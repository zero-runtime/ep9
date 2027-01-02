//! The CommonJS loader (lane L5 design 7.3; stage 2): `require`, `module.exports`, the require
//! cache, JSON files, and node's `-e` names.
//!
//! ```text
//!  require("x")       a host closure per module; its data is [module id, module object]
//!    did the program change a step of the load (Module._load, Module._extensions, a hook, …)?
//!                     ─► node's own steps in `node/module/` (`class.rs`), not this way
//!    Loader::require(id, "x") ─► the id of "x" (builtin table, then oxc_resolver)
//!    K.cjs[name]?  ─► its module.exports                         (the cache; a cycle gives the
//!                                                                 partial exports)
//!    else: module = { id, path, exports: {}, filename, loaded, children, paths }; K.cjs[name] = module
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
//!  K.names("id.list") the same, then an array: module.exports and the value of each name in the list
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

use ep9_bytecode::TsFlags;
use ep9_bytecode::{Instructions, Opcode, VerifiedUnit};
use ep9_frontend::{CodegenError, FileKind};
use ep9_vm::{
    Args, Cx, ErrorKind, HostFn, JsArray, JsKey, JsObject, JsResult, JsString, Local,
    PropertyDescriptor, RequiredModule, Throw,
};

use super::class::{self, Atom, Class, Made, Origin};
use super::error::{BadText, Prop};
use super::facade::{self, Kept};
use super::units::{self, UnitKey, UnitKind};
use super::{Detected, Format, Loader, ModuleId, ResolveError, builtin, typescript};
use crate::keep;
use crate::load::{self, Compile, FileCode, Form, NotCommonJs};
use crate::node::buffer::MAX_STRING;
use crate::node::diagnostics_channel;
use crate::node::source_map::cache as source_map;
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

/// The source of a CommonJS module in its unit text `text`, else `text`.
pub(crate) fn unwrapped(text: &str) -> &str {
    unwrap(text).unwrap_or(text)
}

/// (Each load comes here with the code cache off, so the way through it is a cold one.)
#[inline]
fn compile_wrapped(text: &str, types: Option<TsFlags>) -> Result<VerifiedUnit, CodegenError> {
    match types {
        Some(flags) => ep9_frontend::compile_typescript_wrapper(text, flags),
        None => ep9_frontend::compile_file(text, FileKind::CompletionScript),
    }
}

/// The unit of the CommonJS source of the file `name`: a sloppy script whose completion value is the
/// wrapper function. `types`: it is TypeScript.
pub(crate) fn compile(
    name: &str,
    source: &str,
    types: Option<TsFlags>,
) -> Result<VerifiedUnit, CodegenError> {
    let text = &wrap(source);
    if !load::code_cache_is_on() {
        load::count(Compile::File);
        return compile_wrapped(text, types);
    }
    let form = Form::CommonJs;
    let code = FileCode { form, types, text };
    load::file_code(name, code, || compile_wrapped(text, types))
}

/// [`compile`] for a file that can be an ES module (node's syntax detection).
pub(crate) fn compile_or_module(
    name: &str,
    source: &str,
    types: Option<TsFlags>,
) -> Result<VerifiedUnit, NotCommonJs> {
    let text = &wrap(source);
    if !load::code_cache_is_on() {
        load::count(Compile::File);
        return Ok(compile_wrapped(text, types)?);
    }
    let form = Form::CommonJs;
    let code = FileCode { form, types, text };
    let module = super::module_code(source, types);
    load::detected_code(name, code, module, || compile_wrapped(text, types))
}

/// [`compile`] through the unit cache of the runtime: a module that `require` runs again (its
/// entry left `require.cache`) is compiled at most twice while its file has the same text.
pub(super) fn compile_cached(
    loader: &Rc<RefCell<Loader>>,
    name: &str,
    source: &str,
) -> Result<VerifiedUnit, CodegenError> {
    cached_with(loader, name, source, compile)
}

/// [`compile_or_module`] through the unit cache of the runtime.
pub(super) fn cached_or_module(
    loader: &Rc<RefCell<Loader>>,
    name: &str,
    source: &str,
) -> Result<VerifiedUnit, NotCommonJs> {
    cached_with(loader, name, source, compile_or_module)
}

fn cached_with<E>(
    loader: &Rc<RefCell<Loader>>,
    name: &str,
    source: &str,
    compile: fn(&str, &str, Option<TsFlags>) -> Result<VerifiedUnit, E>,
) -> Result<VerifiedUnit, E> {
    let key = UnitKey::file(UnitKind::CommonJs, name, source);
    units::compile_cached(loader, &key, || {
        let file = super::custom::file_of(name);
        let types = typescript::is(&file).then(|| loader.borrow_mut().typescript.flags(&file));
        compile(name, source, types)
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

/// The closure data of `require` and of its functions is a list: the module id, the module object, `K`, then:
/// `K.loader`.
const MODULE: usize = 1;
const CLASS: usize = 3;
/// `K.cjs`.
const CACHE: usize = 4;
/// `module.filename`, `module.paths` and the list of its folders, as they were at first ([`changed`]).
const FILENAME: usize = 5;
const PATHS: usize = 6;
const FOLDERS: usize = 7;
/// Last non-bare `require.resolve(spec)` fast-hit cache: specifier string, interned
/// `Module._pathCache` key (when `node:module` is open), and resolved string (when closed).
const RESOLVE_SPEC: usize = 8;
const RESOLVE_KEY: usize = 9;
const RESOLVE_VAL: usize = 10;
const DATA: usize = 11;

/// The data of a `require` function.
///
/// The function of `createRequire` has no module object at first ([`make_late_require`]): MODULE is undefined,
/// FILENAME is what the program gave, and PATHS is `module.children` as soon as there is one. [`Data::asks`]
/// makes the object, for each step but [`again`]. No program sees the difference.
#[derive(Clone, Copy)]
struct Data<'s> {
    list: Local<'s, JsArray>,
    id: ModuleId,
    k: Local<'s, JsObject>,
    items: [Local<'s>; DATA],
}

/// The module that a `require` function belongs to.
#[derive(Clone, Copy)]
struct Asks<'s> {
    id: ModuleId,
    module: Local<'s, JsObject>,
    /// FILENAME, PATHS and FOLDERS.
    first: [Local<'s>; 3],
}

impl<'s> Data<'s> {
    /// The data of the function that runs.
    fn of(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<Self> {
        if let Some(list) = cx.closure_data(args.callee()).as_array() {
            let mut items = [Local::undefined(); DATA];
            let read = cx.dense_items(list, 0, &mut items);
            for (i, item) in items.iter_mut().enumerate().skip(read) {
                *item = cx.get_index(list, i as u64)?;
            }
            let [id, _, k, ..] = items;
            if let (Some(id), Some(k)) = (id_of(id), k.as_object()) {
                return Ok(Data { list, id, k, items });
            }
        }
        Err(cx.throw_type_error("ep9_rt: require has no module"))
    }

    fn item(&self, i: usize) -> Local<'s> {
        self.items.get(i).copied().unwrap_or(Local::undefined())
    }

    fn class(&self, cx: &mut Cx<'s>) -> JsResult<Class<'s>> {
        match self.item(CLASS).as_array() {
            Some(class) => Class::read(cx, class),
            None => class::of(cx, self.k),
        }
    }

    /// With the module object.
    fn asks(&self, cx: &mut Cx<'s>, class: &Class<'s>) -> JsResult<Asks<'s>> {
        let (module, first) = match self.item(MODULE).as_object() {
            Some(module) => (module, [FILENAME, PATHS, FOLDERS].map(|i| self.item(i))),
            None => self.make_module(cx, class)?,
        };
        Ok(Asks {
            id: self.id,
            module,
            first,
        })
    }

    #[cold]
    fn make_module(
        &self,
        cx: &mut Cx<'s>,
        class: &Class<'s>,
    ) -> JsResult<(Local<'s, JsObject>, [Local<'s>; 3])> {
        let known = shared(cx)?.loader.borrow().module(self.id);
        let (Some((name, ..)), Some(given)) = (known, self.item(FILENAME).as_string()) else {
            return Err(cx.throw_type_error("ep9_rt: require has no module"));
        };
        let is_url = cx.to_rust_string(given)? != name;
        let origin = Origin::Created(is_url.then(|| given.into()));
        let made = class::new_module(cx, class, None, &name, &origin, Format::Script, false)?;
        if let Some(children) = self.item(PATHS).as_array() {
            let key = class.atom(cx, Atom::Children)?;
            cx.set(made.module, key, children, true)?;
        }
        let key = class.atom(cx, Atom::Paths)?;
        let first = [
            made.filename,
            cx.get(made.module, key)?,
            made.folders.into(),
        ];
        let [filename, paths, folders] = first;
        for (i, v) in [
            (MODULE, made.module.into()),
            (FILENAME, filename),
            (PATHS, paths),
            (FOLDERS, folders),
        ] {
            cx.set_index(self.list, i as u64, v, true)?;
        }
        Ok((made.module, first))
    }

    /// `module` is a child of the module of this function now.
    fn add_child(
        &self,
        cx: &mut Cx<'s>,
        class: &Class<'s>,
        module: Local<'s, JsObject>,
    ) -> JsResult<()> {
        if let Some(parent) = self.item(MODULE).as_object() {
            return class::add_child(cx, class, parent, module, true);
        }
        if let Some(children) = self.item(PATHS).as_array() {
            return class::put_child(cx, children, module, true);
        }
        let children = cx.create_array_from_list(&[module.into()])?;
        cx.set_index(self.list, PATHS as u64, children, true)?;
        Ok(())
    }
}

/// A module id from a JS number (an integer from 0 to 2^32 - 1).
fn id_of(v: Local<'_>) -> Option<ModuleId> {
    let n = v.as_number()?;
    (n.fract() == 0.0 && (0.0..=f64::from(u32::MAX)).contains(&n))
        .then(|| ModuleId::from_raw(n as u32))
}

/// The specifier argument `v` of `require` with the text `text`: a non-empty string (node's `ERR_INVALID_ARG_TYPE` and
/// `ERR_INVALID_ARG_VALUE`).
fn specifier<'s>(cx: &mut Cx<'s>, v: Local<'s>, text: Option<String>) -> JsResult<String> {
    let Some(s) = text else {
        return Err(crate::node::arg_type_error(cx, "id", "string", v));
    };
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

/// Defines `K.req` and `K.names` (the loaders of the `import` facades) at the bootstrap.
pub(crate) fn install<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<()> {
    let f = cx.new_builtin_closure(load_by_id, "req", 1, k);
    cx.create_data_property_or_throw(k, "req", f)?;
    let f = cx.new_builtin_closure(load_names, "names", 1, k);
    cx.create_data_property_or_throw(k, "names", f)?;
    Ok(())
}

/// The `require` function of the module `id` with the object `module`, with `require.resolve`,
/// `require.main` (the module of a CommonJS entry, else undefined), `require.extensions` and
/// `require.cache` (`K.cjs`). `folders`: a list with the items of `module.paths` that no program sees.
pub(crate) fn make_require<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    class: &Class<'s>,
    id: ModuleId,
    module: Local<'s, JsObject>,
    folders: Local<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let name = class.atom(cx, Atom::Filename)?;
    let filename = cx.get(module, name)?;
    let name = class.atom(cx, Atom::Paths)?;
    let paths = cx.get(module, name)?;
    require_of(cx, k, class, id, [module.into(), filename, paths, folders])
}

/// The `require` function of `createRequire(given)` for the file node `id`: its module object comes later
/// ([`Data`]).
pub(crate) fn make_late_require<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    class: &Class<'s>,
    id: ModuleId,
    given: Local<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let none = Local::undefined();
    require_of(cx, k, class, id, [none, given, none, none])
}

fn require_of<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    class: &Class<'s>,
    id: ModuleId,
    [module, filename, paths, folders]: [Local<'s>; 4],
) -> JsResult<Local<'s, JsObject>> {
    let table = keep::cjs_cache(cx, k)?;
    let number = Local::number(f64::from(id.raw()));
    let class_list = class.list().into();
    let none = Local::undefined();
    let data = cx.new_record(&[
        number,
        module,
        k.into(),
        class_list,
        table,
        filename,
        paths,
        folders,
        none,
        none,
        none,
    ]);
    let req = cx.new_builtin_closure(require, "require", 1, data);
    let res = cx.new_builtin_closure(require_resolve, "resolve", 2, data);
    let of_paths = cx.new_builtin_closure(resolve_paths, "paths", 1, data);
    let name = class.atom(cx, Atom::Paths)?;
    cx.create_data_property_or_throw(res, name, of_paths)?;
    let main = keep::main_module(cx, k)?;
    for (atom, v) in [
        (Atom::Resolve, res.into()),
        (Atom::Main, main),
        (Atom::Extensions, class.extensions()),
        (Atom::Cache, table),
    ] {
        let name = class.atom(cx, atom)?;
        cx.create_data_property_or_throw(req, name, v)?;
    }
    Ok(req.into())
}

/// The unit of the CommonJS text `source` of the file `name` that `node/module/` gives; `types`: it is
/// TypeScript, whatever the name says. With `detect`, it can be an ES module.
pub(super) fn unit_of(
    rt: &Shared,
    name: &str,
    source: &str,
    types: bool,
    detect: bool,
) -> Result<VerifiedUnit, NotCommonJs> {
    let same = types == typescript::is(name);
    // (Not the same: a compiler hook gives JavaScript for the name of a TypeScript file.)
    let flags = types && !same;
    let flags = flags.then(|| rt.loader.borrow_mut().typescript.flags(name));
    match (same, detect) {
        (true, true) => cached_or_module(&rt.loader, name, source),
        (true, false) => Ok(compile_cached(&rt.loader, name, source)?),
        (false, true) => compile_or_module(name, source, flags),
        (false, false) => Ok(compile(name, source, flags)?),
    }
}

/// The CommonJS text of a TypeScript file with whitespace in place of its types, or `None` if it
/// does not compile (so the error is reported when it runs).
pub(crate) fn without_types(cx: &mut Cx<'_>, name: &str, source: &str) -> JsResult<Option<String>> {
    let rt = shared(cx)?;
    let unit = unit_of(&rt, name, source, true, false).ok();
    let typed = unit.and_then(|unit| unit.source.clone());
    Ok(typed.as_deref().and_then(unwrap).map(str::to_owned))
}

/// The wrapper function of the CommonJS text `source` of the file `name` that `node/module/` gives;
/// `types`: it is TypeScript, whatever the name says. With `detect`, undefined for a text that is an ES
/// module.
pub(crate) fn compile_text<'s>(
    cx: &mut Cx<'s>,
    name: &str,
    source: &str,
    types: bool,
    detect: bool,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    let unit = unit_of(&rt, name, source, types, detect);
    let is_module = |types: bool| match types {
        true => typescript::module_ok(source),
        false => super::detect::module_ok(source, Compile::File),
    };
    match unit {
        Ok(unit) => cx.run_script_in_wrapper(unit, name, HEAD),
        Err(NotCommonJs::Module(_)) => Ok(Local::undefined()),
        Err(NotCommonJs::Error(e))
            if detect
                && super::is_syntax(&e)
                && (super::detect::is_module_syntax(&e) || is_module(types)) =>
        {
            Ok(Local::undefined())
        }
        Err(NotCommonJs::Error(e)) => Err(throw_compile(cx, name, source, types, &e)),
    }
}

/// The error of a CommonJS text that does not compile: the message of node, and a stack that starts with
/// the place in the file. `types`: the text was compiled as TypeScript.
pub(crate) fn throw_compile(
    cx: &mut Cx<'_>,
    name: &str,
    source: &str,
    types: bool,
    e: &CodegenError,
) -> Throw {
    bad_text(name, source, types, e).throw(cx)
}

/// Whether the file of the module `name` is TypeScript by its name.
fn has_types(name: &str) -> bool {
    typescript::is(&super::custom::file_of(name))
}

/// `e` is the error of the text of [`wrap`]. node compiles the source alone, so its error has another text or place
/// if the source ends too early or closes the wrapper.
pub(super) fn bad_text(name: &str, source: &str, types: bool, e: &CodegenError) -> BadText {
    let own = source.strip_prefix('\u{feff}').unwrap_or(source);
    match super::is_syntax(e).then(|| ep9_frontend::body_error(own, types)) {
        Some(Some(own)) => BadText::new(name, source, &own, 0),
        _ => BadText::new(name, source, e, HEAD),
    }
}

/// The code of a CommonJS file before it runs.
enum Code {
    Unit(Box<VerifiedUnit>),
    Text(String),
}

/// Keeps the source map that the file `name` names, if they are on (`node/source_map/cache.rs`).
#[inline]
fn has_map<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    module: Local<'s, JsObject>,
    name: &str,
    unit: &VerifiedUnit,
) -> JsResult<()> {
    let rt = shared(cx)?;
    if !rt.source_maps.is_on() {
        return Ok(());
    }
    let source = unit.source.as_deref().map_or("", unwrapped);
    source_map::loaded_module(cx, k, &rt, module, [name, source])
}

/// Runs the CommonJS module body of `name` with its `module` object.
fn run_body<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    class: &Class<'s>,
    (id, made): (ModuleId, Made<'s>),
    name: &str,
    code: Code,
) -> JsResult<()> {
    let unit = match code {
        Code::Unit(u) => *u,
        Code::Text(source) => {
            let rt = shared(cx)?;
            match compile_cached(&rt.loader, name, &source) {
                Ok(u) => u,
                Err(e) => return Err(throw_compile(cx, name, &source, has_types(name), &e)),
            }
        }
    };
    let module = made.module;
    has_map(cx, k, module, name, &unit)?;
    let f = cx.run_script_in_wrapper(unit, name, HEAD)?;
    if !f.is_callable() {
        return Err(
            cx.throw_type_error(&format!("ep9_rt: the wrapper of {name} is not a function"))
        );
    }
    let key = class.atom(cx, Atom::Exports)?;
    let exports = cx.get(module, key)?;
    let req = make_require(cx, k, class, id, module, made.folders.into())?;
    let args = [
        exports,
        req.into(),
        module.into(),
        made.filename,
        made.dirname,
    ];
    cx.call(f, exports, &args)?;
    ran(cx, class, module)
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

/// Loads the native addon `name` with the `process.dlopen` that the program sees.
fn load_addon<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    module: Local<'s, JsObject>,
    name: &str,
) -> JsResult<()> {
    let process = crate::node::get(cx, k, "node:process")?;
    let f = cx.get_v(process, "dlopen")?;
    let path = crate::node::path::namespaced(cx, name)?;
    cx.call(f, process, &[module.into(), path])?;
    cx.set(module, "loaded", Local::boolean(true), true)?;
    Ok(())
}

/// `require` of the module `id`: its `module.exports` from the cache, or a load now, and whether it was
/// there already. `asks`: the module that asks (`None`: an `import`).
fn load<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    rt: &Shared,
    id: ModuleId,
    asks: Option<(&Asks<'s>, &Class<'s>)>,
) -> JsResult<(Local<'s>, bool)> {
    cx.check_native_stack()?;
    let from = asks.map(|(asks, _)| asks.id);
    let node = rt.loader.borrow().module(id);
    let Some((name, path, mut format)) = node else {
        return Err(cx.throw_type_error(&format!("ep9_rt: no module with id {}", id.raw())));
    };
    if format == Format::Builtin {
        return Ok((crate::node::get(cx, k, &name)?, true));
    }
    let key = cx.key(&name);
    if let Some(m) = keep::cjs_get(cx, k, key)? {
        if let Some((asks, class)) = asks {
            class::add_child(cx, class, asks.module, m, true)?;
        }
        // An ES module has no exports before it ran.
        if format == Format::Esm && rt.loader.borrow().running.contains(&id) {
            let first = rt.loader.borrow().parents.get(&id).copied();
            return Err(throw_cycle(cx, rt, &name, first, ""));
        }
        return Ok((cx.get(m, "exports")?, true));
    }
    let Some(path) = path else {
        return Err(cx.throw_type_error(&format!("ep9_rt: {name} has no file")));
    };
    {
        let mut loader = rt.loader.borrow_mut();
        // The program deleted it in `require.cache`, or only a URL of the file with a query was loaded: the
        // file can be another one now.
        let decided = loader
            .graph
            .node(id)
            .is_some_and(|n| n.detected && !n.loaded);
        if loader.ran.contains(&id) || decided && !loader.facades.waits(id) {
            loader.forget(id);
            format = loader.format_of(&name).unwrap_or(format);
        }
    }
    let first = format;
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
            Detected::Bad(e) => {
                return Err(throw_compile(cx, &name, &source, has_types(&name), &e));
            }
        }
        rt.loader.borrow_mut().detect(id, format);
    }
    if format != Format::Esm {
        // A file of the unit folder takes no unit here: its line and its warning (`load.rs`).
        load::refuse(&path);
    }
    let own;
    let (origin, class) = match asks {
        Some((asks, class)) => (Origin::Required(asks.module.into()), class),
        None => {
            own = class::of(cx, k)?;
            (Origin::Imported, &own)
        }
    };
    let runs = !matches!(format, Format::Esm | Format::Json | Format::Addon);
    let made = class::new_module(cx, class, None, &name, &origin, first, runs)?;
    let module = made.module;
    keep::cjs_set(cx, k, key, module)?;
    rt.loader.borrow_mut().starts(id, from);
    let r = (|| match format {
        Format::Esm => load_esm(cx, rt, module, &name, from),
        Format::Json => {
            let text = read_source(cx, &path)?;
            load_json(cx, k, module, &name, &text)
        }
        Format::Addon => {
            if asks.is_none() {
                crate::node::addon::imported(cx, k, &rt.addons)?;
            }
            load_addon(cx, k, module, &name)
        }
        _ => {
            let code = match code {
                Some(code) => code,
                None => Code::Text(read_source(cx, &path)?),
            };
            run_body(cx, k, class, (id, made), &name, code)
        }
    })();
    rt.loader.borrow_mut().ends(id);
    if let Err(t) = r {
        // node drops a module that threw from the cache, so a later require runs it again.
        let at = cx.thrown_at();
        let e = cx.catch_exception(t)?;
        keep::cjs_delete(cx, k, &name)?;
        rt.loader.borrow_mut().ran.remove(&id);
        if let Some((asks, class)) = asks {
            class::drop_child(cx, class, asks.module, module)?;
        }
        return Err(cx.throw_again(e, at));
    }
    let key = class.atom(cx, Atom::Exports)?;
    Ok((cx.get(module, key)?, false))
}

/// The text of a module file, or the thrown error.
fn read_source(cx: &mut Cx<'_>, path: &Path) -> JsResult<String> {
    super::read_text(path).map_err(|e| e.throw(cx))
}

// ---- require() of an ES module (HH-4) ----------------------------------------------------------

/// Runs the ES module `name` and its graph now and sets `module.exports`. The errors of node:
/// `ERR_REQUIRE_ASYNC_MODULE` if a module of the graph has a top-level `await`,
/// `ERR_REQUIRE_CYCLE_MODULE` if one of them runs now.
pub(crate) fn load_esm<'s>(
    cx: &mut Cx<'s>,
    rt: &Shared,
    module: Local<'s, JsObject>,
    name: &str,
    from: Option<ModuleId>,
) -> JsResult<()> {
    rt.loader.borrow_mut().walks();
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

/// The error of a `require` of `name` from `node/module/`, if it is an ES module that runs
/// now. `from`: the file that asked for it first.
pub(crate) fn check_cycle(
    cx: &mut Cx<'_>,
    rt: &Shared,
    name: &str,
    from: Option<ModuleId>,
) -> JsResult<()> {
    let runs = {
        let loader = rt.loader.borrow();
        loader.format_of(name) == Some(Format::Esm) && loader.runs(name)
    };
    match runs {
        true => Err(throw_cycle(cx, rt, name, from, "")),
        false => Ok(()),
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

/// Does `specifier` name a package of a `node_modules` folder?
fn is_bare(specifier: &str) -> bool {
    !specifier.starts_with(['.', '/', '#'])
        && !specifier.starts_with("node:")
        && !builtin::is_bare(specifier)
        && !Path::new(specifier).is_absolute()
}

/// Must node's own steps answer for `specifier` in a module: the program changed the extensions, the file
/// name of the module, or the folders of a bare name (`module.paths`)?
fn changed<'s>(
    cx: &mut Cx<'s>,
    class: &Class<'s>,
    asks: &Asks<'s>,
    specifier: Option<&str>,
) -> JsResult<bool> {
    if class::extensions_changed(cx, class) {
        return Ok(true);
    }
    let name = class.atom(cx, Atom::Filename)?;
    let [filename, first_paths, folders] = asks.first;
    if !cx.get(asks.module, name)?.is_same_bits(&filename) {
        return Ok(true);
    }
    if !specifier.is_some_and(is_bare) {
        return Ok(false);
    }
    let name = class.atom(cx, Atom::Paths)?;
    let paths = cx.get(asks.module, name)?;
    if !paths.is_same_bits(&first_paths) {
        return Ok(true);
    }
    match (paths.as_array(), folders.as_array()) {
        (Some(paths), Some(folders)) => Ok(!same_items(cx, paths, folders)?),
        // node: only the global folders.
        _ => Ok(true),
    }
}

/// Have the two lists the same strings (the same objects in memory) at the same places?
fn same_items<'s>(cx: &mut Cx<'s>, a: Local<'s, JsArray>, b: Local<'s, JsArray>) -> JsResult<bool> {
    let length = cx.array_length(a).unwrap_or(0);
    if cx.array_length(b) != Some(length) {
        return Ok(false);
    }
    let mut from = [[Local::undefined(); class::MOST_FOLDERS]; 2];
    let [ours, theirs] = &mut from;
    let read = cx.dense_items(a, 0, ours).min(cx.dense_items(b, 0, theirs));
    if ours
        .iter()
        .zip(&*theirs)
        .take(read)
        .any(|(a, b)| !a.is_same_bits(b))
    {
        return Ok(false);
    }
    for i in read as u64..length {
        if !cx.get_index(a, i)?.is_same_bits(&cx.get_index(b, i)?) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The text of a specifier, if it is a string.
fn text_of<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Option<String>> {
    match v.as_string() {
        Some(text) => Ok(Some(cx.to_rust_string(text)?)),
        None => Ok(None),
    }
}

/// RangeError "Invalid string length" for a request that is too long for the key that node makes of it first
/// (`Module._load`: the folder of the module `id` that asks, a NUL, the request).
#[inline(always)]
fn check_request<'s>(
    cx: &mut Cx<'s>,
    rt: &Shared,
    id: ModuleId,
    request: Local<'s>,
) -> JsResult<()> {
    match request.as_string() {
        Some(text) if cx.string_len(text) > MAX_STRING / 2 => long_request(cx, rt, id, text),
        _ => Ok(()),
    }
}

#[cold]
#[inline(never)]
fn long_request<'s>(
    cx: &mut Cx<'s>,
    rt: &Shared,
    id: ModuleId,
    request: Local<'s, JsString>,
) -> JsResult<()> {
    let asks = rt.loader.borrow().module(id).and_then(|(_, path, _)| path);
    let folder = asks.as_deref().and_then(Path::parent);
    let folder = folder.map_or(0, |f| f.to_string_lossy().encode_utf16().count());
    if cx.string_len(request) + 1 + folder > MAX_STRING {
        return Err(cx.throw_range_error("Invalid string length"));
    }
    Ok(())
}

/// The answer of a `require` function that got `specifier` more than once before, as node gives it
/// (`relativeResolveCache` of `Module._load`: the same module and the same specifier give the same file while
/// that is in `Module._cache`, whatever changed on the disk, in `module.paths` or in the extensions). `None`:
/// the caller takes the steps.
///
/// | Guard | Why |
/// |---|---|
/// | the class is not open, or `module.require`, `Module._load` and `Module._cache` are the first ones | node asks these 3 before its table |
/// | a module that this very `require` did not load: also `Module._resolveFilename`, and no hook was ever there | it is not in node's table |
/// | the file is in `require.cache` with an object | a deleted one loads again; the caller has the error |
/// | a built-in module has no entry there | the entry goes first, not for `node:` |
/// | an ES module does not run now | the error of a cycle |
fn again<'s>(
    cx: &mut Cx<'s>,
    rt: &Shared,
    data: &Data<'s>,
    class: &Class<'s>,
    (given, specifier): (Local<'s>, &str),
) -> JsResult<Option<Local<'s>>> {
    let known = rt.loader.borrow().known_again(data.id, specifier);
    let (Some((name, format, loads)), Some(cache)) = (known, data.item(CACHE).as_object()) else {
        return Ok(None);
    };
    let builtin = format == Format::Builtin;
    let of = (data.item(MODULE).as_object(), cache.into());
    if class::is_open(rt) && !class::loads_as_first(cx, rt, class, of, !loads)? {
        return Ok(None);
    }
    if builtin {
        if !specifier.starts_with("node:") {
            // (The name of a built-in module is no array index. A string of the code is a key already.)
            let over = match cx.as_key(given) {
                Some(key) => cx.get(cache, key)?,
                None => cx.get(cache, specifier)?,
            };
            if !over.is_undefined() {
                return Ok(None);
            }
        }
        let mods = class.atom(cx, Atom::Mods)?;
        let exports = keep::mods_get_by(cx, (data.k, mods), &name)?;
        return Ok((!exports.is_undefined()).then_some(exports));
    }
    let Some(module) = cx.get(cache, name.as_str())?.as_object() else {
        return Ok(None);
    };
    if format == Format::Esm && rt.loader.borrow().runs(&name) {
        return Ok(None);
    }
    cx.check_native_stack()?;
    data.add_child(cx, class, module)?;
    let key = class.atom(cx, Atom::Exports)?;
    Ok(Some(cx.get(module, key)?))
}

/// `require(specifier)`, told to the channel `module.require` if somebody listens (`wrapModuleLoad`).
fn require<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if diagnostics_channel::any(&*shared(cx)?) && args.get(0).is_string() {
        let parts = cx.closure_data(args.callee());
        let id = args.get(0);
        let data = Data::of(cx, &args)?;
        let untraced = (untraced_require as HostFn, parts);
        let traced = diagnostics_channel::tell_sync(cx, "module.require", untraced, id, |cx| {
            let class = data.class(cx)?;
            let module = data.asks(cx, &class)?.module;
            let file = cx.get(module, "filename")?;
            let o = cx.new_object_with_proto(Local::null());
            cx.create_data_property_or_throw(o, "parentFilename", file)?;
            cx.create_data_property_or_throw(o, "id", id)?;
            Ok(o.into())
        })?;
        if let Some(exports) = traced {
            return Ok(exports);
        }
    }
    untraced_require(cx, this, args, nt)
}

fn untraced_require<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let rt = shared(cx)?;
    let given = args.get(0);
    let k = data.k;
    let mut class = data.class(cx)?;
    let text = text_of(cx, given)?;
    if let Some(text) = &text
        && let Some(exports) = again(cx, &rt, &data, &class, (given, text))?
    {
        return Ok(exports);
    }
    let asks = data.asks(cx, &class)?;
    let changed = changed(cx, &class, &asks, text.as_deref())?;
    if changed || class::is_open(&rt) {
        if changed {
            class = class::open(cx, k)?;
        }
        if let Some(exports) = crate::node::module::enter(cx, &class, asks.module, given, changed)?
        {
            return Ok(exports);
        }
    }
    // If `require.resolve` cached this specifier before `node:module` opened (e.g. a symlink that
    // was later replaced on disk), open `node:module` (migrating the cache into `Module._pathCache`)
    // and delegate to `enter()` so cold `require` loads the exact same target as `require.resolve`.
    let has_resolved_cache = !class::is_open(&rt) && rt.loader.borrow().has_resolved_path_cache();
    if has_resolved_cache
        && let (Some(req_s), Some(spec)) = (given.as_string(), text.as_deref())
        && let Some(key_str) =
            crate::node::module::resolve_cache_key_str(cx, req_s, spec, asks.first[0], false)?
    {
        let cached_path = {
            let loader = rt.loader.borrow();
            loader.resolved_path_hit(&key_str).map(str::to_owned)
        };
        if let Some(cached_path) = cached_path {
            // Preserve `K.cjs` non-object slot validation without running getters or bypassing
            // `enter()` (keeps `K.cjs[require.resolve('./c.js')] = 5; require('./c.js')` throwing
            // `TypeError`, while preserving `module.require` hooks, getters, and package checks).
            let cjs_key = cx.key("cjs");
            if let Some(cjs_v) = cx.stored_prop(k.into(), cjs_key) {
                let Some(cjs_obj) = cjs_v.as_object() else {
                    return Err(cx.throw_type_error("ep9_rt: K.cjs is not an object"));
                };
                let name_key = cx.key(&cached_path);
                if let Some(v) = cx.stored_prop(cjs_obj.into(), name_key)
                    && !v.is_undefined()
                    && v.as_object().is_none()
                {
                    return Err(cx.throw_type_error(&format!(
                        "ep9_rt: require.cache[{cached_path:?}] is not a module object"
                    )));
                }
            }
            class = class::open(cx, k)?;
            if let Some(exports) =
                crate::node::module::enter(cx, &class, asks.module, given, false)?
            {
                return Ok(exports);
            }
        }
    }
    // (A `require` of the program got the request above, as in node.)
    check_request(cx, &rt, data.id, given)?;
    let spec = specifier(cx, given, text)?;
    // One short borrow: the resolver runs no JS (rule G-5).
    let to = rt.loader.borrow_mut().require(asks.id, &spec);
    let to = match to {
        Ok(to) => to,
        Err(e) => return Err(e.throw(cx)),
    };
    // A built-in module that the program put another module over in `require.cache`.
    if !spec.starts_with("node:")
        && rt.loader.borrow().is_builtin(to)
        && let Some(m) = keep::cjs_get(cx, k, spec.as_str())?
    {
        class::add_child(cx, &class, asks.module, m, true)?;
        return cx.get(m, "exports");
    }
    let (exports, was_there) = load(cx, k, &rt, to, Some((&asks, &class)))?;
    let mut loader = rt.loader.borrow_mut();
    match was_there {
        true => loader.remember(asks.id, &spec, to),
        false => loader.loads(asks.id, &spec, to),
    }
    Ok(exports)
}

/// True if `module.paths` is still the initial packed dense array (no getter on `module.paths`,
/// no array-like `.length` getter, and no element getter).
fn paths_are_plain_dense(
    cx: &Cx<'_>,
    module: Local<'_, JsObject>,
    paths_key: Local<'_, JsKey>,
    expected: Local<'_>,
) -> bool {
    if !cx.own_is_as(module, paths_key, expected, false) {
        return false;
    }
    let Some(len) = cx.array_length(expected) else {
        return false;
    };
    if len == 0 {
        return true;
    }
    let Some(want) = usize::try_from(len).ok().filter(|&n| n <= 32) else {
        return false;
    };
    let mut items = [Local::undefined(); 32];
    cx.dense_items(expected, 0, items.get_mut(..want).unwrap_or_default()) == want
}

/// True if `module` still has a truthy stored `id`, its initial stored `filename`, and its initial
/// packed dense `paths` array (matching every parent property `_resolveLookupPaths` reads before
/// `_findPath` consults `Module._pathCache`).
fn module_parent_ok<'s>(
    cx: &mut Cx<'s>,
    class: &Class<'s>,
    module: Local<'s, JsObject>,
    expected_filename: Local<'s>,
    expected_paths: Local<'s>,
) -> JsResult<bool> {
    let id_key = cx.key("id");
    if !cx
        .stored_prop(module.into(), id_key)
        .is_some_and(|v| cx.to_boolean(v))
    {
        return Ok(false);
    }
    let fn_key = class.atom(cx, Atom::Filename)?;
    if !cx.own_is_as(module, fn_key, expected_filename, false) {
        return Ok(false);
    }
    let paths_key = class.atom(cx, Atom::Paths)?;
    Ok(paths_are_plain_dense(cx, module, paths_key, expected_paths))
}

/// True if a materialized module's `id`, `filename`, or `paths` changed from its initial plain
/// state (false when a lazy `createRequire` module object has not even been materialized yet).
fn module_parent_changed<'s>(
    cx: &mut Cx<'s>,
    class: &Class<'s>,
    data: &Data<'s>,
) -> JsResult<bool> {
    let Some(module) = data.item(MODULE).as_object() else {
        return Ok(false);
    };
    Ok(!module_parent_ok(
        cx,
        class,
        module,
        data.item(FILENAME),
        data.item(PATHS),
    )?)
}

/// `require.resolve(specifier, options)`: the file name, or the id of a built-in module as given.
fn require_resolve<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let rt = shared(cx)?;
    let k = data.k;
    let mut class = data.class(cx)?;
    let (given, options) = (args.get(0), args.get(1));

    // Fast repeat-hit path for unpatched `require.resolve(str)` with no options: checks live
    // `Module._pathCache` directly when `node:module` is open (respecting deletes/injections and
    // `node:path` patches), or the pre-open cache when `node:module` is closed. Zero syscalls.
    if options.is_undefined_or_null()
        && given.is_string()
        && cx.prototype_changes().is_some()
        && given.is_same_bits(&data.item(RESOLVE_SPEC))
        && !class::extensions_changed(cx, &class)
        && !module_parent_changed(cx, &class, &data)?
    {
        if class::is_open(&rt) {
            if let Some(cache_key) = cx.as_key(data.item(RESOLVE_KEY)) {
                match crate::node::module::lookup_path_cache(cx, &class, cache_key)? {
                    crate::node::module::ResolveHit::Hit(val) => return Ok(val),
                    crate::node::module::ResolveHit::Miss
                    | crate::node::module::ResolveHit::Fallback => {}
                }
            }
        } else if let Some(val) = data.item(RESOLVE_VAL).as_string()
            && crate::node::module::path_hooks_clean_preopen(cx, k)?
        {
            return Ok(val.into());
        }
    }

    let asks = data.asks(cx, &class)?;
    let text = text_of(cx, given)?;
    // (A `node:` id that is no module is a file that is not there, for this function only.)
    let unknown = text.as_deref().is_some_and(|text| {
        text.starts_with("node:") && matches!(builtin::lookup(text), builtin::Builtin::Unknown)
    });
    let parent_changed = !module_parent_ok(cx, &class, asks.module, asks.first[0], asks.first[1])?;
    let preopen_path_patched =
        !class::is_open(&rt) && !crate::node::module::path_hooks_clean_preopen(cx, k)?;
    let changed = unknown
        || !options.is_undefined_or_null()
        || parent_changed
        || preopen_path_patched
        || changed(cx, &class, &asks, text.as_deref())?;

    // Check `Module._pathCache` (or the pre-open mirror) for non-bare paths when unpatched,
    // handling freshly-constructed strings that did not match `RESOLVE_SPEC` by pointer identity.
    // Verified hits return immediately; misses still flow through `resolve_require` so any
    // user-seeded `_pathCache` or patched `path.resolve`/`path.normalize` is respected.
    let mut path_cache_key: Option<Local<'s, JsKey>> = None;
    let mut preopen_key: Option<String> = None;
    let mut already_resolved_open = false;
    let mut force_full_resolve = false;
    if !changed
        && options.is_undefined_or_null()
        && let (Some(req_s), Some(spec)) = (given.as_string(), text.as_deref())
        && crate::node::module::is_path_cache_request(spec)
    {
        if class::is_open(&rt) {
            // Check that `Module` resolution hooks (e.g. `Module._resolveFilename`) are still
            // unpatched BEFORE constructing the `_pathCache` key, so a patched resolver can still
            // handle requests near `MAX_STRING` without hitting `RangeError`, and unpatched
            // lookups validate the exact `_pathCache` key length (`concat_all`).
            if let Some(path_cache) = crate::node::module::plain_path_cache(cx, &class)?
                && let Some(cache_key) =
                    crate::node::module::resolve_cache_key(cx, req_s, spec, asks.first[0])?
            {
                match crate::node::module::read_path_cache(cx, path_cache, cache_key) {
                    crate::node::module::ResolveHit::Hit(_) => {
                        // Validate caller's nearest `package.json` (Node calls `trySelf` before
                        // `_findPath`, and a patched `path.join` could mutate `_pathCache`
                        // during lookup), then re-read live `Module._pathCache`. If `trySelf`
                        // can match `spec` (e.g. `name: ""` or `"."` with `exports`), run the
                        // full resolver.
                        if !crate::node::module::validate_parent_package(
                            cx,
                            &class,
                            asks.first[0],
                            spec,
                        )? {
                            force_full_resolve = true;
                        } else if let crate::node::module::ResolveHit::Hit(val) =
                            crate::node::module::lookup_path_cache(cx, &class, cache_key)?
                        {
                            cx.set_dense_item(data.list, RESOLVE_SPEC as u64, req_s);
                            cx.set_dense_item(data.list, RESOLVE_KEY as u64, cache_key);
                            return Ok(val);
                        }
                    }
                    crate::node::module::ResolveHit::Miss => {
                        // Validate caller's nearest `package.json` on cold open misses too so
                        // `ModuleItem::Nearest` is populated before `RESOLVE_KEY` is cached
                        // (matching Node's `trySelf` step and `human_fast_paths(false)`).
                        if !crate::node::module::validate_parent_package(
                            cx,
                            &class,
                            asks.first[0],
                            spec,
                        )? {
                            force_full_resolve = true;
                        } else if let crate::node::module::ResolveHit::Hit(val) =
                            crate::node::module::lookup_path_cache(cx, &class, cache_key)?
                        {
                            cx.set_dense_item(data.list, RESOLVE_SPEC as u64, req_s);
                            cx.set_dense_item(data.list, RESOLVE_KEY as u64, cache_key);
                            return Ok(val);
                        } else {
                            path_cache_key = Some(cache_key);
                        }
                    }
                    crate::node::module::ResolveHit::Fallback => {}
                }
            }
        } else if cx.prototype_changes().is_some()
            && let Some(cache_key_str) =
                crate::node::module::resolve_cache_key_str(cx, req_s, spec, asks.first[0], true)?
        {
            let (validated, hit) = {
                let loader = rt.loader.borrow();
                (
                    loader.is_resolve_parent_validated(asks.id),
                    loader.resolved_path_hit(&cache_key_str).map(str::to_owned),
                )
            };
            match (validated, hit) {
                (true, Some(cached)) => {
                    let val = cx.new_string(&cached)?;
                    cx.set_dense_item(data.list, RESOLVE_SPEC as u64, req_s);
                    cx.set_dense_item(data.list, RESOLVE_VAL as u64, val);
                    return Ok(val.into());
                }
                (false, Some(_)) => {
                    // A second caller hit a path cached pre-open by another module: open
                    // `node:module` (migrating the shared cache into `Module._pathCache`) so
                    // package validation and live cache lookup share one authoritative table.
                    class = class::open(cx, k)?;
                    if let Some(name) = crate::node::module::resolve_require(
                        cx,
                        &class,
                        asks.module,
                        given,
                        options,
                        false,
                    )? {
                        return Ok(name);
                    }
                    already_resolved_open = true;
                }
                (_, None) => {
                    preopen_key = Some(cache_key_str);
                }
            }
        }
    }

    if !already_resolved_open && (changed || force_full_resolve || class::is_open(&rt)) {
        if changed {
            class = class::open(cx, k)?;
        }
        if let Some(name) = crate::node::module::resolve_require(
            cx,
            &class,
            asks.module,
            given,
            options,
            changed || force_full_resolve,
        )? {
            return Ok(name);
        }
    }
    check_request(cx, &rt, data.id, given)?;
    let Some(spec) = text else {
        return Err(crate::node::arg_type_error(cx, "request", "string", given));
    };
    if matches!(builtin::lookup(&spec), builtin::Builtin::Known(_)) {
        return Ok(cx.new_string(&spec)?.into());
    }
    let to = rt.loader.borrow_mut().require(asks.id, &spec);
    let (name, exact_utf8) = match to.map(|id| rt.loader.borrow().module(id)) {
        Ok(Some((name, path, _))) => {
            let exact = path
                .as_ref()
                .is_none_or(|p| p.to_str() == Some(name.as_str()));
            (name, exact)
        }
        Ok(None) => return Err(cx.throw_type_error("ep9_rt: a resolved id has no module")),
        Err(e) => return Err(e.throw(cx)),
    };
    let resolved_js = cx.new_string(&name)?;
    if exact_utf8 && let Some(req_s) = given.as_string() {
        if let Some(cache_key) = path_cache_key {
            crate::node::module::store_path_cache(cx, &class, cache_key, resolved_js)?;
            cx.set_dense_item(data.list, RESOLVE_SPEC as u64, req_s);
            cx.set_dense_item(data.list, RESOLVE_KEY as u64, cache_key);
        } else if !class::is_open(&rt)
            && let Some(cache_key_str) = preopen_key
        {
            rt.loader
                .borrow_mut()
                .remember_resolved_path(asks.id, &cache_key_str, &name);
            cx.set_dense_item(data.list, RESOLVE_SPEC as u64, req_s);
            cx.set_dense_item(data.list, RESOLVE_VAL as u64, resolved_js);
        }
    }
    Ok(resolved_js.into())
}

/// `require.resolve.paths(specifier)`: the folders that the search looks into, or null for a built-in
/// module.
fn resolve_paths<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let class = class::open(cx, data.k)?;
    let module = data.asks(cx, &class)?.module;
    crate::node::module::resolve_paths(cx, &class, module, args.get(0))
}

/// `K.req(id)`: the exports of the built-in module `id` (the facade modules of `import`; mod.rs), or
/// the `module.exports` of the CommonJS module `id`. Any other id is a `TypeError`.
fn load_by_id<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    load_imported(cx, &args, id_of(args.get(0)))
}

/// The exports of the module `id` for a facade function.
fn load_imported<'s>(
    cx: &mut Cx<'s>,
    args: &Args<'s>,
    id: Option<ModuleId>,
) -> JsResult<Local<'s>> {
    let k = keep::of_callee(cx, args)?;
    let rt = shared(cx)?;
    let node = id.and_then(|id| rt.loader.borrow().module(id));
    // (`require` ran an ES module, and the file is CommonJS now: its module object can still be there.)
    let is_fit =
        |id: ModuleId, format| format != Format::Esm || rt.loader.borrow().ran.contains(&id);
    match (id, node) {
        (Some(id), Some((name, path, format))) if is_fit(id, format) => {
            if format != Format::Builtin {
                if format == Format::Addon {
                    crate::node::addon::imported(cx, k, &rt.addons)?;
                }
                let mut class = class::of(cx, k)?;
                let changed = class::extensions_changed(cx, &class);
                if changed || class::is_open(&rt) {
                    if changed {
                        class = class::open(cx, k)?;
                    }
                    let file = path.map_or_else(|| name.clone(), |p| p.display().to_string());
                    if let Some(exports) =
                        crate::node::module::imported(cx, &class, &name, &file, changed)?
                    {
                        return Ok(exports);
                    }
                }
            }
            Ok(load(cx, k, &rt, id, None)?.0)
        }
        _ => {
            Err(cx.throw_type_error("ep9_rt: K.req needs the id of a CommonJS or built-in module"))
        }
    }
}

/// `K.names("id.list")`: `[module.exports, the value of each name]` of the CommonJS module `id`, in the order
/// of [`Facades::exported`](facade::Facades::exported). A name that is no own property, or whose getter
/// throws, is undefined (node's `createCJSModuleWrap`).
fn load_names<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let said = match args.get(0).as_string() {
        Some(said) => facade::Facades::said(&cx.to_rust_string(said)?),
        None => None,
    };
    let exports = load_imported(cx, &args, said.map(|(id, _)| id))?;
    let list = said.map_or(0, |(_, list)| list);
    let (names, places) = {
        let rt = shared(cx)?;
        let loader = rt.loader.borrow();
        let names = loader.facades.exported(list).collect::<Vec<Rc<str>>>();
        (names, loader.facades.places(list))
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

/// Does the code of the wrapper `unit` read its parameters `require` or `module`, or has it another way to
/// them (`arguments`, a direct eval, a closure: the code copies the parameter then; a debugger)? True for a
/// long text without a look at all of it.
fn names_module(unit: &VerifiedUnit) -> bool {
    /// More code than this can read them.
    const MOST_BYTES: usize = 1 << 12;
    // Function 0 is the script, function 1 the wrapper.
    let Some(wrapper) = unit.unit().functions.get(1) else {
        return true;
    };
    if wrapper.parameter_count != 5 || wrapper.bytecode.len() > MOST_BYTES {
        return true;
    }
    Instructions::new(&wrapper.bytecode).any(|instruction| {
        let Ok(instruction) = instruction else {
            return true;
        };
        let other_way = matches!(
            instruction.opcode,
            Opcode::CreateMappedArguments
                | Opcode::CreateUnmappedArguments
                | Opcode::CreateRestParameter
                | Opcode::Debugger
        );
        other_way
            || (0..instruction.operand_count()).any(|i| {
                instruction.operand_kind(i).is_register()
                    && matches!(instruction.register(i).parameter_index(), Some(1 | 2))
            })
    })
}

/// A CommonJS entry whose code does not name `module` or `require`: no one has its module object yet.
pub(crate) struct LateMain {
    name: String,
    format: Format,
    end: Option<End>,
}

/// How the code of an entry ended.
#[derive(Clone, Copy)]
enum End {
    Done,
    Threw,
}

/// The module object of an entry of [`run_alone`], which another module asks for now. Its exports are in `K`.
pub(crate) fn make_late_main<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    class: &Class<'s>,
) -> JsResult<()> {
    let Some(exports) = keep::main_exports(cx, k)? else {
        return Ok(());
    };
    let Some(LateMain { name, format, end }) = shared(cx)?.late_main.take() else {
        return Ok(());
    };
    let made = class::new_module(cx, class, Some("."), &name, &Origin::Main, format, true)?;
    let key = class.atom(cx, Atom::Exports)?;
    cx.set(made.module, key, exports, true)?;
    keep::set_main_module(cx, k, made.module)?;
    match end {
        Some(End::Threw) => return Ok(()),
        Some(End::Done) => ran(cx, class, made.module)?,
        None => {}
    }
    keep::cjs_set(cx, k, name.as_str(), made.module)
}

/// Turn 0 threw `t`: the entry is in no cache then, as in node.
fn main_threw<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, name: &str, t: Throw) -> JsResult<()> {
    let at = cx.thrown_at();
    let e = cx.catch_exception(t)?;
    keep::cjs_delete(cx, k, name)?;
    Err(cx.throw_again(e, at))
}

/// The code of `module` came to its end.
fn ran<'s>(cx: &mut Cx<'s>, class: &Class<'s>, module: Local<'s, JsObject>) -> JsResult<()> {
    class.set_executing(cx, module, false)?;
    let key = class.atom(cx, Atom::Loaded)?;
    cx.set(module, key, Local::boolean(true), true)?;
    Ok(())
}

/// The body of an entry that does not name `module` or `require` ([`names_module`]): the objects for them
/// are made when another module asks for one (`require.main`, `require.cache`: [`class::of`]).
fn run_alone<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    (id, name, format): (ModuleId, String, Format),
    unit: VerifiedUnit,
) -> JsResult<()> {
    let rt = shared(cx)?;
    let exports = cx.new_object();
    keep::set_main_exports(cx, k, exports)?;
    let filename = cx.new_string(&name)?;
    let dirname = Path::new(&name).parent().unwrap_or(Path::new("."));
    let dirname = cx.new_string(&dirname.display().to_string())?;
    let f = cx.run_script_in_wrapper(unit, &name, HEAD)?;
    rt.late_main.replace(Some(LateMain {
        name: name.clone(),
        format,
        end: None,
    }));
    rt.loader.borrow_mut().starts(id, None);
    let none = Local::undefined();
    let args = [exports.into(), none, none, filename.into(), dirname.into()];
    let r = cx.call(f, exports, &args);
    rt.loader.borrow_mut().ends(id);
    if let Some(main) = rt.late_main.borrow_mut().as_mut() {
        main.end = Some(if r.is_ok() { End::Done } else { End::Threw });
        return r.map(|_| ());
    }
    // (Its module object came while it ran.)
    if let Err(t) = r {
        return main_threw(cx, k, &name, t);
    }
    let class = class::of(cx, k)?;
    match keep::main_module(cx, k)?.as_object() {
        Some(module) => ran(cx, &class, module),
        None => Ok(()),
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
    // (`-r` of the same file: the loader has it, and it does not run again)
    if !rt.node.list("--require").is_empty() && keep::cjs_get(cx, k, name.as_str())?.is_some() {
        return Ok(());
    }
    // (The client of `--inspect` reads `module` and `require` in a frame of any entry; a source map belongs to a module
    // object.)
    let is_seen = rt.inspect.get().is_some() || rt.source_maps.is_on();
    let unit = match unit {
        Some(unit) if !is_seen && !names_module(&unit) && keep::loader(cx, k)?.is_none() => {
            return run_alone(cx, k, (id, name, format), unit);
        }
        unit => unit,
    };
    let class = class::of(cx, k)?;
    let runs = !matches!(format, Format::Json | Format::Addon);
    let origin = Origin::Main;
    let made = class::new_module(cx, &class, Some("."), &name, &origin, format, runs)?;
    let module = made.module;
    keep::set_main_module(cx, k, module)?;
    keep::cjs_set(cx, k, name.as_str(), module)?;
    if format == Format::Json {
        let text = read_source(cx, &path)?;
        return load_json(cx, k, module, &name, &text);
    }
    if format == Format::Addon {
        return load_addon(cx, k, module, &name);
    }
    let code = match unit {
        Some(unit) => Code::Unit(Box::new(unit)),
        None => Code::Text(read_source(cx, &path)?),
    };
    rt.loader.borrow_mut().starts(id, None);
    let r = run_body(cx, k, &class, (id, made), &name, code);
    rt.loader.borrow_mut().ends(id);
    match r {
        Ok(()) => Ok(()),
        Err(t) => main_threw(cx, k, &name, t),
    }
}

/// A `require` that starts from the folder `cwd` (node's parent of the modules of `-r`).
pub(crate) fn require_from<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    cwd: &Path,
) -> JsResult<Local<'s>> {
    let class = class::of(cx, k)?;
    let file = cwd.join(EVAL_FILE).display().to_string();
    let (own, format) = (Some(super::PRELOAD_NAME), Format::Script);
    let made = class::new_module(cx, &class, own, &file, &Origin::Eval, format, false)?;
    let id = shared(cx)?.loader.borrow_mut().preload_node();
    Ok(make_require(cx, k, &class, id, made.module, made.folders.into())?.into())
}

/// node's names of `-e` code (`EntryKind::Auto`): `require` (from the cwd), `module`, `exports`,
/// `__filename` (`[eval]`) and `__dirname` (`.`) as writable, enumerable, configurable
/// properties of the global object. `id` is the graph node of `[eval]`.
pub(crate) fn install_eval<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    id: ModuleId,
    cwd: &Path,
    shown: &str,
) -> JsResult<()> {
    let filename = cwd.join(shown).display().to_string();
    let class = class::of(cx, k)?;
    let (own, format) = (Some(shown), Format::Script);
    let made = class::new_module(cx, &class, own, &filename, &Origin::Eval, format, false)?;
    let module = made.module;
    let req = make_require(cx, k, &class, id, module, made.folders.into())?;
    let exports = cx.get(module, "exports")?;
    let file = cx.new_string(shown)?;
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

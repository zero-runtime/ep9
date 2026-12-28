//! The loader's side of `module.registerHooks()` (`node/lib/module_hooks.js`): the answers and the
//! modules that the hooks of a program gave, until the VM asks for them.
//!
//! ```text
//!  import(x) ─► the VM's import hook (HH-13) ─► module_hooks.js walks the graph: its hooks run
//!       n.answer(R, "x", N)       the module R asked for "x" and gets N; n.answerImport for the import()
//!       n.giveModule(N, …) ─► its requests (the unit is compiled here, once)
//!       n.giveCommonJS(N, names), n.giveText(N, type, text), n.giveBuiltin(N)
//!  then the VM loads the graph: Loader::resolve, load_plan and Hooks::text look here first. No JS code
//!  runs in that walk (rule G-5)
//! ```
//!
//! The name of a module in the VM's map: the path of a `file:` URL with no query and no fragment, as
//! without hooks; every other URL is its own name (`import "./a.mjs?x"`, `data:`, a scheme of the
//! program), so its module is another one. A built-in id with a text from a hook has a name of its own.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::borrow::Cow;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

use ep9_bytecode::{CompiledUnit, TsFlags, UnitString, VerifiedUnit};
use ep9_vm::{Args, Cx, HostFn, JsArray, JsResult, Local};

use super::error::BadText;
use super::typescript::Found;
use super::{Format, Loader, ModuleId, ResolveError, builtin, file_url, file_url_path, typescript};
use super::{cjs, class};
use crate::keep;
use crate::load::Compile;
use crate::node::buffer::MAX_STRING;
use crate::node::{shared, string_arg};
use crate::state::Shared;

/// In front of the id of a built-in module: the name of the module that a hook gave for it.
const OTHER: &str = "[ep9rt hooked] ";

/// What the hooks gave. Empty in a program with no hook.
#[derive(Default)]
pub(crate) struct Custom {
    /// The answer for the `import()` that runs now: the module that asks, its specifier, the name.
    import: Option<(String, String, String)>,
    /// (the module that asks, its specifier) ─► the names, in the order of the requests: a module can
    /// ask for one specifier with two sets of attributes.
    answers: HashMap<(String, String), VecDeque<String>>,
    units: HashMap<String, VerifiedUnit>,
    /// The texts of JSON and text modules, by the name and the type.
    texts: HashMap<(String, String), String>,
    /// The CommonJS files whose export names are known (`Facades::names`).
    commonjs: HashSet<String>,
    /// The JSON and text modules that the VM has.
    typed: HashSet<(String, String)>,
}

impl Custom {
    /// The next answer for `specifier` in `referrer`.
    pub(super) fn answer(&mut self, referrer: &str, specifier: &str) -> Option<String> {
        // (The VM asks for it at once. An `import()` that failed before that leaves it, and no later one
        // may take it.)
        if let Some((from, to, name)) = self.import.take()
            && from == referrer
            && to == specifier
        {
            return Some(name);
        }
        if self.answers.is_empty() {
            return None;
        }
        let key = (referrer.to_string(), specifier.to_string());
        let names = self.answers.get_mut(&key)?;
        let name = names.pop_front();
        if names.is_empty() {
            self.answers.remove(&key);
        }
        name
    }

    // (`remove` hashes the name of an empty table too.)
    pub(super) fn unit(&mut self, name: &str) -> Option<VerifiedUnit> {
        match self.units.is_empty() {
            true => None,
            false => self.units.remove(name),
        }
    }

    pub(super) fn is_commonjs(&mut self, name: &str) -> bool {
        !self.commonjs.is_empty() && self.commonjs.remove(name)
    }

    pub(super) fn text(&mut self, name: &str, ty: &str) -> Option<String> {
        let key = (name.to_string(), ty.to_string());
        let text = self.texts.remove(&key);
        self.typed.insert(key);
        text
    }
}

/// The path of a `file:` URL, if it has one on this system.
fn path_of(url: &str) -> Option<PathBuf> {
    let file = url.strip_prefix("file:")?;
    let end = file.find(['?', '#']).unwrap_or(file.len());
    let path = file_url_path(file.get(..end)?).ok()?;
    if cfg!(windows) {
        // The names of the loader have the separator of the system.
        return Some(path.to_str()?.replace('/', "\\").into());
    }
    Some(path)
}

/// The file of the module `name`: its name says it. That of a name with a query is the path in it.
pub(crate) fn file_of(name: &str) -> Cow<'_, str> {
    match path_of(name) {
        Some(path) => path.display().to_string().into(),
        None => name.into(),
    }
}

/// The name of the module of `url`; `other`: a hook gave a text for it (this file, module docs).
fn name_of(url: &str, other: bool) -> String {
    if other && url.starts_with("node:") {
        return format!("{OTHER}{url}");
    }
    if url.starts_with("file:")
        && !url.contains(['?', '#'])
        && let Some(path) = path_of(url)
    {
        return path.display().to_string();
    }
    url.to_string()
}

impl Loader {
    /// The URL of the module `name`, if its name says it.
    pub(super) fn own_url(name: &str) -> Option<&str> {
        let name = name.strip_prefix(OTHER).unwrap_or(name);
        let scheme = name.split_once(':')?.0;
        // (A Windows path has a drive letter.)
        let named = scheme.len() > usize::from(cfg!(windows))
            && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b));
        named.then_some(name)
    }

    /// Makes the node of a module of the hooks.
    pub(super) fn custom_node(&mut self, name: &str, url: &str, format: Format) -> ModuleId {
        let id = self.graph.intern(name, path_of(url), format);
        // An addition to `require.cache` or a `createRequire` can have made the node.
        self.graph.set_format(id, format);
        id
    }

    /// The node of a module that the hooks gave with the format `format`. The next text of its file can
    /// decide another one, if the name of the file and its `package.json` say none.
    fn given_node(&mut self, name: &str, url: &str, format: Format) -> ModuleId {
        let path = path_of(url);
        let own = path
            .as_deref()
            .and_then(|path| self.resolver.import_format(path).ok());
        let id = self.graph.intern(name, path, own.unwrap_or(format));
        if let Some(own) = own
            && self
                .graph
                .node(id)
                .is_some_and(|n| n.format == Format::Script)
        {
            self.graph.set_format(id, own);
        }
        self.graph.detect(id, format);
        id
    }

    /// The name of the module of `url` if the VM has it, or if the hooks gave it.
    pub(super) fn known(&self, url: &str, ty: Option<&str>) -> Option<String> {
        let names = [name_of(url, false), name_of(url, true)];
        names.into_iter().find(|name| match ty {
            Some(ty) => {
                let key = (name.clone(), ty.to_string());
                self.custom.typed.contains(&key) || self.custom.texts.contains_key(&key)
            }
            None => {
                self.custom.units.contains_key(name)
                    || self.custom.commonjs.contains(name)
                    || self
                        .graph
                        .id_of(name)
                        .is_some_and(|id| self.graph.loaded(id))
            }
        })
    }

    /// `import "specifier"` in the module of the URL `parent`, as with no hooks: the URL and the format.
    fn default_import(
        &mut self,
        specifier: &str,
        parent: Option<&str>,
        conditions: Option<Vec<String>>,
    ) -> Result<(String, Option<&'static str>), ResolveError> {
        let referrer =
            parent.map_or_else(|| super::EVAL_NAME.to_string(), |url| name_of(url, false));
        if self.graph.id_of(&referrer).is_none()
            && let Some(path) = parent.and_then(path_of)
        {
            self.graph.intern(&referrer, Some(path), Format::Script);
        }
        self.resolver.set_conditions(conditions);
        let found = self.import_url(&referrer, specifier);
        self.resolver.set_conditions(None);
        let (url, format) = found?;
        let format = format.and_then(|f| format_name(f, &file_of(&url)));
        Ok((url, format))
    }

    /// The format of the file `path` with the text `source` (`None`: node names none).
    fn text_format(
        &mut self,
        path: &Path,
        source: &str,
    ) -> Result<Option<&'static str>, ResolveError> {
        let name = path.display().to_string();
        let format = match self.resolver.import_format(path)? {
            Format::Other => return Err(super::unknown_extension(path)),
            Format::Detect if typescript::is(&name) => {
                match typescript::commonjs_entry(&name, source, TsFlags::DEFAULT, true) {
                    Ok(Found::Module(_)) => Format::Esm,
                    _ => Format::Cjs,
                }
            }
            Format::Detect => match super::detect::esm_syntax(source, Compile::File) {
                true => Format::Esm,
                false => Format::Cjs,
            },
            format => format,
        };
        Ok(format_name(format, &name))
    }
}

/// node's name of the format of the file `name`.
fn format_name(format: Format, name: &str) -> Option<&'static str> {
    let types = typescript::is(name);
    Some(match format {
        Format::Esm if types => "module-typescript",
        Format::Cjs if types => "commonjs-typescript",
        Format::Esm => "module",
        Format::Cjs => "commonjs",
        Format::Json => "json",
        Format::Addon => "addon",
        Format::Builtin => "builtin",
        Format::Detect | Format::Script | Format::Other => return None,
    })
}

/// The functions of `n` for `module_hooks.js`.
pub(crate) const HOST: [(&str, u32, HostFn); 17] = [
    ("resolveImport", 3, resolve_import),
    ("formatOf", 2, format_of),
    ("urlOf", 1, url_of),
    ("nameOf", 2, host_name_of),
    ("loaded", 2, loaded),
    ("answer", 3, answer),
    ("answerImport", 3, answer_import),
    ("withoutTypes", 2, without_types),
    ("scan", 1, scan),
    ("giveModule", 4, give_module),
    ("giveCommonJS", 3, give_commonjs),
    ("giveAddon", 2, give_addon),
    ("giveText", 4, give_text),
    ("giveBuiltin", 1, give_builtin),
    ("setType", 3, set_type),
    ("forget", 1, forget),
    ("dataBytes", 1, data_bytes),
];

fn strings<'s>(cx: &mut Cx<'s>, list: Local<'s>) -> JsResult<Vec<String>> {
    let Some(list) = list.as_array() else {
        return Err(cx.throw_type_error("ep9_rt: not an array of strings"));
    };
    let count = cx.array_length(list).unwrap_or(0);
    (0..count)
        .map(|i| {
            let v = cx.get_index(list, i)?;
            cx.to_rust_string(v)
        })
        .collect()
}

fn array_of<'s>(cx: &mut Cx<'s>, items: &[String]) -> JsResult<Local<'s, JsArray>> {
    let list = cx.new_array();
    for (i, item) in items.iter().enumerate() {
        let item = cx.new_string(item)?;
        cx.create_data_property_index_or_throw(list, i as u64, item)?;
    }
    Ok(list)
}

fn optional<'s>(cx: &mut Cx<'s>, text: Option<&str>, or: Local<'s>) -> JsResult<Local<'s>> {
    match text {
        Some(text) => Ok(cx.new_string(text)?.into()),
        None => Ok(or),
    }
}

/// `n.resolveImport(specifier, parentURL, conditions)`: `[url, format]`; the format is null for a file
/// that the text decides, and undefined where node gives none.
fn resolve_import<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let specifier = string_arg(cx, args.get(0), "specifier")?;
    check_specifier(cx, &specifier)?;
    let parent = match args.get(1) {
        v if v.is_undefined() => None,
        v => Some(string_arg(cx, v, "parentURL")?),
    };
    let conditions = match args.get(2) {
        v if v.is_undefined() => None,
        v => Some(strings(cx, v)?),
    };
    let rt = shared(cx)?;
    let found = {
        let mut loader = rt.loader.borrow_mut();
        loader.default_import(&specifier, parent.as_deref(), conditions)
    };
    let (url, format) = match found {
        Ok(found) => found,
        Err(e) => return Err(e.throw(cx)),
    };
    let list = cx.new_array();
    let detect = url.starts_with("file:");
    let v = cx.new_string(&url)?;
    cx.create_data_property_index_or_throw(list, 0, v)?;
    let or = if detect && known_extension(&url) {
        Local::null()
    } else {
        Local::undefined()
    };
    let format = optional(cx, format, or)?;
    cx.create_data_property_index_or_throw(list, 1, format)?;
    Ok(list.into())
}

/// Has the file of `url` an extension that node knows, or none?
fn known_extension(url: &str) -> bool {
    let path = path_of(url).unwrap_or_default();
    let extension = path.extension().and_then(|e| e.to_str());
    matches!(extension, None | Some("js" | "ts"))
}

/// `n.formatOf(path, text)`.
fn format_of<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let path = string_arg(cx, args.get(0), "path")?;
    let source = string_arg(cx, args.get(1), "source")?;
    let rt = shared(cx)?;
    let format = rt
        .loader
        .borrow_mut()
        .text_format(Path::new(&path), &source);
    match format {
        Ok(format) => optional(cx, format, Local::undefined()),
        Err(e) => Err(e.throw(cx)),
    }
}

/// `n.urlOf(name)`: the URL of a module of the VM.
fn url_of<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let name = string_arg(cx, args.get(0), "name")?;
    let rt = shared(cx)?;
    let url = {
        let mut loader = rt.loader.borrow_mut();
        // `-e` code and a script are files too (node: `[eval1]`, the file of the script).
        let id = loader.referrer(&name);
        let file = loader.file_name(id).unwrap_or_default();
        match Loader::own_url(&name) {
            Some(url) => url.to_string(),
            None => file_url(&file, cfg!(windows)).unwrap_or(name),
        }
    };
    Ok(cx.new_string(&url)?.into())
}

/// `n.dataBytes(url)`: the bytes of a `data:` URL as a string with a character for each, or undefined for a
/// bad URL.
fn data_bytes<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let url = string_arg(cx, args.get(0), "url")?;
    let bytes = super::data_url::body(&url);
    let text = bytes.map(|bytes| bytes.into_iter().map(char::from).collect::<String>());
    optional(cx, text.as_deref(), Local::undefined())
}

/// `n.nameOf(url, other)`.
fn host_name_of<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let url = string_arg(cx, args.get(0), "url")?;
    let other = args.get(1).as_bool() == Some(true);
    Ok(cx.new_string(&name_of(&url, other))?.into())
}

/// `n.loaded(url, type)`: the name of a module that is there, or undefined.
fn loaded<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let url = string_arg(cx, args.get(0), "url")?;
    let ty = match args.get(1) {
        v if v.is_undefined() => None,
        v => Some(cx.to_rust_string(v)?),
    };
    let rt = shared(cx)?;
    // (A path is no URL: the default load refuses it.)
    let known = Loader::own_url(&url).and_then(|url| rt.loader.borrow().known(url, ty.as_deref()));
    optional(cx, known.as_deref(), Local::undefined())
}

/// The arguments of `n.answer`.
fn answer_args<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<(String, String, String)> {
    Ok((
        string_arg(cx, args.get(0), "referrer")?,
        string_arg(cx, args.get(1), "specifier")?,
        string_arg(cx, args.get(2), "name")?,
    ))
}

/// `n.answer(referrer, specifier, name)`.
fn answer<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (referrer, specifier, name) = answer_args(cx, &args)?;
    let rt = shared(cx)?;
    let mut loader = rt.loader.borrow_mut();
    // A hook that ran for the module can have loaded it in the middle: the VM asks no more for it, and a later
    // `import()` in it may not take the answer.
    if let Some(id) = loader.graph.id_of(&referrer)
        && loader.graph.loaded(id)
    {
        return Ok(Local::undefined());
    }
    let names = loader.custom.answers.entry((referrer, specifier));
    names.or_default().push_back(name);
    Ok(Local::undefined())
}

/// `n.answerImport(referrer, specifier, name)`: the answer for the `import()` that runs now.
fn answer_import<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let given = answer_args(cx, &args)?;
    shared(cx)?.loader.borrow_mut().custom.import = Some(given);
    Ok(Local::undefined())
}

/// `n.withoutTypes(text, filename)`: the CommonJS text of a TypeScript file with white space in the place of
/// its types. A text that does not compile stays: its error comes when it runs.
fn without_types<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let source = string_arg(cx, args.get(0), "source")?;
    let name = string_arg(cx, args.get(1), "filename")?;
    let rt = shared(cx)?;
    let unit = cjs::unit_of(&rt, &name, &source, true, false).ok();
    let typed = unit.and_then(|unit| unit.source.clone());
    match typed.as_deref().and_then(cjs::unwrap) {
        Some(text) => Ok(cx.new_string(text)?.into()),
        None => Ok(args.get(0)),
    }
}

/// `n.scan(text)`: `[names, reexports]` of a CommonJS text.
fn scan<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let source = string_arg(cx, args.get(0), "source")?;
    let found = super::names::scan(&source);
    let (names, reexports) = (
        array_of(cx, &found.exports)?,
        array_of(cx, &found.reexports)?,
    );
    Ok(cx.new_record(&[names.into(), reexports.into()]).into())
}

/// `n.giveModule(name, url, text, typescript)`: compiles the ES module; its requests: `[specifier,
/// attributes, …]`.
fn give_module<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let name = string_arg(cx, args.get(0), "name")?;
    let url = string_arg(cx, args.get(1), "url")?;
    let source = string_arg(cx, args.get(2), "source")?;
    let rt = shared(cx)?;
    let types = args.get(3).as_bool() == Some(true);
    let unit = compile_given(cx, &rt, &name, &url, &source, types)?;
    let requests = requests_of(cx, &unit)?;
    let mut loader = rt.loader.borrow_mut();
    let id = loader.given_node(&name, &url, Format::Esm);
    // (A hook that ran for the module can have loaded it in the middle.)
    if !loader.graph.loaded(id) {
        loader.custom.units.insert(name, unit);
    }
    Ok(requests.into())
}

/// Compiles the ES module `source` of the file `name` for a `require`, if the VM does not have the module.
pub(crate) fn give_text_of_file(
    cx: &mut Cx<'_>,
    rt: &Shared,
    name: &str,
    source: &str,
    types: bool,
) -> JsResult<()> {
    let there = {
        let loader = rt.loader.borrow();
        let id = loader.graph.id_of(name);
        id.is_some_and(|id| loader.graph.loaded(id)) || loader.custom.units.contains_key(name)
    };
    if there {
        return Ok(());
    }
    let file = rt.proc.cwd.join(name).display().to_string();
    let url = file_url(&file, cfg!(windows)).unwrap_or(file);
    let unit = compile_given(cx, rt, name, &url, source, types)?;
    let mut loader = rt.loader.borrow_mut();
    loader.given_node(name, &url, Format::Esm);
    loader.custom.units.insert(name.to_string(), unit);
    Ok(())
}

/// Compiles the ES module `source`; `types`: it is TypeScript.
fn compile_given(
    cx: &mut Cx<'_>,
    rt: &Shared,
    name: &str,
    url: &str,
    source: &str,
    types: bool,
) -> JsResult<VerifiedUnit> {
    let types = types.then(|| rt.loader.borrow_mut().typescript.flags(&file_of(name)));
    let unit = super::compile_file(name, source, types);
    unit.map_err(|e| BadText::new(url, source, &e, 0).throw(cx))
}

fn requests_of<'s>(cx: &mut Cx<'s>, unit: &CompiledUnit) -> JsResult<Local<'s, JsArray>> {
    let list = cx.new_array();
    let Some(records) = &unit.module_records else {
        return Ok(list);
    };
    let mut at = 0;
    for request in &records.requested_modules {
        let specifier = cx.new_string(&text_of(unit.string(request.specifier)))?;
        cx.create_data_property_index_or_throw(list, at, specifier)?;
        let attributes = cx.new_object_with_proto(Local::null());
        for (key, value) in &request.attributes {
            let value = cx.new_string(&text_of(unit.string(*value)))?;
            let key = text_of(unit.string(*key));
            cx.create_data_property_or_throw(attributes, &*key, value)?;
        }
        cx.create_data_property_index_or_throw(list, at + 1, attributes)?;
        at += 2;
    }
    Ok(list)
}

/// The text of a string of a unit, as the VM gives it to the module host.
fn text_of(s: &UnitString) -> String {
    let units = (0..s.len()).map(|i| s.code_unit(i));
    char::decode_utf16(units)
        .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

/// `n.setType(name, index, type)`: request `index` of the module `name` gives a module of `type`
/// (undefined: JavaScript). A hook can give another format than the import attributes say.
fn set_type<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let name = string_arg(cx, args.get(0), "name")?;
    let index = args.get(1).as_number().unwrap_or(-1.0) as usize;
    let ty = match args.get(2) {
        v if v.is_undefined() => None,
        v => Some(cx.to_rust_string(v)?),
    };
    let rt = shared(cx)?;
    let mut loader = rt.loader.borrow_mut();
    let units = &mut loader.custom.units;
    if let Some(unit) = units.remove(&name) {
        match with_type(unit, index, ty.as_deref()) {
            Some(unit) => units.insert(name, unit),
            None => return Err(cx.throw_type_error("ep9_rt: no such request")),
        };
    }
    Ok(Local::undefined())
}

fn with_type(unit: VerifiedUnit, index: usize, ty: Option<&str>) -> Option<VerifiedUnit> {
    let string = |id| text_of(unit.string(id));
    let request = unit.module_records.as_ref()?.requested_modules.get(index)?;
    let given: Vec<(String, String)> = request
        .attributes
        .iter()
        .map(|(key, value)| (string(*key), string(*value)))
        .collect();
    let want: Vec<(&str, &str)> = ty.map(|ty| ("type", ty)).into_iter().collect();
    if given
        .iter()
        .map(|(k, v)| (&**k, &**v))
        .eq(want.iter().copied())
    {
        return Some(unit);
    }
    let mut unit = unit.into_inner();
    let mut attributes = Vec::new();
    for (key, value) in want {
        let mut id = |s: &str| {
            let s = UnitString::new(s);
            let at = unit.strings.iter().position(|have| *have == s);
            let at = at.unwrap_or_else(|| {
                unit.strings.push(s);
                unit.strings.len() - 1
            });
            u32::try_from(at).ok().map(ep9_bytecode::StringId)
        };
        attributes.push((id(key)?, id(value)?));
    }
    let records = unit.module_records.as_mut()?;
    records.requested_modules.get_mut(index)?.attributes = attributes;
    ep9_bytecode::verify(unit).ok()
}

/// `n.giveCommonJS(name, url, names)`.
fn give_commonjs<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let name = string_arg(cx, args.get(0), "name")?;
    let url = string_arg(cx, args.get(1), "url")?;
    let names = strings(cx, args.get(2))?;
    let rt = shared(cx)?;
    let mut loader = rt.loader.borrow_mut();
    let id = loader.given_node(&name, &url, Format::Cjs);
    let walk = loader.walk;
    // The module object of the file keeps them: another URL of the file has the same names.
    if let Some(path) = path_of(&url).filter(|_| url.contains(['?', '#'])) {
        let file = path.display().to_string();
        let file = loader.graph.intern(&file, Some(path), Format::Script);
        loader.facades.set_names(file, names.clone(), walk);
    }
    loader.facades.set_names(id, names, walk);
    loader.custom.commonjs.insert(name);
    Ok(Local::undefined())
}

/// `n.giveAddon(name, url)`: a native addon loaded through hooks.
fn give_addon<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let name = string_arg(cx, args.get(0), "name")?;
    let url = string_arg(cx, args.get(1), "url")?;
    let rt = shared(cx)?;
    let mut loader = rt.loader.borrow_mut();
    let id = loader.custom_node(&name, &url, Format::Addon);
    let walk = loader.walk;
    if let Some(path) = path_of(&url).filter(|_| url.contains(['?', '#'])) {
        let file = path.display().to_string();
        let file = loader.graph.intern(&file, Some(path), Format::Addon);
        loader.facades.set_names(file, Vec::new(), walk);
    }
    loader.facades.set_names(id, Vec::new(), walk);
    loader.custom.commonjs.insert(name);
    Ok(Local::undefined())
}

/// `n.giveText(name, url, type, text)`: a JSON or text module.
fn give_text<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let name = string_arg(cx, args.get(0), "name")?;
    let url = string_arg(cx, args.get(1), "url")?;
    let ty = string_arg(cx, args.get(2), "type")?;
    let text = string_arg(cx, args.get(3), "text")?;
    let rt = shared(cx)?;
    let mut loader = rt.loader.borrow_mut();
    if loader.graph.id_of(&name).is_none() {
        loader.custom_node(&name, &url, Format::Json);
    }
    loader.custom.texts.insert((name, ty), text);
    Ok(Local::undefined())
}

/// `n.giveBuiltin(name)`: the built-in module is loaded as with no hooks.
fn give_builtin<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let name = string_arg(cx, args.get(0), "name")?;
    let rt = shared(cx)?;
    if let builtin::Builtin::Known(name) = builtin::lookup(&name) {
        let mut loader = rt.loader.borrow_mut();
        loader.graph.intern(&name, None, Format::Builtin);
    }
    Ok(Local::undefined())
}

/// `n.forget(name)`: the graph of the module is not complete.
fn forget<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let name = string_arg(cx, args.get(0), "name")?;
    let rt = shared(cx)?;
    let mut loader = rt.loader.borrow_mut();
    loader.custom.units.remove(&name);
    loader
        .custom
        .answers
        .retain(|(referrer, _), _| *referrer != name);
    Ok(Local::undefined())
}

// ---- import() ------------------------------------------------------------------------------------

/// RangeError "Invalid string length" for a specifier that is too long for the key that node makes of it: with
/// "::" behind it. A hook of the program gets the specifier before that.
pub(super) fn check_specifier(cx: &mut Cx<'_>, specifier: &str) -> JsResult<()> {
    const MOST: usize = MAX_STRING - 2;
    if specifier.len() > MOST && specifier.encode_utf16().count() > MOST {
        return Err(cx.throw_range_error("Invalid string length"));
    }
    Ok(())
}

/// The import hook of the VM (HH-13): with hooks in the program, they run for the graph of the module.
pub(crate) fn import_hook(
    cx: &mut Cx<'_>,
    referrer: &str,
    specifier: &str,
    attributes: &mut Vec<(String, String)>,
) -> JsResult<()> {
    let rt = shared(cx)?;
    {
        let mut loader = rt.loader.borrow_mut();
        loader.walks();
        loader.custom.import = None;
    }
    // No hook was ever there, or `node:vm` refuses the imports of this script.
    if !rt.module_hooks.get() || rt.refused.borrow().as_deref() == Some(referrer) {
        return check_specifier(cx, specifier);
    }
    let k = keep::of_global(cx)?;
    let class = class::of(cx, k)?;
    let given = cx.new_object_with_proto(Local::null());
    for (key, value) in attributes.iter() {
        let value = cx.new_string(value)?;
        cx.create_data_property_or_throw(given, &**key, value)?;
    }
    let args = [
        cx.new_string(referrer)?.into(),
        cx.new_string(specifier)?.into(),
        given.into(),
        Local::boolean(keep::in_context(cx)?),
    ];
    let link = class.hook(cx, class::Hook::Link)?;
    let ty = cx.call(link, Local::undefined(), &args)?;
    if ty.is_undefined() {
        return check_specifier(cx, specifier);
    }
    if ty.is_null() {
        // The modules of a context are its own, and what the hooks give is for those of the main one.
        return Err(cx.throw_type_error(
            "import() from a node:vm context is not supported yet while a hook of module.registerHooks() \
             is registered",
        ));
    }
    // A hook ran: the type is that of the module that it gave ("" for JavaScript).
    let ty = cx.to_rust_string(ty)?;
    attributes.clear();
    if !ty.is_empty() {
        attributes.push(("type".to_string(), ty));
    }
    Ok(())
}

//! The loader's side of `module.registerHooks()` (`node/module/hooks.rs`): the answers and the
//! modules that the hooks of a program gave, until the VM asks for them.
//!
//! ```text
//!  import(x) ─► the VM's import hook (HH-13) ─► node/module/hooks.rs walks the graph: its hooks run
//!       custom::answer(R, "x", N)       the module R asked for "x" and gets N; answer_import for import()
//!       custom::give_module(N, …) ─► its requests (the unit is compiled here, once)
//!       custom::give_commonjs(N, names), give_text(N, type, text), give_builtin(N), give_addon(N, url)
//!  then the VM loads the graph: Loader::resolve, load_plan and Hooks::text look here first. No JS code
//!  runs in that walk (rule G-5).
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
use ep9_vm::{Cx, JsResult};

use super::error::BadText;
use super::typescript::Found;
use super::{Format, Loader, ModuleId, ResolveError, builtin, file_url, file_url_path, typescript};
use super::{cjs, class};
use crate::keep;
use crate::load::Compile;
use crate::node::buffer::MAX_STRING;
use crate::node::shared;
use crate::state::Shared;

/// In front of the id of a built-in module: the name of the module that a hook gave for it.
const OTHER: &str = "[ep9rt hooked] ";

/// One static import request `(specifier, [(attr_key, attr_value), ...])` extracted from a
/// compiled ES module unit.
pub(crate) type ModuleRequest = (String, Vec<(String, String)>);

/// Outcome of running `node/module/hooks.rs` for an `import()` hook invocation.
pub(crate) enum LinkOutcome {
    /// No resolve or load hooks are currently registered.
    NoHooks,
    /// Active hooks exist, but the call originated in a `node:vm` context.
    InContextRefused,
    /// Hooks ran and supplied the graph; carries the resolved module's `type` attribute if any.
    Linked(Option<String>),
}

/// Entry in [`Custom::seen`] for one `(url, type)` pair seen during a hook graph walk.
/// Holds only Rust strings and integer ids (no JS values, H40 rule 4).
pub(crate) struct SeenEntry {
    pub(crate) id: u64,
    pub(crate) name: String,
    pub(crate) ty: Option<String>,
    pub(crate) needs: Vec<u64>,
}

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
    /// `url\0type` ─► module seen by the hooks graph walk.
    seen: HashMap<String, SeenEntry>,
    /// Monotonic id for [`SeenEntry::id`] (unique identity across re-entrant walks).
    next_seen_id: u64,
    /// CJS filename ─► `(url, converted_filename)` cache for `convertCJSFilenameToURL` /
    /// `convertURLToCJSFilename`.
    conversions: HashMap<String, (String, Option<String>)>,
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
pub(crate) fn name_of(url: &str, other: bool) -> String {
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

    /// Resolves the format of `path` from its extension and `package.json` alone; returns `None`
    /// only when source text is needed for syntax detection (`.js` / `.ts` with no `"type"`).
    fn path_format(&mut self, path: &Path) -> Result<Option<Option<&'static str>>, ResolveError> {
        let format = match self.resolver.import_format(path)? {
            Format::Other => return Err(super::unknown_extension(path)),
            Format::Detect => return Ok(None),
            format => format,
        };
        let name = path.display().to_string();
        Ok(Some(format_name(format, &name)))
    }
}

/// Detects the format of `path` from its decoded `source` text when [`format_by_path`] needed it.
pub(crate) fn detect_format_from_source(path: &str, source: &str) -> Option<&'static str> {
    let format = if typescript::is(path) {
        match typescript::commonjs_entry(path, source, TsFlags::DEFAULT, true) {
            Ok(Found::Module(_)) => Format::Esm,
            _ => Format::Cjs,
        }
    } else if super::detect::esm_syntax(source, Compile::File) {
        Format::Esm
    } else {
        Format::Cjs
    };
    format_name(format, path)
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

/// Has the file of `url` an extension that node knows, or none?
fn known_extension(url: &str) -> bool {
    let path = path_of(url).unwrap_or_default();
    let extension = path.extension().and_then(|e| e.to_str());
    matches!(extension, None | Some("js" | "ts"))
}

// ---- direct Rust entry points for `node/module/{hooks,resolve}.rs` ------------------------------

/// Resolves an ESM `import` specifier without hooks: `(url, format, null_format_if_none)`.
/// `null_format_if_none` is true when `format` is `None` and the file has an extension whose
/// format is determined from source text (`null` in node, vs `undefined` elsewhere).
pub(crate) fn resolve_import(
    cx: &mut Cx<'_>,
    specifier: &str,
    parent: Option<&str>,
    conditions: Option<Vec<String>>,
) -> JsResult<(String, Option<&'static str>, bool)> {
    check_specifier(cx, specifier)?;
    let rt = shared(cx)?;
    let found = {
        let mut loader = rt.loader.borrow_mut();
        loader.default_import(specifier, parent, conditions)
    };
    let (url, format) = match found {
        Ok(found) => found,
        Err(e) => return Err(e.throw(cx)),
    };
    let null_if_none = url.starts_with("file:") && known_extension(&url);
    Ok((url, format, null_if_none))
}

/// Resolves the format of `path` from extension/`package.json` alone; returns `Ok(None)` when
/// source text must be decoded for syntax detection.
pub(crate) fn format_by_path(
    cx: &mut Cx<'_>,
    path: &str,
) -> JsResult<Option<Option<&'static str>>> {
    let rt = shared(cx)?;
    let format = rt.loader.borrow_mut().path_format(Path::new(path));
    match format {
        Ok(format) => Ok(format),
        Err(e) => Err(e.throw(cx)),
    }
}

/// The URL of a module of the VM (`name`).
pub(crate) fn url_of(cx: &mut Cx<'_>, name: &str) -> JsResult<String> {
    let rt = shared(cx)?;
    let mut loader = rt.loader.borrow_mut();
    // `-e` code and a script are files too (node: `[eval1]`, the file of the script).
    let id = loader.referrer(name);
    let file = loader.file_name(id).unwrap_or_default();
    Ok(match Loader::own_url(name) {
        Some(url) => url.to_string(),
        None => file_url(&file, cfg!(windows)).unwrap_or_else(|| name.to_string()),
    })
}

/// The bytes of a `data:` URL, or `None` for a bad URL.
pub(crate) fn data_bytes(url: &str) -> Option<Vec<u8>> {
    super::data_url::body(url)
}

/// The name of a module that is already loaded or given, or `None`.
pub(crate) fn loaded(cx: &mut Cx<'_>, url: &str, ty: Option<&str>) -> JsResult<Option<String>> {
    let rt = shared(cx)?;
    // (A path is no URL: the default load refuses it.)
    Ok(Loader::own_url(url).and_then(|url| rt.loader.borrow().known(url, ty)))
}

/// Records an answer `(referrer, specifier) -> name` for a static import request.
pub(crate) fn answer(cx: &mut Cx<'_>, referrer: &str, specifier: &str, name: &str) -> JsResult<()> {
    let rt = shared(cx)?;
    let mut loader = rt.loader.borrow_mut();
    // A hook that ran for the module can have loaded it in the middle: the VM asks no more for it,
    // and a later `import()` in it may not take the answer.
    if let Some(id) = loader.graph.id_of(referrer)
        && loader.graph.loaded(id)
    {
        return Ok(());
    }
    loader
        .custom
        .answers
        .entry((referrer.to_string(), specifier.to_string()))
        .or_default()
        .push_back(name.to_string());
    Ok(())
}

/// Records the answer for the `import()` that runs now.
pub(crate) fn answer_import(
    cx: &mut Cx<'_>,
    referrer: &str,
    specifier: &str,
    name: &str,
) -> JsResult<()> {
    shared(cx)?.loader.borrow_mut().custom.import = Some((
        referrer.to_string(),
        specifier.to_string(),
        name.to_string(),
    ));
    Ok(())
}

/// The CommonJS text of a TypeScript file with white space in the place of its types, or `None`
/// if the text does not compile (so the original source stays and its error comes when it runs).
pub(crate) fn without_types(
    cx: &mut Cx<'_>,
    filename: &str,
    source: &str,
) -> JsResult<Option<String>> {
    let rt = shared(cx)?;
    let unit = cjs::unit_of(&rt, filename, source, true, false).ok();
    let typed = unit.and_then(|unit| unit.source.clone());
    Ok(typed.as_deref().and_then(cjs::unwrap).map(str::to_owned))
}

/// Scans a CommonJS text for its static export names and re-exports.
pub(crate) fn scan_cjs(source: &str) -> super::names::Names {
    super::names::scan(source)
}

/// Compiles the ES module `source` and registers its unit; returns its static import requests.
pub(crate) fn give_module(
    cx: &mut Cx<'_>,
    name: &str,
    url: &str,
    source: &str,
    types: bool,
) -> JsResult<Vec<ModuleRequest>> {
    let rt = shared(cx)?;
    let unit = compile_given(cx, &rt, name, url, source, types)?;
    let requests = requests_of(&unit);
    let mut loader = rt.loader.borrow_mut();
    let id = loader.given_node(name, url, Format::Esm);
    // (A hook that ran for the module can have loaded it in the middle.)
    if !loader.graph.loaded(id) {
        loader.custom.units.insert(name.to_string(), unit);
    }
    Ok(requests)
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

fn requests_of(unit: &CompiledUnit) -> Vec<ModuleRequest> {
    let Some(records) = &unit.module_records else {
        return Vec::new();
    };
    records
        .requested_modules
        .iter()
        .map(|request| {
            let specifier = text_of(unit.string(request.specifier));
            let attributes = request
                .attributes
                .iter()
                .map(|(k, v)| (text_of(unit.string(*k)), text_of(unit.string(*v))))
                .collect();
            (specifier, attributes)
        })
        .collect()
}

/// The text of a string of a unit, as the VM gives it to the module host.
fn text_of(s: &UnitString) -> String {
    let units = (0..s.len()).map(|i| s.code_unit(i));
    char::decode_utf16(units)
        .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

/// Updates request `index` of module `name` to expect module type `ty` (`None` for JavaScript).
/// A hook can give another format than the import attributes say.
pub(crate) fn set_type(
    cx: &mut Cx<'_>,
    name: &str,
    index: usize,
    ty: Option<&str>,
) -> JsResult<()> {
    let rt = shared(cx)?;
    let mut loader = rt.loader.borrow_mut();
    let units = &mut loader.custom.units;
    if let Some(unit) = units.remove(name) {
        match with_type(unit, index, ty) {
            Some(unit) => units.insert(name.to_string(), unit),
            None => return Err(cx.throw_type_error("ep9_rt: no such request")),
        };
    }
    Ok(())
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

/// Registers a CommonJS module with its pre-parsed export `names`.
pub(crate) fn give_commonjs(
    cx: &mut Cx<'_>,
    name: &str,
    url: &str,
    names: Vec<String>,
) -> JsResult<()> {
    let rt = shared(cx)?;
    let mut loader = rt.loader.borrow_mut();
    let id = loader.given_node(name, url, Format::Cjs);
    let walk = loader.walk;
    // The module object of the file keeps them: another URL of the file has the same names.
    if let Some(path) = path_of(url).filter(|_| url.contains(['?', '#'])) {
        let file = path.display().to_string();
        let file = loader.graph.intern(&file, Some(path), Format::Script);
        loader.facades.set_names(file, names.clone(), walk);
    }
    loader.facades.set_names(id, names, walk);
    loader.custom.commonjs.insert(name.to_string());
    Ok(())
}

/// Registers a native addon loaded through hooks.
pub(crate) fn give_addon(cx: &mut Cx<'_>, name: &str, url: &str) -> JsResult<()> {
    let rt = shared(cx)?;
    let mut loader = rt.loader.borrow_mut();
    let id = loader.custom_node(name, url, Format::Addon);
    let walk = loader.walk;
    if let Some(path) = path_of(url).filter(|_| url.contains(['?', '#'])) {
        let file = path.display().to_string();
        let file = loader.graph.intern(&file, Some(path), Format::Addon);
        loader.facades.set_names(file, Vec::new(), walk);
    }
    loader.facades.set_names(id, Vec::new(), walk);
    loader.custom.commonjs.insert(name.to_string());
    Ok(())
}

/// Registers a JSON or text module supplied by hooks.
pub(crate) fn give_text(
    cx: &mut Cx<'_>,
    name: &str,
    url: &str,
    ty: &str,
    text: &str,
) -> JsResult<()> {
    let rt = shared(cx)?;
    let mut loader = rt.loader.borrow_mut();
    if loader.graph.id_of(name).is_none() {
        loader.custom_node(name, url, Format::Json);
    }
    loader
        .custom
        .texts
        .insert((name.to_string(), ty.to_string()), text.to_string());
    Ok(())
}

/// Registers a built-in module loaded as with no hooks.
pub(crate) fn give_builtin(cx: &mut Cx<'_>, name: &str) -> JsResult<()> {
    let rt = shared(cx)?;
    if let builtin::Builtin::Known(name) = builtin::lookup(name) {
        let mut loader = rt.loader.borrow_mut();
        loader.graph.intern(&name, None, Format::Builtin);
    }
    Ok(())
}

/// Forgets the incomplete module `name` from the custom loader tables.
pub(crate) fn forget(cx: &mut Cx<'_>, name: &str) -> JsResult<()> {
    let rt = shared(cx)?;
    let mut loader = rt.loader.borrow_mut();
    loader.custom.units.remove(name);
    loader
        .custom
        .answers
        .retain(|(referrer, _), _| *referrer != name);
    Ok(())
}

// ---- `seen` and `conversions` tables in `Custom` (pure Rust strings/ids, no JS values) ----------

/// Looks up `key` (`"url\0type"`) in `Custom::seen`.
pub(crate) fn seen_get(
    cx: &mut Cx<'_>,
    key: &str,
) -> JsResult<Option<(u64, String, Option<String>)>> {
    let rt = shared(cx)?;
    let loader = rt.loader.borrow();
    Ok(loader
        .custom
        .seen
        .get(key)
        .map(|e| (e.id, e.name.clone(), e.ty.clone())))
}

/// Inserts a newly translated module into `Custom::seen` and returns its unique id.
pub(crate) fn seen_insert(
    cx: &mut Cx<'_>,
    key: String,
    name: String,
    ty: Option<String>,
) -> JsResult<u64> {
    let rt = shared(cx)?;
    let mut loader = rt.loader.borrow_mut();
    let id = loader.custom.next_seen_id;
    loader.custom.next_seen_id = id.wrapping_add(1);
    loader.custom.seen.insert(
        key,
        SeenEntry {
            id,
            name,
            ty,
            needs: Vec::new(),
        },
    );
    Ok(id)
}

/// Records that the module at `parent_key` (with `parent_id`) depends on `child_id` during an
/// active walk.
pub(crate) fn seen_add_need(
    cx: &mut Cx<'_>,
    parent_key: &str,
    parent_id: u64,
    child_id: u64,
) -> JsResult<()> {
    let rt = shared(cx)?;
    let mut loader = rt.loader.borrow_mut();
    if let Some(entry) = loader.custom.seen.get_mut(parent_key)
        && entry.id == parent_id
    {
        entry.needs.push(child_id);
    }
    Ok(())
}

/// Clears transient `needs` edges after a walk finishes cleanly.
pub(crate) fn seen_clear_needs(cx: &mut Cx<'_>, given: &[(String, u64, String)]) -> JsResult<()> {
    let rt = shared(cx)?;
    let mut loader = rt.loader.borrow_mut();
    for (key, id, _) in given {
        if let Some(entry) = loader.custom.seen.get_mut(key)
            && entry.id == *id
        {
            entry.needs.clear();
        }
    }
    Ok(())
}

/// Forgets every module in `given` that is in `open_ids` or transitively imports one of them
/// in O(V + E) time using a reverse-dependency worklist and a single pass over `answers`.
pub(crate) fn forget_walk(
    cx: &mut Cx<'_>,
    given: &[(String, u64, String)],
    open_ids: &[u64],
) -> JsResult<()> {
    let rt = shared(cx)?;
    let mut loader = rt.loader.borrow_mut();
    let mut rev: HashMap<u64, Vec<u64>> = HashMap::new();
    for (key, id, _) in given {
        if let Some(entry) = loader.custom.seen.get(key)
            && entry.id == *id
        {
            for &to in &entry.needs {
                rev.entry(to).or_default().push(*id);
            }
        }
    }
    let mut again: HashSet<u64> = open_ids.iter().copied().collect();
    let mut queue: VecDeque<u64> = open_ids.iter().copied().collect();
    while let Some(cur) = queue.pop_front() {
        if let Some(parents) = rev.get(&cur) {
            for &parent in parents {
                if again.insert(parent) {
                    queue.push_back(parent);
                }
            }
        }
    }
    let mut dead_names: HashSet<&str> = HashSet::new();
    for (key, id, name) in given {
        if again.contains(id) {
            if loader.custom.seen.get(key).is_some_and(|e| e.id == *id) {
                loader.custom.seen.remove(key);
            }
            loader.custom.units.remove(name);
            dead_names.insert(name.as_str());
        }
    }
    if !dead_names.is_empty() {
        loader
            .custom
            .answers
            .retain(|(referrer, _), _| !dead_names.contains(referrer.as_str()));
    }
    Ok(())
}

/// Reads the cached `(url, converted_filename)` for `filename`.
pub(crate) fn conversion_get(
    cx: &mut Cx<'_>,
    filename: &str,
) -> JsResult<Option<(String, Option<String>)>> {
    let rt = shared(cx)?;
    Ok(rt.loader.borrow().custom.conversions.get(filename).cloned())
}

/// Stores `(url, None)` for `filename` in the conversions cache.
pub(crate) fn conversion_put(cx: &mut Cx<'_>, filename: String, url: String) -> JsResult<()> {
    let rt = shared(cx)?;
    rt.loader
        .borrow_mut()
        .custom
        .conversions
        .insert(filename, (url, None));
    Ok(())
}

/// Caches the reverse `converted_filename` for an existing conversion entry of `filename`.
pub(crate) fn conversion_set_filename(
    cx: &mut Cx<'_>,
    filename: &str,
    converted: String,
) -> JsResult<()> {
    let rt = shared(cx)?;
    if let Some(entry) = rt.loader.borrow_mut().custom.conversions.get_mut(filename) {
        entry.1 = Some(converted);
    }
    Ok(())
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
    if !rt.module_hooks.get() || crate::node::vm::refused_import(referrer).is_some() {
        return check_specifier(cx, specifier);
    }
    let k = keep::of_global(cx)?;
    let class = class::of(cx, k)?;
    match crate::node::module::link_import(cx, &class, referrer, specifier, attributes)? {
        LinkOutcome::NoHooks => check_specifier(cx, specifier),
        LinkOutcome::InContextRefused => Err(cx.throw_type_error(
            "import() from a node:vm context is not supported yet while a hook of \
             module.registerHooks() is registered",
        )),
        LinkOutcome::Linked(ty) => {
            attributes.clear();
            if let Some(ty) = ty
                && !ty.is_empty()
            {
                attributes.push(("type".to_string(), ty));
            }
            Ok(())
        }
    }
}

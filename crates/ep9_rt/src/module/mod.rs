//! The module loader (lane L5 design 7.1): names, resolution, formats, source text and a
//! host-side graph. The VM owns the module records, Link and Evaluate; the CommonJS loader
//! (`cjs.rs`, design 7.3) owns `require` and its cache.
//!
//! ```text
//!  turn 0 of a module entry: boot script import(WRAP_NAME) ─► wrapper `import "<token>"` ─► entry
//!  import "x" in module R     VM: load_graph
//!    resolve(R, "x") ──► Loader: graph[R] ─► builtin table (R1) | Resolve (R2-R11) ─► name N
//!    load(N) ──────────► Loader: the entry unit, or read, then the bytecode unit of the file if
//!                         the run has one (`load.rs`), else a compile (Esm; through the unit
//!                         cache, `units.rs`); for Cjs a small ES module
//!                         with the names that a scan of the text finds (`names.rs`,
//!                         `facade.rs`); for Detect read, then node's syntax detection (Esm or Cjs);
//!                         for Builtin the facade with the named exports (design 7.4); an error
//!                         for Json with no attribute
//!    text(N, type) ────► Loader: read, drop one BOM
//!  require("x") in CommonJS module R (cjs.rs)
//!    Loader::require(R, "x") ─► builtin table | Resolve (kind Require) ─► id ─► K.cjs[name] or load
//!  a hook that fails          the text goes to the VM, the failure waits in Loader::failed until the
//!                             VM asks for the error to throw (`error.rs`)
//! ```
//!
//! The 3 VM hooks are thin closures over `Rc<RefCell<Loader>>` ([`Hooks`]): each call takes one
//! short borrow and runs no JS (rule G-5), so the hooks of 2 module hosts can be in place at
//! the same time.

pub(crate) mod builtin;
pub(crate) mod cjs;
pub(crate) mod class;
pub(crate) mod custom;
mod data_url;
pub(crate) mod detect;
pub(crate) mod error;
mod facade;
mod format;
mod graph;
pub(crate) mod meta;
mod names;
mod package;
mod resolve;
#[cfg(test)]
mod tests;
pub(crate) mod typescript;
pub(crate) mod units;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use ep9_bytecode::{TsFlags, VerifiedUnit};
#[cfg(test)]
use ep9_frontend::SourceOpts;
use ep9_frontend::{CodegenError, CompileError, CompileOptions, FileKind, Goal};
use ep9_vm::{CompileFailure, CompileResult, Cx, JsResult};

use crate::load::{self, Asked, Compile, FileCode, Form, NotCommonJs};
use crate::node::buffer::MAX_STRING;
use crate::runtime::EVAL_MODULE_NAME;
use crate::state;
use builtin::Builtin;
pub(crate) use cjs::unwrapped;
pub(crate) use custom::file_of;
use error::{BadText, Failure, Prop};
pub(crate) use error::{ResolveError, named_token, place_of};
pub(crate) use facade::stands_for_another;
use facade::{Cached, Kept, Template};
pub(crate) use format::Format;
pub(crate) use graph::{ModuleGraph, ModuleId, ModuleNode};
pub(crate) use resolve::{
    NodeResolver, Resolve, by_text, file_url, file_url_path, plain, url_path,
};
pub(crate) use typescript::is as is_typescript;

/// The file name of `[eval]` code (as node and the ep9 CLI name it).
pub(crate) const EVAL_NAME: &str = "[eval]";

/// The file name that node shows for a module with no file. What `--import` and `--require` ask for has no module:
/// it comes from the current directory, or from a name of node's own.
fn shown_name(cwd: &Path, name: &str) -> String {
    let file = match name {
        PRELOAD_NAME => return name.to_owned(),
        BOOT_NAME => "",
        name => name,
    };
    cwd.join(file).display().to_string()
}

/// The name of the module that loads the files of `--require` (node's name).
pub(crate) const PRELOAD_NAME: &str = "internal/preload";

/// The file name of the host script that imports a module entry (turn 0). Its `import()` of
/// [`WRAP_NAME`] resolves to that name.
pub(crate) const BOOT_NAME: &str = "[ep9rt boot]";

/// The name of the entry wrapper: a host module that imports the entry and exports nothing.
/// The boot script imports it, not the entry, so the `import()` promise resolves with an
/// empty namespace: a `then` export of the entry is not called (node runs the entry directly).
pub(crate) const WRAP_NAME: &str = "[ep9rt entry wrapper]";

/// The specifier of the entry in the wrapper's source (`lib/entry.mts`); it resolves to the entry's
/// name, so no path goes into JS source text.
pub(crate) const ENTRY_TOKEN: &str = "[ep9rt entry]";

/// The source of the entry wrapper. With `serve` (the default-export rule, `RuntimeOptions::port`)
/// it gives the namespace of the entry to `K.serveMain` (`serve.rs`) after the entry ran; it still
/// exports nothing.
pub(crate) fn wrap_source(serve: bool) -> &'static str {
    if serve {
        include_str!("lib/entry_serve.mts")
    } else {
        include_str!("lib/entry.mts")
    }
}

/// What asks for a module.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Kind {
    /// `import` and `import()`.
    Import,
    /// `require()` and `require.resolve()`.
    Require,
}

/// The file that `require` finds for the absolute path `path`, with no loader (the entry of a worker).
pub(crate) fn required_file(path: &str, addons: bool) -> Option<PathBuf> {
    let dir = Path::new(path).parent()?.to_path_buf();
    let mut graph = ModuleGraph::default();
    let from = graph.intern(EVAL_NAME, None, Format::Script);
    match NodeResolver::new(dir, addons).resolve(graph.node(from)?, path, Kind::Require) {
        Ok(found) => Some(found.path),
        Err(e) => e.found,
    }
}

/// The loader of one runtime.
pub(crate) struct Loader {
    graph: ModuleGraph,
    resolver: Box<dyn Resolve>,
    /// The flags of the TypeScript files.
    pub(crate) typescript: typescript::Configs,
    /// The base of `[eval]` code.
    cwd: PathBuf,
    /// The name of the module entry, if the entry is a module.
    entry: Option<String>,
    /// The compiled entry module until the VM loads it.
    entry_unit: Option<VerifiedUnit>,
    /// The compiled entry wrapper until the VM loads it.
    wrap_unit: Option<VerifiedUnit>,
    /// The compiled units by their compile input (`units.rs`): the load hook, the CommonJS
    /// loader and `node:vm` use it.
    units: units::UnitCache,
    /// The export names of CommonJS files, and the texts and units that wait for their turn.
    facades: facade::Facades,
    /// The CommonJS files and the ES modules under `require` whose code runs now.
    running: HashSet<ModuleId>,
    /// The CommonJS files that ran, or that run now: a program can delete one in `require.cache`
    /// ([`Loader::settle`]).
    ran: HashSet<ModuleId>,
    /// The number of the walk over a module graph that runs now, or that was the last one.
    walk: u32,
    /// What [`load_hook`] made for the load hook that comes next: the name of the module, its unit.
    ready: Option<(String, CompileResult)>,
    /// Which module asked first for a CommonJS file with `require`: the require stack.
    parents: HashMap<ModuleId, ModuleId>,
    /// What the hooks of `module.registerHooks` gave, until the VM asks for it.
    custom: custom::Custom,
    /// Cached `require.resolve` `_pathCache` entries accumulated while `node:module` is closed,
    /// keyed by exact Node `_pathCache` key (`spec + "\0"` or `spec + "\0" + dirname(parent)`).
    /// Drained into `Module._pathCache` when `node:module` opens.
    resolved_path_cache: HashMap<Box<str>, Box<str>>,
    /// Modules whose parent `package.json` scope has been validated via a successful resolution
    /// while `node:module` is closed.
    validated_resolve_parents: HashSet<ModuleId>,
    /// The files that `require` found: (the folder of the module that asks, its specifier). Made at the
    /// first question of `node/module/`.
    found: Option<HashMap<(String, String), String>>,
    /// The module that the last [`LoadPlan`] is for.
    planned: Option<ModuleId>,
    /// Why the last hook gave an error, until the VM asks (`error::hook`).
    pub(crate) failed: Option<Failure>,
}

impl Loader {
    #[cfg(test)]
    pub(crate) fn new(cwd: PathBuf, addons: bool) -> Loader {
        Loader::with_conditions(cwd, addons, &[])
    }

    /// `addons`: `RuntimeOptions::addons`; `more`: the names of `--conditions`.
    pub(crate) fn with_conditions(cwd: PathBuf, addons: bool, more: &[String]) -> Loader {
        let mut resolver = NodeResolver::new(cwd.clone(), addons);
        if !more.is_empty() {
            resolver.add_conditions(more);
        }
        Loader {
            graph: ModuleGraph::default(),
            resolver: Box::new(resolver),
            typescript: typescript::Configs::default(),
            cwd,
            entry: None,
            entry_unit: None,
            wrap_unit: None,
            units: units::UnitCache::default(),
            facades: facade::Facades::default(),
            running: HashSet::new(),
            ran: HashSet::new(),
            walk: 0,
            ready: None,
            parents: HashMap::new(),
            custom: custom::Custom::default(),
            resolved_path_cache: HashMap::new(),
            validated_resolve_parents: HashSet::new(),
            found: None,
            planned: None,
            failed: None,
        }
    }

    /// The unit cache (tests read its counts).
    #[cfg(test)]
    pub(crate) fn unit_cache(&self) -> &units::UnitCache {
        &self.units
    }

    /// The node of the module entry `name`: the VM gets `unit` when it loads `name`, and `wrap`
    /// (the unit of [`wrap_source`]) when it loads [`WRAP_NAME`].
    pub(crate) fn set_entry(
        &mut self,
        name: &str,
        path: Option<PathBuf>,
        unit: VerifiedUnit,
        wrap: VerifiedUnit,
    ) {
        self.graph.intern(name, path, Format::Esm);
        self.entry = Some(name.to_string());
        self.entry_unit = Some(unit);
        self.wrap_unit = Some(wrap);
    }

    /// The node of the CommonJS (or JSON) entry `name` (turn 0 of `cjs::run_main`).
    pub(crate) fn entry_node(&mut self, name: &str, path: PathBuf, format: Format) -> ModuleId {
        self.graph.intern(name, Some(path), format)
    }

    /// The node of `[eval]` code (the referrer of its `require`).
    pub(crate) fn eval_node(&mut self) -> ModuleId {
        self.referrer(EVAL_NAME)
    }

    /// The node of [`PRELOAD_NAME`].
    pub(crate) fn preload_node(&mut self) -> ModuleId {
        self.referrer(PRELOAD_NAME)
    }

    /// The file that `path` (absolute) names as the entry: that file, or as `require` finds it (with `.js`, the
    /// index of a folder).
    pub(crate) fn entry_file(&mut self, path: PathBuf) -> PathBuf {
        if path.is_file() {
            return path;
        }
        let id = self.eval_node();
        let found = match (self.graph.node(id), path.to_str()) {
            (Some(node), Some(spec)) => self.resolver.resolve(node, spec, Kind::Require),
            _ => return path,
        };
        found.map_or(path, |found| found.path)
    }

    /// The format of the entry file `path` (rule R4: the extension, then the nearest
    /// `package.json` type).
    pub(crate) fn entry_format(&mut self, path: &Path) -> Result<Format, ResolveError> {
        self.resolver.entry_format(path)
    }

    /// The node of the file `path` (an absolute path; `module.createRequire`): the module of
    /// that name if the loader has one, else a new node that only resolves.
    pub(crate) fn file_node(&mut self, path: &Path) -> ModuleId {
        let name = path.display().to_string();
        if let Some(id) = self.graph.id_of(&name) {
            return id;
        }
        // (A relative name starts from the folder that the text gives, as in node.)
        let path = resolve::by_names(path);
        self.graph.intern(&name, Some(path), Format::Script)
    }

    /// The file of the node `id` is read, and its text is of the format `format`.
    pub(crate) fn detect(&mut self, id: ModuleId, format: Format) {
        self.graph.detect(id, format);
    }

    /// A walk over a module graph starts: an `import()`, or `require` of an ES module.
    pub(crate) fn walks(&mut self) {
        self.walk = self.walk.wrapping_add(1);
    }

    /// The name, file and format of the node `id`.
    pub(crate) fn module(&self, id: ModuleId) -> Option<(String, Option<PathBuf>, Format)> {
        let n = self.graph.node(id)?;
        Some((n.name.clone(), n.path.clone(), n.format))
    }

    /// The node of the referrer `name`: a module this loader named, or else a script that
    /// imports (the entry script, `[eval]`, a host script). A script is named by its file.
    fn referrer(&mut self, name: &str) -> ModuleId {
        if let Some(id) = self.graph.id_of(name) {
            return id;
        }
        let path = (![EVAL_NAME, BOOT_NAME, WRAP_NAME, PRELOAD_NAME].contains(&name))
            .then(|| self.cwd.join(name));
        self.graph.intern(name, path, Format::Script)
    }

    /// Resolves `specifier` of the node `from` for `kind`: the node it names (made if new) and
    /// the edge. With it: the format that the name of the file says (that of the node can come from its text
    /// or from a hook).
    fn resolve_from(
        &mut self,
        from: ModuleId,
        specifier: &str,
        kind: Kind,
    ) -> Result<(ModuleId, Format), ResolveError> {
        let (name, path, format) = match builtin::lookup(specifier) {
            Builtin::Known(name) => (name, None, Format::Builtin),
            Builtin::Unknown => {
                return Err(ResolveError::new(
                    "ERR_UNKNOWN_BUILTIN_MODULE",
                    format!("No such built-in module: {specifier}"),
                ));
            }
            Builtin::No => {
                let Some(node) = self.graph.node(from) else {
                    return Err(ResolveError::new(
                        "ERR_MODULE_NOT_FOUND",
                        format!("ep9_rt: no graph node for module id {}", from.raw()),
                    ));
                };
                let r = self.resolver.resolve(node, specifier, kind)?;
                (r.path.display().to_string(), Some(r.path), r.format)
            }
        };
        let to = self.graph.intern(&name, path, format);
        // A `Script` node with a file is only a referrer or a `createRequire` anchor, never a
        // loaded module (the resolver gives no `Script`): the resolved format replaces it, so
        // an `import` of the anchor's file keeps node's rules (rule R4, the syntax detection).
        if format != Format::Script
            && self
                .graph
                .node(to)
                .is_some_and(|n| n.format == Format::Script)
        {
            self.graph.set_format(to, format);
        }
        self.graph.add_edge(from, specifier, kind, to);
        Ok((to, format))
    }

    /// The resolve hook (`import`): the name of the module that `specifier` names in
    /// `referrer`.
    pub(crate) fn resolve(
        &mut self,
        referrer: &str,
        specifier: &str,
    ) -> Result<String, ResolveError> {
        // The boot script of a module entry imports the wrapper; the wrapper imports the entry.
        if let Some(entry) = &self.entry {
            if referrer == BOOT_NAME && specifier == WRAP_NAME {
                return Ok(WRAP_NAME.to_string());
            }
            if referrer == WRAP_NAME && specifier == ENTRY_TOKEN {
                return Ok(entry.clone());
            }
        }
        if specifier == facade::ORIGINAL
            && let Some(name) = facade::original(referrer)
        {
            return Ok(name.to_string());
        }
        // (Taken in each case: the next question for this specifier is that of an `import()`.)
        let short = !self.facades.short.is_empty()
            && (self.facades.short).remove(&(referrer.to_string(), specifier.to_string()));
        let name = self.resolve_import(referrer, specifier)?;
        let id = self.graph.id_of(&name).filter(|_| short);
        match id.is_some_and(|id| self.is_builtin(id)) {
            true => Ok(facade::default_only(&name)),
            false => Ok(name),
        }
    }

    /// [`Loader::resolve`] for a specifier in the text of a module.
    fn resolve_import(&mut self, referrer: &str, specifier: &str) -> Result<String, ResolveError> {
        if let Some(name) = self.custom.answer(referrer, specifier) {
            return Ok(name);
        }
        if !specifier.starts_with('#')
            && specifier.contains(['?', '#'])
            && let Some(name) = self.import_with_query(referrer, specifier)?
        {
            return Ok(name);
        }
        if let Some(name) = self.import_by_url(referrer, specifier)? {
            return Ok(name);
        }
        let from = self.referrer(referrer);
        let (to, _) = self.resolve_from(from, specifier, Kind::Import)?;
        match self.graph.node(to) {
            Some(n) => Ok(n.name.clone()),
            None => Err(ResolveError::new(
                "ERR_MODULE_NOT_FOUND",
                format!("ep9_rt: no graph node for module id {}", to.raw()),
            )),
        }
    }

    /// The file of the module `name`, and its format.
    pub(crate) fn path_of(&self, name: &str) -> Option<PathBuf> {
        self.graph.node(self.graph.id_of(name)?)?.path.clone()
    }

    pub(crate) fn format_of(&self, name: &str) -> Option<Format> {
        Some(self.graph.node(self.graph.id_of(name)?)?.format)
    }

    /// The URL of the module `name` as the errors of node show it; a name with no file is itself.
    pub(crate) fn url_of(&self, name: &str) -> String {
        if let Some(url) = Self::own_url(name) {
            return url.to_string();
        }
        let path = self.path_of(name).map(|p| p.display().to_string());
        path.and_then(|p| file_url(&p, cfg!(windows)))
            .unwrap_or_else(|| name.to_string())
    }

    /// The file name of the module `id` as node shows it: `-e` code is the file `[eval]` in the
    /// current directory.
    pub(crate) fn file_name(&self, id: ModuleId) -> Option<String> {
        let node = self.graph.node(id)?;
        Some(match node.path {
            Some(_) => node.name.clone(),
            None => shown_name(&self.cwd, &node.name),
        })
    }

    /// The modules from `from` up, each one asked for by the next with `require` (`requireStack`). A
    /// file that left `require.cache` can come again under one that it asked for: each file once.
    pub(crate) fn require_stack(&self, from: ModuleId) -> Vec<String> {
        let mut ids = vec![from];
        let mut seen = HashSet::from([from]);
        while let Some(&up) = ids.last().and_then(|id| self.parents.get(id)) {
            if !seen.insert(up) {
                break;
            }
            ids.push(up);
        }
        ids.iter().filter_map(|id| self.file_name(*id)).collect()
    }

    /// Notes that the code of `id` starts, asked for by `from` with `require` (`None`: by `import`, or
    /// it is the entry).
    pub(crate) fn starts(&mut self, id: ModuleId, from: Option<ModuleId>) {
        self.running.insert(id);
        self.ran.insert(id);
        match from {
            Some(from) => self.parents.insert(id, from),
            None => self.parents.remove(&id),
        };
    }

    pub(crate) fn ends(&mut self, id: ModuleId) {
        self.running.remove(&id);
    }

    /// The built-in modules that the VM has as ES modules.
    pub(crate) fn builtins(&self) -> Vec<String> {
        let nodes = self.graph.nodes().filter(|n| n.format == Format::Builtin);
        nodes.filter(|n| n.loaded).map(|n| n.name.clone()).collect()
    }

    fn is_builtin(&self, id: ModuleId) -> bool {
        self.graph
            .node(id)
            .is_some_and(|n| n.format == Format::Builtin)
    }

    /// Does the code of the module `name` run now? A CommonJS file runs once, whatever the queries of its URLs
    /// are.
    fn runs(&self, name: &str) -> bool {
        let is_running = |name: &str, any: bool| {
            let id = self.graph.id_of(name);
            id.filter(|id| self.running.contains(id))
                .and_then(|id| self.graph.node(id))
                .is_some_and(|n| any || n.format != Format::Esm)
        };
        !self.running.is_empty()
            && (is_running(name, true) || is_running(&custom::file_of(name), false))
    }

    /// The name and the format of the module that `require(specifier)` in `from` gave more than once, and
    /// whether this `require` loaded it.
    fn known_again(&self, from: ModuleId, specifier: &str) -> Option<(String, Format, bool)> {
        let known = &self.graph.node(from)?.known;
        if known.is_empty() {
            return None;
        }
        let (to, loads) = *known.get(specifier)?;
        let to = self.graph.node(to)?;
        Some((to.name.clone(), to.format, loads))
    }

    /// `require(specifier)` in `from` loaded the file `to`.
    fn loads(&mut self, from: ModuleId, specifier: &str, to: ModuleId) {
        self.graph.set_loads(from, specifier, to);
        if let Some(found) = &mut self.found
            && let (Some(from), Some(to)) = (self.graph.node(from), self.graph.node(to))
            && let Some(dir) = from.path.as_ref().and_then(|p| p.parent())
        {
            let key = (dir.display().to_string(), specifier.to_string());
            found.insert(key, to.name.clone());
        }
    }

    /// `require(specifier)` in `from` gave the module `to`, which was loaded before this call. (Most
    /// modules ask for a file once: the first call costs nothing.)
    fn remember(&mut self, from: ModuleId, specifier: &str, to: ModuleId) {
        self.graph.remember(from, specifier, to);
    }

    /// True if any pre-open `require.resolve` entries are queued for migration.
    pub(crate) fn has_resolved_path_cache(&self) -> bool {
        !self.resolved_path_cache.is_empty()
    }

    /// True if `from`'s parent `package.json` scope was already validated pre-open.
    pub(crate) fn is_resolve_parent_validated(&self, from: ModuleId) -> bool {
        self.validated_resolve_parents.contains(&from)
    }

    /// Cached `require.resolve` path for exact `_pathCache` key `cache_key` (while `node:module`
    /// is closed).
    pub(crate) fn resolved_path_hit(&self, cache_key: &str) -> Option<&str> {
        self.resolved_path_cache.get(cache_key).map(Box::as_ref)
    }

    /// Remembers a `require.resolve` hit under exact `_pathCache` key `cache_key` (while
    /// `node:module` is closed) and marks `from` as having a validated parent `package.json` scope.
    pub(crate) fn remember_resolved_path(&mut self, from: ModuleId, cache_key: &str, name: &str) {
        self.validated_resolve_parents.insert(from);
        self.resolved_path_cache
            .insert(cache_key.into(), name.into());
    }

    /// Drains pre-open `require.resolve` entries so `node/module/mod.rs::make` populates
    /// `Module._pathCache` and `PathCacheOwned` seamlessly on initialization.
    pub(crate) fn take_resolved_path_cache(&mut self) -> Vec<(Box<str>, Box<str>)> {
        self.resolved_path_cache
            .drain()
            .collect::<Vec<(Box<str>, Box<str>)>>()
    }

    /// The values of `import.meta` of the module `name` (`meta::fill`; node's rules): its file's
    /// URL, path and directory, and whether it is the entry. `-e` module code (`[eval1]`) is the
    /// file `[eval1]` in the cwd. `None` for a name with no file (a host module, a built-in
    /// facade, `[eval]`).
    pub(crate) fn meta_of(&self, name: &str) -> Option<meta::Meta> {
        let windows = cfg!(windows);
        let (url, filename) = if name == EVAL_MODULE_NAME {
            let cwd = self.cwd.display().to_string();
            let url = format!("{}/{EVAL_MODULE_NAME}", file_url(&cwd, windows)?);
            (url, self.cwd.join(EVAL_MODULE_NAME).display().to_string())
        } else {
            let id = self.graph.id_of(name)?;
            let path = &self.graph.node(id)?.path;
            let path = path.as_ref().map(|p| p.display().to_string());
            let own = Self::own_url(name).filter(|_| !name.starts_with("node:"));
            let url = match (own, &path) {
                (Some(url), _) => url.to_string(),
                (None, path) => file_url(path.as_deref()?, windows)?,
            };
            (url, path.unwrap_or_default())
        };
        let dirname = meta::dirname_of(&filename, windows).to_string();
        Some(meta::Meta {
            url,
            filename,
            dirname,
            main: self.entry.as_deref() == Some(name),
        })
    }

    /// `import.meta.resolve(specifier)` in the module `referrer` (node's `defaultResolve` and
    /// `finalizeResolution`): a bare built-in id is its `node:` name; a `node:` specifier is
    /// itself, as written; a URL whose scheme is not `file:` is its href; else what `import`
    /// resolves (the file's URL, or the built-in name). A file that `import` does not load (a
    /// `.wasm` file, a `.node` addon) still has its URL: node's resolve has no format step. A
    /// relative, absolute or `file:` specifier names a URL against the module's URL: its
    /// pathname must have no encoded `/` or `\`, and off Windows it must have no host; its
    /// query and fragment go on the result; a file that is not there or a directory is that
    /// URL (node takes the `url` of the error). A file that resolves gets its graph node, as
    /// under `import`.
    pub(crate) fn resolve_url(
        &mut self,
        referrer: &str,
        specifier: &str,
    ) -> Result<String, ResolveError> {
        match self.import_url(referrer, specifier) {
            Ok((url, _)) => Ok(url),
            Err(ResolveError {
                missing: Some(url), ..
            }) => Ok(url.into()),
            Err(e) => Err(e),
        }
    }

    /// The URL that `import "specifier"` names in the module `referrer`, and the format of its file as
    /// far as its name and its package.json tell it (`None` for one that `import` does not load). A file
    /// that is not there is an error with its URL in [`ResolveError::missing`].
    fn import_url(
        &mut self,
        referrer: &str,
        specifier: &str,
    ) -> Result<(String, Option<Format>), ResolveError> {
        if !specifier.starts_with("node:")
            && let Builtin::Known(name) = builtin::lookup(specifier)
        {
            return Ok((name, Some(Format::Builtin)));
        }
        // node's `shouldBeTreatedAsRelativeOrAbsolutePath`.
        let path_like = specifier.starts_with("./")
            || specifier.starts_with("../")
            || specifier.starts_with('/')
            || specifier == "."
            || specifier == "..";
        let alone = if path_like {
            None
        } else {
            ep9_url::parse(specifier.as_bytes(), None).ok()
        };
        if let Some(u) = &alone
            && u.protocol() != "file:"
        {
            let own = u.protocol() == "node:";
            let url = if own { specifier } else { u.href() };
            return Ok((url.to_string(), None));
        }
        if alone.is_none()
            && let Some(base) = Self::own_url(referrer)
            && !base.starts_with("file:")
        {
            // A module with no file: only a scheme with a path has relative URLs.
            let joined = path_like
                .then(|| ep9_url::parse(base.as_bytes(), None).ok())
                .flatten()
                .and_then(|base| ep9_url::parse(specifier.as_bytes(), Some(&base)).ok());
            return match joined {
                Some(url) => Ok((url.href().to_string(), None)),
                None => Err(ResolveError::new(
                    "ERR_UNSUPPORTED_RESOLVE_REQUEST",
                    format!(
                        "Failed to resolve module specifier \"{specifier}\" from \"{base}\": \
                         Invalid relative URL or base scheme is not hierarchical."
                    ),
                )),
            };
        }
        // The URL that a relative, absolute or `file:` specifier names (`None` for a bare one).
        let meta = self.meta_of(referrer);
        let target = if path_like {
            meta.as_ref()
                .and_then(|m| ep9_url::parse(m.url.as_bytes(), None).ok())
                .and_then(|base| ep9_url::parse(specifier.as_bytes(), Some(&base)).ok())
        } else {
            alone
        };
        if let Some(t) = &target {
            let from = meta.as_ref().map_or(referrer, |m| m.filename.as_str());
            check_file_url(t, from)?;
        }
        let suffix = match &target {
            Some(t) => format!("{}{}", t.search(), t.hash()),
            // A bare name: a package has no query, a file in it can have one.
            None => match specifier.find(['?', '#']).unwrap_or(0) {
                0 => String::new(),
                at => {
                    let scope = usize::from(specifier.starts_with('@'));
                    let name = specifier.split('/').take(1 + scope);
                    let name = name.collect::<Vec<&str>>().join("/");
                    if at < name.len() {
                        let from = meta.as_ref().map_or(referrer, |m| m.filename.as_str());
                        return Err(ResolveError::new(
                            "ERR_MODULE_NOT_FOUND",
                            format!("Cannot find package '{name}' imported from {from}"),
                        ));
                    }
                    specifier.get(at..).unwrap_or_default().to_string()
                }
            },
        };
        let from = self.referrer(referrer);
        let (path, format) = match self.resolve_from(from, specifier, Kind::Import) {
            Ok((to, own)) => match self.graph.node(to) {
                Some(n) if n.format == Format::Builtin => {
                    return Ok((n.name.clone(), Some(n.format)));
                }
                Some(n) => {
                    let path = n.path.as_ref().map(|p| p.display().to_string());
                    // (Each URL of a file has a module of its own, and the text or a hook decides for each
                    // again.)
                    (path.unwrap_or_else(|| n.name.clone()), Some(own))
                }
                None => {
                    return Err(ResolveError::new(
                        "ERR_MODULE_NOT_FOUND",
                        format!("ep9_rt: no graph node for module id {}", to.raw()),
                    ));
                }
            },
            Err(ResolveError { found: Some(p), .. }) => (p.display().to_string(), None),
            Err(mut e) => {
                if matches!(
                    e.code,
                    "ERR_MODULE_NOT_FOUND" | "ERR_UNSUPPORTED_DIR_IMPORT"
                ) {
                    e.missing = target.map(|t| t.href().into());
                }
                return Err(e);
            }
        };
        let url = match file_url(&path, cfg!(windows)) {
            Some(url) => url + &suffix,
            None => path,
        };
        Ok((url, format))
    }

    /// The name of the module that `import` gives where a URL that is no file has a part in it: a `data:`
    /// URL, a URL whose module a hook gave before, or a module with such a URL that asks. `None`: the rules
    /// of files and packages.
    fn import_by_url(
        &mut self,
        referrer: &str,
        specifier: &str,
    ) -> Result<Option<String>, ResolveError> {
        let other = |name: &str| {
            Self::own_url(name)
                .is_some_and(|url| !url.starts_with("file:") && !url.starts_with("node:"))
        };
        if !(other(specifier) || Self::own_url(referrer).is_some_and(|u| !u.starts_with("file:")))
            || !matches!(builtin::lookup(specifier), Builtin::No)
        {
            return Ok(None);
        }
        let (url, _) = self.import_url(referrer, specifier)?;
        if url.starts_with("file:") {
            return Ok(None);
        }
        let known = [None, Some("json"), Some("text")];
        if let Some(name) = known.into_iter().find_map(|ty| self.known(&url, ty)) {
            return Ok(Some(name));
        }
        if !url.starts_with("data:") {
            return Err(package::scheme_error(&package::Request {
                specifier: &url,
                from: referrer,
                base: Path::new(""),
                kind: Kind::Import,
            }));
        }
        // (A media type with no format fails when the module loads, as in node.)
        let format = data_url::format(&url).unwrap_or(Format::Other);
        self.custom_node(&url, &url, format);
        Ok(Some(url))
    }

    /// The name of the module that `import` of a file with a query or a fragment gives: node has one
    /// module for each URL. `None`: the specifier has none, by the rules of URLs.
    fn import_with_query(
        &mut self,
        referrer: &str,
        specifier: &str,
    ) -> Result<Option<String>, ResolveError> {
        let (url, format) = match self.import_url(referrer, specifier) {
            Ok((url, Some(format))) if url.contains(['?', '#']) => (url, format),
            Err(e) if e.code == "ERR_MODULE_NOT_FOUND" => return Err(e),
            // (The plain way gives another error again, with its text.)
            _ => return Ok(None),
        };
        self.custom_node(&url, &url, format);
        Ok(Some(url))
    }

    /// The file that `require(specifier)` of a module in the folder `dir` loaded (node's
    /// `relativeResolveCache`).
    pub(crate) fn found(&mut self, dir: &str, specifier: &str) -> Option<String> {
        let found = self.found.get_or_insert_with(|| {
            let mut found = HashMap::new();
            for node in self.graph.nodes() {
                for edge in node.edges.iter().filter(|e| e.loads) {
                    let to = self.graph.node(edge.target);
                    if let (Some(dir), Some(to)) = (&node.path, to) {
                        let dir = dir
                            .parent()
                            .map_or(String::new(), |d| d.display().to_string());
                        found.insert((dir, edge.specifier.clone()), to.name.clone());
                    }
                }
            }
            found
        });
        found
            .get(&(dir.to_string(), specifier.to_string()))
            .cloned()
    }

    /// `require(specifier)` in the module `from`: the node it names.
    pub(crate) fn require(
        &mut self,
        from: ModuleId,
        specifier: &str,
    ) -> Result<ModuleId, ResolveError> {
        let found = self.resolve_from(from, specifier, Kind::Require);
        found.map(|(to, _)| to).map_err(|mut e| {
            // node gives the stack to the plain miss only.
            if e.code == "MODULE_NOT_FOUND" && e.props.is_empty() {
                let stack = self.require_stack(from);
                e.message
                    .push_str(&format!("\nRequire stack:\n- {}", stack.join("\n- ")));
                e.props.push(("requireStack", Prop::List(stack)));
            }
            e
        })
    }

    /// What the load hook does for `name`, decided under one short borrow.
    fn load_plan(&mut self, name: &str, cached: Cached<'_>) -> LoadPlan {
        self.planned = None;
        if name == WRAP_NAME
            && let Some(unit) = self.wrap_unit.take()
        {
            return LoadPlan::Unit(Box::new(unit));
        }
        if self.entry.as_deref() == Some(name)
            && let Some(unit) = self.entry_unit.take()
        {
            return LoadPlan::Unit(Box::new(unit));
        }
        if let Some(unit) = self.custom.unit(name) {
            return LoadPlan::Unit(Box::new(unit));
        }
        if self.custom.is_commonjs(name)
            && let Some(id) = self.graph.id_of(name)
        {
            return LoadPlan::Facade(id);
        }
        if facade::original(name).is_some() {
            return LoadPlan::Required;
        }
        if let Some(whole) = facade::whole(name) {
            let plan = self.load_plan(whole, cached);
            // (The VM does not get the module `whole`: `syncBuiltinESMExports` may not read all its names.)
            self.planned = None;
            return match plan {
                LoadPlan::Builtin(id, _) => LoadPlan::Builtin(id, &[]),
                plan => plan,
            };
        }
        let Some(id) = self.graph.id_of(name) else {
            // A name this loader did not give out: read it as a path, as the ep9 CLI does.
            return LoadPlan::Read(PathBuf::from(name));
        };
        self.planned = Some(id);
        // Does the loader know the CommonJS file from an earlier time?
        if let Some(n) = self.graph.node(id)
            && (n.detected || matches!(n.format, Format::Cjs | Format::Script | Format::Detect))
            && let Some(path) = n.path.clone()
        {
            let file = self.file_of(id, &path);
            self.settle(file, cached);
        }
        match self.graph.node(id).map(|n| (n.format, n.path.clone())) {
            Some((Format::Esm, Some(path))) => match self.facades.take(id) {
                Some(Kept::Module(unit)) => LoadPlan::Unit(unit),
                _ => LoadPlan::Read(path),
            },
            Some((Format::Esm, None)) if name.starts_with("data:") => match data_url::text(name) {
                Ok(text) => LoadPlan::Text(text),
                Err(e) => LoadPlan::Fail(e),
            },
            Some((Format::Other, None)) => LoadPlan::Fail(data_url::bad(name)),
            // A script named by a module's import is CommonJS by rule R4 (a `.js` file with no
            // `type`): the facade, as a CommonJS module.
            Some((Format::Cjs | Format::Script, Some(path))) => {
                LoadPlan::CommonJs(self.file_of(id, &path), path)
            }
            // The names of its exports are not known before it runs.
            Some((Format::Addon, Some(path))) => {
                let file = self.file_of(id, &path);
                self.facades.set_names(file, Vec::new(), self.walk);
                LoadPlan::Facade(file)
            }
            Some((Format::Json, _)) => LoadPlan::Fail(ResolveError::new(
                "ERR_IMPORT_ATTRIBUTE_MISSING",
                format!(
                    "Module \"{}\" needs an import attribute of \"type: json\"",
                    self.url_of(name)
                ),
            )),
            Some((Format::Other, Some(path))) => LoadPlan::Fail(unknown_extension(&path)),
            Some((Format::Detect, Some(path))) => LoadPlan::Detect(self.file_of(id, &path), path),
            Some((Format::Builtin, _)) => match crate::node::exports(name) {
                Some(names) => LoadPlan::Builtin(id, names),
                None => LoadPlan::Fail(ResolveError::new(
                    "ERR_UNKNOWN_BUILTIN_MODULE",
                    format!("the built-in module {name} (ep9_rt has no body for it yet)"),
                )),
            },
            _ => LoadPlan::Read(PathBuf::from(name)),
        }
    }

    /// The node of the file `path` itself, for a module `id` whose name can have a query: a CommonJS file
    /// runs once, whatever the URLs are.
    fn file_of(&mut self, id: ModuleId, path: &Path) -> ModuleId {
        let name = path.display().to_string();
        match self.graph.node(id) {
            Some(node) if node.name != name => {
                let format = node.format;
                self.graph.intern(&name, Some(path.to_path_buf()), format)
            }
            _ => id,
        }
    }

    /// The file of the text hook, for a module of the type `ty` (`"json"` or `"text"`); `None` for the text
    /// of a `data:` URL.
    fn text_path(&self, name: &str, ty: &str) -> Result<Option<PathBuf>, ResolveError> {
        let Some(node) = self.graph.id_of(name).and_then(|id| self.graph.node(id)) else {
            return Ok(Some(PathBuf::from(name)));
        };
        match (node.format, &node.path) {
            (Format::Other, Some(path)) if ty == "json" => Err(unknown_extension(path)),
            (Format::Other, None) => Err(data_url::bad(name)),
            (Format::Json, Some(path)) => Ok(Some(path.clone())),
            (format, None)
                if name.starts_with("data:") && (format == Format::Json || ty != "json") =>
            {
                Ok(None)
            }
            (Format::Builtin, _) => Err(self.not_of_type(name, ty)),
            (_, path) if ty != "json" => {
                Ok(Some(path.clone().unwrap_or_else(|| PathBuf::from(name))))
            }
            _ => Err(self.not_of_type(name, ty)),
        }
    }

    fn not_of_type(&self, name: &str, ty: &str) -> ResolveError {
        ResolveError::new(
            "ERR_IMPORT_ATTRIBUTE_TYPE_INCOMPATIBLE",
            format!("Module \"{}\" is not of type \"{ty}\"", self.url_of(name)),
        )
    }
}

/// `import` of a file whose extension names no format.
fn unknown_extension(path: &Path) -> ResolveError {
    let extension = path.extension().unwrap_or_default().display();
    ResolveError::new(
        "ERR_UNKNOWN_FILE_EXTENSION",
        format!(
            "Unknown file extension \".{extension}\" for {}",
            path.display()
        ),
    )
}

/// node's checks of a `file:` URL that a relative, absolute or `file:` specifier names, in the
/// module whose file is `from` (node 24.22.1 `finalizeResolution`, then `fileURLToPath`): an
/// encoded `/` or `\` in the pathname is `ERR_INVALID_MODULE_SPECIFIER`; off Windows a host
/// other than `localhost` is `ERR_INVALID_FILE_URL_HOST` (on Windows it is a UNC path). On Windows a URL
/// with no such host and no drive is `ERR_INVALID_FILE_URL_PATH`.
fn check_file_url(url: &ep9_url::Url, from: &str) -> Result<(), ResolveError> {
    let path = url.pathname();
    let lower = path.to_ascii_lowercase();
    if lower.contains("%2f") || lower.contains("%5c") {
        return Err(ResolveError::new(
            "ERR_INVALID_MODULE_SPECIFIER",
            format!(
                "Invalid module \"{path}\" must not include encoded \"/\" or \"\\\" characters imported from {from}"
            ),
        ));
    }
    let host = url.hostname();
    let local = host.is_empty() || host == "localhost";
    if cfg!(windows)
        && local
        && !resolve::has_drive(&path.replacen("%3A", ":", 1).replacen("%3a", ":", 1))
    {
        let message = "File URL path must be absolute".to_string();
        return Err(ResolveError::new("ERR_INVALID_FILE_URL_PATH", message)
            .with("input", url.href().to_string()));
    }
    if !cfg!(windows) && !local {
        return Err(ResolveError::new(
            "ERR_INVALID_FILE_URL_HOST",
            format!(
                "File URL host must be \"localhost\" or empty on {}",
                crate::node::process::platform()
            ),
        )
        .with("input", url.href().to_string())
        .with(
            "module",
            file_url(from, cfg!(windows)).unwrap_or_else(|| from.to_string()),
        ));
    }
    Ok(())
}

/// What `load` does with a module name. A unit is boxed (it is 10 times the size of the other variants:
/// clippy large_enum_variant).
enum LoadPlan {
    Unit(Box<VerifiedUnit>),
    Read(PathBuf),
    /// The text of an ES module with no file.
    Text(String),
    /// A CommonJS module (its file) under `import`: the module of a [`Template`].
    CommonJs(ModuleId, PathBuf),
    /// The same for a file whose names are known.
    Facade(ModuleId),
    /// A file of [`Format::Detect`]: read it, then an ES module or the facade.
    Detect(ModuleId, PathBuf),
    /// A built-in module under `import`: the module of [`facade::builtin`].
    Builtin(ModuleId, &'static [&'static str]),
    /// The module that stands for an ES module under `require` ([`facade::required`]).
    Required,
    Fail(ResolveError),
}

/// Compiles `source` as an ES module; `what`: how it counts (`load.rs`).
fn compile_module(source: &str, what: Compile) -> Result<VerifiedUnit, CodegenError> {
    load::count(what);
    ep9_frontend::compile_file(source, FileKind::Module)
}

/// The input of the compile of the ES module `source`; `types`: it is TypeScript.
fn module_code(source: &str, types: Option<TsFlags>) -> FileCode<'_> {
    let text = match types {
        Some(_) => source.strip_prefix('\u{feff}').unwrap_or(source),
        None => source,
    };
    let form = Form::Module;
    FileCode { form, types, text }
}

/// The unit of the ES module `source`, the text of the file `name`; `types`: it is TypeScript.
#[inline]
pub(crate) fn compile_file(
    name: &str,
    source: &str,
    types: Option<TsFlags>,
) -> Result<VerifiedUnit, CodegenError> {
    if types.is_none() && !load::code_cache_is_on() {
        return compile_module(source, Compile::File);
    }
    typed_or_stored(name, source, types)
}

/// [`compile_file`] with types, or with the code cache on.
#[cold]
fn typed_or_stored(
    name: &str,
    source: &str,
    types: Option<TsFlags>,
) -> Result<VerifiedUnit, CodegenError> {
    let code = module_code(source, types);
    let options = CompileOptions::default();
    load::file_code(name, code, || match types {
        Some(flags) => ep9_frontend::compile_typescript(code.text, Goal::Module, flags, options),
        None => ep9_frontend::compile_file(code.text, FileKind::Module),
    })
}

/// The text of a module file. Bytes that are no UTF-8 are U+FFFD, as in node. A file with more bytes than
/// the longest string has code units is an error, also as in node.
fn read_text(path: &Path) -> Result<String, ResolveError> {
    match std::fs::read(path) {
        Ok(bytes) if bytes.len() > MAX_STRING => Err(ResolveError::too_long()),
        Ok(bytes) => Ok(match String::from_utf8(bytes) {
            Ok(text) => text,
            Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
        }),
        Err(e) => {
            let message = format!("cannot read {}: {e}", path.display());
            Err(ResolveError::new("ENOENT", message).plain())
        }
    }
}

/// Is `e` a SyntaxError? node's detection tries the text as a module then.
fn is_syntax(e: &CodegenError) -> bool {
    matches!(e, CodegenError::Compile(CompileError::Syntax(_)))
}

/// The module unit of `source`, the text of the file of the module `name`: from the unit
/// cache, else the bytecode unit of the answer `ask` (`load.rs`), else a compile. A second
/// realm hits the cache as before; no loader borrow is held (rule G-5).
fn module_unit(
    loader: &Rc<RefCell<Loader>>,
    name: &str,
    source: &str,
    ask: impl FnOnce() -> Option<Asked>,
) -> Result<VerifiedUnit, CodegenError> {
    let key = units::UnitKey::file(units::UnitKind::Module, name, source);
    let file = custom::file_of(name);
    let types = || typescript::is(&file).then(|| loader.borrow_mut().typescript.flags(&file));
    units::compile_cached(loader, &key, || {
        match ask().and_then(|asked| asked.take_for(types)) {
            Some(unit) => Ok(unit),
            None => compile_file(name, source, types()),
        }
    })
}

/// What a file of [`Format::Detect`] is.
enum Detected {
    CommonJs(VerifiedUnit),
    /// An ES module; also a text that is neither, if `import` or `export` is what stops the compile as
    /// CommonJS (node then reports the error of the module).
    Module(Result<VerifiedUnit, CodegenError>),
    /// Neither: the error of the compile as CommonJS.
    Bad(CodegenError),
}

/// node's syntax detection (`detect.rs`) with the unit that it finds. `asked`: the bytecode unit of
/// the file, if the run has one; one with an import or export entry needs no check, and one with none
/// is a unit of a module too, if the text does not compile as CommonJS.
fn detect_unit(
    loader: &Rc<RefCell<Loader>>,
    name: &str,
    source: &str,
    asked: Option<Asked>,
) -> Detected {
    if asked.as_ref().is_some_and(Asked::proves_module) {
        return Detected::Module(module_unit(loader, name, source, || asked));
    }
    let bad = match cjs::cached_or_module(loader, name, source) {
        Ok(unit) => {
            if let Some(a) = asked {
                a.refuse();
            }
            return Detected::CommonJs(unit);
        }
        Err(NotCommonJs::Module(unit)) => {
            let types = || typescript::is(name).then(|| loader.borrow_mut().typescript.flags(name));
            let unit = asked.and_then(|a| a.take_for(types)).unwrap_or(*unit);
            return Detected::Module(Ok(unit));
        }
        Err(NotCommonJs::Error(e)) if is_syntax(&e) => e,
        Err(NotCommonJs::Error(e)) => return Detected::Bad(e),
    };
    // An answer with no unit is reported when it is known what the file is.
    let (unit, rest) = match asked {
        Some(a) if a.has_unit() => (Some(a), None),
        a => (None, a),
    };
    match module_unit(loader, name, source, || unit) {
        Err(e) if is_syntax(&e) => {
            if let Some(a) = rest {
                a.refuse();
            }
            if detect::is_module_syntax(&bad) {
                Detected::Module(Err(e))
            } else {
                Detected::Bad(bad)
            }
        }
        module => {
            if let Some(a) = rest {
                a.take();
            }
            Detected::Module(module)
        }
    }
}

/// The module load hook of the VM (HH-14): makes the unit of the module `name`, with a look into
/// `require.cache` where the loader knows the file from an earlier time. The load hook gives it.
pub(crate) fn load_hook(cx: &mut Cx<'_>, name: &str) -> JsResult<()> {
    let Some(rt) = state::current() else {
        return Ok(());
    };
    let mut thrown = None;
    let unit = {
        let mut cached = |file: &str| {
            let there = match thrown {
                Some(_) => Ok(true),
                None => class::is_cached(cx, &rt, file),
            };
            there.unwrap_or_else(|t| {
                thrown = Some(t);
                true
            })
        };
        Hooks::new(Rc::clone(&rt.loader)).find(name, &mut cached)
    };
    match thrown {
        Some(t) => Err(t),
        None => {
            rt.loader.borrow_mut().ready = Some((name.to_string(), unit));
            Ok(())
        }
    }
}

/// The 3 module hooks of a turn, over the loader of the runtime.
pub(crate) struct Hooks {
    loader: Rc<RefCell<Loader>>,
}

impl Hooks {
    pub(crate) fn new(loader: Rc<RefCell<Loader>>) -> Hooks {
        Hooks { loader }
    }

    /// Keeps the error `e` for the VM (`error::hook`) and gives its text.
    pub(crate) fn fail(&self, e: ResolveError) -> String {
        let text = e.text();
        self.loader.borrow_mut().failed = Some(Failure::Resolve(e));
        text
    }

    /// Keeps the error of the module `name`, whose text `source` does not compile.
    fn bad_text(&self, name: &str, source: &str, e: CodegenError) -> CompileFailure {
        let mut loader = self.loader.borrow_mut();
        let mut bad = BadText::new(&loader.url_of(name), source, &e, 0);
        bad.types = typescript::is(name);
        loader.failed = Some(Failure::Compile(bad));
        crate::hooks::hook_failure(e)
    }

    /// `resolve(referrer, specifier)`.
    pub(crate) fn resolve(&self, referrer: &str, specifier: &str) -> Result<String, String> {
        if let Some(e) = crate::node::vm::refused_import(referrer) {
            return Err(self.fail(e));
        }
        let found = self.loader.borrow_mut().resolve(referrer, specifier);
        match found {
            // (The characters of a URL that are escaped there are ASCII then.)
            Ok(name) if name.len() > MAX_STRING && name.is_ascii() => {
                Err(self.fail(ResolveError::too_long()))
            }
            Ok(name) => Ok(name),
            Err(e) => Err(self.fail(e)),
        }
    }

    /// `load(name)`: a module unit. The file is read and compiled after the borrow ends. A
    /// module that each realm loads (one module map per realm) is compiled at most twice: the
    /// unit cache keys it by its name and text, so a changed file compiles again. A file with a
    /// bytecode unit that fits is not compiled (`load.rs`).
    pub(crate) fn load(&self, name: &str) -> CompileResult {
        let ready = self.loader.borrow_mut().ready.take();
        match ready {
            Some((ready, unit)) if ready == name => unit,
            // (A host with no [`load_hook`].)
            _ => self.find(name, &mut |_| true),
        }
    }

    /// [`Hooks::load`] with `cached`, which looks into `require.cache`.
    fn find(&self, name: &str, cached: Cached<'_>) -> CompileResult {
        let unit = self.unit(name, cached);
        if let Ok(unit) = &unit {
            let mut loader = self.loader.borrow_mut();
            let short = facade::defaults_only(unit);
            let places = short.into_iter().map(|s| (name.to_string(), s));
            loader.facades.short.extend(places);
            let planned = loader.planned.take();
            if let Some(id) = planned.or_else(|| loader.graph.id_of(name)) {
                loader.graph.set_loaded(id);
            }
        }
        unit
    }

    fn unit(&self, name: &str, cached: Cached<'_>) -> CompileResult {
        let failed = |e| CompileFailure::Internal(self.fail(e));
        let plan = self.loader.borrow_mut().load_plan(name, cached);
        let path = match plan {
            LoadPlan::Unit(unit) => return Ok(*unit),
            LoadPlan::Fail(e) => return Err(failed(e)),
            LoadPlan::Facade(id) => return self.template(id, name),
            LoadPlan::Required => return self.facade(name, facade::REQUIRED_SOURCE),
            LoadPlan::CommonJs(id, path) => {
                load::refuse(&path);
                let source = read_text(&path).map_err(failed)?;
                // The names of a TypeScript file come from its text without the types: compile it now.
                let file = custom::file_of(name);
                if typescript::is(&file)
                    && let Ok(unit) = cjs::compile_cached(&self.loader, &file, &source)
                {
                    return self.compiled_commonjs(id, name, &source, unit, cached);
                }
                let text = |source: &str| Kept::Text(source.to_string());
                return self.commonjs(id, name, &source, text, cached);
            }
            LoadPlan::Builtin(id, names) => {
                return self.facade(name, &facade::builtin(id, names));
            }
            LoadPlan::Detect(id, path) => {
                let source = read_text(&path).map_err(failed)?;
                let asked = load::ask(&path, &source);
                // (By the name of the file: its other URLs share the compile.)
                let file = custom::file_of(name);
                let found = detect_unit(&self.loader, &file, &source, asked);
                let format = match found {
                    Detected::Module(_) => Format::Esm,
                    Detected::CommonJs(_) | Detected::Bad(_) => Format::Cjs,
                };
                {
                    let mut loader = self.loader.borrow_mut();
                    // The file can be in `require.cache` with an older text.
                    if !loader.ran.contains(&id) {
                        loader.detect(id, format);
                    }
                }
                return match found {
                    Detected::Module(unit) => {
                        self.has_map(name, &source);
                        unit.map_err(|e| self.bad_text(name, &source, e))
                    }
                    Detected::CommonJs(unit) => {
                        self.compiled_commonjs(id, name, &source, unit, cached)
                    }
                    // The error comes when the file runs, as in node.
                    Detected::Bad(_) => {
                        let text = |source: &str| Kept::Text(source.to_string());
                        self.commonjs(id, name, &source, text, cached)
                    }
                };
            }
            LoadPlan::Read(path) => path,
            LoadPlan::Text(text) => {
                self.has_map(name, &text);
                // (No file: not in the code cache.)
                return compile_module(&text, Compile::File)
                    .map_err(|e| self.bad_text(name, &text, e));
            }
        };
        let source = read_text(&path).map_err(failed)?;
        self.has_map(name, &source);
        module_unit(&self.loader, name, &source, || load::ask(&path, &source))
            .map_err(|e| self.bad_text(name, &source, e))
    }

    /// Keeps the source map that the ES module `name` with the text `source` names, if they are on.
    fn has_map(&self, name: &str, source: &str) {
        if let Some(shared) = crate::state::current()
            && shared.source_maps.is_on()
        {
            let url = self.loader.borrow().url_of(name);
            shared.source_maps.loaded(&url, source);
        }
    }

    /// [`Hooks::commonjs`] of the file `id` with its compiled wrapper.
    fn compiled_commonjs(
        &self,
        id: ModuleId,
        name: &str,
        source: &str,
        unit: VerifiedUnit,
        cached: Cached<'_>,
    ) -> CompileResult {
        // A TypeScript file: the text without the types.
        let typed = unit
            .source
            .clone()
            .filter(|_| unit.header.typescript.is_some());
        let text = typed.as_deref().and_then(cjs::unwrap).unwrap_or(source);
        self.commonjs(id, name, text, |_| Kept::CommonJs(Box::new(unit)), cached)
    }

    /// The module that stands for the CommonJS file `id` with the text `source`. The file runs when that
    /// module runs: `kept` is what it needs then.
    fn commonjs(
        &self,
        id: ModuleId,
        name: &str,
        source: &str,
        kept: impl FnOnce(&str) -> Kept,
        cached: Cached<'_>,
    ) -> CompileResult {
        {
            let mut loader = self.loader.borrow_mut();
            loader.find_names(id, source, cached);
            // A file that ran is in `require.cache`.
            if !loader.ran.contains(&id) {
                loader.facades.keep(id, kept(source));
            }
        }
        self.template(id, name)
    }

    /// The module that stands for the CommonJS file `id`, whose export names are known.
    fn template(&self, id: ModuleId, name: &str) -> CompileResult {
        let places = {
            let loader = self.loader.borrow();
            if let Some(unit) = loader.facades.unit(id) {
                return Ok(unit);
            }
            loader.facades.needs(id)
        };
        let unit = compile_module(&Template::text(places), Compile::Host);
        let template = Template::new(places, unit.map_err(crate::hooks::hook_failure)?);
        let mut loader = self.loader.borrow_mut();
        if let Some(template) = template {
            loader.facades.learn(places, template);
        }
        let bad = || CompileFailure::Internal(format!("ep9_rt: no module for {name}"));
        loader.facades.unit(id).ok_or_else(bad)
    }

    /// The module unit of the facade text `source` (the module `name`), through the unit cache.
    fn facade(&self, name: &str, source: &str) -> CompileResult {
        let key = units::UnitKey::file(units::UnitKind::Module, name, source);
        units::compile_cached(&self.loader, &key, || compile_module(source, Compile::Host))
            .map_err(crate::hooks::hook_failure)
    }

    /// `text(name, type)`: the text of a JSON or text module (`type` is `"json"` or `"text"`;
    /// the VM parses the JSON). One leading UTF-8 BOM is not part of the text (WHATWG "UTF-8
    /// decode", as node and the ep9 CLI).
    pub(crate) fn text(&self, name: &str, ty: &str) -> Result<String, String> {
        if let Some(text) = self.loader.borrow_mut().custom.text(name, ty) {
            let text = text
                .strip_prefix('\u{feff}')
                .map(str::to_string)
                .unwrap_or(text);
            return Ok(text);
        }
        let path = self.loader.borrow().text_path(name, ty);
        let text = match path {
            Ok(None) => data_url::text(name),
            Ok(Some(path)) => read_text(&path),
            Err(e) => Err(e),
        };
        match text {
            Ok(s) => Ok(match s.strip_prefix('\u{feff}') {
                Some(rest) => rest.to_string(),
                None => s,
            }),
            Err(e) => Err(self.fail(e)),
        }
    }
}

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
//!                         cache, `units.rs`); for Cjs the facade
//!                         `export default K.req(<id>)` (design 7.4, the default only); for
//!                         Detect read, then node's syntax detection (Esm or the Cjs facade);
//!                         for Builtin the facade with the named exports (design 7.4); an error
//!                         for Json with no attribute
//!    text(N, type) ────► Loader: read, drop one BOM
//!  require("x") in CommonJS module R (cjs.rs)
//!    Loader::require(R, "x") ─► builtin table | Resolve (kind Require) ─► id ─► K.cjs[name] or load
//! ```
//!
//! The 3 VM hooks are thin closures over `Rc<RefCell<Loader>>` ([`Hooks`]): each call takes one
//! short borrow and runs no JS (rule G-5), so the hooks of 2 module hosts can be in place at
//! the same time.

pub(crate) mod builtin;
pub(crate) mod cjs;
pub(crate) mod detect;
mod format;
mod graph;
pub(crate) mod meta;
mod package;
mod resolve;
#[cfg(test)]
mod tests;
pub(crate) mod typescript;
pub(crate) mod units;

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use ep9_bytecode::VerifiedUnit;
#[cfg(test)]
use ep9_frontend::{CompileOptions, SourceOpts};
use ep9_vm::{CompileFailure, CompileResult};

use crate::load::{self, Asked, Compile};
use crate::runtime::EVAL_MODULE_NAME;
use builtin::Builtin;
pub(crate) use format::Format;
pub(crate) use graph::{ModuleGraph, ModuleId, ModuleNode};
pub(crate) use resolve::{
    NodeResolver, Resolve, ResolveError, by_text, file_url, file_url_path, plain,
};

/// The file name of `[eval]` code (as node and the ep9 CLI name it).
pub(crate) const EVAL_NAME: &str = "[eval]";

/// The file name of the host script that imports a module entry (turn 0). Its `import()` of
/// [`WRAP_NAME`] resolves to that name.
pub(crate) const BOOT_NAME: &str = "[ep9rt boot]";

/// The name of the entry wrapper: a host module that imports the entry and exports nothing.
/// The boot script imports it, not the entry, so the `import()` promise resolves with an
/// empty namespace: a `then` export of the entry is not called (node runs the entry directly).
pub(crate) const WRAP_NAME: &str = "[ep9rt entry wrapper]";

/// The specifier of the entry in the wrapper's source (`lib/entry.mjs`); it resolves to the entry's
/// name, so no path goes into JS source text.
pub(crate) const ENTRY_TOKEN: &str = "[ep9rt entry]";

/// The source of the entry wrapper. With `serve` (the default-export rule, `RuntimeOptions::port`)
/// it gives the namespace of the entry to `K.serveMain` (`serve.rs`) after the entry ran; it still
/// exports nothing.
pub(crate) fn wrap_source(serve: bool) -> &'static str {
    if serve {
        include_str!("lib/entry_serve.mjs")
    } else {
        include_str!("lib/entry.mjs")
    }
}

/// What asks for a module.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// `import` and `import()`.
    Import,
    /// `require()` and `require.resolve()`.
    Require,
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
}

impl Loader {
    pub(crate) fn new(cwd: PathBuf) -> Loader {
        Loader {
            graph: ModuleGraph::default(),
            resolver: Box::new(NodeResolver::new(cwd.clone())),
            typescript: typescript::Configs::default(),
            cwd,
            entry: None,
            entry_unit: None,
            wrap_unit: None,
            units: units::UnitCache::default(),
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
        self.graph
            .intern(&name, Some(path.to_path_buf()), Format::Script)
    }

    /// Sets the format of the node `id` (a [`Format::Detect`] node once its file is read).
    pub(crate) fn set_format(&mut self, id: ModuleId, format: Format) {
        self.graph.set_format(id, format);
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
        let path = (name != EVAL_NAME && name != BOOT_NAME && name != WRAP_NAME)
            .then(|| self.cwd.join(name));
        self.graph.intern(name, path, Format::Script)
    }

    /// Resolves `specifier` of the node `from` for `kind`: the node it names (made if new) and
    /// the edge.
    fn resolve_from(
        &mut self,
        from: ModuleId,
        specifier: &str,
        kind: Kind,
    ) -> Result<ModuleId, ResolveError> {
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
        Ok(to)
    }

    /// The resolve hook (`import`): the name of the module that `specifier` names in
    /// `referrer`.
    pub(crate) fn resolve(&mut self, referrer: &str, specifier: &str) -> Result<String, String> {
        // The boot script of a module entry imports the wrapper; the wrapper imports the entry.
        if let Some(entry) = &self.entry {
            if referrer == BOOT_NAME && specifier == WRAP_NAME {
                return Ok(WRAP_NAME.to_string());
            }
            if referrer == WRAP_NAME && specifier == ENTRY_TOKEN {
                return Ok(entry.clone());
            }
        }
        let from = self.referrer(referrer);
        let to = self
            .resolve_from(from, specifier, Kind::Import)
            .map_err(|e| e.text())?;
        match self.graph.node(to) {
            Some(n) => Ok(n.name.clone()),
            None => Err(format!("ep9_rt: no graph node for module id {}", to.raw())),
        }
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
            let path = self.graph.node(id)?.path.as_ref()?.display().to_string();
            (file_url(&path, windows)?, path)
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
        if !specifier.starts_with("node:")
            && let Builtin::Known(name) = builtin::lookup(specifier)
        {
            return Ok(name);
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
            if u.protocol() == "node:" {
                return Ok(specifier.to_string());
            }
            return Ok(u.href().to_string());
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
        let suffix = target
            .as_ref()
            .map_or_else(String::new, |t| format!("{}{}", t.search(), t.hash()));
        let from = self.referrer(referrer);
        let path = match self.resolve_from(from, specifier, Kind::Import) {
            Ok(to) => match self.graph.node(to) {
                Some(n) if n.format == Format::Builtin => return Ok(n.name.clone()),
                Some(n) => n
                    .path
                    .as_ref()
                    .map_or_else(|| n.name.clone(), |p| p.display().to_string()),
                None => {
                    return Err(ResolveError::new(
                        "ERR_MODULE_NOT_FOUND",
                        format!("ep9_rt: no graph node for module id {}", to.raw()),
                    ));
                }
            },
            Err(ResolveError { found: Some(p), .. }) => p.display().to_string(),
            Err(e) => {
                if matches!(
                    e.code,
                    "ERR_MODULE_NOT_FOUND" | "ERR_UNSUPPORTED_DIR_IMPORT"
                ) && let Some(t) = &target
                {
                    return Ok(t.href().to_string());
                }
                return Err(e);
            }
        };
        Ok(match file_url(&path, cfg!(windows)) {
            Some(url) => url + &suffix,
            None => path,
        })
    }

    /// `require(specifier)` in the module `from`: the node it names.
    pub(crate) fn require(
        &mut self,
        from: ModuleId,
        specifier: &str,
    ) -> Result<ModuleId, ResolveError> {
        self.resolve_from(from, specifier, Kind::Require)
    }

    /// What the load hook does for `name`, decided under one short borrow.
    fn load_plan(&mut self, name: &str) -> LoadPlan {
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
        let Some(id) = self.graph.id_of(name) else {
            // A name this loader did not give out: read it as a path, as the ep9 CLI does.
            return LoadPlan::Read(PathBuf::from(name));
        };
        match self.graph.node(id).map(|n| (n.format, n.path.clone())) {
            Some((Format::Esm, Some(path))) => LoadPlan::Read(path),
            // A script named by a module's import is CommonJS by rule R4 (a `.js` file with no
            // `type`): the facade, as a CommonJS module.
            Some((Format::Cjs | Format::Script, Some(path))) => LoadPlan::Facade(id, path),
            Some((Format::Json, _)) => LoadPlan::Fail(CompileFailure::Syntax(format!(
                "Module \"{name}\" needs an import attribute of \"type: json\" [ERR_IMPORT_ATTRIBUTE_MISSING]"
            ))),
            Some((Format::Detect, Some(path))) => LoadPlan::Detect(id, path),
            Some((Format::Builtin, _)) => match crate::node::exports(name) {
                Some(names) => LoadPlan::Builtin(id, names),
                None => LoadPlan::Fail(CompileFailure::Unsupported(format!(
                    "the built-in module {name} (ep9_rt has no body for it yet)"
                ))),
            },
            _ => LoadPlan::Read(PathBuf::from(name)),
        }
    }

    /// The file of the text hook.
    fn text_path(&self, name: &str) -> Result<PathBuf, String> {
        match self.graph.id_of(name).and_then(|id| self.graph.node(id)) {
            Some(n) if n.format == Format::Builtin => Err(format!(
                "the built-in module {name} has no source text [ERR_UNKNOWN_FILE_EXTENSION]"
            )),
            Some(n) => Ok(n.path.clone().unwrap_or_else(|| PathBuf::from(name))),
            None => Ok(PathBuf::from(name)),
        }
    }
}

/// node's checks of a `file:` URL that a relative, absolute or `file:` specifier names, in the
/// module whose file is `from` (node 24.22.1 `finalizeResolution`, then `fileURLToPath`): an
/// encoded `/` or `\` in the pathname is `ERR_INVALID_MODULE_SPECIFIER`; off Windows a host
/// other than `localhost` is `ERR_INVALID_FILE_URL_HOST` (on Windows it is a UNC path).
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
    if !cfg!(windows) && !host.is_empty() && host != "localhost" {
        return Err(ResolveError::new(
            "ERR_INVALID_FILE_URL_HOST",
            format!(
                "File URL host must be \"localhost\" or empty on {}",
                crate::node::process::platform()
            ),
        ));
    }
    Ok(())
}

/// What `load` does with a module name. The entry's unit is boxed (it is 10 times the size of
/// the other variants: clippy large_enum_variant).
enum LoadPlan {
    Unit(Box<VerifiedUnit>),
    Read(PathBuf),
    /// A CommonJS module (its file) under `import`: the facade module of [`facade_source`].
    Facade(ModuleId, PathBuf),
    /// A file of [`Format::Detect`]: read it, then an ES module or the facade.
    Detect(ModuleId, PathBuf),
    /// A built-in module under `import`: the facade of [`builtin_facade_source`].
    Builtin(ModuleId, &'static [&'static str]),
    Fail(CompileFailure),
}

/// The source of the ES module that stands for the CommonJS module `id` under `import` (design
/// 7.4, the stage 2 form): its default export is the `module.exports` that `K.req` gives (the
/// CommonJS loader: the require cache, or a load now). The binding is a copy, not live (HH-3
/// makes it live); named exports come with a scan (stage 4). The id is a number, so no path
/// goes into JS source text.
pub(crate) fn facade_source(id: ModuleId) -> String {
    format!(
        "export default globalThis[Symbol.for(\"ep9.rt\")].req({});",
        id.raw()
    )
}

/// The source of the ES module that stands for the built-in module `id` under `import` (design
/// 7.4): the default export is the module's exports (`K.req` makes them at first use), and each
/// of `names` is a named export, a copy of the property at the first import (HH-3 makes the
/// bindings live).
pub(crate) fn builtin_facade_source(id: ModuleId, names: &[&str]) -> String {
    let mut s = format!(
        "const m = globalThis[Symbol.for(\"ep9.rt\")].req({});\nexport default m;\n",
        id.raw()
    );
    if !names.is_empty() {
        let list = names
            .iter()
            .map(|n| format!("{n} = m.{n}"))
            .collect::<Vec<String>>()
            .join(", ");
        s.push_str(&format!("export const {list};\n"));
    }
    s
}

/// Compiles `source` as an ES module; `what`: how it counts (`load.rs`).
fn compile_module(source: &str, what: Compile) -> CompileResult {
    load::count(what);
    ep9_frontend::compile_file(source, ep9_frontend::FileKind::Module)
        .map_err(crate::hooks::hook_failure)
}

/// The text of a module file (UTF-8 only).
fn read_text(name: &str, path: &Path) -> Result<String, CompileFailure> {
    match std::fs::read(path).map(String::from_utf8) {
        Ok(Ok(s)) => Ok(s),
        Ok(Err(_)) => Err(CompileFailure::Syntax(format!(
            "{name}: the file is not valid UTF-8"
        ))),
        Err(e) => Err(CompileFailure::Internal(format!(
            "cannot read {}: {e}",
            path.display()
        ))),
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

    /// `resolve(referrer, specifier)`.
    pub(crate) fn resolve(&self, referrer: &str, specifier: &str) -> Result<String, String> {
        self.loader.borrow_mut().resolve(referrer, specifier)
    }

    /// `load(name)`: a module unit. The file is read and compiled after the borrow ends. A
    /// module that each realm loads (one module map per realm) is compiled at most twice: the
    /// unit cache keys it by its name and text, so a changed file compiles again. A file with a
    /// bytecode unit that fits is not compiled (`load.rs`).
    pub(crate) fn load(&self, name: &str) -> CompileResult {
        let plan = self.loader.borrow_mut().load_plan(name);
        let path = match plan {
            LoadPlan::Unit(unit) => return Ok(*unit),
            LoadPlan::Fail(f) => return Err(f),
            LoadPlan::Facade(id, path) => {
                load::refuse(&path);
                return self.facade(name, &facade_source(id));
            }
            LoadPlan::Builtin(id, names) => {
                return self.facade(name, &builtin_facade_source(id, names));
            }
            LoadPlan::Detect(id, path) => {
                let source = read_text(name, &path)?;
                let asked = load::ask(&path, &source);
                // A unit that fits and has an import or export entry needs no syntax check.
                let esm = asked.as_ref().is_some_and(Asked::proves_module)
                    || if typescript::is(name) {
                        typescript::esm_syntax(&source)
                    } else {
                        detect::esm_syntax(&source, Compile::File)
                    };
                let format = if esm { Format::Esm } else { Format::Cjs };
                self.loader.borrow_mut().set_format(id, format);
                return if esm {
                    self.module(name, &source, || asked)
                } else {
                    if let Some(a) = asked {
                        a.refuse();
                    }
                    self.facade(name, &facade_source(id))
                };
            }
            LoadPlan::Read(path) => path,
        };
        let source = read_text(name, &path)?;
        self.module(name, &source, || load::ask(&path, &source))
    }

    /// The module unit of `source`, the text of the file of the module `name`: from the unit
    /// cache, else the bytecode unit of the answer `ask` (`load.rs`), else a compile. A second
    /// realm hits the cache as before; no loader borrow is held (rule G-5).
    fn module(
        &self,
        name: &str,
        source: &str,
        ask: impl FnOnce() -> Option<Asked>,
    ) -> CompileResult {
        let key = units::UnitKey::file(units::UnitKind::Module, name, source);
        units::compile_cached(&self.loader, &key, || match ask().and_then(Asked::take) {
            Some(unit) => Ok(unit),
            None if typescript::is(name) => {
                let flags = self.loader.borrow_mut().typescript.flags(name);
                typescript::compile_module(source, flags).map_err(crate::hooks::hook_failure)
            }
            None => compile_module(source, Compile::File),
        })
    }

    /// The module unit of the facade text `source` (the module `name`), through the unit cache.
    fn facade(&self, name: &str, source: &str) -> CompileResult {
        let key = units::UnitKey::file(units::UnitKind::Module, name, source);
        units::compile_cached(&self.loader, &key, || compile_module(source, Compile::Host))
    }

    /// `text(name, type)`: the text of a JSON or text module (`type` is `"json"` or `"text"`;
    /// the VM parses the JSON). One leading UTF-8 BOM is not part of the text (WHATWG "UTF-8
    /// decode", as node and the ep9 CLI).
    pub(crate) fn text(&self, name: &str, _ty: &str) -> Result<String, String> {
        let path = self.loader.borrow().text_path(name)?;
        match std::fs::read(&path).map(String::from_utf8) {
            Ok(Ok(s)) => Ok(match s.strip_prefix('\u{feff}') {
                Some(rest) => rest.to_string(),
                None => s,
            }),
            Ok(Err(_)) => Err(format!("{name}: the file is not valid UTF-8")),
            Err(e) => Err(format!("cannot read {}: {e}", path.display())),
        }
    }
}

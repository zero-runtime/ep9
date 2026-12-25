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

use ep9_bytecode::VerifiedUnit;
use ep9_frontend::{CodegenError, CompileError, CompileOptions, SourceOpts};
use ep9_vm::{CompileFailure, CompileResult};

use crate::load::{self, Asked, Compile};
use crate::runtime::EVAL_MODULE_NAME;
use builtin::Builtin;
pub(crate) use error::ResolveError;
use error::{BadText, Failure, Prop};
use facade::{Kept, Template};
pub(crate) use format::Format;
pub(crate) use graph::{ModuleGraph, ModuleId, ModuleNode};
pub(crate) use resolve::{NodeResolver, Resolve, by_text, file_url, file_url_path, plain};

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
    /// The export names of CommonJS files, and the texts and units that wait for their turn.
    facades: facade::Facades,
    /// The CommonJS files and the ES modules under `require` whose code runs now.
    running: HashSet<ModuleId>,
    /// The CommonJS files that ran, or that run now.
    ran: HashSet<ModuleId>,
    /// Which module asked first for a CommonJS file with `require`: the require stack.
    parents: HashMap<ModuleId, ModuleId>,
    /// Why the last hook gave an error, until the VM asks (`error::hook`).
    pub(crate) failed: Option<Failure>,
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
            facades: facade::Facades::default(),
            running: HashSet::new(),
            ran: HashSet::new(),
            parents: HashMap::new(),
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
        let from = self.referrer(referrer);
        let to = self.resolve_from(from, specifier, Kind::Import)?;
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
            None => self.cwd.join(&node.name).display().to_string(),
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
    fn starts(&mut self, id: ModuleId, from: Option<ModuleId>) {
        self.running.insert(id);
        self.ran.insert(id);
        match from {
            Some(from) => self.parents.insert(id, from),
            None => self.parents.remove(&id),
        };
    }

    fn ends(&mut self, id: ModuleId) {
        self.running.remove(&id);
    }

    /// Does the code of the CommonJS file `name` run now?
    fn runs(&self, name: &str) -> bool {
        self.graph
            .id_of(name)
            .is_some_and(|id| self.running.contains(&id))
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
            .map_err(|mut e| {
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
        if facade::original(name).is_some() {
            return LoadPlan::Required;
        }
        let Some(id) = self.graph.id_of(name) else {
            // A name this loader did not give out: read it as a path, as the ep9 CLI does.
            return LoadPlan::Read(PathBuf::from(name));
        };
        match self.graph.node(id).map(|n| (n.format, n.path.clone())) {
            Some((Format::Esm, Some(path))) => match self.facades.take(id) {
                Some(Kept::Module(unit)) => LoadPlan::Unit(unit),
                _ => LoadPlan::Read(path),
            },
            // A script named by a module's import is CommonJS by rule R4 (a `.js` file with no
            // `type`): the facade, as a CommonJS module.
            Some((Format::Cjs | Format::Script, Some(path))) => LoadPlan::CommonJs(id, path),
            Some((Format::Json, _)) => LoadPlan::Fail(ResolveError::new(
                "ERR_IMPORT_ATTRIBUTE_MISSING",
                format!(
                    "Module \"{}\" needs an import attribute of \"type: json\"",
                    self.url_of(name)
                ),
            )),
            Some((Format::Other, Some(path))) => LoadPlan::Fail(unknown_extension(&path)),
            Some((Format::Detect, Some(path))) => LoadPlan::Detect(id, path),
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

    /// The file of the text hook, for a module of the type `ty` (`"json"` or `"text"`).
    fn text_path(&self, name: &str, ty: &str) -> Result<PathBuf, ResolveError> {
        let Some(node) = self.graph.id_of(name).and_then(|id| self.graph.node(id)) else {
            return Ok(PathBuf::from(name));
        };
        match (node.format, &node.path) {
            (Format::Other, Some(path)) if ty == "json" => Err(unknown_extension(path)),
            (Format::Json, Some(path)) => Ok(path.clone()),
            (Format::Builtin, _) => Err(self.not_of_type(name, ty)),
            (_, path) if ty != "json" => Ok(path.clone().unwrap_or_else(|| PathBuf::from(name))),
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
    /// A CommonJS module (its file) under `import`: the module of a [`Template`].
    CommonJs(ModuleId, PathBuf),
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
    ep9_frontend::compile(source, SourceOpts::module(), CompileOptions::default())
}

/// The text of a module file. Bytes that are no UTF-8 are U+FFFD, as in node.
fn read_text(path: &Path) -> Result<String, ResolveError> {
    match std::fs::read(path) {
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
    units::compile_cached(loader, &key, || match ask().and_then(Asked::take) {
        Some(unit) => Ok(unit),
        None if typescript::is(name) => {
            let flags = loader.borrow_mut().typescript.flags(name);
            typescript::compile_module(source, flags)
        }
        None => compile_module(source, Compile::File),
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
    let bad = match cjs::compile_cached(loader, name, source) {
        Ok(unit) => {
            if let Some(a) = asked {
                a.refuse();
            }
            return Detected::CommonJs(unit);
        }
        Err(e) if is_syntax(&e) => e,
        Err(e) => return Detected::Bad(e),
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
        let bad = BadText::new(&loader.url_of(name), source, &e, 0);
        loader.failed = Some(Failure::Compile(bad));
        crate::hooks::hook_failure(e)
    }

    /// `resolve(referrer, specifier)`.
    pub(crate) fn resolve(&self, referrer: &str, specifier: &str) -> Result<String, String> {
        let found = self.loader.borrow_mut().resolve(referrer, specifier);
        found.map_err(|e| self.fail(e))
    }

    /// `load(name)`: a module unit. The file is read and compiled after the borrow ends. A
    /// module that each realm loads (one module map per realm) is compiled at most twice: the
    /// unit cache keys it by its name and text, so a changed file compiles again. A file with a
    /// bytecode unit that fits is not compiled (`load.rs`).
    pub(crate) fn load(&self, name: &str) -> CompileResult {
        let failed = |e| CompileFailure::Internal(self.fail(e));
        let plan = self.loader.borrow_mut().load_plan(name);
        let path = match plan {
            LoadPlan::Unit(unit) => return Ok(*unit),
            LoadPlan::Fail(e) => return Err(failed(e)),
            LoadPlan::Required => return self.facade(name, facade::REQUIRED_SOURCE),
            LoadPlan::CommonJs(id, path) => {
                load::refuse(&path);
                let source = read_text(&path).map_err(failed)?;
                // The names of a TypeScript file come from its text without the types: compile it now.
                if typescript::is(name)
                    && let Ok(unit) = cjs::compile_cached(&self.loader, name, &source)
                {
                    return self.compiled_commonjs(id, name, &source, unit);
                }
                return self.commonjs(id, name, &source, |source| Kept::Text(source.to_string()));
            }
            LoadPlan::Builtin(id, names) => {
                return self.facade(name, &facade::builtin(id, names));
            }
            LoadPlan::Detect(id, path) => {
                let source = read_text(&path).map_err(failed)?;
                let asked = load::ask(&path, &source);
                let found = detect_unit(&self.loader, name, &source, asked);
                let format = match found {
                    Detected::Module(_) => Format::Esm,
                    Detected::CommonJs(_) | Detected::Bad(_) => Format::Cjs,
                };
                self.loader.borrow_mut().set_format(id, format);
                return match found {
                    Detected::Module(unit) => unit.map_err(|e| self.bad_text(name, &source, e)),
                    Detected::CommonJs(unit) => self.compiled_commonjs(id, name, &source, unit),
                    // The error comes when the file runs, as in node.
                    Detected::Bad(_) => {
                        self.commonjs(id, name, &source, |source| Kept::Text(source.to_string()))
                    }
                };
            }
            LoadPlan::Read(path) => path,
        };
        let source = read_text(&path).map_err(failed)?;
        module_unit(&self.loader, name, &source, || load::ask(&path, &source))
            .map_err(|e| self.bad_text(name, &source, e))
    }

    /// [`Hooks::commonjs`] of the file `id` with its compiled wrapper.
    fn compiled_commonjs(
        &self,
        id: ModuleId,
        name: &str,
        source: &str,
        unit: VerifiedUnit,
    ) -> CompileResult {
        // A TypeScript file: the text without the types.
        let typed = unit
            .source
            .clone()
            .filter(|_| unit.header.typescript.is_some());
        let text = typed.as_deref().and_then(cjs::unwrap).unwrap_or(source);
        self.commonjs(id, name, text, |_| Kept::CommonJs(Box::new(unit)))
    }

    /// The module that stands for the CommonJS file `id` with the text `source`. The file runs when that
    /// module runs: `kept` is what it needs then.
    fn commonjs(
        &self,
        id: ModuleId,
        name: &str,
        source: &str,
        kept: impl FnOnce(&str) -> Kept,
    ) -> CompileResult {
        let places = {
            let mut loader = self.loader.borrow_mut();
            loader.find_names(id, source);
            // A file that ran is in `require.cache`.
            if !loader.ran.contains(&id) {
                loader.facades.keep(id, kept(source));
            }
            if let Some(unit) = loader.facades.unit(id) {
                return Ok(unit);
            }
            loader.facades.places(id)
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
        let path = self.loader.borrow().text_path(name, ty);
        let text = path.and_then(|path| read_text(&path));
        match text {
            Ok(s) => Ok(match s.strip_prefix('\u{feff}') {
                Some(rest) => rest.to_string(),
                None => s,
            }),
            Err(e) => Err(self.fail(e)),
        }
    }
}

//! The module loader (lane L5 design 7.1): names, resolution, formats, source text and a
//! host-side graph. The VM owns the module records, Link and Evaluate.
//!
//! ```text
//!  turn 0 of a module entry: boot script import(WRAP_NAME) ─► wrapper `import "<token>"` ─► entry
//!  import "x" in module R     VM: load_graph
//!    resolve(R, "x") ──► Loader: graph[R] ─► builtin table (R1) | Resolve (R2, R3) ─► name N
//!    load(N) ──────────► Loader: the entry unit, or read + compile (Esm); an error for Cjs,
//!                         Json with no attribute, Builtin (stage 2, 3)
//!    text(N, type) ────► Loader: read, drop one BOM
//! ```
//!
//! The 3 VM hooks are thin closures over `Rc<RefCell<Loader>>` ([`Hooks`]): each call takes one
//! short borrow and runs no JS (rule G-5), so the hooks of 2 module hosts can be in place at
//! the same time.

mod builtin;
mod format;
mod graph;
mod resolve;
#[cfg(test)]
mod tests;

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use ep9_bytecode::VerifiedUnit;
use ep9_frontend::{CompileOptions, SourceOpts};
use ep9_vm::{CompileFailure, CompileResult};

use builtin::Builtin;
pub(crate) use format::Format;
pub(crate) use graph::{ModuleGraph, ModuleNode};
pub(crate) use resolve::{PathResolver, Resolve};

/// The file name of `[eval]` code (as node and the ep9 CLI name it).
pub(crate) const EVAL_NAME: &str = "[eval]";

/// The file name of the host script that imports a module entry (turn 0). Its `import()` of
/// [`WRAP_NAME`] resolves to that name.
pub(crate) const BOOT_NAME: &str = "[ep9rt boot]";

/// The name of the entry wrapper: a host module that imports the entry and exports nothing.
/// The boot script imports it, not the entry, so the `import()` promise resolves with an
/// empty namespace: a `then` export of the entry is not called (node runs the entry directly).
pub(crate) const WRAP_NAME: &str = "[ep9rt entry wrapper]";

/// The specifier of the entry in the wrapper's source; it resolves to the entry's name, so no
/// path goes into JS source text.
pub(crate) const ENTRY_TOKEN: &str = "[ep9rt entry]";

/// The source of the entry wrapper.
pub(crate) fn wrap_source() -> String {
    format!("import \"{ENTRY_TOKEN}\";")
}

/// What asks for a module.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// `import` and `import()`.
    Import,
    /// `require()` (stage 2).
    #[expect(
        dead_code,
        reason = "stage 2: require() resolves with the require conditions"
    )]
    Require,
}

/// The loader of one runtime.
pub(crate) struct Loader {
    graph: ModuleGraph,
    resolver: Box<dyn Resolve>,
    /// The base of `[eval]` code.
    cwd: PathBuf,
    /// The name of the module entry, if the entry is a module.
    entry: Option<String>,
    /// The compiled entry module until the VM loads it.
    entry_unit: Option<VerifiedUnit>,
    /// The compiled entry wrapper until the VM loads it.
    wrap_unit: Option<VerifiedUnit>,
}

impl Loader {
    pub(crate) fn new(cwd: PathBuf) -> Loader {
        Loader {
            graph: ModuleGraph::default(),
            resolver: Box::new(PathResolver::new(cwd.clone())),
            cwd,
            entry: None,
            entry_unit: None,
            wrap_unit: None,
        }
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

    /// The node of the referrer `name`: a module this loader named, or else a script that
    /// imports (the entry script, `[eval]`, a host script). A script is named by its file.
    fn referrer(&mut self, name: &str) -> graph::ModuleId {
        if let Some(id) = self.graph.id_of(name) {
            return id;
        }
        let path = (name != EVAL_NAME && name != BOOT_NAME && name != WRAP_NAME)
            .then(|| self.cwd.join(name));
        self.graph.intern(name, path, Format::Script)
    }

    /// The resolve hook: the name of the module that `specifier` names in `referrer`.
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
        let (name, path, format) = match builtin::lookup(specifier) {
            Builtin::Known(name) => (name, None, Format::Builtin),
            Builtin::Unknown => {
                return Err(format!(
                    "No such built-in module: {specifier} [ERR_UNKNOWN_BUILTIN_MODULE]"
                ));
            }
            Builtin::No => {
                let Some(node) = self.graph.node(from) else {
                    return Err(format!("ep9_rt: no graph node for {referrer}"));
                };
                let path = self
                    .resolver
                    .resolve(node, specifier, Kind::Import)
                    .map_err(|e| e.text())?;
                let format = Format::of_import(&path);
                (path.display().to_string(), Some(path), format)
            }
        };
        let to = self.graph.intern(&name, path, format);
        self.graph.add_edge(from, specifier, Kind::Import, to);
        Ok(name)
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
        let node = self.graph.id_of(name).and_then(|id| self.graph.node(id));
        match node.map(|n| (n.format, n.path.clone())) {
            Some((Format::Esm | Format::Script, Some(path))) => LoadPlan::Read(path),
            Some((Format::Cjs, _)) => LoadPlan::Fail(CompileFailure::Unsupported(format!(
                "the CommonJS module {name} (ep9_rt loads CommonJS from stage 2)"
            ))),
            Some((Format::Json, _)) => LoadPlan::Fail(CompileFailure::Syntax(format!(
                "Module \"{name}\" needs an import attribute of \"type: json\" [ERR_IMPORT_ATTRIBUTE_MISSING]"
            ))),
            Some((Format::Builtin, _)) => LoadPlan::Fail(CompileFailure::Unsupported(format!(
                "the built-in module {name} (ep9_rt has node:* modules from stage 3)"
            ))),
            // A name this loader did not give out: read it as a path, as the ep9 CLI does.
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

/// What `load` does with a module name. The entry's unit is boxed (it is 10 times the size of
/// the other variants: clippy large_enum_variant).
enum LoadPlan {
    Unit(Box<VerifiedUnit>),
    Read(PathBuf),
    Fail(CompileFailure),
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

    /// `load(name)`: a module unit. The file is read and compiled after the borrow ends.
    pub(crate) fn load(&self, name: &str) -> CompileResult {
        let plan = self.loader.borrow_mut().load_plan(name);
        let path = match plan {
            LoadPlan::Unit(unit) => return Ok(*unit),
            LoadPlan::Fail(f) => return Err(f),
            LoadPlan::Read(path) => path,
        };
        let source = match std::fs::read(&path).map(String::from_utf8) {
            Ok(Ok(s)) => s,
            Ok(Err(_)) => {
                return Err(CompileFailure::Syntax(format!(
                    "{name}: the file is not valid UTF-8"
                )));
            }
            Err(e) => {
                return Err(CompileFailure::Internal(format!(
                    "cannot read {}: {e}",
                    path.display()
                )));
            }
        };
        ep9_frontend::compile(&source, SourceOpts::module(), CompileOptions::default())
            .map_err(crate::hooks::hook_failure)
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

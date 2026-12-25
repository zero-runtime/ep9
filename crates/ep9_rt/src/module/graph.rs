//! The host-side module graph (lane L5 design 7.1): Rust data only, no JS value (rule G-1). The
//! VM keeps the module records; this graph keeps what the host decided for each name: the file,
//! the format and the edges.

use std::collections::HashMap;
use std::path::PathBuf;

use super::{Format, Kind};

/// The index of a node in its [`ModuleGraph`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ModuleId(u32);

impl ModuleId {
    /// The id as a number (the closure data of a `require` function: an int32).
    pub(crate) fn raw(self) -> u32 {
        self.0
    }

    /// The id of a number from JS; the graph checks that a node has it ([`ModuleGraph::node`]).
    pub(crate) fn from_raw(n: u32) -> ModuleId {
        ModuleId(n)
    }
}

/// One name the host gave out (the VM module-map key), or a script that imports.
#[derive(Debug)]
pub(crate) struct ModuleNode {
    pub(crate) name: String,
    /// The file. `None` for `[eval]` code and a built-in module.
    pub(crate) path: Option<PathBuf>,
    pub(crate) format: Format,
    pub(crate) edges: Vec<Edge>,
    /// The VM has its module (not a JSON or text module: `custom.rs`).
    pub(crate) loaded: bool,
    /// Specifier ─► the module that `require` in this one gave for it more than once (`cjs.rs` `again`).
    pub(crate) known: HashMap<Box<str>, ModuleId>,
}

/// An import of a node: its specifier, its kind and the node it resolved to. A node has at most
/// one edge for each `(specifier, kind, target)`. The T1.4 tests read the edges; a
/// --trace-modules print and the code-cache key (A1) will read them.
#[derive(Debug)]
pub(crate) struct Edge {
    pub(crate) specifier: String,
    pub(crate) kind: Kind,
    pub(crate) target: ModuleId,
}

#[derive(Default)]
pub(crate) struct ModuleGraph {
    nodes: Vec<ModuleNode>,
    by_name: HashMap<String, ModuleId>,
}

impl ModuleGraph {
    /// The node of `name`, made with `path` and `format` if it is new.
    pub(crate) fn intern(&mut self, name: &str, path: Option<PathBuf>, format: Format) -> ModuleId {
        if let Some(id) = self.by_name.get(name) {
            return *id;
        }
        let id = ModuleId(u32::try_from(self.nodes.len()).unwrap_or(u32::MAX));
        self.nodes.push(ModuleNode {
            name: name.to_string(),
            path,
            format,
            edges: Vec::new(),
            loaded: false,
            known: HashMap::new(),
        });
        self.by_name.insert(name.to_string(), id);
        id
    }

    /// Sets the format of the node `id` (no node: nothing).
    pub(crate) fn set_format(&mut self, id: ModuleId, format: Format) {
        if let Some(n) = self.nodes.get_mut(id.0 as usize) {
            n.format = format;
        }
    }

    /// Notes that the VM got the unit of the module `id`.
    pub(crate) fn set_loaded(&mut self, id: ModuleId) {
        if let Some(n) = self.nodes.get_mut(id.0 as usize) {
            n.loaded = true;
        }
    }

    pub(crate) fn loaded(&self, id: ModuleId) -> bool {
        self.node(id).is_some_and(|n| n.loaded)
    }

    /// The nodes in the order in which they came.
    pub(crate) fn nodes(&self) -> impl Iterator<Item = &ModuleNode> {
        self.nodes.iter()
    }

    pub(crate) fn remember(&mut self, from: ModuleId, specifier: &str, to: ModuleId) {
        if let Some(n) = self.nodes.get_mut(from.0 as usize) {
            n.known.insert(specifier.into(), to);
        }
    }

    pub(crate) fn id_of(&self, name: &str) -> Option<ModuleId> {
        self.by_name.get(name).copied()
    }

    pub(crate) fn node(&self, id: ModuleId) -> Option<&ModuleNode> {
        self.nodes.get(id.0 as usize)
    }

    /// Adds the edge if the node does not have it yet: the VM calls the resolve hook on every
    /// `import()`, also of a module it has cached, so a repeat must not grow the graph.
    pub(crate) fn add_edge(&mut self, from: ModuleId, specifier: &str, kind: Kind, to: ModuleId) {
        if let Some(n) = self.nodes.get_mut(from.0 as usize)
            && !n
                .edges
                .iter()
                .any(|e| e.specifier == specifier && e.kind == kind && e.target == to)
        {
            n.edges.push(Edge {
                specifier: specifier.to_string(),
                kind,
                target: to,
            });
        }
    }
}

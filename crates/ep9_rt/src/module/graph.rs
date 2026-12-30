//! The host-side module graph (lane L5 design 7.1): Rust data only, no JS value (rule G-1). The
//! VM keeps the module records; this graph keeps what the host decided for each name: the file,
//! the format and the edges.

use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};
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
    /// The text of the file decided `format`, which was [`Format::Detect`]: another text can decide another
    /// one.
    pub(crate) detected: bool,
    pub(crate) edges: Vec<Edge>,
    /// The hash of an edge ─► its place in `edges`; empty for a node with at most [`FEW`] edges.
    pub(crate) places: HashMap<u64, usize>,
    /// The VM has its module (not a JSON or text module: `custom.rs`).
    pub(crate) loaded: bool,
    /// Specifier ─► the module that `require` in this one gave for it more than once (`cjs.rs` `again`).
    /// With it: did this very `require` load the module ([`Edge::loads`])?
    pub(crate) known: HashMap<Box<str>, (ModuleId, bool)>,
}

/// An import of a node: its specifier, its kind and the node it resolved to. A node has at most
/// one edge for each `(specifier, kind, target)`. The T1.4 tests read the edges; a
/// --trace-modules print and the code-cache key (A1) will read them.
#[derive(Debug)]
pub(crate) struct Edge {
    pub(crate) specifier: String,
    pub(crate) kind: Kind,
    pub(crate) target: ModuleId,
    /// This `require` found no module in `require.cache` and loaded it: node's `relativeResolveCache` has
    /// such files only.
    pub(crate) loads: bool,
}

impl Edge {
    fn is(&self, specifier: &str, kind: Kind, target: ModuleId) -> bool {
        self.target == target && self.kind == kind && self.specifier == specifier
    }
}

/// A node with at most so many edges looks at each of them for a new one.
const FEW: usize = 32;

impl ModuleNode {
    /// The place of an edge in `edges`.
    fn place(&self, hasher: &RandomState, of: (&str, Kind, ModuleId)) -> Option<usize> {
        let is = |e: &Edge| e.is(of.0, of.1, of.2);
        if self.places.is_empty() {
            return self.edges.iter().position(is);
        }
        let place = self.places.get(&hasher.hash_one(of)).copied();
        place.filter(|i| self.edges.get(*i).is_some_and(is))
    }
}

#[derive(Default)]
pub(crate) struct ModuleGraph {
    nodes: Vec<ModuleNode>,
    by_name: HashMap<String, ModuleId>,
    hasher: RandomState,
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
            detected: false,
            edges: Vec::new(),
            places: HashMap::new(),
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
            n.detected = false;
        }
    }

    /// The text of the file `id`, a node of [`Format::Detect`], is of the format `format`.
    pub(crate) fn detect(&mut self, id: ModuleId, format: Format) {
        if let Some(n) = self.nodes.get_mut(id.0 as usize) {
            n.detected |= n.format == Format::Detect;
            n.format = format;
        }
    }

    /// Takes the answer of [`ModuleGraph::detect`] back.
    pub(crate) fn undetect(&mut self, id: ModuleId) {
        if let Some(n) = self.nodes.get_mut(id.0 as usize)
            && n.detected
        {
            n.detected = false;
            n.format = Format::Detect;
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

    /// `require(specifier)` in `from` gives the module `to` again.
    pub(crate) fn remember(&mut self, from: ModuleId, specifier: &str, to: ModuleId) {
        if let Some(n) = self.nodes.get_mut(from.0 as usize) {
            let place = n.place(&self.hasher, (specifier, Kind::Require, to));
            let loads = place.and_then(|i| n.edges.get(i)).is_some_and(|e| e.loads);
            n.known.insert(specifier.into(), (to, loads));
        }
    }

    /// `require(specifier)` in `from` loaded the module `to`.
    pub(crate) fn set_loads(&mut self, from: ModuleId, specifier: &str, to: ModuleId) {
        if let Some(n) = self.nodes.get_mut(from.0 as usize)
            && let Some(i) = n.place(&self.hasher, (specifier, Kind::Require, to))
            && let Some(edge) = n.edges.get_mut(i)
        {
            edge.loads = true;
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
        let Some(n) = self.nodes.get_mut(from.0 as usize) else {
            return;
        };
        let hash = |e: (&str, Kind, ModuleId)| self.hasher.hash_one(e);
        let of = (specifier, kind, to);
        if n.place(&self.hasher, of).is_some() {
            return;
        }
        if n.edges.len() == FEW {
            let edges = n.edges.iter().enumerate();
            n.places = edges
                .map(|(i, e)| (hash((&e.specifier, e.kind, e.target)), i))
                .collect();
        }
        if n.edges.len() >= FEW {
            n.places.insert(hash(of), n.edges.len());
        }
        n.edges.push(Edge {
            specifier: specifier.to_string(),
            kind,
            target: to,
            loads: false,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_edge_is_there_once_with_few_and_with_many() {
        let mut graph = ModuleGraph::default();
        let from = graph.intern("from", None, Format::Esm);
        let to: Vec<ModuleId> = (0..200)
            .map(|i| graph.intern(&format!("m{}", i / 2), None, Format::Esm))
            .collect();
        for round in 0..3 {
            for (i, to) in to.iter().enumerate() {
                graph.add_edge(from, &format!("./{i}"), Kind::Import, *to);
                let edges = &graph.node(from).expect("a node").edges;
                assert_eq!(edges.len(), if round == 0 { i + 1 } else { 200 });
            }
        }
        graph.add_edge(from, "./7", Kind::Require, to[7]);
        graph.add_edge(from, "./7", Kind::Import, to[9]);
        let node = graph.node(from).expect("a node");
        assert_eq!((node.edges.len(), node.places.len()), (202, 202));
        let last: Vec<_> = node.edges[200..]
            .iter()
            .map(|e| (e.kind, e.target))
            .collect();
        assert_eq!(last, [(Kind::Require, to[7]), (Kind::Import, to[9])]);
        // Which `require` loaded the module: with few and with many edges.
        let few = graph.intern("few", None, Format::Cjs);
        graph.add_edge(few, "./7", Kind::Require, to[7]);
        graph.add_edge(few, "./8", Kind::Require, to[8]);
        for from in [from, few] {
            graph.set_loads(from, "./7", to[7]);
            graph.set_loads(from, "./9", to[9]);
            graph.remember(from, "./7", to[7]);
            graph.remember(from, "./8", to[8]);
            let node = graph.node(from).expect("a node");
            assert_eq!(node.known.get("./7"), Some(&(to[7], true)));
            assert_eq!(node.known.get("./8"), Some(&(to[8], false)));
            assert_eq!(node.edges.iter().filter(|e| e.loads).count(), 1);
        }
    }

    #[test]
    fn the_format_of_a_text_can_be_taken_back() {
        let mut graph = ModuleGraph::default();
        let (js, cjs) = (
            graph.intern("a.js", None, Format::Detect),
            graph.intern("a.cjs", None, Format::Cjs),
        );
        let of = |graph: &ModuleGraph, id| graph.node(id).map(|n| n.format);
        graph.detect(js, Format::Cjs);
        graph.detect(js, Format::Esm);
        graph.detect(cjs, Format::Cjs);
        assert_eq!(of(&graph, js), Some(Format::Esm));
        graph.undetect(js);
        graph.undetect(cjs);
        assert_eq!(of(&graph, js), Some(Format::Detect));
        assert_eq!(of(&graph, cjs), Some(Format::Cjs));
        // A hook decides the format: that one stays.
        graph.detect(js, Format::Cjs);
        graph.set_format(js, Format::Cjs);
        graph.undetect(js);
        assert_eq!(of(&graph, js), Some(Format::Cjs));
    }
}

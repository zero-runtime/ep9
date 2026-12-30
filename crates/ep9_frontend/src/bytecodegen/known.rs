//! Which bindings are surely initialized at a place of a function, so that a second hole check
//! of the same binding is left out (V8: `HoleCheckElisionScope`).
//!
//! ```text
//! x;  if (c) { y; x; }  x; y;          (`x` and `y` need a hole check: scope pass)
//! ^check       ^check      ^check       the other two `x` come after a check of `x`
//!
//! nodes      0 <- x <- y                one per check, below the state before it
//! state      after `x;`: x    in the block: y    after the block: x   (its label joins x and y)
//! ```
//!
//! | # | Rule | Why |
//! |---|---|---|
//! | K1 | A check that passed makes its binding known in the state after it. A state is a node: the bindings on its path to node 0 are known | A binding does not become uninitialized again in the same environment. A place that a check dominates is in the environment of that check: a way into a new one goes through the check too |
//! | K2 | A label gets the common part of the states of its jumps, and [`Known::bind`] the common part of that and of the state before the label | Each way to the place has the common part |
//! | K3 | The label of a loop header is bound before its `JumpLoop` ([`Known::jump`] is not called for one). It keeps the state | The code of the loop comes after the header, so the state at the back edge has all of it |
//! | K4 | A handler target gets the state at the start of its range | A throw can come before each check of the range |
//! | K5 | The label where a suspended frame goes on keeps the state ([`Known::bind`] is not called) | The frame ran the code before the suspend point, with the same environment |
//! | K6 | At most [`MOST`] bindings are known. Until the first check there are no states | The work per check, jump and label is bounded, and it is none for the most functions |

use ep9_bytecode::Label;

/// The longest path (K6).
const MOST: u32 = 64;
/// "No jump to the label yet".
const NONE: u32 = u32::MAX;

#[derive(Clone, Copy, Debug)]
struct Node {
    /// The binding (a `BindingId`).
    binding: u32,
    /// The state before the check. Its index is smaller.
    parent: u32,
    depth: u32,
}

/// The states of one function.
#[derive(Debug, Default)]
pub(super) struct Known {
    /// Node 0 stands for "no binding". Empty until the first check.
    nodes: Vec<Node>,
    /// The state here.
    here: u32,
    /// Per label: the common part of the states of its jumps, or [`NONE`].
    labels: Vec<u32>,
}

impl Known {
    /// Threshold above which `Known`'s vectors are released before caching `Scratch` in TLS.
    const MAX_KEPT_BYTES: usize = 64 << 10;

    pub(super) fn clear(&mut self) {
        self.nodes.clear();
        self.here = 0;
        self.labels.clear();
    }

    pub(super) fn capacity_bytes(&self) -> usize {
        self.nodes.capacity() * size_of::<Node>() + self.labels.capacity() * size_of::<u32>()
    }

    #[cold]
    #[inline(never)]
    fn drop_buffers(&mut self) {
        *self = Self::default();
    }

    /// Clears `Known` and releases oversized buffers so idle compiler threads never retain
    /// megabyte hole-check tables from a branch-heavy function.
    #[inline]
    pub(super) fn release_large(&mut self) {
        if self.capacity_bytes() >= Self::MAX_KEPT_BYTES {
            self.drop_buffers();
        } else {
            self.clear();
        }
    }
    /// Whether `binding` is initialized here.
    pub(super) fn has(&self, binding: u32) -> bool {
        let mut s = self.here;
        while s != 0 {
            let node = self.nodes[s as usize];
            if node.binding == binding {
                return true;
            }
            s = node.parent;
        }
        false
    }

    /// `binding` is initialized from here on (K1). `labels`: the labels that exist.
    pub(super) fn add(&mut self, binding: u32, labels: usize) {
        if self.nodes.is_empty() {
            self.nodes.push(Node {
                binding: 0,
                parent: 0,
                depth: 0,
            });
            // Any of them can have a jump already.
            self.labels.resize(labels, 0);
        }
        let depth = self.nodes[self.here as usize].depth + 1;
        if depth > MOST || self.has(binding) {
            return;
        }
        self.nodes.push(Node {
            binding,
            parent: self.here,
            depth,
        });
        self.here = self.nodes.len() as u32 - 1;
    }

    /// The bindings that both states know: their last common node.
    fn common(&self, mut a: u32, mut b: u32) -> u32 {
        while a != b {
            // A node comes after its parent, so the larger one is not on the path of the other.
            if a > b {
                a = self.nodes[a as usize].parent;
            } else {
                b = self.nodes[b as usize].parent;
            }
        }
        a
    }

    /// `state` leads to the label with the index `i`.
    fn join(&mut self, i: usize, state: u32) {
        if i >= self.labels.len() {
            self.labels.resize(i + 1, NONE);
        }
        self.labels[i] = match self.labels[i] {
            NONE => state,
            s => self.common(s, state),
        };
    }

    /// The code here can jump to `label`, which is not bound yet.
    pub(super) fn jump(&mut self, label: Label) {
        self.jump_to(label.index());
    }

    /// [`Self::jump`], by the index of the label.
    #[inline]
    pub(super) fn jump_to(&mut self, label: usize) {
        if !self.nodes.is_empty() {
            self.join(label, self.here);
        }
    }

    /// `label` is bound here (K2).
    pub(super) fn bind(&mut self, label: Label) {
        if self.nodes.is_empty() {
            return;
        }
        if let Some(&s) = self.labels.get(label.index())
            && s != NONE
        {
            self.here = self.common(self.here, s);
        }
        // For a handler range that starts here.
        self.join(label.index(), self.here);
    }

    /// A handler of the range from `start` on goes to `target`, which is not bound yet (K4).
    pub(super) fn handler(&mut self, start: Label, target: Label) {
        if !self.nodes.is_empty() {
            let state = self.labels.get(start.index()).copied();
            self.join(target.index(), state.filter(|&s| s != NONE).unwrap_or(0));
        }
    }
}

#[cfg(test)]
mod tests {
    use ep9_bytecode::{CodeKind, FunctionBuilder, FunctionMeta};

    use super::*;

    fn labels(n: usize) -> Vec<Label> {
        let mut b = FunctionBuilder::new(FunctionMeta::entry(CodeKind::Script, false, 0));
        (0..n).map(|_| b.new_label()).collect()
    }

    /// The states of the picture in the module doc, and of a loop and a handler.
    #[test]
    fn states_join_at_labels() {
        let labels = labels(5);
        let label = |i: usize| labels[i];
        let mut k = Known::default();
        // No state before the first check: a jump then gives "nothing is known".
        k.jump(label(0));
        k.add(7, 2);
        assert!(k.has(7) && !k.has(8));
        k.jump(label(2));
        k.add(8, 3);
        assert!(k.has(7) && k.has(8));
        k.bind(label(2));
        assert!(k.has(7) && !k.has(8));
        // A label without a jump keeps the state: the start of a handler range.
        k.bind(label(3));
        k.add(9, 4);
        k.handler(label(3), label(4));
        k.add(10, 5);
        k.bind(label(4));
        assert!(k.has(7) && !k.has(9) && !k.has(10));
        // The jump of before the first check.
        k.bind(label(0));
        assert!(!k.has(7));
    }

    /// Two branches with the same check do not share a node: the binding is not known after
    /// them. (Another check is always right.)
    #[test]
    fn branches_are_apart() {
        let labels = labels(5);
        let label = |i: usize| labels[i];
        let mut k = Known::default();
        k.add(1, 0);
        k.jump(label(0));
        k.add(2, 1);
        k.jump(label(1));
        k.bind(label(0));
        k.add(2, 2);
        k.bind(label(1));
        assert!(k.has(1) && !k.has(2));
    }

    #[test]
    fn the_path_is_bounded() {
        let mut k = Known::default();
        for b in 0..10 * MOST {
            k.add(b, 0);
        }
        assert!(k.has(0) && k.has(MOST - 1) && !k.has(MOST));
        assert_eq!(k.nodes.len() as u32, MOST + 1);
    }
}

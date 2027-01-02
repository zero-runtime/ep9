//! What the graph says of an element op: the tests that its code can leave out, and the inputs that it does not read.
//!
//! | Rule | Text |
//! |---|---|
//! | C1 | With an [`Op::Elements`] as an input the op knows the kinds of its array and the address of element 0 |
//! | C2 | Only JS and the steps that run it take an element away. So an op on an element that the block read or wrote before, with no step between, has no test of the index, and a store no test of the old element |
//! | C3 | An op with C1 and no test of the index does not read its array. The array needs no register there |

use ep9_facts::{ElementsKind, ElementsKindSet};

use super::{Graph, NodeId, Op, Safepoint};

/// True if an array with one of the kinds `kinds`, or with any kind for an empty set, can have a hole.
pub fn has_holes(kinds: ElementsKindSet) -> bool {
    use ElementsKind::{PackedDouble, PackedElements, PackedInt32};
    let packed = [PackedInt32, PackedDouble, PackedElements];
    kinds.is_empty() || !kinds.kinds().all(|k| packed.contains(&k))
}

impl Graph {
    /// Rule C1: the kinds of the [`Op::Elements`] of the element op `n`.
    pub fn known_elements(&self, n: NodeId) -> Option<ElementsKindSet> {
        let at = match self.node(n).op {
            Op::LoadElement { .. } => 2,
            Op::StoreElement { .. } => 3,
            _ => return None,
        };
        let &cell = self.node(n).ins.get(at)?;
        match self.node(cell).op {
            Op::Elements { kinds } => Some(kinds),
            _ => None,
        }
    }

    /// Rule C2: an op above `n` in its block read or wrote the same element.
    pub fn is_there(&self, n: NodeId) -> bool {
        let place = |n: NodeId| {
            let (&a, &i) = (self.node(n).ins.first()?, self.node(n).ins.get(1)?);
            let index = self.node(i);
            let i = match index.op {
                Op::CheckIndex => *index.ins.first()?,
                _ => i,
            };
            Some((self.js(a), self.js(i)))
        };
        let own = place(n);
        let above = self.block(self.node(n).block).nodes.iter().rev().copied();
        let above = above.skip_while(|&m| m != n).skip(1);
        let mut above = above.take_while(|&m| self.node(m).op.safepoint() != Safepoint::Hot);
        let element = |op| {
            matches!(
                op,
                Op::LoadElement { .. } | Op::StoreElement { .. } | Op::GrowElement { .. }
            )
        };
        above.any(|m| element(self.node(m).op) && place(m) == own)
    }

    /// True if an element op with [`Graph::known_elements`] tests its index.
    pub fn tests_index(&self, n: NodeId) -> bool {
        let inside = matches!(
            self.node(n).op,
            Op::LoadElement { inside: true, .. } | Op::StoreElement { inside: true, .. }
        );
        !inside && !self.is_there(n)
    }

    /// Rule C3: the code of `n` does not read its input `i`.
    pub fn unread(&self, n: NodeId, i: usize) -> bool {
        i == 0 && self.known_elements(n).is_some() && !self.tests_index(n)
    }
}

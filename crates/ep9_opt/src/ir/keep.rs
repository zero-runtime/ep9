//! What still holds after a node: may a later node use an earlier check or an earlier load again?
//!
//! ```text
//!  c = CheckShapes(S) o ; x = LoadField(+24) c
//!     StoreField(+32) p, v      c and x hold                 (another field)
//!     StoreField(+24) p, v      c holds ; x does not         (p can be o)
//!     StoreField(+24) d, v      c and x hold                 (d = CheckShapes(T) p, T and S have no
//!                                                             shape in common: p is not o)
//!     AddField(T -> U, +40) p   c holds if T is not in S     (p is no object of the set)
//!     StoreElement a, i, v      c and x hold ; a CheckValid does not (the array can be a prototype)
//!     Step, CallAny             nothing holds
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | K1 | [`Graph::keeps`] is the one answer for `build/memo.rs`, `pass/hoist.rs`, `pass/gvn.rs` and rule V9 of `verify`. It says yes only for what holds with any two names for one object |
//! | K2 | The slow arm of an element store gives its array another elements kind, and so another shape. An array stays an Array with dense elements that is not frozen, and its fields stay where they are and take what they took: a check of the kind or of the shape above the store still holds for what it is asked. Only [`Op::AddField`] needs the exact shape, and `build` makes it only for objects that are no arrays |
//! | K3 | A field is one place: in the object, or in the SLOTS cell. No field is at the place of a length, of an element or of a context slot |
//! | K4 | An object that is a prototype has a shape of its own, and no row adds a field to such a shape. So [`Op::AddField`] leaves the validity cells as they are |
//! | K5 | `hoist` asks the same question the other way round: may `what` move above `by`? So a load of the place that a store writes is never kept, but for rule K6 |
//! | K7 | The fields of an iterator ([`Op::CheckIter`]) are no properties: no named access of any object is at the place of one. So a store into an iterator changes only loads from iterators, and a store into a property changes none of those |
//! | K6 | Two objects that have, at one time, shapes from two sets with nothing in common are two objects. The set of an object is that of the check that it went through ([`Graph::shapes_of`]). Between two steps an object keeps its shape, but for an added field and for an array: the ids of both are in [`Graph::loose`], and a set with one of them says nothing. At a step nothing holds anyway |
//! | K9 | A store of an element changes no named property, also where its slow arm changes the kind of an array that is a prototype. A field store writes no accessor. So a [`Op::CheckGetter`] still holds for what it is asked. An added field can be on the object of the check itself |
//! | K8 | A [`Op::GrowElement`] is about an array that is no prototype. So it makes no index key on a prototype, and [`Op::CheckGrows`] holds below it. The array can get the kind DICTIONARY: its elements cell then has no room, so each element op leaves, and its length stays below 2^30 + 1 |

use super::analysis::Analysis;
use super::hash::Set;
use super::{BlockId, FieldAt, Get, Graph, IdSet, Ins, JsValue, NodeId, Op};

/// The most checks of a [`Known`]: a longer list starts again.
const MOST: usize = 64;

/// The shapes that an object can have, if they are known.
type Shapes<'a> = Option<&'a [u32]>;

/// True if an object of `a` and one of `b` can be one object.
fn meet(a: Shapes<'_>, b: Shapes<'_>) -> bool {
    match (a, b) {
        (Some(x), Some(y)) => x.iter().any(|id| y.contains(id)),
        _ => true,
    }
}

impl Graph {
    /// True if the result of `what`, made above the node `by`, still holds below it. `object` is the
    /// first input of `what`; without it the answer is that for any object.
    pub fn keeps(&self, by: NodeId, what: Op, object: Option<NodeId>) -> bool {
        let by = self.node(by);
        if what.reads().disjoint(by.op.writes()) {
            return true;
        }
        let first = by.ins.first().copied();
        match (by.op, what) {
            // Rule K2.
            (
                Op::StoreElement { .. } | Op::GrowElement { .. },
                Op::CheckArray { .. }
                | Op::CheckGrows
                | Op::CheckShape { .. }
                | Op::CheckShapes(_)
                // Rule K9.
                | Op::CheckGetter { .. },
            )
            | (Op::AddField { .. }, Op::CheckArray { .. } | Op::CheckGrows) => true,
            (Op::AddField { from, .. }, Op::CheckShapes(ids)) => {
                let from = self.ids_of(from);
                !self.ids_of(ids).iter().any(|id| from.contains(id))
            }
            // Rule K7.
            (Op::StoreField { .. }, Op::LoadField { .. } | Op::LoadSlotsField { .. })
                if let (Some(a), Some(b)) = (first, object)
                    && self.is_iter(a) != self.is_iter(b) =>
            {
                true
            }
            (Op::StoreField { at, .. }, _) => {
                !self.may_load(what, object, at, || first.and_then(|o| self.shapes_of(o)))
            }
            (Op::StoreCases { cases, .. }, _) => self.cases_of(cases).iter().all(|c| match c.get {
                Get::Own(at) => !self.may_load(what, object, at, || self.firm(c.ids)),
                _ => false,
            }),
            // Two slots with two numbers are two places, whichever contexts they are of.
            (Op::StoreContextSlot { index, .. }, Op::LoadContextSlot { index: i, .. }) => {
                i != index
            }
            // The object has the shape `from`, and then `to`.
            (
                Op::AddField { from, to, at, .. },
                Op::LoadField { .. } | Op::LoadSlotsField { .. },
            ) => [from, to]
                .iter()
                .all(|&ids| !self.may_load(what, object, at, || Some(self.ids_of(ids)))),
            _ => false,
        }
    }

    /// True if `v` is an iterator below its check.
    fn is_iter(&self, v: NodeId) -> bool {
        self.node(v).op == Op::CheckIter
    }

    /// True if `what` can read the field `at` of an object that has one of `shapes`. The place comes
    /// first and the shapes last: a long function asks this for each load at each store.
    fn may_load<'a>(
        &'a self,
        what: Op,
        object: Option<NodeId>,
        at: FieldAt,
        shapes: impl Fn() -> Shapes<'a>,
    ) -> bool {
        match what {
            Op::LoadField { .. } | Op::LoadSlotsField { .. } => {
                what == at.load() && meet(object.and_then(|o| self.shapes_of(o)), shapes())
            }
            Op::LoadCases(list) => self.cases_of(list).iter().any(|c| match c.get {
                Get::Own(place) => place == at && meet(self.firm(c.ids), shapes()),
                Get::Holder { at: place, .. } => place == at,
                Get::Missing { .. } => false,
            }),
            _ => true,
        }
    }

    /// Rule K6: the shapes of the object `v` of a field op, by the check above it.
    pub fn shapes_of(&self, v: NodeId) -> Option<&[u32]> {
        self.set_of(v).and_then(|ids| self.firm(ids))
    }

    /// The set of the check above the object `v`.
    fn set_of(&self, v: NodeId) -> Option<IdSet> {
        let mut v = v;
        // Each step goes to an input that dominates the node; the count bounds a bad graph.
        for _ in 0..self.nodes.len() {
            let n = self.node(v);
            match n.op {
                Op::CheckShapes(ids) => return Some(ids),
                Op::NewObject { shape, .. } => return Some(shape),
                op if op.same_js_value() => v = *n.ins.first()?,
                _ => return None,
            }
        }
        None
    }

    /// The shapes of a set, if an object keeps them until the next step.
    fn firm(&self, ids: IdSet) -> Option<&[u32]> {
        let ids = self.ids_of(ids);
        let loose = ids.is_empty() || ids.iter().any(|id| self.loose.contains(id));
        (!loose).then_some(ids)
    }

    /// The objects with one of these shapes can get another one with no step between ([`Graph::loose`]).
    pub fn add_loose(&mut self, ids: &[u32]) {
        self.loose.extend(ids);
    }

    /// The inputs under which an earlier node of `op` is found. A field load and the length of a typed array
    /// read the object: which check of it is the input says nothing.
    pub fn key(&self, op: Op, ins: &[NodeId]) -> Ins {
        let mut key = Ins::new(ins);
        if matches!(
            op,
            Op::LoadField { .. } | Op::LoadSlotsField { .. } | Op::ViewLength
        ) && let Some(o) = key.first_mut()
            && let JsValue::Node(root) = self.js(*o)
        {
            *o = root;
        }
        key
    }

    /// True if each set of `a` is in `b`.
    pub fn is_subset(&self, a: IdSet, b: IdSet) -> bool {
        let all = self.ids_of(b);
        a == b || !self.ids_of(a).is_empty() && self.ids_of(a).iter().all(|id| all.contains(id))
    }

    /// For each loop: its header, and the nodes in it that write memory, one for each kind.
    pub fn loop_writers(&self, a: &Analysis) -> Vec<(BlockId, Vec<NodeId>)> {
        let writers = |blocks: &[BlockId]| {
            self.writers(
                blocks
                    .iter()
                    .flat_map(|&b| self.block(b).nodes.iter().copied()),
            )
        };
        let loops = a.loops.iter();
        loops.map(|l| (l.header, writers(&l.blocks))).collect()
    }

    /// The nodes of `list` that write memory, one for each kind, in the order of `list`: the same op on
    /// an object with the same set of shapes ([`Graph::keeps`] reads nothing else of a node).
    pub fn writers(&self, list: impl Iterator<Item = NodeId>) -> Vec<NodeId> {
        let mut seen = Set::default();
        let mut is_new = |n: NodeId| {
            let node = self.node(n);
            node.op.is_effect()
                && seen.insert((node.op, node.ins.first().and_then(|&o| self.set_of(o))))
        };
        list.filter(|&n| is_new(n)).collect()
    }
}

/// A check of a shape that holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Checked {
    /// The object.
    pub object: JsValue,
    /// Its shape is one of these.
    pub ids: IdSet,
    /// A node with the object as a Value, made below the check.
    pub node: NodeId,
}

/// The checks of shapes that hold at one point, the newest last.
#[derive(Clone, Debug, Default)]
pub struct Known(Vec<Checked>);

impl Known {
    /// The object below a check that is at least as narrow as `ids`.
    pub fn find(&self, g: &Graph, object: JsValue, ids: IdSet) -> Option<NodeId> {
        let mut all = self.0.iter().rev().filter(|c| c.object == object);
        all.find(|c| g.is_subset(c.ids, ids)).map(|c| c.node)
    }

    /// The object below its last check.
    pub fn object(&self, object: JsValue) -> Option<NodeId> {
        let last = self.0.iter().rev().find(|c| c.object == object);
        last.map(|c| c.node)
    }

    /// One more check.
    pub fn add(&mut self, c: Checked) {
        if self.0.len() >= MOST {
            self.0.clear();
        }
        self.0.push(c);
    }

    /// Goes past a node that writes memory. An added field says which shape its object has now.
    pub fn after(&mut self, g: &Graph, n: NodeId) {
        let node = g.node(n);
        self.0.retain(|c| g.keeps(n, Op::CheckShapes(c.ids), None));
        if let (Op::AddField { to, .. }, Some(&o)) = (node.op, node.ins.first()) {
            self.add(Checked {
                object: g.js(o),
                ids: to,
                node: o,
            });
        }
    }

    /// The start of a loop with these writers.
    pub fn enter_loop(&mut self, g: &Graph, writers: &[NodeId]) {
        let check = |c: &Checked| Op::CheckShapes(c.ids);
        let holds = |c: &Checked| writers.iter().all(|&w| g.keeps(w, check(c), None));
        self.0.retain(holds);
    }

    /// Nothing is known.
    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// Only what `other` has too.
    pub fn join(&mut self, other: &Known) {
        self.0.retain(|c| other.0.contains(c));
    }
}

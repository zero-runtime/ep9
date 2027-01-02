//! Moves the checks of a loop, and what depends only on them, to its pre-header, so that an element
//! access in the loop is the bounds test and the load.
//!
//! ```text
//!  before   pre -> header: a = phi-free value ; body: CheckArray a ; LoadElement
//!  after    pre: CheckArray a ; Elements a -> header ; body: LoadElement a, i, cell
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | H1 | Only in a loop with no `Step`, no `StepBranch` and no `CallAny`. A node moves if each node of the loop that writes memory keeps it ([`Graph::keeps`]) |
//! | H2 | Only a node whose inputs are made outside the loop, and only one that runs in every round: its block dominates each back edge. Else a round that never ran the check would leave. A loop with no round can leave for a check of its body; that costs one exit |
//! | H3 | The state of a moved check is the state at the entry of the loop (rule V8): [`Graph::entry_from`]. A loop whose header has no entry state moves nothing |
//! | H4 | The guard keeps its source and its slot, so an exit counts at the site it came from |
//! | H5 | [`Op::Elements`] goes below the moved `CheckArray`, for an array whose element ops in the loop have a form of the cell that each of them takes, and of which one runs in every round. An element op with it still tests the bounds and the hole. If the sites saw PACKED kinds only, it asks for one, and then no op tests the hole: no node of such a loop makes a hole. In the same way it asks for an int32 kind. With both forms the loads look at the lowest bit of the address, and the stores do the full test |
//! | H6 | The slow arm of a store can change the kind and the cell of its array, and two names can be one array. So the elements of a cell of doubles move only if each stored value of the loop is an int32 or a double, and those of a cell of Values only if each store takes doubles only or stores an int32; none moves in a loop with an [`Op::GrowElement`] |
//! | H7 | Loads of fields, of the length and of context slots, and arithmetic move by the same rules, but for H3 if they are no guard. A compare stays next to its `Branch`. A constant moves only with a node that reads it |
//! | H8 | Inner loops first: what is in the pre-header of an inner loop can then leave the outer loop too |
//! | H9 | Two checks of one array in a pre-header are one check: it takes the kinds of both, and it is `writable` if one of them is. An element op tests the cell itself |
//! | H10 | At most [`MOST`] nodes move in one function, the first ones of this walk. A value that moved can live over the whole loop, and a function that needs more than [`MAX_SPILLS`](crate::regalloc::MAX_SPILLS) native slots has no code |

use std::collections::BTreeSet;

use ep9_facts::{ElementsKind, ElementsKindSet};

use crate::ir::analysis::{Analysis, BitSet, Loop};
use crate::ir::{BlockId, FrameId, FrameState, Graph, NodeId, Op, Repr, Stores};
use crate::pass::forms::Subst;
use crate::request::Refusal;

/// The most nodes that move (rule H10): with them half of the native slots is left for the rest.
pub const MOST: usize = 128;

/// Moves the checks.
pub fn run(g: &mut Graph) -> Result<(), Refusal> {
    let a = Analysis::new(g);
    let mut moved = BTreeSet::new();
    let mut loops: Vec<&Loop> = a.loops.iter().collect();
    // Rule H8. The order of two loops of one depth is that of their headers.
    loops.sort_by_key(|l| core::cmp::Reverse(l.depth));
    for l in loops {
        if let Some(pre) = l.preheader {
            Hoist::new(g, l, pre, &mut moved).run(&a);
        }
    }
    Ok(())
}

/// The work on one loop.
struct Hoist<'a> {
    g: &'a mut Graph,
    l: &'a Loop,
    pre: BlockId,
    /// The blocks of the loop.
    inside: BitSet,
    /// The state of the moved checks, when there is one.
    state: Option<FrameId>,
    subst: Subst,
    /// The nodes that moved, out of this loop or out of one in it.
    moved: &'a mut BTreeSet<NodeId>,
}

impl<'a> Hoist<'a> {
    fn new(
        g: &'a mut Graph,
        l: &'a Loop,
        pre: BlockId,
        moved: &'a mut BTreeSet<NodeId>,
    ) -> Hoist<'a> {
        let mut inside = BitSet::new(g.blocks.len());
        for b in &l.blocks {
            inside.insert(b.index());
        }
        let subst = Subst::new(g);
        Hoist {
            g,
            l,
            pre,
            inside,
            state: None,
            subst,
            moved,
        }
    }

    fn run(mut self, a: &Analysis) {
        let g = &*self.g;
        let nodes: Vec<NodeId> = self
            .l
            .blocks
            .iter()
            .flat_map(|b| g.block(*b).nodes.iter().copied())
            .collect();
        let ops = || nodes.iter().map(|&n| g.node(n).op);
        let runs_js = |op| matches!(op, Op::Step { .. } | Op::StepBranch { .. } | Op::CallAny);
        if ops().any(runs_js) {
            return;
        }
        let writers = g.writers(nodes.iter().copied());
        let keeps = Keeps::of(g, &nodes);
        let Some(entry) = g.entry_from(self.l.header, self.pre) else {
            return;
        };
        let every_round = |b: BlockId| self.l.back_edges.iter().all(|&e| a.dominates(b, e));
        let always: Vec<bool> = nodes
            .iter()
            .map(|&n| every_round(g.node(n).block))
            .collect();
        for (&n, &always) in nodes.iter().zip(&always) {
            for i in 0..self.g.node(n).ins.len() {
                let v = self.subst.get(self.g.node(n).ins[i]);
                self.g.node_mut(n).ins[i] = v;
            }
            if !always || !self.may_move(n, &writers, keeps) {
                continue;
            }
            if let Some(same) = self.same_in_pre(n) {
                self.subst.set(n, same);
                continue;
            }
            // Rule H10.
            if self.moved.len() >= MOST && !self.moved.contains(&n) {
                continue;
            }
            self.moved.insert(n);
            for i in 0..self.g.node(n).ins.len() {
                let v = self.g.node(n).ins[i];
                if self.is_inside(v) {
                    self.g.place_at_end(v, self.pre);
                }
            }
            self.g.place_at_end(n, self.pre);
            if self.g.node(n).op.is_guard() {
                let state = self.state(&entry);
                self.g.node_mut(n).frame = Some(state);
            }
        }
        if keeps.doubles || keeps.values {
            self.elements(&nodes, &always, keeps, &entry);
        }
        self.subst.apply(self.g);
    }

    /// The state of the checks in the pre-header (rule H3).
    fn state(&mut self, entry: &FrameState) -> FrameId {
        let state = self
            .state
            .unwrap_or_else(|| self.g.add_frame(entry.clone()));
        self.state = Some(state);
        state
    }

    fn is_inside(&self, v: NodeId) -> bool {
        self.inside.contains(self.g.node(v).block.index())
    }

    /// Rules H1, H2, H6 and H7, but for the place in the loop.
    fn may_move(&self, n: NodeId, writers: &[NodeId], keeps: Keeps) -> bool {
        let node = self.g.node(n);
        let kept = match node.op {
            Op::CheckInt32
            | Op::CheckNumber
            | Op::CheckBool
            | Op::CheckNotHole
            | Op::TruncateInt32
            | Op::TruncateFloat64
            | Op::Int32(_)
            | Op::Float64(_)
            | Op::Float64Neg
            | Op::Float64Fn(_)
            | Op::Float64Call(_)
            | Op::Float64ToInt32
            | Op::Clz32
            | Op::Int32ToFloat64
            | Op::BoxInt32
            | Op::BoxFloat64
            | Op::BoxBool
            | Op::UnitConst(_)
            | Op::FrameWord(_)
            | Op::Realm(_)
            | Op::ContextOf(_)
            | Op::FunctionContext
            | Op::ConstOf(_)
            | Op::CheckTarget(_)
            | Op::CheckIter
            | Op::IsTarget(_)
            | Op::CheckString
            | Op::CheckObject
            | Op::CheckTag(_)
            | Op::CheckIs(_)
            | Op::Is(_)
            | Op::Truthy
            | Op::StringLength
            | Op::CheckShapes(_)
            | Op::CheckValid { .. }
            | Op::CheckKnown(_)
            | Op::CheckPrototype { .. }
            | Op::CheckShape { .. }
            | Op::CheckArray { .. }
            | Op::CheckGrows
            | Op::LoadCases(_)
            | Op::LoadField { .. }
            | Op::LoadSlotsField { .. }
            | Op::ArrayLength
            | Op::LoadElement { .. }
            // typed arrays (build/view.rs)
            | Op::CheckView(_)
            | Op::CheckIndex
            | Op::CheckUint32
            | Op::CheckGetter { .. }
            | Op::Uint32ToFloat64
            | Op::ClampToUint8
            | Op::ViewLength
            | Op::ViewData
            | Op::LoadView { .. }
            | Op::LoadContextSlot { .. } => {
                let object = node.ins.first().copied();
                writers.iter().all(|&w| self.g.keeps(w, node.op, object))
            }
            Op::Elements { kinds } => Stores::of(kinds).is_some_and(|form| keeps.has(form)),
            _ => false,
        };
        let constant = |v: NodeId| {
            matches!(
                self.g.node(v).op,
                Op::Const(_) | Op::ConstInt32(_) | Op::ConstFloat64(_)
            )
        };
        kept && node.ins.iter().all(|&v| !self.is_inside(v) || constant(v))
    }

    /// The node in the pre-header that does the work of `n`: the same op on the same inputs, with
    /// nothing below it that changes what it reads (rule H9).
    fn same_in_pre(&mut self, n: NodeId) -> Option<NodeId> {
        let node = self.g.node(n);
        let (op, ins, form) = (node.op, node.ins.clone(), node.repr);
        for &m in self.g.block(self.pre).nodes.iter().rev() {
            let have = self.g.node(m);
            // A value from above a call has no home in the loop (rule V5).
            let object = ins.first().copied();
            if !self.g.keeps(m, op, object) || have.op.is_js_call() {
                return None;
            }
            if have.ins != ins || have.repr != form {
                continue;
            }
            if have.op == op {
                return Some(m);
            }
            if let (
                Op::CheckArray {
                    kinds: k,
                    writable: w,
                },
                Op::CheckArray { kinds, writable },
            ) = (have.op, op)
            {
                self.g.node_mut(m).op = Op::CheckArray {
                    kinds: k.union(kinds),
                    writable: w || writable,
                };
                return Some(m);
            }
        }
        None
    }

    /// Rule H5: the element ops of the loop get the elements of their array.
    fn elements(&mut self, nodes: &[NodeId], always: &[bool], keeps: Keeps, entry: &FrameState) {
        let mut arrays: Vec<Elements> = Vec::new();
        for (&n, &always) in nodes.iter().zip(always) {
            let node = self.g.node(n);
            let (stores, at, kinds) = match node.op {
                Op::LoadElement { stores, kinds, .. } => (stores, 2, kinds),
                Op::StoreElement { stores, kinds, .. } => (stores, 3, kinds),
                _ => continue,
            };
            let array = self.subst.get(node.ins[0]);
            if !self.is_inside(n) || self.is_inside(array) {
                continue;
            }
            let fresh = node.ins.len() == at;
            let x = match arrays.iter().position(|x| x.array == array) {
                Some(i) => &mut arrays[i],
                None => {
                    arrays.push(Elements {
                        array,
                        form: Some(stores),
                        kinds: ElementsKindSet::EMPTY,
                        always: None,
                        users: Vec::new(),
                    });
                    arrays.last_mut().expect("just pushed")
                }
            };
            x.form = x.form.and_then(|f| f.intersect(stores));
            x.kinds = x.kinds.union(kinds);
            if fresh {
                x.users.push(n);
                if always && x.always.is_none() {
                    x.always = Some(n);
                }
            }
        }
        for mut x in arrays {
            let (Some(first), Some(form)) = (x.always, x.form) else {
                continue;
            };
            if form == Stores::Both {
                let load = |&n: &NodeId| matches!(self.g.node(n).op, Op::LoadElement { .. });
                x.users.retain(load);
            }
            if !keeps.has(form) || x.users.is_empty() {
                continue;
            }
            let op = Op::Elements {
                kinds: guess(form, x.kinds),
            };
            let state = self.state(entry);
            let from = self.g.node(first);
            let (bc, guard) = (from.bc, from.guard);
            let cell = self.g.push(self.pre, bc, op, &[x.array]);
            let node = self.g.node_mut(cell);
            (node.guard, node.frame) = (guard, Some(state));
            self.g.place_at_end(cell, self.pre);
            for n in x.users {
                let mut ins = self.g.node(n).ins.to_vec();
                ins[0] = x.array;
                ins.push(cell);
                self.g.set_ins(n, &ins);
            }
        }
    }
}

/// An array of rule H5.
struct Elements {
    array: NodeId,
    /// The forms of the cell that all its element ops in the loop take.
    form: Option<Stores>,
    /// The kinds that their sites saw.
    kinds: ElementsKindSet,
    /// An element op that runs in every round (rule H2).
    always: Option<NodeId>,
    /// The ops that take the elements.
    users: Vec<NodeId>,
}

/// The kinds that [`Op::Elements`] asks for, for a cell of the form `form` and the kinds `seen`: those with no
/// hole or of int32 only, if the sites saw no other of this form.
fn guess(form: Stores, seen: ElementsKindSet) -> ElementsKindSet {
    use ElementsKind::{HoleyInt32, PackedDouble, PackedElements, PackedInt32};
    let all = form.kinds();
    let seen = all.intersect(seen);
    let set = |kinds: &[ElementsKind]| {
        let sets = kinds.iter().map(|&k| ElementsKindSet::of(k));
        all.intersect(sets.fold(ElementsKindSet::EMPTY, ElementsKindSet::union))
    };
    let sets = [
        set(&[PackedInt32]),
        set(&[PackedInt32, HoleyInt32]),
        set(&[PackedInt32, PackedDouble, PackedElements]),
    ];
    let mut sets = sets.into_iter().filter(|s| {
        // A set with one form of two would leave for the other.
        !seen.is_empty() && seen.union(*s) == *s && Stores::of(*s) == Some(form)
    });
    sets.next().unwrap_or(all)
}

/// Rule H6: which elements cells no store of a loop replaces, by their form.
#[derive(Clone, Copy, Debug)]
struct Keeps {
    doubles: bool,
    values: bool,
}

impl Keeps {
    fn of(g: &Graph, nodes: &[NodeId]) -> Keeps {
        let mut keeps = Keeps {
            doubles: true,
            values: true,
        };
        for n in nodes.iter().map(|&n| g.node(n)) {
            match n.op {
                Op::StoreElement { stores, .. } => {
                    let form = g.node(n.ins[2]).repr;
                    keeps.doubles &= matches!(form, Repr::Int32 | Repr::Float64);
                    keeps.values &= stores == Stores::Doubles || form == Repr::Int32;
                }
                Op::GrowElement { .. } => {
                    keeps = Keeps {
                        doubles: false,
                        values: false,
                    }
                }
                _ => {}
            }
        }
        keeps
    }

    fn has(self, form: Stores) -> bool {
        match form {
            Stores::Doubles => self.doubles,
            Stores::Values => self.values,
            Stores::Both => self.doubles && self.values,
        }
    }
}

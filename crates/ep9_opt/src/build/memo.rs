//! The nodes that can be used again: the same op on the same inputs gives the same value.
//!
//! ```text
//!  pure      reads no memory: a check of a value, a change of form, arithmetic
//!  memory    reads a class of `Mem`: a load, a check of an array or of a validity cell
//!  shapes    which objects have which ShapeIds (`ir::Known`)
//!
//!  a node      add                       a store    memory, shapes: what Graph::keeps says
//!  a merge     what every edge has       a step     memory, shapes: nothing
//!  a loop      pure only                 a call     memory, shapes: nothing ; pure: values with a home
//! ```
//!  a field load of `memory` has a table of its own, in the order of the places
//!
//! `pass::gvn` walks the finished graph with the same tables. It knows what the body of a loop writes, so
//! it keeps more there.
//!
//! | Rule | Text |
//! |---|---|
//! | R1 | An entry is a node that every path to this point has run, so the node dominates the point |
//! | R2 | The key names the raw inputs: a check is under the value that it checked. So [`Builder::form`](super::Builder::form) finds the int32 of a register that any instruction above has checked |
//! | R3 | A loop may write any memory that a body not built yet writes, so `build` starts a loop with no memory entry. `pass::hoist` moves what the loop does not change |
//! | R4 | A value that lives across a JS call needs a home (rule V5). So a call, and a loop with a call in it, keeps only entries whose JS value is in a register of the state: the checks and the changes of form. A constant needs no home, but a check of a constant has none: it is no immediate. A callee, a `new.target` and a constant of the unit are an entry in `pass::gvn` only |
//! | R5 | A store keeps what [`Graph::keeps`] says. The value that a store writes into a field is the value of the next load of that field (rule R6) |
//! | R6 | A field load is under the object, not under the check of it ([`Graph::key`]): two checks of one object give one entry |
//! | R7 | A store and an added field end a load of a field only if it is of the same place ([`Graph::keeps`]). So a function that writes many fields does not look at all loads for each |

use std::collections::BTreeMap;

use crate::ir::hash::Table;
use crate::ir::{Checked, FieldAt, Graph, IdSet, Ins, Known, Mem, NodeId, Op};

/// The loads and the checks that read memory: the node, and the object that it reads, as the node has it.
type Reads = Table<(Op, Ins), (NodeId, Option<NodeId>)>;

/// The loads of one field, by the place of the field and the object of the key: the node, and the object
/// that it reads. A store asks only the loads of its own place (rule R7).
type Fields = BTreeMap<(FieldAt, NodeId), (NodeId, NodeId)>;

/// The most entries of a table. Each edge copies the tables, so a long function needs a bound. A full
/// table starts again: that costs a check more, and no result changes.
const MOST: usize = 512;

/// The nodes that hold at one point.
#[derive(Clone, Debug, Default)]
pub struct Memo {
    pure: Table<(Op, Ins), NodeId>,
    memory: Reads,
    fields: Fields,
    shapes: Known,
}

/// The place and the object of the load of one field, for the key `ins`.
fn field(op: Op, ins: &[NodeId]) -> Option<(FieldAt, NodeId)> {
    let at = match op {
        Op::LoadField { offset } => FieldAt::Inside(offset),
        Op::LoadSlotsField { offset } => FieldAt::Outside(offset),
        _ => return None,
    };
    Some((at, *ins.first()?))
}

impl Memo {
    /// The node of `op` on `ins`, if there is one.
    pub fn find(&self, g: &Graph, op: Op, ins: &[NodeId]) -> Option<NodeId> {
        let key = (op, g.key(op, ins));
        if let Some(at) = field(op, &key.1) {
            return self.fields.get(&at).map(|e| e.0);
        }
        if op.reads() == Mem::NONE {
            self.pure.get(&key).copied()
        } else {
            self.memory.get(&key).map(|e| e.0)
        }
    }

    /// `n` is `op` on `ins`.
    pub fn add(&mut self, g: &Graph, op: Op, ins: &[NodeId], n: NodeId) {
        let key = (op, g.key(op, ins));
        if let (Some(at), Some(&object)) = (field(op, &key.1), ins.first()) {
            if self.fields.len() >= MOST {
                self.fields.clear();
            }
            self.fields.insert(at, (n, object));
        } else if op.reads() == Mem::NONE {
            if self.pure.len() >= MOST {
                self.pure.clear();
            }
            self.pure.insert(key, n);
        } else {
            if self.memory.len() >= MOST {
                self.memory.clear();
            }
            self.memory.insert(key, (n, ins.first().copied()));
        }
    }

    /// `object` below a check that it has one of the shapes `ids`.
    pub fn shape(&self, g: &Graph, object: NodeId, ids: IdSet) -> Option<NodeId> {
        self.shapes.find(g, g.js(object), ids)
    }

    /// `object` below the last check of its shape.
    pub fn object(&self, g: &Graph, object: NodeId) -> Option<NodeId> {
        self.shapes.object(g.js(object))
    }

    /// `node` is `object` with one of the shapes `ids`.
    pub fn add_shape(&mut self, g: &Graph, object: NodeId, ids: IdSet, node: NodeId) {
        let object = g.js(object);
        self.shapes.add(Checked { object, ids, node });
    }

    /// A step ran: any memory may be new.
    pub fn step(&mut self) {
        self.memory.clear();
        self.fields.clear();
        self.shapes.clear();
    }

    /// The store `n` ran (rules R5 and R6).
    pub fn store(&mut self, g: &Graph, n: NodeId) {
        let node = g.node(n);
        self.memory
            .retain(|&(op, _), &mut (_, object)| g.keeps(n, op, object));
        self.shapes.after(g, n);
        let ends = |at: FieldAt, object| !g.keeps(n, at.load(), Some(object));
        match node.op {
            Op::StoreField { at, .. } | Op::AddField { at, .. } => {
                let same = (at, NodeId(0))..=(at, NodeId(u32::MAX));
                let all = self.fields.range(same);
                let gone: Vec<_> = all.filter(|(k, e)| ends(k.0, e.1)).map(|e| *e.0).collect();
                for key in gone {
                    self.fields.remove(&key);
                }
            }
            _ => self
                .fields
                .retain(|&(at, _), &mut (_, object)| !ends(at, object)),
        }
        let (Op::StoreField { at, .. } | Op::AddField { at, .. }) = node.op else {
            return;
        };
        if let [object, value] = node.ins[..] {
            self.add(g, at.load(), &[object], value);
        }
    }

    /// A JS call ran: `home` says if the JS value of a node is in the state of the call (rule R4).
    pub fn call(&mut self, home: impl Fn(NodeId) -> bool) {
        self.step();
        self.pure.retain(|_, n| home(*n));
    }

    /// The start of a loop that is not built yet (rules R3 and R4).
    pub fn enter_loop(&mut self, g: &Graph, calls: bool) {
        self.step();
        if calls {
            self.keep_checks(g);
        }
    }

    /// The start of a loop whose nodes that write memory are `writers`.
    pub fn enter_known_loop(&mut self, g: &Graph, writers: &[NodeId]) {
        let holds = |op: Op, object| writers.iter().all(|&w| g.keeps(w, op, object));
        self.memory
            .retain(|&(op, _), &mut (_, object)| holds(op, object));
        self.fields
            .retain(|&(at, _), &mut (_, object)| holds(at.load(), Some(object)));
        self.shapes.enter_loop(g, writers);
        if writers.iter().any(|&w| g.node(w).op.is_js_call()) {
            self.keep_checks(g);
        }
    }

    /// Rule R4: a value whose input is alive at a use has a home if the input has one. A constant has none.
    fn keep_checks(&mut self, g: &Graph) {
        let constant = |n| g.const_value(n).is_some();
        let keep = |op: Op, n| g.const_node(n) || op.same_js_value() && !constant(n);
        self.pure.retain(|&(op, _), n| keep(op, *n));
    }

    /// Only what `other` has too.
    pub fn join(&mut self, other: &Memo) {
        self.pure.retain(|k, n| other.pure.get(k) == Some(n));
        self.memory.retain(|k, e| other.memory.get(k) == Some(e));
        self.fields.retain(|k, e| other.fields.get(k) == Some(e));
        self.shapes.join(&other.shapes);
    }
}

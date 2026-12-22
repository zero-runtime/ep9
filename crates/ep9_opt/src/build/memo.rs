//! The nodes that can be used again: the same op on the same inputs gives the same value.
//!
//! ```text
//!  pure      reads no memory: a check of a value, a change of form, arithmetic
//!  memory    reads a class of `Mem`: a load, a check of a shape or of an array
//!
//!  a node      add                       a store    memory: only what the store does not write
//!  a merge     what every edge has       a step     memory: nothing
//!  a loop      pure only                 a call     memory: nothing ; pure: values with a home
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | R1 | An entry is a node that every path to this point has run, so the node dominates the point |
//! | R2 | The key names the raw inputs: a check is under the value that it checked. So [`Builder::form`](super::Builder::form) finds the int32 of a register that any instruction above has checked |
//! | R3 | A loop may write any memory that a body not built yet writes, so a loop starts with no memory entry. `pass::hoist` moves what the loop does not change |
//! | R4 | A value that lives across a JS call needs a home (rule V5). So a call, and a loop with a call in it, keeps only entries whose JS value is in a register of the state: the checks and the changes of form. A callee, a `new.target` and a constant of the unit are never an entry |
//! | R5 | The slow arm of an element store can change the kind of an array, and with it its shape. An array stays an Array with dense elements that is not frozen, and its fields stay where they are: a [`Op::CheckArray`] and a [`Op::CheckShape`] above a store still hold for what they are asked, and each element op tests the form of the elements cell itself |

use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::BuildHasherDefault;

use crate::ir::{Graph, Ins, Mem, NodeId, Op};

/// A hash with no random seed. The order of a table is never read (rule L3 of the crate).
type Table = HashMap<(Op, Ins), NodeId, BuildHasherDefault<DefaultHasher>>;

/// The most entries of a table. Each edge copies the tables, so a long function needs a bound. A full
/// table starts again: that costs a check more, and no result changes.
const MOST: usize = 512;

/// The nodes that hold at one point.
#[derive(Clone, Debug, Default)]
pub struct Memo {
    pure: Table,
    memory: Table,
}

impl Memo {
    /// The node of `op` on `ins`, if there is one.
    pub fn find(&self, op: Op, ins: &[NodeId]) -> Option<NodeId> {
        let key = (op, Ins::new(ins));
        self.table(op).get(&key).copied()
    }

    /// `n` is `op` on `ins`.
    pub fn add(&mut self, op: Op, ins: &[NodeId], n: NodeId) {
        let table = if op.reads() != Mem::NONE {
            &mut self.memory
        } else if !matches!(op, Op::FrameWord(_) | Op::UnitConst(_)) {
            &mut self.pure
        } else {
            return;
        };
        if table.len() >= MOST {
            table.clear();
        }
        table.insert((op, Ins::new(ins)), n);
    }

    /// A step ran: any memory may be new.
    pub fn step(&mut self) {
        self.memory.clear();
    }

    /// An element store ran (rule R5).
    pub fn store(&mut self, store: Op) {
        self.memory.retain(|(op, _), _| {
            matches!(op, Op::CheckArray { .. } | Op::CheckShape { .. })
                || op.reads().disjoint(store.writes())
        });
    }

    /// A JS call ran: `home` says if the JS value of a node is in the state of the call (rule R4).
    pub fn call(&mut self, home: impl Fn(NodeId) -> bool) {
        self.memory.clear();
        self.pure.retain(|_, n| home(*n));
    }

    /// The start of a loop (rules R3 and R4).
    pub fn enter_loop(&mut self, g: &Graph, calls: bool) {
        self.memory.clear();
        if calls {
            self.pure
                .retain(|(op, _), n| op.same_js_value() || g.const_value(*n).is_some());
        }
    }

    /// Only what `other` has too.
    pub fn join(&mut self, other: &Memo) {
        self.pure.retain(|k, n| other.pure.get(k) == Some(n));
        self.memory.retain(|k, n| other.memory.get(k) == Some(n));
    }

    fn table(&self, op: Op) -> &Table {
        if op.reads() == Mem::NONE {
            &self.pure
        } else {
            &self.memory
        }
    }
}

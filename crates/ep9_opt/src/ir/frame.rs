//! The state of the VM frame before one instruction, and the question "are these two nodes one JS
//! value".
//!
//! ```text
//!  FrameState { bc, acc, regs, inline, objects }
//!     guard fails     -> T0 goes on at `bc` with these registers and this accumulator
//!     safepoint       -> the sync writes these registers to their slots before the table call
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | F1 | `regs` are the registers that are live into `bc`, sorted: the receiver, the parameters, the locals. A register that is live there is never missing: the liveness of `cfg` says which are live, with the handlers of the try ranges |
//! | F2 | `acc` is set if and only if the accumulator is live into `bc` |
//! | F3 | A value of a state has a form that boxes with no allocation ([`Repr::is_js`]) and is no [`Op::Elements`] |
//! | F4 | The state of a hot safepoint is also what a throw needs: the handler of this frame runs in T0 with the slots |
//! | F6 | In a body with a frame ([`Inline`](super::Inline)) `bc` and `acc` are those of the innermost function. `regs` has the registers of every frame, each under the name that it has as a local of the outermost one ([`Inline::name`](super::Inline::name)), and the function of each inline frame |
//! | F7 | `objects` are the new objects that exist only in T0 after an exit: nothing in the graph reads one, so the code does not make it ([`crate::pass::sink`]). A register that holds one is in `to` of the object and not in `regs`. Only the state of a guard has one, and of a cold safepoint at which no one reads the frame |
//! | F5 | A state may name a node or any node with the same [`JsValue`]. A pass may change one for the other |
//! | F8 | `budget` is the budget of the isolate, where it is in a register (`pass/poll.rs`). It is no JS value and in no record: the exit stub writes it to the isolate |

use ep9_bytecode::Register;

use super::{Graph, Node, NodeId, Op, Repr, Ty};

/// The T0 state before one instruction.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FrameState {
    /// The instruction that T0 runs next.
    pub bc: u32,
    /// The accumulator, if it is live.
    pub acc: Option<NodeId>,
    /// The live registers and their values, sorted: the receiver, the parameters, the locals.
    pub regs: Vec<(Register, NodeId)>,
    /// The innermost inline frame, an index of [`Graph::inlines`]; `None`: the frame of the function itself.
    pub inline: Option<u32>,
    /// The new objects that an exit makes (rule F7).
    pub objects: Vec<Sunk>,
    /// The budget that a guard writes to the isolate when it leaves (rule F8).
    pub budget: Option<NodeId>,
    /// For a guard inside a strip-mined chunk (`budget = Some(ChunkBase)`): the chunk IV `i`,
    /// so the exit stub stores `base - i` into `Cx.budget`.
    pub budget_iv: Option<NodeId>,
}

/// A new object that only states name (rule F7).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sunk {
    /// Its shape, as in [`Op::NewObject`].
    pub shape: u32,
    /// The fields that it has room for.
    pub capacity: u16,
    /// The registers that hold it; `None` is the accumulator.
    pub to: Vec<Option<Register>>,
    /// The byte offset and the value of each field.
    pub fields: Vec<(u32, NodeId)>,
}

/// The place of a register in a state: the receiver, the parameters, the locals.
pub fn frame_order(r: Register) -> (u8, u32) {
    match (r.local_index(), r.parameter_index()) {
        (Some(i), _) => (2, i),
        (_, Some(k)) => (1, k),
        _ => (0, 0),
    }
}

impl FrameState {
    /// A state with `regs` in any order.
    pub fn new(bc: u32, acc: Option<NodeId>, mut regs: Vec<(Register, NodeId)>) -> FrameState {
        regs.sort_by_key(|&(r, _)| frame_order(r));
        FrameState {
            bc,
            acc,
            regs,
            inline: None,
            objects: Vec::new(),
            budget: None,
            budget_iv: None,
        }
    }

    /// The value of register `r`, if it is live.
    pub fn get(&self, r: Register) -> Option<NodeId> {
        self.regs
            .binary_search_by_key(&frame_order(r), |&(r, _)| frame_order(r))
            .ok()
            .map(|i| self.regs[i].1)
    }

    /// Every JS value of the state: the registers, the accumulator, the fields of the objects.
    pub fn values(&self) -> impl Iterator<Item = NodeId> + '_ {
        let fields = self.objects.iter().flat_map(|o| &o.fields);
        let regs = self.regs.iter().map(|&(_, v)| v);
        regs.chain(self.acc).chain(fields.map(|&(_, v)| v))
    }

    /// The place of the accumulator in [`FrameState::values`].
    pub fn acc_place(&self) -> Option<usize> {
        self.acc.map(|_| self.regs.len())
    }

    /// The values, then the budget (and optional chunk IV): each node that must have a place.
    pub fn words(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.values().chain(self.budget).chain(self.budget_iv)
    }
}

/// The JS value of a node, by where it comes from. Two nodes with equal `JsValue`s hold the same JS
/// value, also when one is a Tagged Value and the other its int32 or its double.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum JsValue {
    /// An immediate Value.
    Const(u64),
    /// The result of a node that is no constant, no check and no change of form.
    Node(NodeId),
    /// The number of the 32 bits of a node, read as a uint32: an [`Op::Uint32ToFloat64`] and an
    /// [`Op::CheckUint32`] of one node are one number. The node itself is another one: its bits are also the int32
    /// that `x | 0` gives.
    Uint32(NodeId),
}

impl Graph {
    /// The JS value of `v`: through checks, boxes and int32-to-double steps to the node that made
    /// it. So a parameter that passed `CheckInt32` still has its home in the parameter slot.
    /// `IsTrue` of a boolean is that boolean: it is the way to the form [`Repr::Bool`].
    ///
    /// The number of a Value has one Value form but for a double Value like 5.0, which a store may
    /// change to the int32 5. T0 takes the two as one number.
    pub fn js(&self, v: NodeId) -> JsValue {
        let mut v = v;
        // Each step goes to an input that dominates the node, so this ends; a bad graph with a
        // cycle of checks ends by the count.
        for _ in 0..self.nodes.len() {
            let n = self.node(v);
            match n.op {
                Op::Const(bits) => return JsValue::Const(bits),
                Op::ConstInt32(i) => return JsValue::Const(self.values.int32(i)),
                Op::ConstFloat64(b) => {
                    return JsValue::Const(self.values.number(f64::from_bits(b)));
                }
                Op::Uint32ToFloat64 | Op::CheckUint32 => {
                    return n
                        .ins
                        .first()
                        .map_or(JsValue::Node(v), |&bits| JsValue::Uint32(bits));
                }
                _ => {
                    let input = n.ins.first().copied();
                    let from = input.and_then(|i| self.nodes.get(i.index()));
                    let same =
                        |m: &Node| n.op.same_js_value() || n.op == Op::IsTrue && m.ty == Ty::BOOL;
                    match input {
                        Some(i) if from.is_some_and(same) => v = i,
                        _ => return JsValue::Node(v),
                    }
                }
            }
        }
        JsValue::Node(v)
    }

    /// The immediate Value of a constant node, or of a constant below a box.
    pub fn const_value(&self, v: NodeId) -> Option<u64> {
        match self.js(v) {
            JsValue::Const(bits) => Some(bits),
            JsValue::Node(_) | JsValue::Uint32(_) => None,
        }
    }

    /// True if a frame state may name `v` (rule F3).
    pub fn may_be_in_state(&self, v: NodeId) -> bool {
        let n = self.node(v);
        n.repr.is_js()
            && n.repr != Repr::None
            && !matches!(
                n.op,
                Op::Elements { .. }
                    | Op::ViewData
                    | Op::ViewSlice { .. }
                    | Op::DivMagic
                    | Op::BudgetLoad
                    | Op::BudgetPoll { .. }
                    | Op::ChunkBudget
                    | Op::ChunkPoll { .. }
                    | Op::ChunkBase
            )
    }
}

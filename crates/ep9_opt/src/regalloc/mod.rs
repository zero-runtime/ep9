//! A place for each value: linear scan over live intervals, two register classes, split at each
//! table call.
//!
//! ```text
//!  Graph, Passed, Machine
//!     │ intervals.rs   a number for each node, live ranges with holes
//!     v
//!  scan.rs ──> Allocation
//!     nodes[n]     before: moves    ins, state: Loc of each value    out, temps
//!     at_start[b]  moves of the edge into a block with 1 predecessor
//!     at_end[b]    moves of the edge out of a block that ends in Jump, with the phi moves
//!     spills       how many native slots
//! ```
//!
//! What `lower` does with it, for a node `n`:
//!
//! ```text
//!   hot path     before moves ; [safepoint: write unsynced(n) from `state`] ; the op: ins, temps -> out
//!   cold block   (Poll, the slow arm of a store)
//!                saves: register -> slot ; write unsynced(n) from `state` ; the table call ;
//!                saves again: slot -> register ; back to the hot path
//!   exit stub    unsynced(n) from `state` -> the exit record
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | K1 | A value is in a register of its class (`Float64`: double; the others: general), in a native slot (its machine form, 8 bytes), or in its home |
//! | K2 | **Home**: a value whose JS value is in a frame slot needs no native slot. [`Loc::Home`] names the register; `pass::sync::Homes` says from where to where the slot has the value. A load from a home takes the form out of the Value with no check: the type is known. A `Float64` from a home may find an int32 Value |
//! | K3 | A constant has no interval: [`Loc::Const`], and a move makes it again. A frame state may name it |
//! | K4 | After a hot safepoint no register holds a value but the result. A value that lives on is in a home or in a native slot before it |
//! | K5 | A cold safepoint does not split an interval. `saves` lists the live registers for its cold block |
//! | K6 | The values of the frame state of a guard are in their places when the exit stub runs, so at the whole node: the result and the temps of a guard take no register of `state`. The result of a check that gives its input as it is may take the register of the input: the move comes after the last exit ([`Op::in_place`]) |
//! | K7 | Moves in one list are parallel: each `from` is read before any `to` is written. `lower` orders them and breaks a cycle (`lower::moves`) |
//! | K8 | Only registers of [`Machine`]: all are caller-saved, so no seam saves one |
//! | K9 | Same graph, same allocation: no hash order |
//! | K10 | [`Loc::Const`] is a place of an input only where the code can take a number in the instruction: [`takes_const`] |
//! | K11 | Over a call of [`Graph::sites`] no native slot lives. A value that has a slot and lives on gets it again from its home, just below the call: each value that lives on is in the state of the call, so it has a home there |
//! | K12 | [`Loc::Const`] is also the place of an input that the code does not read ([`Graph::unread`]) |

pub mod intervals;
mod scan;
pub mod verify;

use ep9_bytecode::Register;
use ep9_facts::{ElementsKind, ElementsKindSet};

use crate::ir::elem::has_holes;
use crate::ir::{Graph, NodeId, Op, Repr, Stores};
use crate::mach::{Fp, Gp, Machine, Needs};
use crate::pass::Passed;
use crate::request::Refusal;

/// Where a value is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Loc {
    /// A general register.
    Gp(Gp),
    /// A double register.
    Fp(Fp),
    /// A native slot, in the machine form of the value.
    Spill(u32),
    /// The frame slot of this register, as a Value (rule K2).
    Home(Register),
    /// Nowhere: it is a constant (rule K3).
    Const,
}

/// One move of the value `value`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Move {
    /// The node whose value it is. Its `repr` says the form.
    pub value: NodeId,
    /// From here.
    pub from: Loc,
    /// To a register or a native slot. Never to a home: only a sync writes the frame.
    pub to: Loc,
}

/// The places at one node.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NodeAlloc {
    /// The moves just before the node.
    pub before: Vec<Move>,
    /// The place of each input: a register, or [`Loc::Const`] where [`takes_const`] says so.
    pub ins: Vec<Loc>,
    /// The place of each value of the frame state, in the order of
    /// [`FrameState::values`](crate::ir::FrameState::values). Any [`Loc`].
    pub state: Vec<Loc>,
    /// The register of the result. `None` for a node with none, for a constant, for a value that its
    /// readers find in its home, and for a result that nothing reads. A guard with a result always has
    /// one: its code writes it. A phi may start in a native slot.
    pub out: Option<Loc>,
    /// The general registers of [`Needs`].
    pub gp_temps: Vec<Gp>,
    /// The double registers of [`Needs`].
    pub fp_temps: Vec<Fp>,
    /// Rule K5: for the cold block of a cold safepoint, each live register with a native slot.
    pub saves: Vec<Move>,
}

/// The allocation of a graph.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Allocation {
    /// By node.
    pub nodes: Vec<NodeAlloc>,
    /// By block: the moves at its start. Empty for a block with more than 1 predecessor.
    pub at_start: Vec<Vec<Move>>,
    /// By block: the moves before its `Jump`. Empty for a block that ends in another way.
    pub at_end: Vec<Vec<Move>>,
    /// By block: live register assignments `(value, Loc::Gp | Loc::Fp)` at block entry (for loop fast paths).
    pub entry_regs: Vec<Vec<(NodeId, Loc)>>,
    /// The number of native slots.
    pub spills: u32,
}

/// The most native slots: 2 KiB of the native stack. It is below 1 page, so the entry needs no probe
/// of the pages between, and the Win64 codes have one short form.
pub const MAX_SPILLS: u32 = 256;

/// True if input `i` of `op` may be a constant in the instruction (rule K10): the second input of an
/// int32 operation and of a compare, and the value of a store.
pub const fn takes_const(op: &Op, i: usize) -> bool {
    match op {
        Op::Int32(_) | Op::CompareInt32(_) | Op::RefEqual => i == 1,
        Op::StoreElement { .. } | Op::GrowElement { .. } => i == 2,
        Op::StoreField { .. }
        | Op::InitField { .. }
        | Op::StoreCases { .. }
        | Op::StoreContextSlot { .. }
        | Op::AddField { .. } => i == 1,
        _ => false,
    }
}

/// What the node `n` needs: less than its op, if an [`Op::Elements`] says the kinds of its array.
pub fn needs(machine: &Machine, g: &Graph, n: NodeId) -> Needs {
    let node = g.node(n);
    let mut needs = (machine.needs)(&node.op);
    let Some(kinds) = g.known_elements(n) else {
        return needs;
    };
    let form = Stores::of(kinds);
    let bound = machine.loads_bound && g.tests_index(n);
    let doubles = form == Some(Stores::Doubles);
    let (gp, fp) = match node.op {
        Op::LoadElement { .. } => {
            let number = node.repr == Repr::Float64;
            let value = match node.repr {
                _ if doubles => has_holes(kinds),
                Repr::Int32 => kinds != ElementsKindSet::of(ElementsKind::PackedInt32),
                repr => repr == Repr::Float64,
            };
            let both = form == Some(Stores::Both);
            (bound || value || both, !number && (doubles || both))
        }
        _ => {
            let value = node.ins.get(2).copied();
            let number = value.is_some_and(|v| g.node(v).repr == Repr::Float64);
            (bound || !doubles || has_holes(kinds), doubles && !number)
        }
    };
    (needs.gp_temps, needs.fp_temps) = (gp.into(), fp.into());
    needs
}

/// The allocation of `g` for `machine`.
///
/// It gives an allocation that [`verify::verify`] passes, or `Refusal::TooLarge` when the native slots
/// do not fit the spill area. It never gives up on a good graph for another reason: with 8 general
/// registers and a slot for each value there is always an answer.
pub fn allocate(
    g: &Graph,
    passed: &Passed,
    machine: &'static Machine,
) -> Result<Allocation, Refusal> {
    scan::scan(g, passed, machine)
}

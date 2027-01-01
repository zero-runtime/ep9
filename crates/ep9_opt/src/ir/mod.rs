//! The graph: SSA values in basic blocks. `build` makes it, `pass` changes it, `regalloc` and
//! `lower` read it.
//!
//! ```text
//!  Graph
//!    blocks : Vec<Block>       block 0 is the entry; the index order is the order of the code:
//!                              every edge but a back edge goes to a later block
//!    nodes  : Vec<Node>        an arena; a Block lists its nodes: phis, the rest, 1 terminator
//!    frames : Vec<FrameState>  the T0 state before an instruction; its guards share it
//!    shapes : Vec<ShapeFact>   ShapeSpan -> the shapes of a fact, by content
//!    cells  : Vec<u32>         CellRef -> a word of the FEEDBACK cell (word 2s + 1 = value of slot s)
//!    ids    : Vec<Vec<u32>>    IdSet -> ShapeIds of this isolate, sorted
//!    cases  : Vec<Vec<Case>>   CaseList -> what a load or a store does for each shape
//!    funcs  : Vec<FunctionRef> call targets (S3, S4)
//!
//!  file         holds
//!  ty.rs        Repr, Trust, Ty
//!  op.rs        Op and its properties
//!  keep.rs      what still holds after a node: Graph::keeps, the known shapes
//!  frame.rs     FrameState, JsValue: when are two nodes the same JS value
//!  analysis.rs  BitSet, dominators, loops, liveness
//!  verify.rs    the rules V1 to V8 and the form rules
//!  print.rs     the text of a graph (the golden files)
//!  eval.rs      runs a graph on plain values: the meaning of each op, for tests
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | G1 | No heap constant: a Value in the graph is an immediate. A string or a BigInt is a [`Op::UnitConst`], a shape a [`ShapeFact`] behind a [`CellRef`]. A holder and a validity cell are an index of [`LiveIds::holders`](crate::request::LiveIds::holders) |
//! | G8 | A ShapeId is a number, not an address: it is in the graph and in the code. The caller keeps the shape alive (rule I2 of [`LiveIds`](crate::request::LiveIds)) |
//! | G2 | A critical edge (from a block with 2 successors to a block with 2 predecessors) has a block of its own. That block has the bytecode offset of its successor |
//! | G3 | Each predecessor of a block with phis ends in `Jump`: the moves of the phis go there |
//! | G4 | A loop header has one predecessor from outside, the **pre-header**, and the pre-header has no other successor. A hoisted check goes to its end |
//! | G5 | A block that no path reaches is not in the graph |
//! | G6 | [`Graph::guards`] numbers the guards in block order. The number is the exit index of the deopt table and of `TestControls::fail_guard` |
//! | G7 | `build` gives each loop header its [`Block::entry`]. [`Graph::entry_from`] makes the state of a hoisted check from it, and rule V8 checks that state with it. It is no use of a node: `dce` takes the registers out whose values go away |

pub mod analysis;
pub mod eval;
mod frame;
pub mod hash;
mod keep;
mod op;
mod print;
pub mod range;
mod ty;
pub mod verify;

use core::fmt;
use std::collections::BTreeSet;
use std::ops::{Deref, DerefMut};
use std::sync::Arc;

use ep9_bytecode::Register;
use ep9_facts::{FactSource, FunctionRef, ShapeDesc};

use range::Range;

pub use frame::{FrameState, JsValue};
pub use keep::{Checked, Known};
pub use op::{
    Cond, FieldAt, FloatFn, FloatOp, FrameWord, Int32Op, Mem, Op, OpText, RealmCell, RegRange,
    Safepoint, StepEntry, Stores, Takes,
};
pub use ty::{Repr, Trust, Ty};
pub use verify::Rule;

use crate::request::{Policy, ValueBits};

macro_rules! ids {
    ($( $(#[$doc:meta])* $name:ident $prefix:literal; )*) => { $(
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(pub u32);

        impl $name {
            /// The index in its table.
            pub const fn index(self) -> usize {
                self.0 as usize
            }

            /// The id of table index `i`. A table never has 2^32 entries: a function of
            /// [`crate::request::MAX_BYTECODE`] bytes is far below it.
            pub const fn at(i: usize) -> $name {
                $name(i as u32)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!($prefix, "{}"), self.0)
            }
        }
    )* };
}

ids! {
    /// A node of [`Graph::nodes`].
    NodeId "v";
    /// A block of [`Graph::blocks`].
    BlockId "b";
    /// A frame state of [`Graph::frames`].
    FrameId "f";
    /// A word of [`Graph::cells`].
    CellRef "c";
    /// A set of ShapeIds of [`Graph::ids`]. Two equal sets have one id.
    IdSet "i";
    /// A list of [`Graph::cases`]. Two equal lists have one id.
    CaseList "t";
}

/// One case of a [`CaseList`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Case {
    /// The shapes of the object.
    pub ids: IdSet,
    /// Where the property is.
    pub get: Get,
}

/// Where a case has the property.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Get {
    /// In a field of the object.
    Own(FieldAt),
    /// In a field of the holder, while the validity cell is valid. Both are indices of
    /// [`LiveIds::holders`](crate::request::LiveIds::holders).
    Holder {
        /// The object that has the field.
        holder: u32,
        /// The validity cell.
        cell: u32,
        /// The field of the holder.
        at: FieldAt,
    },
    /// Nowhere, while the validity cell is valid: the value is `undefined`.
    Missing {
        /// The validity cell.
        cell: u32,
    },
}

/// How many checks and loads the property instructions of a function ask for, before one is used
/// again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Asked {
    /// Checks of a shape.
    pub shapes: u32,
    /// Checks of a validity cell.
    pub chains: u32,
    /// Loads of a field.
    pub loads: u32,
    /// Calls and accessors that became nodes.
    pub calls: u32,
}

/// A run of [`Graph::shapes`]: the shapes that one check takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ShapeSpan {
    /// The first index.
    pub first: u32,
    /// How many: 1 for a monomorphic site.
    pub len: u32,
}

impl fmt::Display for ShapeSpan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "s{}", self.first)?;
        if self.len > 1 {
            write!(f, "..s{}", self.first + self.len - 1)?;
        }
        Ok(())
    }
}

/// A shape that a check names, by content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShapeFact {
    /// What the shape is.
    pub desc: Arc<ShapeDesc>,
    /// Its id in this isolate (S2, JIT code only). None in S1: the check compares with the IC cell.
    pub live_id: Option<u32>,
}

/// The inputs of a node: at most 4 in line; a phi of a block with more predecessors has a list.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Ins(Few);

#[derive(Clone, PartialEq, Eq, Hash)]
enum Few {
    Line(u8, [NodeId; 4]),
    List(Vec<NodeId>),
}

impl Ins {
    /// The inputs `v`.
    pub fn new(v: &[NodeId]) -> Ins {
        if v.len() <= 4 {
            let mut line = [NodeId(u32::MAX); 4];
            line[..v.len()].copy_from_slice(v);
            Ins(Few::Line(v.len() as u8, line))
        } else {
            Ins(Few::List(v.to_vec()))
        }
    }
}

impl Deref for Ins {
    type Target = [NodeId];
    fn deref(&self) -> &[NodeId] {
        match &self.0 {
            Few::Line(n, v) => &v[..*n as usize],
            Few::List(v) => v,
        }
    }
}

impl DerefMut for Ins {
    fn deref_mut(&mut self) -> &mut [NodeId] {
        match &mut self.0 {
            Few::Line(n, v) => &mut v[..*n as usize],
            Few::List(v) => v,
        }
    }
}

impl fmt::Debug for Ins {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

/// Why a guard is there and what it does when it fails.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Guard {
    /// What a failed check does. S1 makes [`Policy::Deopt`] only.
    pub policy: Policy,
    /// The source of the fact.
    pub source: FactSource,
    /// The feedback slot of the instruction, for the exit record: two exits there end the
    /// speculation at the slot.
    pub slot: Option<u32>,
}

impl Guard {
    /// A guard that leaves to T0.
    pub const fn deopt(source: FactSource, slot: Option<u32>) -> Guard {
        Guard {
            policy: Policy::Deopt,
            source,
            slot,
        }
    }
}

/// One node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    /// What it does.
    pub op: Op,
    /// Its inputs.
    pub ins: Ins,
    /// The form of its result.
    pub repr: Repr,
    /// How sure `ty` is.
    pub trust: Trust,
    /// The type of its result.
    pub ty: Ty,
    /// The bytecode instruction that it comes from. A step, a call and a poll run this instruction.
    pub bc: u32,
    /// Its block.
    pub block: BlockId,
    /// The T0 state before the instruction: a guard and a safepoint have one, no other node has.
    pub frame: Option<FrameId>,
    /// Set if and only if [`Op::is_guard`].
    pub guard: Option<Guard>,
    /// False when a pass removed it. A dead node is in no block and in no input list.
    pub live: bool,
}

/// One basic block.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Block {
    /// The offset of its first instruction. The block of a split edge has the offset of its
    /// successor.
    pub bc: u32,
    /// The copies of its bytecode block before this one (rule L4 of `cfg.rs`).
    pub copy: u32,
    /// Phis first, then the other nodes, then one terminator.
    pub nodes: Vec<NodeId>,
    /// Where control comes from. The order is the order of the phi inputs.
    pub preds: Vec<BlockId>,
    /// Where control goes ([`Op::successors`] gives the meaning of the order).
    pub succs: Vec<BlockId>,
    /// For a loop header: the state at its first instruction, which names the phis (rule G7).
    pub entry: Option<FrameId>,
}

/// The graph of one function.
#[derive(Clone, Debug)]
pub struct Graph {
    /// The stable function id.
    pub function: u32,
    /// The formal parameters.
    pub parameter_count: u32,
    /// The local registers.
    pub register_count: u32,
    /// The Value encoding, for the types and the text of the constants.
    pub values: ValueBits,
    /// The blocks, in the order of the code.
    pub blocks: Vec<Block>,
    /// The nodes.
    pub nodes: Vec<Node>,
    /// The frame states.
    pub frames: Vec<FrameState>,
    /// The shapes of the checks.
    pub shapes: Vec<ShapeFact>,
    /// The feedback words of the checks.
    pub cells: Vec<u32>,
    /// The sets of ShapeIds, each sorted.
    pub ids: Vec<Vec<u32>>,
    /// The places of the sets in [`Graph::ids`], in the order of the sets.
    ids_in_order: Vec<u32>,
    /// The case lists.
    pub cases: Vec<Vec<Case>>,
    /// The ShapeIds of arrays, and those that an added field takes away: an object with one of them can
    /// get another shape between two steps (rule K6 of `keep.rs`).
    pub loose: BTreeSet<u32>,
    /// The bodies that are in the graph: the instruction of the call or of the access, the copy of its block
    /// ([`Block::copy`]), and the function. Every node of a body has the offset of that instruction and the state
    /// before it (rule V10). In another copy the same call can have no body.
    pub bodies: Vec<(u32, u32, FunctionRef)>,
    /// The int32 phis of loop headers with a range that holds in every round ([`range`]).
    pub claims: Vec<(NodeId, Range)>,
    /// What `build` counted.
    pub asked: Asked,
    /// The entry is the header of a loop, for a frame that is there already: each register of the entry is the
    /// `SlotLoad` of its slot, and no slot has a value that is known (rule L1 of `cfg.rs`).
    pub osr: bool,
    /// The calls that go to their callee with no Rust between, each with its operands (rule L9 of
    /// `build/call.rs`).
    pub sites: Vec<(NodeId, Site)>,
}

/// The registers of a call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Site {
    /// The function.
    pub callee: Register,
    /// `None`: the receiver is `undefined`.
    pub this: Option<Register>,
    /// The arguments.
    pub args: Vec<Register>,
    /// A construct: its feedback slot. The input of its node is new.target.
    pub new: Option<u32>,
}

/// The lengths of the tables of a graph ([`Graph::mark`]).
#[derive(Clone, Debug)]
pub struct Mark {
    block: BlockId,
    in_block: usize,
    sizes: [usize; 8],
    asked: Asked,
}

impl Graph {
    /// The operands of the call `n`, if it goes to its callee with no Rust between.
    pub fn site(&self, n: NodeId) -> Option<&Site> {
        self.sites.iter().find(|s| s.0 == n).map(|s| &s.1)
    }

    /// What the graph has now, with `block` as the last block that has nodes and no terminator.
    pub fn mark(&self, block: BlockId) -> Mark {
        Mark {
            block,
            in_block: self.block(block).nodes.len(),
            sizes: [
                self.blocks.len(),
                self.nodes.len(),
                self.frames.len(),
                self.shapes.len(),
                self.cells.len(),
                self.ids.len(),
                self.cases.len(),
                self.bodies.len(),
            ],
            asked: self.asked,
        }
    }

    /// Takes everything out that came after `mark`. A shape that became loose stays loose: that takes a
    /// fact away and gives none.
    pub fn undo(&mut self, mark: &Mark) {
        let [blocks, nodes, frames, shapes, cells, ids, cases, bodies] = mark.sizes;
        self.blocks.truncate(blocks);
        self.nodes.truncate(nodes);
        self.frames.truncate(frames);
        self.shapes.truncate(shapes);
        self.cells.truncate(cells);
        self.ids.truncate(ids);
        self.ids_in_order.retain(|&i| (i as usize) < ids);
        self.cases.truncate(cases);
        self.bodies.truncate(bodies);
        self.asked = mark.asked;
        let block = &mut self.blocks[mark.block.index()];
        block.nodes.truncate(mark.in_block);
        block.succs.clear();
    }

    /// An empty graph.
    pub fn new(
        function: u32,
        parameter_count: u32,
        register_count: u32,
        values: ValueBits,
    ) -> Graph {
        Graph {
            function,
            parameter_count,
            register_count,
            values,
            blocks: Vec::new(),
            nodes: Vec::new(),
            frames: Vec::new(),
            shapes: Vec::new(),
            cells: Vec::new(),
            ids: Vec::new(),
            ids_in_order: Vec::new(),
            cases: Vec::new(),
            loose: BTreeSet::new(),
            bodies: Vec::new(),
            claims: Vec::new(),
            asked: Asked::default(),
            osr: false,
            sites: Vec::new(),
        }
    }

    /// A new last block. The first one is the entry.
    pub fn add_block(&mut self, bc: u32) -> BlockId {
        self.blocks.push(Block {
            bc,
            ..Block::default()
        });
        BlockId::at(self.blocks.len() - 1)
    }

    /// An edge: the next successor of `from` and the next predecessor of `to`.
    pub fn add_edge(&mut self, from: BlockId, to: BlockId) {
        self.blocks[from.index()].succs.push(to);
        self.blocks[to.index()].preds.push(from);
    }

    /// The state of a check at the end of `pre`, the pre-header of `header`: that of the header, with
    /// the value that each phi takes from `pre`. `None` if the header has no entry state.
    pub fn entry_from(&self, header: BlockId, pre: BlockId) -> Option<FrameState> {
        let block = self.block(header);
        let edge = block.preds.iter().position(|&p| p == pre)?;
        let mut state = self.frame(block.entry?).clone();
        for v in state
            .regs
            .iter_mut()
            .map(|(_, v)| v)
            .chain(state.acc.as_mut())
        {
            let node = self.node(*v);
            if node.op == Op::Phi && node.block == header {
                *v = *node.ins.get(edge)?;
            }
        }
        Some(state)
    }

    /// The frame state, in the arena. A state equal to the last one is not stored again.
    pub fn add_frame(&mut self, state: FrameState) -> FrameId {
        if self.frames.last() != Some(&state) {
            self.frames.push(state);
        }
        FrameId::at(self.frames.len() - 1)
    }

    /// The feedback word `word` as a [`CellRef`]; each word is stored once.
    pub fn add_cell(&mut self, word: u32) -> CellRef {
        let i = self.cells.iter().position(|&w| w == word);
        CellRef::at(i.unwrap_or_else(|| {
            self.cells.push(word);
            self.cells.len() - 1
        }))
    }

    /// The set of these ShapeIds, in any order; each set is stored once.
    pub fn add_ids(&mut self, ids: &[u32]) -> IdSet {
        let mut ids = ids.to_vec();
        ids.sort_unstable();
        ids.dedup();
        let order = &self.ids_in_order;
        let k = match order.binary_search_by(|&i| self.ids_of(IdSet(i)).cmp(&ids)) {
            Ok(k) => return IdSet(order[k]),
            Err(k) => k,
        };
        let set = IdSet::at(self.ids.len());
        self.ids_in_order.insert(k, set.0);
        self.ids.push(ids);
        set
    }

    /// The case list; each list is stored once.
    pub fn add_cases(&mut self, cases: Vec<Case>) -> CaseList {
        let i = self.cases.iter().position(|c| *c == cases);
        CaseList::at(i.unwrap_or_else(|| {
            self.cases.push(cases);
            self.cases.len() - 1
        }))
    }

    /// The ShapeIds of a set. Empty for a set that is not there.
    pub fn ids_of(&self, set: IdSet) -> &[u32] {
        self.ids.get(set.index()).map_or(&[], |s| s)
    }

    /// The cases of a list. Empty for a list that is not there.
    pub fn cases_of(&self, list: CaseList) -> &[Case] {
        self.cases.get(list.index()).map_or(&[], |c| c)
    }

    /// The shapes of one check, as a run of the arena.
    pub fn add_shapes(&mut self, shapes: impl IntoIterator<Item = ShapeFact>) -> ShapeSpan {
        let first = self.shapes.len();
        self.shapes.extend(shapes);
        ShapeSpan {
            first: first as u32,
            len: (self.shapes.len() - first) as u32,
        }
    }

    /// A node with the form, the type and the trust that its op gives, in no block yet.
    fn make(&mut self, block: BlockId, bc: u32, op: Op, ins: &[NodeId]) -> NodeId {
        let id = NodeId::at(self.nodes.len());
        self.nodes.push(Node {
            op,
            ins: Ins::new(ins),
            repr: op.repr(),
            trust: Trust::Unknown,
            ty: Ty::TOP,
            bc,
            block,
            frame: None,
            guard: None,
            live: true,
        });
        self.nodes[id.index()].ty = self.ty_of(id);
        self.nodes[id.index()].trust = self.trust_of(id);
        id
    }

    /// A node at the end of `block`: an op that is no guard and no safepoint. A phi must come before
    /// every other node; its inputs may come later ([`Graph::set_ins`]).
    pub fn push(&mut self, block: BlockId, bc: u32, op: Op, ins: &[NodeId]) -> NodeId {
        let id = self.make(block, bc, op, ins);
        self.blocks[block.index()].nodes.push(id);
        id
    }

    /// A guard at the end of `block`. `frame` is the state before its instruction.
    pub fn push_guard(
        &mut self,
        block: BlockId,
        bc: u32,
        op: Op,
        ins: &[NodeId],
        frame: FrameId,
        guard: Guard,
    ) -> NodeId {
        let id = self.make(block, bc, op, ins);
        let n = &mut self.nodes[id.index()];
        n.frame = Some(frame);
        n.guard = Some(guard);
        self.nodes[id.index()].trust = self.trust_of(id);
        self.blocks[block.index()].nodes.push(id);
        id
    }

    /// A safepoint that is no guard (a step, a call, a poll, a leave) at the end of `block`.
    pub fn push_safepoint(
        &mut self,
        block: BlockId,
        bc: u32,
        op: Op,
        ins: &[NodeId],
        frame: FrameId,
    ) -> NodeId {
        let id = self.push(block, bc, op, ins);
        self.nodes[id.index()].frame = Some(frame);
        id
    }

    /// New inputs of a node. Its type and trust stay: see [`Graph::settle`].
    pub fn set_ins(&mut self, n: NodeId, ins: &[NodeId]) {
        self.nodes[n.index()].ins = Ins::new(ins);
    }

    /// Moves the node `n`, the last one of its block, to just before the terminator of `block`.
    /// The way to add a node to a block that is done: push it, then place it.
    pub fn place_at_end(&mut self, n: NodeId, block: BlockId) {
        let from = self.nodes[n.index()].block;
        self.blocks[from.index()].nodes.retain(|&m| m != n);
        let nodes = &self.blocks[block.index()].nodes;
        let at = match nodes.last() {
            Some(&t) if self.node(t).op.is_terminator() => nodes.len() - 1,
            _ => nodes.len(),
        };
        self.blocks[block.index()].nodes.insert(at, n);
        self.nodes[n.index()].block = block;
    }

    /// Takes `n` out of its block. No node may use it after that; verify checks it.
    pub fn kill(&mut self, n: NodeId) {
        let block = self.nodes[n.index()].block;
        self.blocks[block.index()].nodes.retain(|&m| m != n);
        self.nodes[n.index()].live = false;
    }

    /// The node `n`.
    pub fn node(&self, n: NodeId) -> &Node {
        &self.nodes[n.index()]
    }

    /// The node `n`, to change it.
    pub fn node_mut(&mut self, n: NodeId) -> &mut Node {
        &mut self.nodes[n.index()]
    }

    /// The block `b`.
    pub fn block(&self, b: BlockId) -> &Block {
        &self.blocks[b.index()]
    }

    /// The frame state `f`.
    pub fn frame(&self, f: FrameId) -> &FrameState {
        &self.frames[f.index()]
    }

    /// The frame state of a node.
    pub fn frame_of(&self, n: NodeId) -> Option<&FrameState> {
        self.node(n).frame.map(|f| self.frame(f))
    }

    /// The blocks, in order.
    pub fn block_ids(&self) -> impl DoubleEndedIterator<Item = BlockId> + use<> {
        (0..self.blocks.len()).map(BlockId::at)
    }

    /// The live nodes in the order of the code.
    pub fn order(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.blocks.iter().flat_map(|b| b.nodes.iter().copied())
    }

    /// The guards, in the order of the code: the exit index is the place in this list (rule G6).
    pub fn guards(&self) -> Vec<NodeId> {
        self.order()
            .filter(|&n| self.node(n).op.is_guard())
            .collect()
    }

    /// The nodes that `n` reads: its inputs (for a phi, at the end of the predecessors), and the
    /// values of its frame state.
    pub fn uses(&self, n: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        let node = self.node(n);
        let state = node.frame.map(|f| self.frame(f));
        node.ins
            .iter()
            .copied()
            .chain(state.into_iter().flat_map(FrameState::values))
    }

    /// The narrowest type that the op and the inputs of `n` prove.
    pub fn ty_of(&self, n: NodeId) -> Ty {
        let node = self.node(n);
        let tys: Vec<Ty> = node
            .ins
            .iter()
            .map(|&i| self.nodes.get(i.index()).map_or(Ty::TOP, |m| m.ty))
            .collect();
        node.op.ty(&self.values, node.repr, &tys)
    }

    /// The strongest trust that the op and the inputs of `n` give.
    ///
    /// | Node | Trust |
    /// |---|---|
    /// | an op whose result has its type for any input | proven |
    /// | a guard that leaves | predicted, by the source of its fact |
    /// | a phi, a box | the weakest of the inputs |
    /// | all others | unknown |
    pub fn trust_of(&self, n: NodeId) -> Trust {
        let node = self.node(n);
        if node.op.proven() {
            return Trust::Proven;
        }
        if node.op.is_guard() {
            return match node.guard {
                Some(g) if g.policy == Policy::Deopt && node.repr != Repr::None => {
                    Trust::Predicted(g.source)
                }
                _ => Trust::Unknown,
            };
        }
        match node.op {
            Op::Phi if node.ins.is_empty() => Trust::Unknown,
            Op::Phi | Op::BoxInt32 | Op::BoxFloat64 | Op::BoxBool => {
                node.ins.iter().fold(Trust::Proven, |t, &i| {
                    t.join(
                        self.nodes
                            .get(i.index())
                            .map_or(Trust::Unknown, |m| m.trust),
                    )
                })
            }
            _ => Trust::Unknown,
        }
    }

    /// Gives every live node its narrowest type and strongest trust: the least fixed point. `build`
    /// calls it when each phi has its inputs, and a pass calls it after a change of inputs or
    /// forms.
    pub fn settle(&mut self) {
        let order: Vec<NodeId> = self.order().collect();
        for &n in &order {
            let node = self.node_mut(n);
            node.ty = Ty::NONE;
            node.trust = Trust::Proven;
        }
        // Types only grow and trust only weakens, so this ends: 11 type bits and 5 ranks a node.
        loop {
            let mut changed = false;
            for &n in &order {
                let ty = self.ty_of(n).union(self.node(n).ty);
                let trust = self.trust_of(n).join(self.node(n).trust);
                let node = self.node_mut(n);
                if ty != node.ty || trust != node.trust {
                    node.ty = ty;
                    node.trust = trust;
                    changed = true;
                }
            }
            if !changed {
                return;
            }
        }
    }
}

//! Runs a graph on plain values. It is the meaning of each op in Rust: the tests of `build` and of
//! the passes compare its result with the JS result, with no VM and no machine code, and the back
//! half compares its machine code with it.
//!
//! ```text
//!  run(&graph, &Args, &mut host, Options) ──> End::Return(value)
//!                                          ├> End::Exit { index, bc, regs, acc }   a guard failed
//!                                          ├> End::Leave { bc, acc }              T0 goes on here
//!                                          └> End::Gone                           T0 left the frame
//!
//!  typed nodes (int32, double, compare, box, phi, branch)   run here
//!  memory, constants of the unit, steps, calls, polls        ask the Host
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | E1 | The evaluator never guesses. A form that does not fit, a node with no value, or a question that the host does not answer is an [`Error`] |
//! | E2 | At a hot safepoint it writes the registers of the state to the [`Slots`], as the machine code does, and it makes every value of the graph that has no home at a JS call go away |
//! | E3 | With [`Options::sync`] it writes only what the plan says, and then compares every slot of the state: a register that the plan forgot is [`Error::Slot`]. So at an exit: the slots of the registers that the plan does not list must have their values |
//! | E4 | With [`Options::poison`] it writes a bad Value to each slot that is not in the state. A row of `effects` that forgets a read then gives a wrong result |
//! | E5 | It counts nodes and stops at [`Options::limit`] |

use ep9_bytecode::Register;
use ep9_facts::{ElementsKind, ElementsKindSet};

use super::FloatCall;
use super::frame::frame_order;
use super::{
    BlockId, FieldAt, FrameWord, Get, Graph, IdSet, Int32Op, NodeId, Op, RealmCell, Repr, Stores,
    ViewType, clamp_to_uint8,
};
use crate::pass::sync::SyncPlan;
use crate::request::ValueBits;

/// The value of a node.
#[derive(Clone, Copy, Debug)]
pub enum Word {
    /// A Value.
    Tagged(u64),
    /// An int32.
    Int32(i32),
    /// A boolean.
    Bool(bool),
    /// A double.
    Float64(f64),
}

impl Word {
    /// The Value of the word: what a sync or an exit writes.
    pub fn boxed(self, values: &ValueBits) -> u64 {
        match self {
            Word::Tagged(v) => v,
            Word::Int32(i) => values.int32(i),
            Word::Bool(b) => values.boolean(b),
            Word::Float64(d) => values.number(d),
        }
    }

    fn repr(self) -> Repr {
        match self {
            Word::Tagged(_) => Repr::Tagged,
            Word::Int32(_) => Repr::Int32,
            Word::Bool(_) => Repr::Bool,
            Word::Float64(_) => Repr::Float64,
        }
    }
}

/// The register slots of one VM frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slots {
    /// The receiver.
    pub receiver: u64,
    /// The parameters `a0..`.
    pub params: Vec<u64>,
    /// The locals `r0..`.
    pub locals: Vec<u64>,
}

impl Slots {
    fn at(&mut self, r: Register) -> Option<&mut u64> {
        match (r.local_index(), r.parameter_index()) {
            (Some(i), _) => self.locals.get_mut(i as usize),
            (_, Some(k)) => self.params.get_mut(k as usize),
            _ => Some(&mut self.receiver),
        }
    }

    /// The Value of `r`; `None` for a register that the frame does not have.
    pub fn get(&self, r: Register) -> Option<u64> {
        match (r.local_index(), r.parameter_index()) {
            (Some(i), _) => self.locals.get(i as usize).copied(),
            (_, Some(k)) => self.params.get(k as usize).copied(),
            _ => Some(self.receiver),
        }
    }

    /// Writes `r`; false for a register that the frame does not have.
    pub fn set(&mut self, r: Register, v: u64) -> bool {
        match self.at(r) {
            Some(slot) => {
                *slot = v;
                true
            }
            None => false,
        }
    }
}

/// The arguments of a run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Args {
    /// The receiver.
    pub receiver: u64,
    /// One Value for each formal parameter.
    pub params: Vec<u64>,
}

/// What T0 did with one instruction. The three are the results of the step entries of the runtime
/// table: not 0, 0 with this frame, 0 with another frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum T0 {
    /// It is at the next instruction, with this accumulator.
    Next(u64),
    /// It is at another instruction of this frame: a jump, or the handler of a throw.
    At {
        /// The instruction.
        bc: u32,
        /// The accumulator there.
        acc: u64,
    },
    /// The frame ended (a throw with no handler here).
    Gone,
}

/// What a store did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stored {
    /// The element or the field has the value.
    Done,
    /// The check failed: nothing changed.
    Leaves,
    /// The cell can not take the value as it is, or the store needs the barrier: the instruction must run
    /// in T0.
    Slow,
}

/// An Array, as a check sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArrayInfo {
    /// The elements kind.
    pub kind: ElementsKind,
    /// True for a frozen array.
    pub frozen: bool,
}

/// A typed array that a [`Op::CheckView`] takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewInfo {
    /// The type; `None` for one with no plain form (BigInt64, Float16).
    pub ty: Option<ViewType>,
    /// The length.
    pub length: i32,
}

/// The world outside the graph. A method that gives `None` says "I can not answer": the run ends with
/// [`Error::Host`]. The default of each method is that answer, so a test writes only what it needs.
pub trait Host {
    /// T0 runs the instruction at `bc` in `frame`. `acc` is the accumulator, if it is live.
    fn step(&mut self, bc: u32, acc: Option<u64>, frame: &mut Slots) -> Option<T0> {
        let _ = (bc, acc, frame);
        None
    }

    /// The poll at `bc`; false when it throws.
    fn poll(&mut self, bc: u32) -> Option<bool> {
        let _ = bc;
        Some(true)
    }

    /// True if `v` is a cell whose shape has the handler `handler` in the IC entry at the feedback
    /// word `word`.
    fn shape(&mut self, v: u64, word: u32, handler: u64) -> Option<bool> {
        let _ = (v, word, handler);
        None
    }

    /// [`Host::shape`] for a word of the feedback of the function `function` of the unit.
    fn shape_in(&mut self, function: u32, v: u64, word: u32, handler: u64) -> Option<bool> {
        let _ = (function, v, word, handler);
        None
    }

    /// The Array `v`; the inner `None` if `v` is no Array.
    fn array(&mut self, v: u64) -> Option<Option<ArrayInfo>> {
        let _ = v;
        None
    }

    /// The field at `offset` of the object, or of its SLOTS cell.
    fn field(&mut self, object: u64, offset: u32, out_of_line: bool) -> Option<u64> {
        let _ = (object, offset, out_of_line);
        None
    }

    /// The `length` of an Array.
    fn length(&mut self, array: u64) -> Option<i32> {
        let _ = array;
        None
    }

    /// `array[index]`; the inner `None` when it is not there or is a hole.
    fn element(&mut self, array: u64, index: i32) -> Option<Option<u64>> {
        let _ = (array, index);
        None
    }

    /// `array[index] = value` for an element that is there.
    fn store(&mut self, array: u64, index: i32, value: u64) -> Option<Stored> {
        let _ = (array, index, value);
        None
    }

    /// True if the array `array` has one of the kinds and its elements cell the room of [`Op::Elements`], or if
    /// the array is empty.
    fn elements(&mut self, array: u64, kinds: ElementsKindSet) -> Option<bool> {
        let _ = (array, kinds);
        None
    }

    /// True if the array `array` is extensible and no prototype, and no prototype has an index key.
    fn grows(&mut self, array: u64) -> Option<bool> {
        let _ = array;
        None
    }

    /// `array[index] = value` for any index from 0 to 2^30 - 1 of an array that [`Host::grows`].
    /// It is `Slow` if the elements cell has none of the forms `stores`.
    fn grow(&mut self, array: u64, index: i32, value: u64, stores: Stores) -> Option<Stored> {
        let _ = (array, index, value, stores);
        None
    }

    /// The typed array `v` with a fixed length below 2^31 on bytes that are not shared; the inner `None` if `v`
    /// is none.
    fn view(&mut self, v: u64) -> Option<Option<ViewInfo>> {
        let _ = v;
        None
    }

    /// The bits of the element `index` of the typed array `v`, which is there.
    fn view_get(&mut self, v: u64, index: i32) -> Option<u64> {
        let _ = (v, index);
        None
    }

    /// The low bits of `bits` go into the element `index` of the typed array `v`, which is there.
    fn view_set(&mut self, v: u64, index: i32, bits: u64) -> Option<()> {
        let _ = (v, index, bits);
        None
    }

    /// True if the object `v` has the shape of the IC entry at the feedback word `at.1`, and the getter of the
    /// entry is the builtin `getter`. `at.0`: the function that has the entry, if it is not that of the graph.
    fn getter(&mut self, v: u64, at: (Option<u32>, u32), getter: u32) -> Option<bool> {
        let _ = (v, at, getter);
        None
    }

    /// Slot `index` of the context `depth` steps out from `context`; the inner `None` when there is
    /// no such slot.
    fn context_slot(&mut self, context: u64, depth: u32, index: u32) -> Option<Option<u64>> {
        let _ = (context, depth, index);
        None
    }

    /// The cell is an iterator over the values of an object.
    fn is_iterator(&mut self, v: u64) -> Option<bool> {
        let _ = v;
        None
    }

    /// `at` = `value` for the slot `at.1` of the context `at.0` steps out from `context`; `Leaves` when there is no
    /// such slot.
    fn set_context_slot(
        &mut self,
        context: u64,
        at: (u32, u32),
        value: u64,
        barrier: bool,
    ) -> Option<Stored> {
        let _ = (context, at, value, barrier);
        None
    }

    /// A word of the frame header.
    fn frame_word(&mut self, word: FrameWord) -> Option<u64> {
        let _ = word;
        None
    }

    /// The context of the function `v`.
    fn context_of(&mut self, v: u64) -> Option<u64> {
        let _ = v;
        None
    }

    /// True if the cell `v` is a function of the unit of the code with the id `function`.
    fn is_function(&mut self, v: u64, function: u32) -> Option<bool> {
        let _ = (v, function);
        None
    }

    /// Entry `i` of the constant pool.
    fn unit_const(&mut self, i: u32) -> Option<u64> {
        let _ = i;
        None
    }

    /// True if the ShapeId of the cell `v` is one of `ids`.
    fn has_shape(&mut self, v: u64, ids: &[u32]) -> Option<bool> {
        let _ = (v, ids);
        None
    }

    /// True if the validity cell `cell` (an index of the live cells) is valid.
    fn is_valid(&mut self, cell: u32) -> Option<bool> {
        let _ = cell;
        None
    }

    /// The live cell `holder`: an object.
    fn holder(&mut self, holder: u32) -> Option<u64> {
        let _ = holder;
        None
    }

    /// True if the cell `v` is an object: also an array or a function.
    fn is_object(&mut self, v: u64) -> Option<bool> {
        let _ = v;
        None
    }

    /// The length of the string `v`; the inner `None` if `v` is no string.
    fn string_length(&mut self, v: u64) -> Option<Option<i32>> {
        let _ = v;
        None
    }

    /// The digit count of the BigInt `v`, with its sign as the highest bit; the inner `None` if `v` is no
    /// BigInt.
    fn bigint_length(&mut self, v: u64) -> Option<Option<u32>> {
        let _ = v;
        None
    }

    /// A cell of the current realm.
    fn realm(&mut self, cell: RealmCell) -> Option<u64> {
        let _ = cell;
        None
    }

    /// `object.at = value` for a field that is there. With `barrier` the answer may be
    /// [`Stored::Slow`].
    fn set_field(&mut self, object: u64, at: FieldAt, value: u64, barrier: bool) -> Option<Stored> {
        let _ = (object, at, value, barrier);
        None
    }

    /// A new field `at` with the shape `to`.
    fn add_field(&mut self, object: u64, at: FieldAt, value: u64, to: u32) -> Option<Stored> {
        let _ = (object, at, value, to);
        None
    }

    /// A new object with the shape `shape`, that has `capacity` fields inside, each with `undefined`.
    fn new_object(&mut self, shape: u32, capacity: u16) -> Option<u64> {
        let _ = (shape, capacity);
        None
    }

    /// The code unit of the string `v` at `index`; `Some(None)`: the string is not that long.
    fn code_unit(&mut self, v: u64, index: i32) -> Option<Option<u16>> {
        let _ = (v, index);
        None
    }

    /// The function `f` of the VM. `y` is 0 for one of one number.
    fn math(&mut self, f: FloatCall, x: f64, y: f64) -> Option<f64> {
        let _ = (f, x, y);
        None
    }

    /// The first value of the field `at` of a new object.
    fn init_field(&mut self, object: u64, at: FieldAt, value: u64) -> Option<()> {
        let _ = (object, at, value);
        None
    }

    /// The `prototype` of a function: the field at `offset` of its SLOTS cell. `Some(None)`: it has a property
    /// table.
    fn prototype(&mut self, function: u64, offset: u32) -> Option<Option<u64>> {
        let _ = (function, offset);
        None
    }

    /// True if the link `id` of a unit has its shape.
    fn is_known(&mut self, id: u32) -> Option<bool> {
        let _ = id;
        Some(true)
    }
}

/// A host that answers nothing: for a graph of numbers.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoHost;

impl Host for NoHost {}

/// How to run.
#[derive(Clone, Copy, Debug)]
pub struct Options<'a> {
    /// The guard with this exit index fails when it runs.
    pub fail_guard: Option<u32>,
    /// Rule E4.
    pub poison: bool,
    /// Rule E3.
    pub sync: Option<&'a SyncPlan>,
    /// The most nodes to run.
    pub limit: u64,
    /// After a step for an added field the shape is another one than the graph counts on
    /// (`TestControls::lose_add`).
    pub lose_add: bool,
}

impl Default for Options<'_> {
    fn default() -> Self {
        Options {
            fail_guard: None,
            poison: false,
            sync: None,
            limit: 1_000_000,
            lose_add: false,
        }
    }
}

/// How a run ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum End {
    /// The function returned this Value.
    Return(u64),
    /// A guard failed: T0 goes on with this state.
    Exit {
        /// The exit index ([`Graph::guards`]).
        index: u32,
        /// The instruction that T0 runs next.
        bc: u32,
        /// The live registers.
        regs: Vec<(Register, u64)>,
        /// The accumulator, if it is live.
        acc: Option<u64>,
    },
    /// T0 goes on at `bc`; the slots have the state.
    Leave {
        /// The instruction that T0 runs next.
        bc: u32,
        /// The accumulator there.
        acc: Option<u64>,
        /// The slots.
        frame: Slots,
    },
    /// T0 ended the frame.
    Gone,
}

/// Why a run has no result. It is a defect of the graph, of the plan or of the test.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// The host does not answer for this node.
    Host(NodeId),
    /// A node read a value that is not there, or of another form.
    Value(NodeId, NodeId),
    /// The slot of a register does not have the value of the state at this safepoint.
    Slot(NodeId, Register),
    /// The arguments or a block do not fit the graph.
    Graph(BlockId),
    /// A value that the ranges say this node can not have.
    Range(NodeId),
    /// More nodes than [`Options::limit`].
    Limit,
}

/// Runs `g`.
pub fn run(
    g: &Graph,
    args: &Args,
    host: &mut dyn Host,
    options: Options<'_>,
) -> Result<End, Error> {
    if args.params.len() != g.parameter_count as usize || g.blocks.is_empty() {
        return Err(Error::Graph(BlockId(0)));
    }
    let mut exit = vec![None; g.nodes.len()];
    for (i, n) in g.guards().into_iter().enumerate() {
        exit[n.index()] = Some(i as u32);
    }
    Machine {
        g,
        host,
        options,
        exit,
        words: vec![None; g.nodes.len()],
        slots: Slots {
            receiver: args.receiver,
            params: args.params.clone(),
            locals: vec![g.values.undefined; g.register_count as usize],
        },
        entry: args,
        count: 0,
    }
    .run()
}

struct Machine<'a, 'h> {
    g: &'a Graph,
    host: &'h mut dyn Host,
    options: Options<'a>,
    exit: Vec<Option<u32>>,
    words: Vec<Option<Word>>,
    slots: Slots,
    entry: &'a Args,
    count: u64,
}

/// What a node did to the control flow.
enum Flow {
    /// The next node.
    Next,
    /// This successor.
    To(usize),
    /// The run ended.
    End(End),
}

impl Machine<'_, '_> {
    fn run(mut self) -> Result<End, Error> {
        let mut b = BlockId(0);
        let mut from: Option<BlockId> = None;
        loop {
            let block = self.g.block(b);
            self.phis(b, from)?;
            let mut next = None;
            for &n in &block.nodes {
                if self.g.node(n).op == Op::Phi {
                    continue;
                }
                self.count += 1;
                if self.count > self.options.limit {
                    return Err(Error::Limit);
                }
                match self.node(n)? {
                    Flow::Next => {}
                    Flow::To(i) => next = block.succs.get(i).copied(),
                    Flow::End(e) => return Ok(e),
                }
            }
            from = Some(b);
            b = next.ok_or(Error::Graph(b))?;
        }
    }

    /// All phis read before one of them is written.
    fn phis(&mut self, b: BlockId, from: Option<BlockId>) -> Result<(), Error> {
        let block = self.g.block(b);
        let edge = from.and_then(|p| block.preds.iter().position(|&q| q == p));
        let mut new = Vec::new();
        for &n in &block.nodes {
            let node = self.g.node(n);
            if node.op != Op::Phi {
                break;
            }
            let v = edge.and_then(|e| node.ins.get(e)).ok_or(Error::Graph(b))?;
            let w = self.word(n, *v)?;
            let claim = self.g.claims.iter().find(|c| c.0 == n);
            if let (Some((_, r)), Word::Int32(i)) = (claim, w)
                && !r.has(i)
            {
                return Err(Error::Range(n));
            }
            new.push((n, w));
        }
        for (n, w) in new {
            self.words[n.index()] = Some(w);
        }
        Ok(())
    }

    /// An error if the graph says that `i` is inside the array `a`, and it is not.
    fn is_inside(&mut self, n: NodeId, inside: bool, a: u64, i: i32) -> Result<(), Error> {
        if inside {
            let length = self.host.length(a).ok_or(Error::Host(n))?;
            if !(0..length).contains(&i) {
                return Err(Error::Range(n));
            }
        }
        Ok(())
    }

    /// The typed array at the address of the view op `n`, and the index, which must be inside.
    fn view_element(&mut self, n: NodeId, ty: ViewType) -> Result<(u64, i32), Error> {
        let data = *self.g.node(n).ins.first().ok_or(Error::Value(n, n))?;
        let (v, i) = match self.g.node(data).op {
            Op::ViewSlice { .. } => {
                let v = self.tagged(data, 0)?;
                let base = self.int32(data, 1)?;
                let idx = self.int32(n, 1)?;
                let sum = i64::from(base) + i64::from(idx);
                let sum = i32::try_from(sum).map_err(|_| Error::Range(n))?;
                (v, sum)
            }
            _ => (self.tagged(n, 0)?, self.int32(n, 1)?),
        };
        let info = self.host.view(v).ok_or(Error::Host(n))?;
        match info {
            Some(x) if x.ty == Some(ty) && (0..x.length).contains(&i) => Ok((v, i)),
            _ => Err(Error::Range(n)),
        }
    }

    fn word(&self, user: NodeId, v: NodeId) -> Result<Word, Error> {
        let w = self.words.get(v.index()).copied().flatten();
        w.ok_or(Error::Value(user, v))
    }

    fn tagged(&self, n: NodeId, i: usize) -> Result<u64, Error> {
        match self.input(n, i)? {
            (_, Word::Tagged(v)) => Ok(v),
            (v, _) => Err(Error::Value(n, v)),
        }
    }

    fn int32(&self, n: NodeId, i: usize) -> Result<i32, Error> {
        match self.input(n, i)? {
            (_, Word::Int32(v)) => Ok(v),
            (v, _) => Err(Error::Value(n, v)),
        }
    }

    fn boolean(&self, n: NodeId, i: usize) -> Result<bool, Error> {
        match self.input(n, i)? {
            (_, Word::Bool(v)) => Ok(v),
            (v, _) => Err(Error::Value(n, v)),
        }
    }

    fn float64(&self, n: NodeId, i: usize) -> Result<f64, Error> {
        match self.input(n, i)? {
            (_, Word::Float64(v)) => Ok(v),
            (v, _) => Err(Error::Value(n, v)),
        }
    }

    fn input(&self, n: NodeId, i: usize) -> Result<(NodeId, Word), Error> {
        let v = *self.g.node(n).ins.get(i).ok_or(Error::Value(n, n))?;
        Ok((v, self.word(n, v)?))
    }

    /// The state of the guard `n`, for T0.
    fn leave(&mut self, n: NodeId) -> Result<Flow, Error> {
        let (Some(state), Some(index)) = (self.g.frame_of(n), self.exit[n.index()]) else {
            return Err(Error::Value(n, n));
        };
        let values = &self.g.values;
        let mut regs = Vec::new();
        for &(r, v) in &state.regs {
            let bits = self.word(n, v)?.boxed(values);
            if let Some(plan) = self.options.sync
                && !plan.unsynced(n).iter().any(|&(listed, _)| listed == r)
                && !self
                    .slots
                    .get(r)
                    .is_some_and(|have| same_js(values, bits, have))
            {
                return Err(Error::Slot(n, r));
            }
            regs.push((r, bits));
        }
        let mut acc = match state.acc {
            Some(v) => Some(self.word(n, v)?.boxed(values)),
            None => None,
        };
        for o in &state.objects {
            let new = (self.host.new_object(o.shape, o.capacity)).ok_or(Error::Host(n))?;
            for &(offset, v) in &o.fields {
                let (at, v) = (FieldAt::Inside(offset), self.word(n, v)?.boxed(values));
                (self.host.init_field(new, at, v)).ok_or(Error::Host(n))?;
            }
            for &to in &o.to {
                match to {
                    Some(r) => regs.push((r, new)),
                    None => acc = Some(new),
                }
            }
        }
        regs.sort_by_key(|&(r, _)| frame_order(r));
        Ok(Flow::End(End::Exit {
            index,
            bc: state.bc,
            regs,
            acc,
        }))
    }

    /// Writes the state of `n` to the slots, and gives the accumulator.
    fn sync(&mut self, n: NodeId) -> Result<Option<u64>, Error> {
        let g = self.g;
        let state = g.frame_of(n).ok_or(Error::Value(n, n))?;
        let stores: &[(Register, NodeId)] = match self.options.sync {
            Some(plan) => plan.unsynced(n),
            None => &state.regs,
        };
        for &(r, v) in stores {
            let bits = self.word(n, v)?.boxed(&g.values);
            if !self.slots.set(r, bits) {
                return Err(Error::Slot(n, r));
            }
        }
        for &(r, v) in &state.regs {
            let want = self.word(n, v)?.boxed(&g.values);
            let have = self.slots.get(r).ok_or(Error::Slot(n, r))?;
            if !same_js(&g.values, want, have) {
                return Err(Error::Slot(n, r));
            }
        }
        if self.options.poison {
            let params = (0..g.parameter_count).map(Register::parameter);
            let locals = (0..g.register_count).map(Register::local);
            for r in params.chain(locals).chain([Register::RECEIVER]) {
                if state.get(r).is_none() {
                    self.slots.set(r, POISON);
                }
            }
        }
        match state.acc {
            Some(v) => Ok(Some(self.word(n, v)?.boxed(&g.values))),
            None => Ok(None),
        }
    }

    /// T0 runs the instruction of `n`.
    fn t0(&mut self, n: NodeId) -> Result<T0, Error> {
        let acc = self.sync(n)?;
        self.host
            .step(self.g.node(n).bc, acc, &mut self.slots)
            .ok_or(Error::Host(n))
    }

    /// T0 goes on in this frame.
    fn gone(&self, bc: u32, acc: Option<u64>) -> Flow {
        Flow::End(End::Leave {
            bc,
            acc,
            frame: self.slots.clone(),
        })
    }

    fn has_shape(&mut self, n: NodeId, v: u64, ids: IdSet) -> Result<bool, Error> {
        if !self.g.values.is_cell(v) {
            return Ok(false);
        }
        let ids = self.g.ids_of(ids);
        self.host.has_shape(v, ids).ok_or(Error::Host(n))
    }

    fn field(&mut self, n: NodeId, object: u64, at: FieldAt) -> Result<u64, Error> {
        let (offset, far) = match at {
            FieldAt::Inside(o) => (o, false),
            FieldAt::Outside(o) => (o, true),
        };
        self.host.field(object, offset, far).ok_or(Error::Host(n))
    }

    /// The end of a store.
    fn stored(&mut self, n: NodeId, did: Stored) -> Result<Flow, Error> {
        match did {
            Stored::Done => Ok(Flow::Next),
            Stored::Leaves => self.leave(n),
            Stored::Slow => match self.t0(n)? {
                T0::Next(_) => Ok(Flow::Next),
                T0::At { bc, acc } => Ok(self.gone(bc, Some(acc))),
                T0::Gone => Ok(Flow::End(End::Gone)),
            },
        }
    }

    fn node(&mut self, n: NodeId) -> Result<Flow, Error> {
        let node = self.g.node(n);
        let values = self.g.values;
        if self.options.fail_guard.is_some() && self.options.fail_guard == self.exit[n.index()] {
            return self.leave(n);
        }
        let word = match node.op {
            Op::Phi => return Ok(Flow::Next),
            Op::Param(r) => Word::Tagged(match r.parameter_index() {
                Some(k) => *self
                    .entry
                    .params
                    .get(k as usize)
                    .ok_or(Error::Value(n, n))?,
                None => self.entry.receiver,
            }),
            Op::Const(v) => Word::Tagged(v),
            Op::ConstInt32(i) => Word::Int32(i),
            Op::ConstFloat64(b) => Word::Float64(f64::from_bits(b)),
            Op::UnitConst(i) => Word::Tagged(self.host.unit_const(i).ok_or(Error::Host(n))?),
            Op::SlotLoad(r) => Word::Tagged(self.slots.get(r).ok_or(Error::Slot(n, r))?),
            Op::FrameWord(w) => Word::Tagged(self.host.frame_word(w).ok_or(Error::Host(n))?),
            Op::CheckInt32 => {
                let v = self.tagged(n, 0)?;
                if !values.is_int32(v) {
                    return self.leave(n);
                }
                Word::Int32(v as u32 as i32)
            }
            Op::CheckNumber => match values.as_number(self.tagged(n, 0)?) {
                Some(d) => Word::Float64(d),
                None => return self.leave(n),
            },
            Op::CheckBool => {
                let v = self.tagged(n, 0)?;
                if v != values.true_ && v != values.false_ {
                    return self.leave(n);
                }
                Word::Bool(v == values.true_)
            }
            Op::CheckNotHole => {
                let v = self.tagged(n, 0)?;
                if v == values.hole {
                    return self.leave(n);
                }
                Word::Tagged(v)
            }
            Op::TruncateInt32 => {
                let d = values.as_number(self.tagged(n, 0)?);
                match d.and_then(truncate) {
                    Some(i) => Word::Int32(i),
                    None => return self.leave(n),
                }
            }
            Op::TruncateFloat64 => match truncate(self.float64(n, 0)?) {
                Some(i) => Word::Int32(i),
                None => return self.leave(n),
            },
            Op::CheckShape { cell, handler, .. } => {
                let v = self.tagged(n, 0)?;
                let (of, word) = self.g.word(cell).ok_or(Error::Value(n, n))?;
                let pass = values.is_cell(v)
                    && match of {
                        None => self.host.shape(v, word, handler),
                        Some(function) => self.host.shape_in(function, v, word, handler),
                    }
                    .ok_or(Error::Host(n))?;
                if !pass {
                    return self.leave(n);
                }
                Word::Tagged(v)
            }
            Op::CheckArray { kinds, writable } => {
                let v = self.tagged(n, 0)?;
                let info = if values.is_cell(v) {
                    self.host.array(v).ok_or(Error::Host(n))?
                } else {
                    None
                };
                let is_in = |i: &ArrayInfo| kinds.is_empty() || kinds.contains(i.kind);
                if !info.is_some_and(|i| is_in(&i) && !(writable && i.frozen)) {
                    return self.leave(n);
                }
                Word::Tagged(v)
            }
            Op::Int32(op) => {
                let (a, b) = (self.int32(n, 0)?, self.int32(n, 1)?);
                match op.eval(a, b) {
                    Some(i) => Word::Int32(i),
                    // The check that is gone would fail.
                    None if op.proven() => return Err(Error::Range(n)),
                    None if op == Int32Op::MulZero && a.checked_mul(b).is_none() => {
                        return Err(Error::Range(n));
                    }
                    None => return self.leave(n),
                }
            }
            Op::Float64(op) => Word::Float64(op.eval(self.float64(n, 0)?, self.float64(n, 1)?)),
            Op::Float64Neg => Word::Float64(-self.float64(n, 0)?),
            Op::Float64Fn(f) => Word::Float64(f.eval(self.float64(n, 0)?)),
            Op::Float64Call(f) => {
                let x = self.float64(n, 0)?;
                let y = if f.two() { self.float64(n, 1)? } else { 0.0 };
                Word::Float64(self.host.math(f, x, y).ok_or(Error::Host(n))?)
            }
            Op::Clz32 => Word::Int32(self.int32(n, 0)?.leading_zeros() as i32),
            Op::Float64ToInt32 => {
                let v = values.number(self.float64(n, 0)?);
                if !values.is_int32(v) {
                    return self.leave(n);
                }
                Word::Int32(v as u32 as i32)
            }
            Op::CheckIs(cell) => {
                let v = self.tagged(n, 0)?;
                if v != self.host.holder(cell).ok_or(Error::Host(n))? {
                    return self.leave(n);
                }
                Word::Tagged(v)
            }
            Op::Int32ToFloat64 => Word::Float64(f64::from(self.int32(n, 0)?)),
            // typed arrays (build/view.rs)
            Op::Uint32ToFloat64 => Word::Float64(f64::from(self.int32(n, 0)? as u32)),
            Op::ClampToUint8 => Word::Int32(clamp_to_uint8(self.float64(n, 0)?)),
            Op::CheckUint32 => match self.int32(n, 0)? {
                i @ 0.. => Word::Int32(i),
                _ => return self.leave(n),
            },
            Op::CheckIndex => {
                let (i, length) = (self.int32(n, 0)?, self.int32(n, 1)?);
                if !(0..length).contains(&i) {
                    return self.leave(n);
                }
                Word::Int32(i)
            }
            Op::CheckView(ty) => {
                let v = self.tagged(n, 0)?;
                let info = if values.is_cell(v) {
                    self.host.view(v).ok_or(Error::Host(n))?
                } else {
                    None
                };
                if !info.is_some_and(|x| ty.is_none() || x.ty == ty) {
                    return self.leave(n);
                }
                Word::Tagged(v)
            }
            Op::CheckGetter { cell, getter } => {
                let v = self.tagged(n, 0)?;
                let at = self.g.word(cell).ok_or(Error::Value(n, n))?;
                let pass =
                    values.is_cell(v) && self.host.getter(v, at, getter).ok_or(Error::Host(n))?;
                if !pass {
                    return self.leave(n);
                }
                Word::Tagged(v)
            }
            Op::ViewLength => {
                let info = self.host.view(self.tagged(n, 0)?).ok_or(Error::Host(n))?;
                Word::Int32(info.ok_or(Error::Host(n))?.length)
            }
            Op::ViewData => Word::Tagged(self.tagged(n, 0)?),
            Op::ViewSlice { .. } => Word::Tagged(self.tagged(n, 0)?),
            Op::CheckBound => {
                let (limit, length) = (self.int32(n, 0)?, self.int32(n, 1)?);
                if limit > length {
                    return self.leave(n);
                }
                return Ok(Flow::Next);
            }
            Op::CheckSlice => {
                let (base, limit, length) =
                    (self.int32(n, 0)?, self.int32(n, 1)?, self.int32(n, 2)?);
                if limit > 0 && (base < 0 || base > length || limit > length - base) {
                    return self.leave(n);
                }
                return Ok(Flow::Next);
            }
            Op::DivMagic => {
                let u = self.int32(n, 0)?;
                if u <= 0 {
                    return Err(Error::Range(n));
                }
                let u = u as u64;
                Word::Tagged((1u64 << 62).div_ceil(u))
            }
            Op::ModMagic => {
                let (j, u) = (self.int32(n, 0)?, self.int32(n, 1)?);
                if j < 0 || u <= 0 {
                    return Err(Error::Range(n));
                }
                Word::Int32(j % u)
            }
            Op::LoadView { ty, .. } => {
                let (v, i) = self.view_element(n, ty)?;
                let bits = self.host.view_get(v, i).ok_or(Error::Host(n))?;
                match ty.repr() {
                    Repr::Float64 => Word::Float64(ty.float64(bits)),
                    _ => Word::Int32(ty.int32(bits)),
                }
            }
            Op::StoreView { ty, .. } => {
                let (v, i) = self.view_element(n, ty)?;
                let bits = match ty.repr() {
                    Repr::Float64 => ty.bits_of(self.float64(n, 2)?),
                    _ => u64::from(self.int32(n, 2)? as u32),
                };
                self.host.view_set(v, i, bits).ok_or(Error::Host(n))?;
                return Ok(Flow::Next);
            }
            Op::CompareInt32(c) => Word::Bool(c.int32(self.int32(n, 0)?, self.int32(n, 1)?)),
            Op::CompareFloat64(c) => {
                Word::Bool(c.float64(self.float64(n, 0)?, self.float64(n, 1)?))
            }
            Op::IsTrue => Word::Bool(self.tagged(n, 0)? == values.true_),
            Op::IsFalse => Word::Bool(self.tagged(n, 0)? == values.false_),
            Op::Truthy => {
                let v = self.tagged(n, 0)?;
                let answer = if let Some(d) = values.as_number(v) {
                    d != 0.0 && !d.is_nan()
                } else if !values.is_cell(v) {
                    v == values.true_
                } else if let Some(len) = self.host.string_length(v).ok_or(Error::Host(n))? {
                    len != 0
                } else {
                    let digits = self.host.bigint_length(v).ok_or(Error::Host(n))?;
                    digits != Some(0)
                };
                Word::Bool(answer)
            }
            Op::ContextOf(cell) => {
                let v = self.host.holder(cell).ok_or(Error::Host(n))?;
                Word::Tagged(self.host.context_of(v).ok_or(Error::Host(n))?)
            }
            Op::Is(cell) => {
                let v = self.tagged(n, 0)?;
                Word::Bool(self.host.holder(cell).ok_or(Error::Host(n))? == v)
            }
            // Calls of functions that the unit names.
            Op::ConstOf(_) => return Err(Error::Host(n)),
            Op::FunctionContext => {
                let v = self.tagged(n, 0)?;
                Word::Tagged(self.host.context_of(v).ok_or(Error::Host(n))?)
            }
            Op::CheckTarget(function) | Op::IsTarget(function) => {
                let v = self.tagged(n, 0)?;
                let is = values.is_cell(v)
                    && self.host.is_function(v, function).ok_or(Error::Host(n))?;
                match node.op {
                    Op::IsTarget(_) => Word::Bool(is),
                    _ if is => Word::Tagged(v),
                    _ => return self.leave(n),
                }
            }
            Op::IsNullish => {
                let v = self.tagged(n, 0)?;
                Word::Bool(v == values.undefined || v == values.null)
            }
            Op::RefEqual => Word::Bool(self.tagged(n, 0)? == self.tagged(n, 1)?),
            Op::BoolNot => Word::Bool(!self.boolean(n, 0)?),
            Op::Float64ToBool => {
                let d = self.float64(n, 0)?;
                Word::Bool(d != 0.0 && !d.is_nan())
            }
            Op::BoxInt32 => Word::Tagged(values.int32(self.int32(n, 0)?)),
            Op::BoxFloat64 => Word::Tagged(values.number(self.float64(n, 0)?)),
            Op::BoxBool => Word::Tagged(values.boolean(self.boolean(n, 0)?)),
            Op::LoadField { offset } | Op::LoadSlotsField { offset } => {
                let far = matches!(node.op, Op::LoadSlotsField { .. });
                let v = self.host.field(self.tagged(n, 0)?, offset, far);
                Word::Tagged(v.ok_or(Error::Host(n))?)
            }
            Op::ArrayLength => {
                Word::Int32(self.host.length(self.tagged(n, 0)?).ok_or(Error::Host(n))?)
            }
            // The element ops read the array itself.
            Op::Elements { kinds } => {
                let a = self.tagged(n, 0)?;
                if !self.host.elements(a, kinds).ok_or(Error::Host(n))? {
                    return self.leave(n);
                }
                Word::Tagged(0)
            }
            Op::LoadElement { stores, inside, .. } => {
                let (a, i) = (self.tagged(n, 0)?, self.int32(n, 1)?);
                self.is_inside(n, inside, a, i)?;
                let info = self.host.array(a).ok_or(Error::Host(n))?;
                if !info.is_some_and(|x| takes(stores, x.kind)) {
                    return self.leave(n);
                }
                let v = self.host.element(a, i).ok_or(Error::Host(n))?;
                match (v, node.repr) {
                    (None, _) => return self.leave(n),
                    (Some(v), Repr::Float64) => match values.as_number(v) {
                        Some(d) => Word::Float64(d),
                        None => return self.leave(n),
                    },
                    (Some(v), Repr::Int32) => match values.is_int32(v) {
                        true => Word::Int32(v as i32),
                        false => return self.leave(n),
                    },
                    (Some(v), _) => Word::Tagged(v),
                }
            }
            Op::StoreElement { stores, inside, .. } => {
                let (a, i) = (self.tagged(n, 0)?, self.int32(n, 1)?);
                self.is_inside(n, inside, a, i)?;
                let v = self.input(n, 2)?.1.boxed(&values);
                let info = self.host.array(a).ok_or(Error::Host(n))?;
                if !info.is_some_and(|x| takes(stores, x.kind)) {
                    return self.leave(n);
                }
                let did = self.host.store(a, i, v).ok_or(Error::Host(n))?;
                return self.stored(n, did);
            }
            Op::CheckGrows => {
                let v = self.tagged(n, 0)?;
                if !self.host.grows(v).ok_or(Error::Host(n))? {
                    return self.leave(n);
                }
                Word::Tagged(v)
            }
            Op::GrowElement { stores } => {
                let (a, i) = (self.tagged(n, 0)?, self.int32(n, 1)?);
                let v = self.input(n, 2)?.1.boxed(&values);
                if !(0..1 << 30).contains(&i) {
                    return self.leave(n);
                }
                let did = self.host.grow(a, i, v, stores).ok_or(Error::Host(n))?;
                return self.stored(n, did);
            }
            Op::LoadContextSlot { depth, index } => {
                let c = self.tagged(n, 0)?;
                match self.host.context_slot(c, depth, index) {
                    Some(Some(v)) => Word::Tagged(v),
                    Some(None) => return self.leave(n),
                    None => return Err(Error::Host(n)),
                }
            }
            Op::StoreContextSlot {
                depth,
                index,
                barrier,
            } => {
                let (c, v) = (self.tagged(n, 0)?, self.input(n, 1)?.1.boxed(&values));
                let did = self.host.set_context_slot(c, (depth, index), v, barrier);
                return match did.ok_or(Error::Host(n))? {
                    Stored::Leaves => self.leave(n),
                    did => self.stored(n, did),
                };
            }
            Op::Realm(cell) => Word::Tagged(self.host.realm(cell).ok_or(Error::Host(n))?),
            Op::CheckShapes(ids) => {
                let v = self.tagged(n, 0)?;
                if !self.has_shape(n, v, ids)? {
                    return self.leave(n);
                }
                Word::Tagged(v)
            }
            Op::CheckValid { cell, holder } => {
                if !self.host.is_valid(cell).ok_or(Error::Host(n))? {
                    return self.leave(n);
                }
                if cell == holder {
                    // No node reads it.
                    Word::Tagged(POISON)
                } else {
                    Word::Tagged(self.host.holder(holder).ok_or(Error::Host(n))?)
                }
            }
            Op::CheckString => {
                let v = self.tagged(n, 0)?;
                let text = if values.is_cell(v) {
                    self.host.string_length(v).ok_or(Error::Host(n))?
                } else {
                    None
                };
                if text.is_none() {
                    return self.leave(n);
                }
                Word::Tagged(v)
            }
            // No node reads it.
            Op::IterResult => Word::Tagged(POISON),
            Op::CheckIter => {
                let v = self.tagged(n, 0)?;
                if !values.is_cell(v) || !self.host.is_iterator(v).ok_or(Error::Host(n))? {
                    return self.leave(n);
                }
                Word::Tagged(v)
            }
            Op::CheckObject => {
                let v = self.tagged(n, 0)?;
                if !values.is_cell(v) || !self.host.is_object(v).ok_or(Error::Host(n))? {
                    return self.leave(n);
                }
                Word::Tagged(v)
            }
            Op::CodeUnit => {
                let (v, i) = (self.tagged(n, 0)?, self.int32(n, 1)?);
                match self.host.code_unit(v, i).ok_or(Error::Host(n))? {
                    Some(unit) => Word::Int32(i32::from(unit)),
                    None => return self.leave(n),
                }
            }
            Op::StringLength => {
                let v = self.host.string_length(self.tagged(n, 0)?).flatten();
                Word::Int32(v.ok_or(Error::Host(n))?)
            }
            Op::CheckTag(number) => {
                let v = self.tagged(n, 0)?;
                if values.is_number(v) != number {
                    return self.leave(n);
                }
                Word::Tagged(v)
            }
            Op::LoadCases(list) => {
                let v = self.tagged(n, 0)?;
                let mut found = None;
                for c in self.g.cases_of(list) {
                    if self.has_shape(n, v, c.ids)? {
                        found = Some(c.get);
                        break;
                    }
                }
                let (cell, from) = match found {
                    None => return self.leave(n),
                    Some(Get::Own(at)) => (None, Some((v, at))),
                    Some(Get::Holder { holder, cell, at }) => {
                        let h = self.host.holder(holder).ok_or(Error::Host(n))?;
                        (Some(cell), Some((h, at)))
                    }
                    Some(Get::Missing { cell }) => (Some(cell), None),
                };
                if let Some(cell) = cell
                    && !self.host.is_valid(cell).ok_or(Error::Host(n))?
                {
                    return self.leave(n);
                }
                Word::Tagged(match from {
                    Some((object, at)) => self.field(n, object, at)?,
                    None => values.undefined,
                })
            }
            Op::StoreField { at, barrier } => {
                let (o, v) = (self.tagged(n, 0)?, self.input(n, 1)?.1.boxed(&values));
                let did = self.host.set_field(o, at, v, barrier);
                return self.stored(n, did.ok_or(Error::Host(n))?);
            }
            Op::StoreCases { cases, barrier } => {
                let (o, v) = (self.tagged(n, 0)?, self.input(n, 1)?.1.boxed(&values));
                for c in self.g.cases_of(cases) {
                    if let Get::Own(at) = c.get
                        && self.has_shape(n, o, c.ids)?
                    {
                        let did = self.host.set_field(o, at, v, barrier);
                        return self.stored(n, did.ok_or(Error::Host(n))?);
                    }
                }
                return self.leave(n);
            }
            Op::AddField { from, to, at, next } => {
                let (o, v) = (self.tagged(n, 0)?, self.input(n, 1)?.1.boxed(&values));
                let to_id = *self.g.ids_of(to).first().ok_or(Error::Value(n, n))?;
                if !self.has_shape(n, o, from)? {
                    // A check above it said so.
                    return Err(Error::Value(n, n));
                }
                let did = self.host.add_field(o, at, v, to_id).ok_or(Error::Host(n))?;
                let end = self.stored(n, did)?;
                let there = did != Stored::Slow || self.has_shape(n, o, to)?;
                let lost = did == Stored::Slow && self.options.lose_add;
                return Ok(match end {
                    Flow::Next if !there || lost => self.gone(next, None),
                    end => end,
                });
            }
            Op::NewObject {
                shape, capacity, ..
            } => {
                let id = *self.g.ids_of(shape).first().ok_or(Error::Value(n, n))?;
                let new = self.host.new_object(id, capacity);
                Word::Tagged(new.ok_or(Error::Host(n))?)
            }
            Op::InitField { at } => {
                let (o, v) = (self.tagged(n, 0)?, self.input(n, 1)?.1.boxed(&values));
                self.host.init_field(o, at, v).ok_or(Error::Host(n))?;
                return Ok(Flow::Next);
            }
            Op::CheckPrototype { offset, value } => {
                let v = self.tagged(n, 0)?;
                let want = self.host.holder(value).ok_or(Error::Host(n))?;
                return match self.host.prototype(v, offset) {
                    Some(have) if have == Some(want) => Ok(Flow::Next),
                    Some(_) => self.leave(n),
                    None => Err(Error::Host(n)),
                };
            }
            Op::CheckKnown(id) => {
                return match self.host.is_known(id) {
                    Some(true) => Ok(Flow::Next),
                    Some(false) => self.leave(n),
                    None => Err(Error::Host(n)),
                };
            }
            Op::Step { .. } | Op::CallAny => {
                let r = self.t0(n)?;
                if node.op.is_js_call() {
                    self.drop_homeless(n);
                }
                match r {
                    T0::Next(acc) => Word::Tagged(acc),
                    T0::At { bc, acc } => return Ok(self.gone(bc, Some(acc))),
                    T0::Gone => return Ok(Flow::End(End::Gone)),
                }
            }
            Op::StepBranch { .. } => {
                return match self.t0(n)? {
                    T0::Next(_) => Ok(Flow::To(0)),
                    T0::At { bc, acc } => match self.g.block(node.block).succs.get(1) {
                        Some(&s) if self.g.block(s).bc == bc => Ok(Flow::To(1)),
                        _ => Ok(self.gone(bc, Some(acc))),
                    },
                    T0::Gone => Ok(Flow::End(End::Gone)),
                };
            }
            Op::Poll { .. } => {
                return match self.host.poll(node.bc) {
                    Some(true) => Ok(Flow::Next),
                    Some(false) => Ok(Flow::End(End::Gone)),
                    None => Err(Error::Host(n)),
                };
            }
            // The host has the budget: carry a realistic 10,000-unit budget so ChunkEnd takes full chunks.
            Op::BudgetLoad => Word::Tagged(10_000),
            Op::BudgetStore | Op::ChunkStore => return Ok(Flow::Next),
            Op::BudgetPoll { .. } => match self.host.poll(node.bc) {
                Some(true) => Word::Tagged(10_000),
                Some(false) => return Ok(Flow::End(End::Gone)),
                None => return Err(Error::Host(n)),
            },
            Op::ChunkPoll { .. } => {
                let b = self.tagged(n, 0)? as i64;
                if b > 0 {
                    Word::Tagged(b as u64)
                } else {
                    match self.host.poll(node.bc) {
                        Some(true) => Word::Tagged(10_000),
                        Some(false) => return Ok(Flow::End(End::Gone)),
                        None => return Err(Error::Host(n)),
                    }
                }
            }
            Op::ChunkEnd => {
                let (i, limit, b) = (
                    self.int32(n, 0)?,
                    self.int32(n, 1)?,
                    self.tagged(n, 2)? as i64,
                );
                let rem = i64::from(limit) - i64::from(i);
                let take = if rem <= 0 {
                    0
                } else if b <= 0 {
                    1
                } else {
                    rem.min(b).min(4096)
                };
                Word::Int32((i64::from(i) + take) as i32)
            }
            Op::ChunkBudget => {
                let (i, end, b) = (
                    self.int32(n, 0)?,
                    self.int32(n, 1)?,
                    self.tagged(n, 2)? as i64,
                );
                Word::Tagged((b - (i64::from(end) - i64::from(i))) as u64)
            }
            Op::ChunkBase => {
                let (i, b) = (self.int32(n, 0)?, self.tagged(n, 1)? as i64);
                Word::Tagged(b.wrapping_add(i64::from(i)) as u64)
            }
            Op::StorePackedDouble => {
                let (a, i) = (self.tagged(n, 0)?, self.int32(n, 1)?);
                self.is_inside(n, true, a, i)?;
                let v = Word::Float64(self.float64(n, 2)?).boxed(&values);
                let did = self.host.store(a, i, v).ok_or(Error::Host(n))?;
                return self.stored(n, did);
            }
            Op::Jump => return Ok(Flow::To(0)),
            Op::Branch => return Ok(Flow::To(usize::from(!self.boolean(n, 0)?))),
            Op::Return => return Ok(Flow::End(End::Return(self.tagged(n, 0)?))),
            Op::Exit => return self.leave(n),
            Op::LeaveT0 => {
                let acc = self.sync(n)?;
                return Ok(self.gone(node.bc, acc));
            }
        };
        if word.repr() != node.repr {
            return Err(Error::Value(n, n));
        }
        self.words[n.index()] = Some(word);
        Ok(Flow::Next)
    }

    /// Only a constant and a value with a home are there after a JS call (rule V5).
    fn drop_homeless(&mut self, n: NodeId) {
        let g = self.g;
        let Some(state) = g.frame_of(n) else { return };
        let homes: Vec<_> = state.regs.iter().map(|&(_, v)| g.js(v)).collect();
        for i in 0..self.words.len() {
            let v = NodeId::at(i);
            if g.const_value(v).is_none() && !homes.contains(&g.js(v)) {
                self.words[i] = None;
            }
        }
    }
}

/// The address of no cell: a table call that reads it gives a wrong result, which a test sees.
pub const POISON: u64 = 0x0000_0BAD_0BAD_0BA8;

/// ToInt32 by the integer part, if that fits 64 bits and is not -2^63 ([`Op::TruncateFloat64`]).
fn truncate(d: f64) -> Option<i32> {
    // The cast rounds to zero, gives 0 for a NaN and stops at the two ends.
    let i = d as i64;
    (!d.is_nan() && i != i64::MIN && i != i64::MAX).then_some(i as i32)
}

/// True if an elements cell of kind `kind` has a form of `stores`.
fn takes(stores: Stores, kind: ElementsKind) -> bool {
    match Stores::of(ElementsKindSet::of(kind)) {
        Some(form) => stores == Stores::Both || stores == form,
        None => false,
    }
}

/// True if the two Values are one JS value: the same bits, or the same number (5.0 as a double Value
/// is the int32 5).
pub fn same_js(values: &ValueBits, a: u64, b: u64) -> bool {
    a == b
        || match (values.as_number(a), values.as_number(b)) {
            (Some(x), Some(y)) => values.number(x) == values.number(y),
            _ => false,
        }
}

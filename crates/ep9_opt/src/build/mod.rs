//! Bytecode to graph: one round over the compiled blocks of the [`Cfg`], or two (`learn.rs`).
//!
//! ```text
//!  flow.rs   the blocks of the graph, with the split edges and the pre-headers
//!  for each bytecode block, in offset order:
//!     entry Env: the one of its predecessor, or a merge with phis (flow.rs)
//!     for each instruction: family(op) ──> its file
//!          facts say typed, slot not exited, policy Deopt ──> guards + typed nodes
//!          else ─────────────────────────────────────────────> step.rs, call.rs: the generic form
//!     terminator ; edge blocks
//!  then: phi inputs ; pass::forms (phis that are one value, boxes) ; Graph::settle
//! ```
//!
//! | File | Opcodes | Typed when |
//! |---|---|---|
//! | `num.rs` | arithmetic, bit operations, `Inc`, `Dec`, `Negate`, `ToNumber`, `ToNumeric` | the BinaryOp bits are in int32 and number, or the inputs are numbers for certain |
//! | `cmp.rs` | compares, `TestNull` and its family, `ToBoolean`, the `JumpIf` opcodes, `LogicalNot` | the CompareOp bits, or the type of the input; a test of a value for `true` needs neither |
//! | `elem.rs` | `GetKeyedProperty`, `SetKeyedProperty` | index keys, an Array, kinds with a fast form, no miss seen |
//! | `field.rs` | `GetNamedProperty` and its `Star` form | the `length` of an array; with no live ids: 1 shape, a field |
//! | `prop.rs` | the named loads, `SetNamedProperty`, `DefineNamedOwnProperty` | with live ids: at most 4 shapes; a field, a prototype field, a missing property, an added field, the `length` of a string |
//! | `global.rs` | `LdaGlobal`, its form for `typeof`, `StaGlobal` | with live ids: 1 binding |
//! | `ctx.rs` | the context slot loads, `ThrowReferenceErrorIfHole` | depth at most 2 |
//! | `call.rs` | the calls of `call_any`, the leaves | with live ids: 1 callee, a function of `Math`, `parseInt` or a small one; a method of objects with up to 4 shapes whose functions are all small |
//! | `step.rs` | all others, and every instruction with no typed form | - |
//!
//! | File | Holds |
//! |---|---|
//! | `env.rs` | what each register holds |
//! | `memo.rs` | the nodes that can be used again |
//! | `flow.rs` | blocks, edges, merges, loops |
//! | `learn.rs` | the forms of the loop phis, for a second round |
//! | `leaf.rs` | the body of a small function in place of its call |
//!
//! | Rule | Text |
//! |---|---|
//! | B1 | One state for each instruction: the first guard of an instruction makes it ([`Env::state`]), and the others share it. It is made before the instruction changes the [`Env`] |
//! | B2 | An instruction makes all its guards before its effect, and changes the [`Env`] last |
//! | B3 | A fact of a slot in `exited` is no fact. Neither is one whose policy is not `Deopt` ([`Builder::fact`]) |
//! | B4 | "int32" on a slot can mean "never ran" (the exporter adds it). The guard may then leave once; the slot becomes an exited slot |
//! | B5 | The builder gives the graph the shape of rules G2 to G5: it splits critical edges, and makes a pre-header for each loop, also when the header is the first block. It gives each loop header its entry state (rule G7): the live registers at the offset of the header, with the phis |
//! | B6 | Rules C1 to C4 of the [`Cfg`] say which registers a state has. A handler block is never built |
//! | B7 | The [`Env`] holds the value as the instruction made it. A use asks for a form of it ([`Builder::int32`], [`Builder::number`], [`Builder::tagged`]), and a state names the narrowest form that is known ([`Builder::form`]), so that one form is live and not two |
//! | B8 | No guard that leaves for certain: an input whose type is no number makes the arithmetic generic, whatever the facts say |

pub mod call;
pub mod cmp;
pub mod ctx;
pub mod elem;
pub mod env;
pub mod field;
pub mod flow;
pub mod global;
pub mod iter;
pub mod leaf;
pub mod learn;
mod make;
pub mod memo;
pub mod num;
pub mod prop;
pub mod step;
pub mod view;

use ep9_bytecode::{Constant, Instruction, Opcode, Register};
use ep9_facts::{FactSource, RecordFlags, SlotFacts};

use crate::cfg::Cfg;
use crate::effects::Fallback;
use crate::ir::{
    BlockId, FrameId, FrameState, FrameWord, Graph, Guard, NodeId, Op, Repr, ShapeSpan, Ty,
};
use crate::request::{CompileRequest, Policy, Refusal};
use env::Env;
use flow::Flow;
use learn::Hint;
use memo::Memo;

/// The state of the builder at one instruction. The family files get it.
pub struct Builder<'a> {
    /// The request.
    pub req: &'a CompileRequest<'a>,
    /// The bytecode blocks and the liveness.
    pub cfg: &'a Cfg,
    /// The graph so far.
    pub g: Graph,
    /// The frame before the instruction. The family file changes it last.
    pub env: Env,
    /// The block that gets the nodes.
    pub block: BlockId,
    /// The instruction, as an index of [`Cfg::insns`].
    pub at: usize,
    /// The state before the instruction, if a guard or a safepoint of it made one.
    pub state: Option<FrameId>,
    /// The nodes that can be used again here.
    pub memo: Memo,
    /// True when the block has its terminator.
    pub ended: bool,
    /// The run of [`Graph::shapes`] for each [`Graph::cells`] word that a check names.
    shapes: Vec<(usize, ShapeSpan)>,
    /// The blocks and the edges.
    flow: Flow,
    /// What round 1 said about the loop phis.
    hints: &'a [Hint],
    /// The call that the builder builds a body for; `None` for the function of the request.
    body: Option<leaf::Body>,
    /// The blocks of the bodies (rule W6 of `flow.rs`).
    after: Vec<leaf::After>,
    /// The bodies so far (rule T10 of `leaf.rs`).
    work: leaf::Work,
    /// The stores of a body that are in no block yet (rule T2 of `leaf.rs`).
    late: Vec<NodeId>,
    /// The loads of fields that had int32 values only (rule L9 of `prop.rs`), sorted.
    ints: Vec<NodeId>,
    /// The last step of an iterator whose result object is not made.
    iter: Option<iter::Iter>,
    /// The object of the constructor whose body is built (`make.rs`).
    made: Option<make::Made>,
    /// Each way through the bodies around this one comes to it.
    sure: bool,
}

/// What a family file did with an instruction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Done {
    /// It made the typed nodes and changed the frame.
    Typed,
    /// It made nothing: the instruction takes its generic form.
    Generic,
}

/// The file of an opcode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    /// This file: a constant or a move. It changes the frame and makes at most a constant.
    Move,
    /// `num.rs`.
    Num,
    /// `cmp.rs`.
    Cmp,
    /// `elem.rs` and `view.rs`.
    Elem,
    /// `field.rs` and `prop.rs`.
    Field,
    /// `global.rs`.
    Global,
    /// `ctx.rs`.
    Ctx,
    /// `call.rs`.
    Call,
    /// This file: `Jump`, `JumpLoop`, `Return`.
    Control,
    /// `step.rs`.
    Step,
}

/// The file of `op`. An opcode with no row here takes its generic form.
pub const fn family(op: Opcode) -> Family {
    use Opcode as O;
    match op {
        O::LdaZero
        | O::LdaSmi
        | O::LdaUndefined
        | O::LdaNull
        | O::LdaTheHole
        | O::LdaTrue
        | O::LdaFalse
        | O::LdaConstant
        | O::Ldar
        | O::Star
        | O::Mov
        | O::LdaCurrentFunction
        | O::LdaNewTarget
        | O::LdaCurrentContext => Family::Move,
        O::Add
        | O::Sub
        | O::Mul
        | O::Div
        | O::Mod
        | O::Exp
        | O::ExpSmi
        | O::BitwiseOr
        | O::BitwiseXor
        | O::BitwiseAnd
        | O::ShiftLeft
        | O::ShiftRight
        | O::ShiftRightLogical
        | O::AddSmi
        | O::SubSmi
        | O::MulSmi
        | O::DivSmi
        | O::ModSmi
        | O::BitwiseOrSmi
        | O::BitwiseXorSmi
        | O::BitwiseAndSmi
        | O::ShiftLeftSmi
        | O::ShiftRightSmi
        | O::ShiftRightLogicalSmi
        | O::Inc
        | O::Dec
        | O::Negate
        | O::BitwiseNot
        | O::ToNumber
        | O::ToNumeric => Family::Num,
        O::TestEqual
        | O::TestEqualStrict
        | O::TestLessThan
        | O::TestGreaterThan
        | O::TestLessThanOrEqual
        | O::TestGreaterThanOrEqual
        | O::TestReferenceEqual
        | O::TestNull
        | O::TestUndefined
        | O::TestUndetectable
        | O::LogicalNot
        | O::ToBoolean
        | O::ToBooleanLogicalNot
        | O::JumpIfTrue
        | O::JumpIfFalse
        | O::JumpIfNull
        | O::JumpIfNotNull
        | O::JumpIfUndefined
        | O::JumpIfNotUndefined
        | O::JumpIfUndefinedOrNull
        | O::JumpIfToBooleanTrue
        | O::JumpIfToBooleanFalse
        | O::JumpIfJSReceiver => Family::Cmp,
        O::GetKeyedProperty | O::SetKeyedProperty => Family::Elem,
        O::GetNamedProperty
        | O::GetNamedPropertyStar
        | O::SetNamedProperty
        | O::DefineNamedOwnProperty => Family::Field,
        O::LdaGlobal | O::LdaGlobalInsideTypeof | O::StaGlobal => Family::Global,
        O::LdaContextSlot
        | O::LdaImmutableContextSlot
        | O::LdaCurrentContextSlot
        | O::LdaImmutableCurrentContextSlot
        | O::LdaCurrentContextSlotStar
        | O::LdaContextSlotStar
        | O::StaContextSlot
        | O::StaCurrentContextSlot
        | O::ThrowReferenceErrorIfHole => Family::Ctx,
        O::Jump | O::JumpLoop | O::Return | O::SwitchOnSmi => Family::Control,
        _ => match crate::effects::row(op).fallback {
            crate::effects::Fallback::Call | crate::effects::Fallback::Leave => Family::Call,
            _ => Family::Step,
        },
    }
}

impl<'a> Builder<'a> {
    /// The instruction with its operands.
    pub fn insn(&self) -> Result<Instruction<'a>, Refusal> {
        crate::cfg::decode(self.req, self.cfg.insns[self.at].offset)
    }

    /// The offset of the instruction that the nodes are for: in a body it is that of the call (rule T2 of
    /// `leaf.rs`).
    pub fn bc(&self) -> u32 {
        match &self.body {
            Some(body) => body.bc,
            None => self.cfg.insns[self.at].offset,
        }
    }

    /// The fact of the feedback slot `slot`, with the guard that a check on it has (rule B3).
    ///
    /// `None`: the slot had speculation exits, the snapshot has no record, a record says that the
    /// site exited, or the policy of the source is not to leave.
    pub fn fact(&self, slot: u32) -> Option<(&'a SlotFacts, Guard)> {
        let guard = self.guard_at(slot)?;
        Some((self.req.facts.get(self.req.function, slot)?, guard))
    }

    /// The guard of a check at `slot`, which may have no record; `None` as for [`Builder::fact`].
    pub fn guard_at(&self, slot: u32) -> Option<Guard> {
        if self.req.exited.binary_search(&slot).is_ok() {
            return None;
        }
        let facts = self.req.facts;
        let source: FactSource = facts.header().source;
        if self.req.guards.policy(source) != Policy::Deopt {
            return None;
        }
        let meta = facts.meta(self.req.function, slot);
        if meta.is_some_and(|m| m.flags.contains(RecordFlags::EXITED)) {
            return None;
        }
        // Rule T9 of `leaf.rs`.
        let slot = self.body.as_ref().map_or(slot, |b| b.slot);
        Some(Guard::deopt(source, Some(slot)))
    }

    /// The guard of a check that no feedback is behind; `None` when the policy is not to leave.
    pub fn no_fact(&self) -> Option<Guard> {
        let slot = self.body.as_ref().map(|b| b.slot);
        (self.req.guards.runtime == Policy::Deopt).then(|| Guard::deopt(FactSource::Runtime, slot))
    }

    /// The state before the instruction: made once (rule B1).
    pub fn state(&mut self) -> Result<FrameId, Refusal> {
        if let Some(f) = self.state {
            return Ok(f);
        }
        let state = self.current_state()?;
        let f = self.g.add_frame(state);
        self.state = Some(f);
        Ok(f)
    }

    /// The state before the instruction, with the forms of rule B7.
    fn current_state(&self) -> Result<FrameState, Refusal> {
        self.around(self.own_state()?)
    }

    /// The same for the function that the instruction is of, without the frames around a body.
    fn own_state(&self) -> Result<FrameState, Refusal> {
        let mut state = self.env.state(self.cfg, self.at)?;
        for (_, v) in &mut state.regs {
            *v = self.state_form(*v);
        }
        state.acc = state.acc.map(|v| self.state_form(v));
        // Rule I1 of `iter.rs`: nothing can have the object that is not made.
        let not_made = |v: NodeId| self.g.node(v).op == Op::IterResult;
        if state.acc.is_some_and(not_made) || state.regs.iter().any(|r| not_made(r.1)) {
            return Err(Refusal::Bytecode(self.bc()));
        }
        Ok(state)
    }

    /// The current context. That of a body is the one of its function (rule T4 of `leaf.rs`); `None` if no
    /// row names the function.
    pub fn context(&mut self) -> Option<NodeId> {
        Some(match self.body.as_ref().map(|b| b.callee) {
            Some(callee) => match callee? {
                leaf::Named::Cell(cell) => self.op(Op::ContextOf(cell), &[]),
                leaf::Named::Value(v) => self.op(Op::FunctionContext, &[v]),
                leaf::Named::New(cell, _) => self.op(Op::ContextOf(cell), &[]),
            },
            None => self.op(Op::FrameWord(FrameWord::Context), &[]),
        })
    }

    // ---- registers ----

    /// The accumulator.
    pub fn acc(&self) -> Result<NodeId, Refusal> {
        self.env.acc.ok_or(Refusal::Bytecode(self.bc()))
    }

    /// The value of `r`.
    pub fn reg(&self, r: Register) -> Result<NodeId, Refusal> {
        self.env
            .get(self.cfg, r)
            .ok_or(Refusal::Bytecode(self.bc()))
    }

    /// `r` = `v`.
    pub fn set(&mut self, r: Register, v: NodeId) -> Result<(), Refusal> {
        if self.env.set(self.cfg, r, v) {
            Ok(())
        } else {
            Err(Refusal::Bytecode(self.bc()))
        }
    }

    // ---- nodes ----

    /// A node with no guard: the one that is there, or a new one.
    pub fn op(&mut self, op: Op, ins: &[NodeId]) -> NodeId {
        if let Some(n) = self.memo.find(&self.g, op, ins) {
            return n;
        }
        self.see(op, ins.first().copied());
        let bc = self.bc();
        let n = self.g.push(self.block, bc, op, ins);
        // Rule R4 of `memo.rs`.
        if !matches!(op, Op::FrameWord(_) | Op::UnitConst(_)) {
            self.memo.add(&self.g, op, ins, n);
        }
        n
    }

    /// A check that leaves with the state before the instruction: the one that is there, or a new
    /// one.
    pub fn check(&mut self, op: Op, ins: &[NodeId], guard: Guard) -> Result<NodeId, Refusal> {
        if let Some(n) = self.memo.find(&self.g, op, ins) {
            return Ok(n);
        }
        self.see(op, ins.first().copied());
        let state = self.state()?;
        let bc = self.bc();
        let n = self.g.push_guard(self.block, bc, op, ins, state, guard);
        self.memo.add(&self.g, op, ins, n);
        Ok(n)
    }

    /// The immediate Value `v`.
    pub fn constant(&mut self, v: u64) -> NodeId {
        self.op(Op::Const(v), &[])
    }

    /// The int32 `i`.
    pub fn int(&mut self, i: i32) -> NodeId {
        self.op(Op::ConstInt32(i), &[])
    }

    /// A boolean as a Value.
    pub fn boolean(&mut self, b: bool) -> NodeId {
        self.constant(self.g.values.boolean(b))
    }

    // ---- forms ----

    /// The type of `v`.
    pub fn ty(&self, v: NodeId) -> Ty {
        self.g.node(v).ty
    }

    /// The narrowest form of `v` that is known here (rule B7): its int32, its double, its boolean, or
    /// `v`.
    pub fn form(&self, v: NodeId) -> NodeId {
        flow::form(&self.g, &self.memo, v)
    }

    /// The form of `v` in a state: the one that the instructions below use too.
    fn state_form(&self, v: NodeId) -> NodeId {
        let form = self.form(v);
        if self.g.node(form).repr != Repr::Tagged {
            return form;
        }
        elem::checked_array(&self.g, &self.memo, v, false)
            .or_else(|| self.memo.object(&self.g, v))
            .unwrap_or(form)
    }

    /// `v` as a Value.
    pub fn tagged(&mut self, v: NodeId) -> NodeId {
        let n = self.g.node(v);
        if n.repr == Repr::Tagged {
            return v;
        }
        if let Some(bits) = self.g.const_value(v) {
            return self.constant(bits);
        }
        // The Value that was checked is the same JS value.
        let mut from = v;
        while self.g.node(from).op.same_js_value() {
            from = self.g.node(from).ins[0];
            if self.g.node(from).repr == Repr::Tagged {
                return from;
            }
        }
        match self.g.node(v).repr {
            Repr::Int32 => self.op(Op::BoxInt32, &[v]),
            Repr::Bool => self.op(Op::BoxBool, &[v]),
            _ => self.op(Op::BoxFloat64, &[v]),
        }
    }

    /// `v` as an int32: a check, if it is not one for certain.
    pub fn int32(&mut self, v: NodeId, guard: Guard) -> Result<NodeId, Refusal> {
        let v = self.form(v);
        if let Some(i) = self.known_int32(v) {
            return Ok(i);
        }
        if self.g.node(v).repr == Repr::Float64 {
            return self.check(Op::Float64ToInt32, &[v], guard);
        }
        let v = self.tagged(v);
        self.check(Op::CheckInt32, &[v], guard)
    }

    /// `v` as a double: a check, if it is no number for certain.
    pub fn number(&mut self, v: NodeId, guard: Guard) -> Result<NodeId, Refusal> {
        let v = self.form(v);
        if let Some(d) = self.known_number(v) {
            return Ok(d);
        }
        let v = self.tagged(v);
        self.check(Op::CheckNumber, &[v], guard)
    }

    /// ToInt32 of `v`: a check, if it is no int32 for certain.
    pub fn truncated(&mut self, v: NodeId, guard: Guard) -> Result<NodeId, Refusal> {
        let v = self.form(v);
        if let Some(i) = self.known_int32(v) {
            return Ok(i);
        }
        if self.g.node(v).repr == Repr::Float64 {
            return self.check(Op::TruncateFloat64, &[v], guard);
        }
        let v = self.tagged(v);
        self.check(Op::TruncateInt32, &[v], guard)
    }

    /// `v` as an int32 with no check, if it is one for certain.
    pub fn known_int32(&mut self, v: NodeId) -> Option<NodeId> {
        let v = self.form(v);
        let node = self.g.node(v);
        match (node.op, node.repr) {
            (_, Repr::Int32) => Some(v),
            (Op::Int32ToFloat64, _) => node.ins.first().copied(),
            _ => {
                let bits = self.g.const_value(v)?;
                let is = self.g.values.is_int32(bits);
                is.then(|| self.int(bits as u32 as i32))
            }
        }
    }

    /// `v` as a double with no check, if it is a number for certain.
    pub fn known_number(&mut self, v: NodeId) -> Option<NodeId> {
        let v = self.form(v);
        if let Some(bits) = self.g.const_value(v) {
            let d = self.g.values.as_number(bits)?;
            return Some(self.op(Op::ConstFloat64(d.to_bits()), &[]));
        }
        match self.g.node(v).repr {
            Repr::Float64 => Some(v),
            Repr::Int32 => Some(self.op(Op::Int32ToFloat64, &[v])),
            _ => None,
        }
    }
}

/// The graph of the function of `req`.
///
/// The graph passes `ir::verify`. Its phis are `Tagged` (`pass::repr` gives them better forms), and
/// it has the types of [`Graph::settle`].
pub fn build(req: &CompileRequest<'_>, cfg: &Cfg) -> Result<Graph, Refusal> {
    let first = round(req, cfg, &[])?;
    let hints = learn::learn(&first);
    if hints.is_empty() {
        return Ok(first);
    }
    // Rule N3 of `learn.rs`.
    Ok(round(req, cfg, &hints).unwrap_or(first))
}

/// One round.
fn round(req: &CompileRequest<'_>, cfg: &Cfg, hints: &[Hint]) -> Result<Graph, Refusal> {
    let mut b = Builder::start(req, cfg, hints)?;
    for (i, block) in cfg.blocks.iter().enumerate() {
        if !b.open(i)? {
            continue;
        }
        for at in block.insns.clone() {
            b.at = at;
            b.state = None;
            b.instruction()?;
        }
        if !b.ended {
            b.jump(0)?;
        }
    }
    b.finish()
}

impl Builder<'_> {
    /// Builds the instruction `at`.
    fn instruction(&mut self) -> Result<(), Refusal> {
        let x = self.cfg.insns[self.at];
        let done = if x.fallback == Fallback::Leave {
            Done::Generic
        } else {
            match family(x.opcode) {
                Family::Move => self.moves()?,
                Family::Num => num::build(self)?,
                Family::Cmp => cmp::build(self)?,
                Family::Elem => elem::build(self)?,
                Family::Field => field::build(self)?,
                Family::Global => global::build(self)?,
                Family::Ctx => ctx::build(self)?,
                Family::Control => self.control()?,
                Family::Step => make::initializer(self)?,
                Family::Call => Done::Generic,
            }
        };
        if done == Done::Typed {
            return Ok(());
        }
        match x.fallback {
            Fallback::Call => call::build(self),
            _ if self.in_leaf() || self.in_body() && x.opcode == Opcode::Throw => {
                return self.end_of_path();
            }
            Fallback::Leave | Fallback::Switch => call::build(self),
            _ => step::build(self),
        }
        .map(|_| ())
    }

    /// Rule T11 of `leaf.rs`: the path of a body ends with an exit at a `throw`. Any other instruction with
    /// no typed form is in no body.
    fn end_of_path(&mut self) -> Result<(), Refusal> {
        let throw = self.cfg.insns[self.at].opcode == Opcode::Throw;
        let guard = self.no_fact().filter(|_| throw);
        let guard = guard.ok_or(Refusal::Bytecode(self.bc()))?;
        let (block, bc, state) = (self.block, self.bc(), self.state()?);
        self.g.push_guard(block, bc, Op::Exit, &[], state, guard);
        self.ended = true;
        Ok(())
    }

    /// The constants and the moves.
    fn moves(&mut self) -> Result<Done, Refusal> {
        use Opcode as O;
        let insn = self.insn()?;
        let values = self.g.values;
        let v = match insn.opcode {
            O::LdaZero => self.int(0),
            O::LdaSmi => self.int(insn.signed(0)),
            O::LdaUndefined => self.constant(values.undefined),
            O::LdaNull => self.constant(values.null),
            O::LdaTheHole => self.constant(values.hole),
            O::LdaTrue => self.constant(values.true_),
            O::LdaFalse => self.constant(values.false_),
            O::LdaConstant => {
                let k = insn.unsigned(0);
                match self.req.constants.get(k as usize) {
                    Some(Constant::Number(bits)) => {
                        // The one Value of the number says which constant it is.
                        let v = values.number(bits.value());
                        if values.is_int32(v) {
                            self.int(v as u32 as i32)
                        } else {
                            let d = values.as_number(v).unwrap_or(f64::NAN);
                            self.op(Op::ConstFloat64(d.to_bits()), &[])
                        }
                    }
                    Some(Constant::String(_) | Constant::BigInt(_)) => {
                        match self.body.as_ref().map(|b| b.function) {
                            None => self.op(Op::UnitConst(k), &[]),
                            Some(Some(f)) if !self.in_leaf() => self.op(Op::ConstOf(k), &[f]),
                            _ => return Ok(Done::Generic),
                        }
                    }
                    _ => return Ok(Done::Generic),
                }
            }
            O::LdaCurrentFunction => match self.body.as_ref().and_then(|b| b.function) {
                Some(v) => v,
                _ => self.op(Op::FrameWord(FrameWord::Callee), &[]),
            },
            O::LdaNewTarget => match self.body.as_ref().and_then(|b| b.callee) {
                Some(leaf::Named::New(_, v)) => v,
                // A body with a frame is one of a call.
                _ if self.in_body() && !self.in_leaf() => self.constant(values.undefined),
                _ => self.op(Op::FrameWord(FrameWord::NewTarget), &[]),
            },
            O::LdaCurrentContext => match self.context() {
                Some(v) => v,
                None => return Ok(Done::Generic),
            },
            O::Ldar => self.reg(insn.register(0))?,
            O::Star => {
                let v = self.acc()?;
                self.set(insn.register(0), v)?;
                return Ok(Done::Typed);
            }
            O::Mov => {
                let v = self.reg(insn.register(0))?;
                self.set(insn.register(1), v)?;
                return Ok(Done::Typed);
            }
            _ => return Ok(Done::Generic),
        };
        self.env.acc = Some(v);
        Ok(Done::Typed)
    }

    /// `Jump`, `JumpLoop`, `Return`.
    fn control(&mut self) -> Result<Done, Refusal> {
        let insn = self.insn()?;
        match insn.opcode {
            Opcode::Jump => self.jump(0)?,
            Opcode::SwitchOnSmi => return self.switch(),
            Opcode::JumpLoop => {
                let state = self.state()?;
                let op = Op::Poll {
                    slot: insn.unsigned(2),
                };
                let bc = self.bc();
                self.g.push_safepoint(self.block, bc, op, &[], state);
                self.jump(0)?;
            }
            _ => {
                let v = self.acc()?;
                self.ended = true;
                if let Some(body) = &mut self.body {
                    body.ends.push(leaf::End {
                        block: self.block,
                        value: v,
                        memo: self.memo.clone(),
                        late: core::mem::take(&mut self.late),
                    });
                    return Ok(Done::Typed);
                }
                let v = self.tagged(v);
                let bc = self.bc();
                self.g.push(self.block, bc, Op::Return, &[v]);
            }
        }
        Ok(Done::Typed)
    }
}

//! Graph and allocation to machine code, once for both CPUs, on top of [`Mach`].
//!
//! ```text
//!  text     entry seam, overflow test, spill area          seams.rs
//!           block 0 .. block n in order: for each node
//!              before moves ; sync ; op                    this file, moves.rs, memory.rs
//!           cold blocks in the order they were asked for:
//!              polls, slow arms of stores, full tests      this file, memory.rs
//!              step results that are 0                     seams.rs (leave, throw)
//!              the full native stack                       seams.rs
//!           exit stubs in guard order, those of the added
//!           fields, the shared exit                        exit.rs
//!           aarch64: the addresses of the live cells       Mach::finish
//!  deopt    1 record for each stub                         deopt_meta.rs
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | W1 | A safepoint writes `sync.unsynced(n)` to the frame slots first: each value from its place in `state`, boxed, with the scratch registers only |
//! | W2 | A table call that gives 0 means: the state is in the isolate. `Step`: the leave seam. `StepBranch`: if `out_fp` is this frame and `out_pc` is the bytecode address of successor 1, go there; else the leave seam. `CallAny`: the throw seam |
//! | W3 | A compare or a test whose one use is the `Branch` of its block, with only constants between and no move before the `Branch`, makes no boolean: it is a compare and branch. Its `out` in the allocation is then not written |
//! | W4 | `Branch` and `StepBranch` fall through to a successor that is the next block; `Jump` to the next block is no code |
//! | W5 | `TestControls::fail_guard = k`: guard k jumps to its stub with no test. `poison`: before a safepoint a bad Value goes to each frame slot that is not in the state and that the code does not rely on later (`lower/poison.rs`); after it, to each register that has no value |
//! | W6 | Text has no address: the relocations are `Local`, `Runtime`, `IcCell` and `HeapConst` |
//! | W7 | The code of a `CheckShape`, a `CheckArray` and the element ops follows the meaning in `ir::eval` and the layout facts. A bound test is one unsigned compare ([`Mach::br_index`]) |
//! | W8 | The stores of one safepoint are parallel, like moves (rule K7): a store must not write a slot that a later one still reads as a [`Loc::Home`]. [`moves::order`] orders them, and breaks a cycle (two locals that change places) with one more native slot. An exit record has no order: its reader reads every value before it writes one |
//! | W9 | The accumulator of a slow arm is read below the stores of rule W1. If its only place is the slot of a register that gets another value there, it goes to a native slot first |
//! | W10 | A jump back to a loop header that only tests is the code of the test once more: each value of the header is in the same place there. So a round has one jump that is taken |

mod call;
mod clean;
pub mod deopt_meta;
pub mod exit;
mod memory;
pub mod moves;
mod poison;
mod prop;
pub mod seams;
mod simd;
mod view;

use std::collections::BTreeSet;

use ep9_bytecode::Register;
use ep9_masm::{Arch, Label};

use crate::ir::eval::POISON;
use crate::ir::{
    BlockId, Cond, FrameWord, Graph, Int32Op, Mem, NodeId, Op, Repr, Safepoint, Site, StepEntry,
};
use crate::mach::a64::A64;
use crate::mach::x64::X64;
use crate::mach::{self, Bits, Fp, Gp, Mach, Machine, Place, RtArg, Src, Src64, This, machine};
use crate::pass::Passed;
use crate::product::Product;
use crate::regalloc::{Allocation, Loc, Move, NodeAlloc};
use crate::request::{CompileRequest, OptLayout, Refusal};

use exit::ExitSite;
use memory::Arm;
use moves::{Step, needs_slot, order};
use prop::Links;
use seams::{Seams, Way};

/// The code of `g`: the form of `req.arch` and one generic function over it. The caller fills
/// [`Product::stats`].
pub fn lower(
    req: &CompileRequest<'_>,
    g: &Graph,
    passed: &Passed,
    alloc: &Allocation,
) -> Result<Product, Refusal> {
    match req.arch {
        Arch::A64 => Lower::<A64>::run(req, g, passed, alloc),
        Arch::X64 => Lower::<X64>::run(req, g, passed, alloc),
    }
}

/// A block that the hot path does not run through. `back` is where it goes on.
#[derive(Clone, Copy, Debug)]
enum Cold {
    /// The step at this offset gave 0.
    Zero { label: Label, off: u32 },
    /// The `StepBranch` gave 0: rule W2.
    Jumped { label: Label, n: NodeId },
    /// The call at this offset threw.
    Throw { label: Label, off: u32 },
    /// The budget is gone.
    Poll {
        label: Label,
        n: NodeId,
        back: Label,
    },
    /// The direct call `n` goes the way of the other calls: from `spent` it gives its budget unit back first.
    Site {
        slow: Label,
        spent: Label,
        back: Label,
        n: NodeId,
    },
    /// The added field in a body with a frame whose step gave another shape: T0 goes on in that frame.
    Lost { label: Label, n: NodeId },
    /// The check of a self-call target when `a != fp[callee]` (rare: second closure of same function).
    SelfTarget {
        label: Label,
        back: Label,
        n: NodeId,
        cell: bool,
    },
    /// An arm of a load or a store.
    Memory { label: Label, arm: Arm },
}

struct Lower<'a, M> {
    m: M,
    req: &'a CompileRequest<'a>,
    l: &'a OptLayout,
    g: &'a Graph,
    passed: &'a Passed,
    alloc: &'a Allocation,
    machine: &'static Machine,
    seams: Seams<'a>,
    blocks: Vec<Label>,
    sites: Vec<ExitSite>,
    /// The added fields whose slow arm can go on in T0, with the labels of their stubs.
    lost: Vec<ExitSite>,
    /// The label of the stub of each guard.
    exits: Vec<Option<Label>>,
    /// How often each value is read, by nodes and by states.
    reads: Vec<u32>,
    /// The int32 nodes with a high half of 0 (`clean.rs`).
    clean: Vec<bool>,
    /// Rule W5: the slots that each safepoint fills. Empty with no poison.
    free: Vec<Vec<Register>>,
    /// The slow arm of each store that has one, with the way back.
    slow: Vec<Option<Label>>,
    cold: Vec<Cold>,
    /// The native slot of [`acc_slot`].
    old_acc: Place,
    /// The code reads the data register.
    data: bool,
    /// The feedback word of link 0: the live ids of the request are links ([`LiveIds`](crate::request::LiveIds), rule I9).
    links: Option<Links>,
    /// The links that the code reads.
    used: BTreeSet<u32>,
    /// Whether the function has no `Step`/`StepBranch` (so `FP_CONTEXT` never changes).
    fixed_ctx: bool,
    /// Depth-0 context checks already emitted: `(block, ctx_node, index)`.
    ctx_checked: Vec<(BlockId, NodeId, u32)>,
}

impl<'a, M: Mach> Lower<'a, M> {
    fn run(
        req: &'a CompileRequest<'a>,
        g: &'a Graph,
        passed: &'a Passed,
        alloc: &'a Allocation,
    ) -> Result<Product, Refusal> {
        let machine = machine(req.arch);
        let mut m = M::new(req.layout.values);
        let mut exits = vec![None; g.nodes.len()];
        let mut sites = Vec::new();
        for guard in g.guards() {
            let label = m.new_label();
            exits[guard.index()] = Some(label);
            sites.push(ExitSite { guard, label });
        }
        let mut reads = vec![0; g.nodes.len()];
        for v in g.order().flat_map(|n| g.uses(n)) {
            reads[v.index()] += 1;
        }
        let blocks = g.block_ids().map(|_| m.new_label()).collect();
        let text = m.new_label();
        let cycles = u32::from(extra_slot(g, passed, alloc));
        let extra = cycles + u32::from(acc_slot(g, passed, alloc));
        let mut this = Lower {
            m,
            req,
            l: req.layout,
            g,
            passed,
            alloc,
            machine,
            seams: Seams::new(req, machine, alloc.spills + extra),
            blocks,
            sites,
            lost: Vec::new(),
            exits,
            reads,
            free: if req.tests.poison {
                poison::free_slots(g, passed, alloc)
            } else {
                Vec::new()
            },
            clean: match req.arch {
                Arch::X64 => clean::clean(g),
                Arch::A64 => vec![false; g.nodes.len()],
            },
            slow: vec![None; g.nodes.len()],
            cold: Vec::new(),
            old_acc: Place::Spill(alloc.spills + cycles),
            data: false,
            links: Links::of(req),
            used: BTreeSet::new(),
            fixed_ctx: !g
                .order()
                .any(|n| matches!(g.node(n).op, Op::Step { .. } | Op::StepBranch { .. })),
            ctx_checked: Vec::new(),
        };
        this.m.bind(text)?;
        let shapes = |n| matches!(g.node(n).op, Op::CheckShape { .. } | Op::CheckGetter { .. });
        // The text of a construct reads its slot.
        let data = g.order().any(shapes)
            || g.sites.iter().any(|s| s.1.new.is_some())
            || (this.links.is_some() && g.order().any(|n| prop::has_link(g.node(n).op)));
        this.data = data;
        this.seams.enter(&mut this.m, data)?;
        for b in g.block_ids() {
            this.block(b)?;
        }
        // A cold block may ask for another one.
        let mut next = 0;
        while let Some(&c) = this.cold.get(next) {
            next += 1;
            this.cold_block(c)?;
        }
        this.seams.site_ways(&mut this.m)?;
        this.seams.full(&mut this.m)?;
        let records = exit::emit(
            &mut this.m,
            &mut this.seams,
            req,
            g,
            passed,
            alloc,
            machine,
            &this.sites,
            &this.lost,
            text,
        )?;
        // The VM reads these shapes at an exit.
        let states = g.order().filter_map(|n| g.frame_of(n));
        let sunk = states.flat_map(|s| &s.objects).map(|o| o.shape);
        let links: BTreeSet<u32> = (this.used.iter().copied())
            .chain(g.counted.iter().copied())
            .chain(sunk)
            .collect();
        Ok(Product {
            deopt: deopt_meta::write(&records, this.links.map(Links::slots))?,
            unwind: this.seams.rows,
            osr: req.osr.zip(this.seams.way_in).into_iter().collect(),
            exits: this.sites.len() as u32,
            spills: alloc.spills + extra,
            links: links.into_iter().collect(),
            stats: Default::default(),
            desc: this.m.finish()?,
        })
    }

    // ---- places ----

    fn alloc(&self, n: NodeId) -> &'a NodeAlloc {
        &self.alloc.nodes[n.index()]
    }

    fn repr(&self, v: NodeId) -> Repr {
        self.g.node(v).repr
    }

    /// The general register of input `i`.
    fn gp(&self, n: NodeId, i: usize) -> Result<Gp, Refusal> {
        match self.alloc(n).ins.get(i) {
            Some(&Loc::Gp(r)) => Ok(r),
            _ => Err(Refusal::Emit),
        }
    }

    /// The double register of input `i`.
    fn fp(&self, n: NodeId, i: usize) -> Result<Fp, Refusal> {
        match self.alloc(n).ins.get(i) {
            Some(&Loc::Fp(r)) => Ok(r),
            _ => Err(Refusal::Emit),
        }
    }

    /// Input `i` of an int32 operation.
    fn src(&self, n: NodeId, i: usize) -> Result<Src, Refusal> {
        match (self.alloc(n).ins.get(i), self.input(n, i)?) {
            (Some(&Loc::Gp(r)), _) => Ok(Src::Reg(r)),
            (Some(Loc::Const), Op::ConstInt32(v)) => Ok(Src::Imm(v)),
            _ => Err(Refusal::Emit),
        }
    }

    /// Input `i` of a compare of two Values.
    fn src64(&self, n: NodeId, i: usize) -> Result<Src64, Refusal> {
        match (self.alloc(n).ins.get(i), self.input(n, i)?) {
            (Some(&Loc::Gp(r)), _) => Ok(Src64::Reg(r)),
            (Some(Loc::Const), Op::Const(v)) => Ok(Src64::Imm(v)),
            _ => Err(Refusal::Emit),
        }
    }

    fn input(&self, n: NodeId, i: usize) -> Result<Op, Refusal> {
        let v = self.g.node(n).ins.get(i).ok_or(Refusal::Emit)?;
        Ok(self.g.node(*v).op)
    }

    /// The general register of the result.
    fn out(&self, n: NodeId) -> Result<Gp, Refusal> {
        match self.alloc(n).out {
            Some(Loc::Gp(r)) => Ok(r),
            _ => Err(Refusal::Emit),
        }
    }

    /// The double register of the result.
    fn fout(&self, n: NodeId) -> Result<Fp, Refusal> {
        match self.alloc(n).out {
            Some(Loc::Fp(r)) => Ok(r),
            _ => Err(Refusal::Emit),
        }
    }

    /// The label of the stub of the guard `n`.
    fn exit(&self, n: NodeId) -> Result<Label, Refusal> {
        self.exits[n.index()].ok_or(Refusal::Emit)
    }

    fn slot(&self, r: Register) -> Place {
        Place::Frame(self.l.frame.slot(r))
    }

    fn extra(&self) -> Loc {
        Loc::Spill(self.alloc.spills)
    }

    // ---- moves ----

    /// Parallel moves of values in their machine form.
    fn moves(&mut self, list: &[Move]) -> Result<(), Refusal> {
        let ends: Vec<(Loc, Loc)> = list.iter().map(|m| (m.from, m.to)).collect();
        for step in order(&ends) {
            match step {
                Step::Move(i) => self.move_value(list[i].value, list[i].from, list[i].to)?,
                Step::Load(i) => self.move_value(list[i].value, self.extra(), list[i].to)?,
                Step::Swap(Loc::Gp(a), Loc::Gp(b)) => self.m.swap(a, b)?,
                Step::Swap(Loc::Fp(a), Loc::Fp(b)) => self.m.fswap(a, b)?,
                Step::Swap(..) => return Err(Refusal::Emit),
                Step::Save(from) => {
                    let to = Place::Spill(self.alloc.spills);
                    match from {
                        Loc::Gp(r) => self.m.store64(r, to)?,
                        Loc::Fp(r) => self.m.fstore(r, to)?,
                        Loc::Spill(k) => self.m.copy(to, Place::Spill(k))?,
                        Loc::Home(_) | Loc::Const => return Err(Refusal::Emit),
                    }
                }
            }
        }
        Ok(())
    }

    /// One move of the value `v`.
    fn move_value(&mut self, v: NodeId, from: Loc, to: Loc) -> Result<(), Refusal> {
        let m = &mut self.m;
        match (from, to) {
            (Loc::Gp(a), Loc::Gp(b)) => m.mov(b, a)?,
            (Loc::Fp(a), Loc::Fp(b)) => m.fmov(b, a)?,
            (Loc::Gp(a), Loc::Spill(k)) => m.store64(a, Place::Spill(k))?,
            (Loc::Fp(a), Loc::Spill(k)) => m.fstore(a, Place::Spill(k))?,
            (Loc::Spill(k), Loc::Gp(b)) => m.load64(b, Place::Spill(k))?,
            (Loc::Spill(k), Loc::Fp(b)) => m.fload(b, Place::Spill(k))?,
            (Loc::Spill(k), Loc::Spill(t)) => m.copy(Place::Spill(t), Place::Spill(k))?,
            (Loc::Home(r), _) => {
                let to = match to {
                    Loc::Gp(b) => Bits::Gp(b),
                    Loc::Fp(b) => Bits::Fp(b),
                    Loc::Spill(t) => Bits::At(Place::Spill(t)),
                    Loc::Home(_) | Loc::Const => return Err(Refusal::Emit),
                };
                let from = self.slot(r);
                self.m.load_unboxed(self.repr(v), to, from)?;
            }
            (Loc::Const, _) => match (self.g.node(v).op, to) {
                (Op::Const(bits), Loc::Gp(b)) => m.imm64(b, bits)?,
                (Op::ConstInt32(i), Loc::Gp(b)) => m.imm32(b, i)?,
                (Op::ConstFloat64(bits), Loc::Fp(b)) => m.fimm(b, bits)?,
                (Op::Const(bits) | Op::ConstFloat64(bits), Loc::Spill(k)) => {
                    m.store_imm(bits, Place::Spill(k))?;
                }
                (Op::ConstInt32(i), Loc::Spill(k)) => {
                    m.store_imm(u64::from(i as u32), Place::Spill(k))?;
                }
                _ => return Err(Refusal::Emit),
            },
            _ => return Err(Refusal::Emit),
        }
        Ok(())
    }

    /// Rule W1: the registers of the state of `n` that their slots do not have yet.
    fn sync(&mut self, n: NodeId) -> Result<(), Refusal> {
        let list = stores(self.g, self.passed, self.alloc, n);
        let ends: Vec<(Loc, Loc)> = list.iter().map(|&(_, from, to)| (from, to)).collect();
        for step in order(&ends) {
            let (i, from) = match step {
                Step::Move(i) => (i, list[i].1),
                Step::Load(i) => (i, self.extra()),
                // Only slots of the frame are written, so a cycle is one of slots.
                Step::Save(Loc::Home(r)) => {
                    let from = self.slot(r);
                    self.m.copy(Place::Spill(self.alloc.spills), from)?;
                    continue;
                }
                Step::Save(_) | Step::Swap(..) => return Err(Refusal::Emit),
            };
            let (v, _, Loc::Home(r)) = list[i] else {
                return Err(Refusal::Emit);
            };
            let to = self.slot(r);
            let form = self.repr(v);
            match from {
                Loc::Gp(r) => self.m.store_boxed(form, Bits::Gp(r), to)?,
                Loc::Fp(r) => self.m.store_boxed(form, Bits::Fp(r), to)?,
                // The extra slot has the Value of another slot.
                l if l == self.extra() => self.m.copy(to, Place::Spill(self.alloc.spills))?,
                Loc::Spill(k) => self.m.store_boxed(form, Bits::At(Place::Spill(k)), to)?,
                Loc::Home(r) => {
                    let from = self.slot(r);
                    self.m.copy(to, from)?;
                }
                Loc::Const => {
                    let bits = self.g.const_value(v).ok_or(Refusal::Emit)?;
                    self.m.store_imm(bits, to)?;
                }
            }
        }
        for r in self.free.get(n.index()).into_iter().flatten() {
            let to = self.slot(*r);
            self.m
                .store_imm(self.req.tests.poison_value.unwrap_or(POISON), to)?;
        }
        Ok(())
    }

    /// Rule W5, after the table call of `n`: every register but the result of the call, which the
    /// code tests next, and those that a cold block kept.
    fn poison_registers(&mut self, n: NodeId) -> Result<(), Refusal> {
        if !self.req.tests.poison {
            return Ok(());
        }
        let a = self.alloc(n);
        let acc = Loc::Gp(self.machine.acc);
        let kept = |l: Loc| l == acc || a.saves.iter().any(|m| m.from == l);
        for &r in self.machine.gp {
            if !kept(Loc::Gp(r)) {
                self.m
                    .imm64(r, self.req.tests.poison_value.unwrap_or(POISON))?;
            }
        }
        for &r in self.machine.fp {
            if !kept(Loc::Fp(r)) {
                self.m
                    .fimm(r, self.req.tests.poison_value.unwrap_or(POISON))?;
            }
        }
        Ok(())
    }

    // ---- blocks ----

    fn block(&mut self, b: BlockId) -> Result<(), Refusal> {
        let g = self.g;
        self.m.bind(self.blocks[b.index()])?;
        self.moves(&self.alloc.at_start[b.index()])?;
        let next = Some(BlockId::at(b.index() + 1)).filter(|n| n.index() < g.blocks.len());
        self.nodes(b, next)
    }

    /// Rule W10: the block `b`, a loop header, has at most 3 nodes above its `Branch`, and none of them leaves,
    /// writes or is a safepoint.
    fn is_short(&self, b: BlockId) -> bool {
        let g = self.g;
        let nodes = &g.block(b).nodes;
        let mut rest = nodes
            .iter()
            .filter(|&&n| g.node(n).op != Op::Phi && !g.const_node(n));
        let branch = rest.next_back().map(|&n| g.node(n).op) == Some(Op::Branch);
        let ops: Vec<Op> = rest.map(|&n| g.node(n).op).collect();
        let plain = |op: &Op| {
            !op.is_guard() && op.safepoint() == Safepoint::None && op.writes() == Mem::NONE
        };
        branch && ops.len() <= 3 && ops.iter().all(plain)
    }

    /// The nodes of the block `b`, before the block `next`.
    fn nodes(&mut self, b: BlockId, next: Option<BlockId>) -> Result<(), Refusal> {
        let g = self.g;
        let block = g.block(b);
        let mut fused = None;
        for (i, &n) in block.nodes.iter().enumerate() {
            let node = g.node(n);
            if node.op == Op::Phi {
                continue;
            }
            self.moves(&self.alloc(n).before)?;
            if self.fuses(n, &block.nodes[i + 1..]) {
                fused = Some(n);
                continue;
            }
            match node.op {
                Op::Jump => {
                    self.moves(&self.alloc.at_end[b.index()])?;
                    let to = block.succs[0];
                    if to > b {
                        self.emit_fast_loop(b, to)?;
                    }
                    match to <= b && self.is_short(to) {
                        true => self.nodes(to, next)?,
                        false => self.goto(to, next)?,
                    }
                }
                Op::Branch => self.branch(n, fused, block.succs[0], block.succs[1], next)?,
                Op::StepBranch { entry } => {
                    self.step_call(n, entry)?;
                    let label = self.m.new_label();
                    self.m
                        .br_eq64(self.machine.acc, Src64::Imm(0), true, label)?;
                    self.cold.push(Cold::Jumped { label, n });
                    self.goto(block.succs[0], next)?;
                }
                _ => self.node(n)?,
            }
        }
        Ok(())
    }

    /// Rule W4.
    fn goto(&mut self, to: BlockId, next: Option<BlockId>) -> Result<(), Refusal> {
        if Some(to) != next {
            self.m.jmp(self.blocks[to.index()])?;
        }
        Ok(())
    }

    /// Rule W3: `rest` are the nodes below `n`.
    fn fuses(&self, n: NodeId, rest: &[NodeId]) -> bool {
        let g = self.g;
        let test = matches!(
            g.node(n).op,
            Op::CompareInt32(_)
                | Op::CompareFloat64(_)
                | Op::IsTrue
                | Op::IsFalse
                | Op::IsNullish
                | Op::RefEqual
                | Op::Is(_)
                | Op::IsTarget(_)
                | Op::BoolNot
        );
        if !test {
            return false;
        }
        let Some(&below) = rest.iter().find(|&&m| !g.const_node(m)) else {
            return false;
        };
        let a = self.alloc(below);
        g.node(below).op == Op::Branch
            && g.node(below).ins.first() == Some(&n)
            && a.before.is_empty()
            && self.reads[n.index()] == 1
    }

    fn branch(
        &mut self,
        n: NodeId,
        fused: Option<NodeId>,
        yes: BlockId,
        no: BlockId,
        next: Option<BlockId>,
    ) -> Result<(), Refusal> {
        // The one jump goes to the block that is not next.
        let (when, to, other) = if Some(yes) == next {
            (false, no, yes)
        } else {
            (true, yes, no)
        };
        let label = self.blocks[to.index()];
        match fused {
            Some(c) => self.br_test(c, when, label)?,
            None => {
                let r = self.gp(n, 0)?;
                self.m.br_bool(r, when, label)?;
            }
        }
        self.goto(other, next)
    }

    /// To `to` if the test `c` gives `when`.
    fn br_test(&mut self, c: NodeId, when: bool, to: Label) -> Result<(), Refusal> {
        let v = self.l.values;
        match self.g.node(c).op {
            Op::CompareInt32(cond) => {
                let cond = if when { cond } else { cond.negate_int32() };
                let (a, b) = (self.gp(c, 0)?, self.src(c, 1)?);
                self.m.br_int32(cond, a, b, to)?;
            }
            Op::CompareFloat64(cond) => {
                let (a, b) = (self.fp(c, 0)?, self.fp(c, 1)?);
                self.m.br_f64(cond, a, b, when, to)?;
            }
            Op::IsTrue | Op::IsFalse => {
                let a = self.gp(c, 0)?;
                let bits = v.boolean(self.g.node(c).op == Op::IsTrue);
                self.m.br_eq64(a, Src64::Imm(bits), when, to)?;
            }
            Op::RefEqual => {
                let (a, b) = (self.gp(c, 0)?, self.src64(c, 1)?);
                self.m.br_eq64(a, b, when, to)?;
            }
            Op::Is(cell) => {
                let (a, t) = (self.gp(c, 0)?, self.temp(c)?);
                self.live_cell(t, cell)?;
                self.m.br_eq64(a, Src64::Reg(t), when, to)?;
            }
            Op::IsTarget(function) => self.br_target(c, function, when, to)?,
            Op::BoolNot => {
                let a = self.gp(c, 0)?;
                self.m.br_bool(a, !when, to)?;
            }
            Op::IsNullish => {
                let a = self.gp(c, 0)?;
                if when {
                    self.m.br_eq64(a, Src64::Imm(v.undefined), true, to)?;
                    self.m.br_eq64(a, Src64::Imm(v.null), true, to)?;
                } else {
                    let nullish = self.m.new_label();
                    self.m.br_eq64(a, Src64::Imm(v.undefined), true, nullish)?;
                    self.m.br_eq64(a, Src64::Imm(v.null), false, to)?;
                    self.m.bind(nullish)?;
                }
            }
            _ => return Err(Refusal::Emit),
        }
        Ok(())
    }

    // ---- nodes ----

    /// The code of a node that is no phi, no jump and no fused test.
    fn node(&mut self, n: NodeId) -> Result<(), Refusal> {
        let node = self.g.node(n);
        let op = node.op;
        let v = self.l.values;
        if op.is_guard() {
            let fails = self.req.tests.fail_guard;
            let fails = fails.and_then(|k| self.sites.get(k as usize));
            if fails.is_some_and(|s| s.guard == n) {
                let stub = self.exit(n)?;
                self.m.jmp(stub)?;
            }
        } else if self.alloc(n).out.is_none() && node.repr != Repr::None && op.removable() {
            // Nothing reads it, or its readers find it in its home, or it is a constant.
            return Ok(());
        }
        match op {
            Op::Phi | Op::Const(_) | Op::ConstInt32(_) | Op::ConstFloat64(_) => {}
            Op::Param(r) | Op::SlotLoad(r) => {
                let (dst, from) = (self.out(n)?, self.slot(r));
                self.m.load64(dst, from)?;
            }
            Op::FrameWord(w) => {
                let f = &self.l.frame;
                let from = match w {
                    FrameWord::Callee => f.callee,
                    FrameWord::NewTarget => f.new_target,
                    FrameWord::Context => f.context,
                };
                let dst = self.out(n)?;
                self.m.load64(dst, Place::Frame(from))?;
            }
            Op::Realm(cell) => {
                let dst = self.out(n)?;
                self.realm(dst, cell)?;
            }
            Op::ContextOf(cell) => {
                let dst = self.out(n)?;
                self.live_cell(dst, cell)?;
                self.m
                    .load64(dst, near(dst, self.l.object.function_context)?)?;
            }
            // Calls of functions that the unit names.
            Op::FunctionContext => self.function_context(n)?,
            Op::ConstOf(i) => self.const_of(n, i)?,
            Op::CheckTarget(function) => self.check_target(n, function)?,
            Op::CheckIter => self.check_iter(n)?,
            // No node takes it (`build/iter.rs`).
            Op::IterResult => {}
            Op::IsTarget(_) => {
                let (dst, no, done) = (self.out(n)?, self.m.new_label(), self.m.new_label());
                self.br_test(n, false, no)?;
                self.m.imm32(dst, 1)?;
                self.m.jmp(done)?;
                self.m.bind(no)?;
                self.m.imm32(dst, 0)?;
                self.m.bind(done)?;
            }
            Op::UnitConst(i) => {
                let dst = self.out(n)?;
                let consts = self.l.function.consts;
                self.seams.function_word(&mut self.m, dst, consts)?;
                let at = i.checked_mul(8).and_then(|o| i32::try_from(o).ok());
                let at = at.ok_or(Refusal::Emit)?;
                self.m.load64(dst, Place::At(dst, at))?;
            }

            Op::CheckInt32 => {
                let (dst, a, exit) = (self.out(n)?, self.gp(n, 0)?, self.exit(n)?);
                self.m.check_int32(dst, a, exit)?;
            }
            Op::CheckNumber => {
                let (dst, a, exit) = (self.fout(n)?, self.gp(n, 0)?, self.exit(n)?);
                self.m.check_number(dst, a, exit)?;
            }
            Op::CheckBool => {
                let (dst, a, exit) = (self.out(n)?, self.gp(n, 0)?, self.exit(n)?);
                self.m.check_bool(dst, a, exit)?;
            }
            Op::CheckNotHole => {
                let (dst, a, exit) = (self.out(n)?, self.gp(n, 0)?, self.exit(n)?);
                self.m.br_eq64(a, Src64::Imm(v.hole), true, exit)?;
                self.m.mov(dst, a)?;
            }
            Op::TruncateInt32 => {
                let (dst, a, exit) = (self.out(n)?, self.gp(n, 0)?, self.exit(n)?);
                self.m.truncate_number(dst, a, exit)?;
            }
            Op::TruncateFloat64 => {
                let (dst, a, exit) = (self.out(n)?, self.fp(n, 0)?, self.exit(n)?);
                self.m.truncate_f64(dst, a, exit)?;
            }
            Op::CheckShape { .. } => self.check_shape(n)?,
            Op::CheckArray { .. } => self.check_array(n)?,
            Op::CheckShapes(ids) => self.check_shapes(n, ids)?,
            Op::CheckValid { cell, holder } => self.check_valid(n, cell, holder)?,
            Op::CheckString => self.check_string(n)?,
            Op::CheckObject => self.check_object(n)?,
            Op::Truthy => self.truthy(n)?,
            Op::CheckIs(cell) => self.check_is(n, cell)?,
            Op::Float64ToInt32 => {
                let (dst, a, exit) = (self.out(n)?, self.fp(n, 0)?, self.exit(n)?);
                self.m.f64_to_int32(dst, a, exit)?;
            }
            Op::CheckTag(number) => {
                let (dst, a, exit) = (self.out(n)?, self.gp(n, 0)?, self.exit(n)?);
                self.m.br_number(a, !number, exit)?;
                self.m.mov(dst, a)?;
            }

            Op::Int32(o) => {
                let exit = if o.proven() {
                    None
                } else {
                    Some(self.exit(n)?)
                };
                let (dst, a, b) = (self.out(n)?, self.gp(n, 0)?, self.src(n, 1)?);
                match (o, b, exit) {
                    (Int32Op::Mul | Int32Op::MulZero, Src::Reg(b), Some(exit)) => {
                        let back = self.m.new_label();
                        let zero = self.arm(Arm::Zero { a, b, exit, back });
                        let wide = (o == Int32Op::Mul).then_some(exit);
                        self.m.mul_zero(dst, a, b, wide, (zero, back))?;
                    }
                    _ => self.m.int32(o, dst, a, b, exit)?,
                }
            }
            Op::Clz32 => {
                let (dst, a) = (self.out(n)?, self.gp(n, 0)?);
                self.m.clz32(dst, a)?;
            }
            Op::Float64Fn(f) => {
                let (dst, a) = (self.fout(n)?, self.fp(n, 0)?);
                self.m.float_fn(f, dst, a)?;
            }
            Op::Float64Call(f) => {
                let (dst, acc) = (self.fout(n)?, self.machine.acc);
                let y = if f.two() { Some(self.fp(n, 1)?) } else { None };
                let args = RtArg::Doubles(self.fp(n, 0)?, y);
                self.moves(&self.alloc(n).saves)?;
                self.m.call_rt(self.l.rt.math, f as u32, args)?;
                self.poison_registers(n)?;
                self.m.bits_to_f64(dst, acc)?;
                for m in &self.alloc(n).saves {
                    self.move_value(m.value, m.to, m.from)?;
                }
            }
            Op::Float64(o) => {
                let (dst, a, b) = (self.fout(n)?, self.fp(n, 0)?, self.fp(n, 1)?);
                self.m.float64(o, dst, a, b)?;
            }
            Op::Float64Neg => {
                let (dst, a) = (self.fout(n)?, self.fp(n, 0)?);
                self.m.fneg(dst, a)?;
            }
            Op::Int32ToFloat64 => {
                let (dst, a) = (self.fout(n)?, self.gp(n, 0)?);
                self.m.int32_to_f64(dst, a)?;
            }

            Op::CompareInt32(c) => {
                let (dst, a, b) = (self.out(n)?, self.gp(n, 0)?, self.src(n, 1)?);
                self.m.set_int32(dst, c, a, b)?;
            }
            Op::CompareFloat64(c) => {
                let (dst, a, b) = (self.out(n)?, self.fp(n, 0)?, self.fp(n, 1)?);
                self.m.set_f64(dst, c, a, b)?;
            }
            Op::IsTrue | Op::IsFalse => {
                let (dst, a) = (self.out(n)?, self.gp(n, 0)?);
                let bits = v.boolean(op == Op::IsTrue);
                self.m.set_eq64(dst, a, Src64::Imm(bits))?;
            }
            Op::IsNullish => {
                let (dst, no, done) = (self.out(n)?, self.m.new_label(), self.m.new_label());
                self.br_test(n, false, no)?;
                self.m.imm32(dst, 1)?;
                self.m.jmp(done)?;
                self.m.bind(no)?;
                self.m.imm32(dst, 0)?;
                self.m.bind(done)?;
            }
            Op::RefEqual => {
                let (dst, a, b) = (self.out(n)?, self.gp(n, 0)?, self.src64(n, 1)?);
                self.m.set_eq64(dst, a, b)?;
            }
            Op::Is(cell) => {
                let (dst, a, t) = (self.out(n)?, self.gp(n, 0)?, self.temp(n)?);
                self.live_cell(t, cell)?;
                self.m.set_eq64(dst, a, Src64::Reg(t))?;
            }
            Op::BoolNot => {
                let (dst, a) = (self.out(n)?, self.gp(n, 0)?);
                self.m.not_bool(dst, a)?;
            }
            Op::Float64ToBool => {
                let (dst, a) = (self.out(n)?, self.fp(n, 0)?);
                self.m.set_truthy_f64(dst, a)?;
            }

            Op::BoxInt32 => {
                let (dst, a) = (self.out(n)?, self.gp(n, 0)?);
                self.m.box_int32(dst, a)?;
            }
            Op::BoxFloat64 => {
                let (dst, a) = (self.out(n)?, self.fp(n, 0)?);
                self.m.box_f64(dst, a)?;
            }
            Op::BoxBool => {
                let (dst, a) = (self.out(n)?, self.gp(n, 0)?);
                self.m.box_bool(dst, a)?;
            }

            Op::LoadField { offset } => {
                let (dst, a) = (self.out(n)?, self.gp(n, 0)?);
                self.m.load64(dst, near(a, offset)?)?;
            }
            Op::LoadSlotsField { offset } => {
                let (dst, a) = (self.out(n)?, self.gp(n, 0)?);
                self.m.load64(dst, near(a, self.l.object.slots)?)?;
                self.m.load64(dst, near(dst, offset)?)?;
            }
            Op::ArrayLength => {
                // The low half of an int32 Value is the int32.
                let (dst, a) = (self.out(n)?, self.gp(n, 0)?);
                self.m.load32(dst, near(a, self.l.array.length)?)?;
            }
            Op::Elements { kinds } => self.elements(n, kinds)?,
            Op::LoadElement { .. } => self.load_element(n)?,
            Op::StoreElement { .. } => self.store_element(n)?,
            Op::CheckGrows => self.check_grows(n)?,
            Op::GrowElement { stores } => self.grow_element(n, stores)?,
            Op::LoadContextSlot { depth, index } => self.context_slot(n, depth, index)?,
            Op::StoreContextSlot {
                depth,
                index,
                barrier,
            } => self.store_context(n, depth, index, barrier)?,
            Op::CodeUnit => self.code_unit(n)?,
            Op::StringLength => {
                let (dst, a) = (self.out(n)?, self.gp(n, 0)?);
                self.m.load32(dst, near(a, self.l.object.string_length)?)?;
            }
            // typed arrays (build/view.rs)
            Op::CheckView(ty) => self.check_view(n, ty)?,
            Op::CheckGetter { .. } => self.check_getter(n)?,
            Op::CheckIndex => {
                let (dst, i, length, exit) =
                    (self.out(n)?, self.gp(n, 0)?, self.gp(n, 1)?, self.exit(n)?);
                self.m.br_index(i, length, exit)?;
                self.m.mov(dst, i)?;
            }
            Op::CheckUint32 => {
                let (dst, a, exit) = (self.out(n)?, self.gp(n, 0)?, self.exit(n)?);
                self.m.br_int32(Cond::Lt, a, Src::Imm(0), exit)?;
                self.m.mov(dst, a)?;
            }
            Op::Uint32ToFloat64 => {
                let (dst, a) = (self.fout(n)?, self.gp(n, 0)?);
                self.m.uint32_to_f64(dst, a)?;
            }
            Op::ClampToUint8 => {
                let (dst, a) = (self.out(n)?, self.fp(n, 0)?);
                self.m.clamp_to_uint8(dst, a)?;
            }
            Op::ViewLength => {
                let (dst, a) = (self.out(n)?, self.gp(n, 0)?);
                self.m.load32(dst, near(a, self.l.view.length)?)?;
            }
            Op::ViewData => self.view_data(n)?,
            Op::ViewSlice { ty } => {
                let (dst, data, base) = (self.out(n)?, self.gp(n, 0)?, self.gp(n, 1)?);
                self.m.view_slice(dst, data, base, ty.shift())?;
            }
            Op::CheckBound => {
                let (limit, length, exit) = (self.gp(n, 0)?, self.gp(n, 1)?, self.exit(n)?);
                self.m.br_int32(Cond::Gt, limit, Src::Reg(length), exit)?;
            }
            Op::CheckSlice => {
                let (base, limit, length, exit) = (
                    self.gp(n, 0)?,
                    self.gp(n, 1)?,
                    self.gp(n, 2)?,
                    self.exit(n)?,
                );
                let t = self.temp(n)?;
                let ok = self.m.new_label();
                self.m.br_int32(Cond::Le, limit, Src::Imm(0), ok)?;
                self.m.br_int32(Cond::Lt, base, Src::Imm(0), exit)?;
                self.m.br_int32(Cond::Gt, base, Src::Reg(length), exit)?;
                self.m
                    .int32(Int32Op::SubIn, t, length, Src::Reg(base), None)?;
                self.m.br_int32(Cond::Gt, limit, Src::Reg(t), exit)?;
                self.m.bind(ok)?;
            }
            Op::DivMagic => {
                let (dst, u) = (self.out(n)?, self.gp(n, 0)?);
                self.m.div_magic(dst, u)?;
            }
            Op::ModMagic => {
                let (dst, j, u, m) = (self.out(n)?, self.gp(n, 0)?, self.gp(n, 1)?, self.gp(n, 2)?);
                self.m.mod_magic(dst, j, u, m)?;
            }
            Op::LoadView { ty, .. } => self.load_view(n, ty)?,
            Op::StoreView { ty, .. } => self.store_view(n, ty)?,
            Op::LoadCases(list) => self.load_cases(n, list)?,
            Op::StoreField { at, barrier } => self.store_field(n, at, barrier)?,
            Op::StoreCases { cases, barrier } => self.store_cases(n, cases, barrier)?,
            Op::AddField {
                from: _, to, at, ..
            } => self.add_field(n, to, at)?,

            // New objects.
            Op::NewObject {
                shape,
                size,
                capacity,
            } => self.new_object(n, shape, capacity, size)?,
            Op::InitField { at } => self.init_field(n, at)?,
            Op::CheckKnown(id) => self.check_known(n, id)?,
            Op::CheckPrototype { offset, value } => self.check_prototype(n, offset, value)?,

            Op::Step { entry, .. } => {
                self.step_call(n, entry)?;
                let label = self.m.new_label();
                self.m
                    .br_eq64(self.machine.acc, Src64::Imm(0), true, label)?;
                self.cold.push(Cold::Zero {
                    label,
                    off: self.off(n),
                });
                self.leave_frames(n)?;
            }
            Op::CallAny if let Some(site) = self.g.site(n) => {
                self.sync(n)?;
                self.site_call(n, site)?;
                self.poison_registers(n)?;
                if self.up(n)? != 0 {
                    self.leave_frames(n)?;
                    if self.data {
                        let mut free = self.machine.gp.iter().filter(|&&r| r != self.machine.acc);
                        let t = *free.next().ok_or(Refusal::Emit)?;
                        self.seams.data(&mut self.m, t)?;
                    }
                }
            }
            Op::CallAny => {
                self.sync(n)?;
                // The 4th argument is `new.target` of a construct. A call has none, as in T1.
                let arg = match node.ins.is_empty() {
                    true => RtArg::Imm(v.undefined),
                    false => RtArg::Reg(self.gp(n, 0)?),
                };
                let used = self.used(n)?;
                self.enter_frames(n, &used)?;
                self.m.call_rt(self.l.rt.call_any, self.off(n), arg)?;
                self.poison_registers(n)?;
                let label = self.m.new_label();
                self.m
                    .br_eq64(self.machine.acc, Src64::Imm(0), true, label)?;
                self.cold.push(Cold::Throw {
                    label,
                    off: self.off(n),
                });
                self.leave_frames(n)?;
            }
            Op::Poll { .. } if self.req.tests.no_poll => {}
            Op::Poll { .. } => {
                let (label, back) = (self.m.new_label(), self.m.new_label());
                self.m.budget_dec(self.l.cx.budget, label)?;
                self.m.bind(back)?;
                self.cold.push(Cold::Poll { label, n, back });
            }
            // the budget in a register (pass/poll.rs)
            Op::BudgetLoad => {
                let dst = self.out(n)?;
                self.m.load64(dst, Place::Cx(self.l.cx.budget))?;
            }
            Op::BudgetPoll { .. } => {
                let (dst, a) = (self.out(n)?, self.gp(n, 0)?);
                let (label, back) = (self.m.new_label(), self.m.new_label());
                self.m.count_down(dst, a, label)?;
                self.m.bind(back)?;
                self.cold.push(Cold::Poll { label, n, back });
            }
            Op::BudgetStore => {
                let a = self.gp(n, 0)?;
                self.m.store64(a, Place::Cx(self.l.cx.budget))?;
            }
            Op::ChunkEnd => {
                let (dst, i, lim, b) =
                    (self.out(n)?, self.gp(n, 0)?, self.gp(n, 1)?, self.gp(n, 2)?);
                let t = self.alloc(n).gp_temps.first().copied();
                self.m.chunk_end(dst, i, lim, b, t)?;
            }
            Op::ChunkBudget => {
                let (dst, i, end, b) =
                    (self.out(n)?, self.gp(n, 0)?, self.gp(n, 1)?, self.gp(n, 2)?);
                let t = self.alloc(n).gp_temps.first().copied();
                self.m.chunk_budget(dst, i, end, b, t)?;
            }
            Op::ChunkPoll { .. } => {
                let (dst, a) = (self.out(n)?, self.gp(n, 0)?);
                let (label, back) = (self.m.new_label(), self.m.new_label());
                self.m.chunk_poll(dst, a, label)?;
                self.m.bind(back)?;
                self.cold.push(Cold::Poll { label, n, back });
            }
            Op::ChunkBase => {
                let (dst, i, b) = (self.out(n)?, self.gp(n, 0)?, self.gp(n, 1)?);
                self.m.chunk_base(dst, i, b)?;
            }
            Op::ChunkStore => {
                let (base, i) = (self.gp(n, 0)?, self.gp(n, 1)?);
                let t = self.alloc(n).gp_temps.first().copied();
                self.m.chunk_store(base, i, self.l.cx.budget, t)?;
            }
            Op::StorePackedDouble => self.store_packed_double(n)?,

            Op::Return => self.seams.out(&mut self.m, Way::Return)?,
            Op::Exit => {
                let exit = self.exit(n)?;
                self.m.jmp(exit)?;
            }
            Op::LeaveT0 => {
                self.sync(n)?;
                if node.ins.is_empty() {
                    self.m.imm64(self.machine.acc, v.undefined)?;
                }
                self.seams.out(&mut self.m, Way::At(node.bc))?;
            }
            // `block` has these.
            Op::Jump | Op::Branch | Op::StepBranch { .. } => return Err(Refusal::Emit),
        }
        Ok(())
    }

    /// The call of rule L9 of `build/call.rs`. Its operands are in the frame.
    fn site_call(&mut self, n: NodeId, site: &Site) -> Result<(), Refusal> {
        let used = self.used(n)?;
        self.enter_frames(n, &used)?;
        let inline = self.g.frame_of(n).and_then(|s| s.inline);
        let inline = inline.and_then(|i| self.g.inlines.get(i as usize));
        // The text of a construct reads the feedback of the function that calls.
        if inline.is_some() && site.new.is_some() {
            let mut free = self.machine.gp.iter().filter(|r| !used.contains(r));
            let t = *free.next().ok_or(Refusal::Emit)?;
            self.seams.data(&mut self.m, t)?;
        }
        // The registers of the frame that calls.
        let registers = inline.map_or(self.g.register_count, |f| f.registers);
        if let Some(d) = &site.direct {
            return self.direct_call(n, site, d, registers);
        }
        self.site_way(n, site, registers)
    }

    /// The call of `site` by the shared text, in the frame that the frame register names.
    fn site_way(&mut self, n: NodeId, site: &Site, registers: u32) -> Result<(), Refusal> {
        let (l, argc) = (self.l, site.args.len() as u32);
        let mut above = registers + argc + 1 + l.frame.header_words;
        let mut limit = argc << l.runtime.site_argc_shift | l.runtime.site_low_bits;
        let this = match (site.new, site.this) {
            (Some(slot), _) => {
                above += l.runtime.construct_stub;
                limit = argc;
                // 2 words for each slot.
                This::New(self.gp(n, 0)?, 2 * slot)
            }
            (None, Some(r)) => This::At(l.frame.slot(r)),
            (None, None) => This::Bits(l.values.undefined),
        };
        let args: Vec<i32> = site.args.iter().map(|&r| l.frame.slot(r)).collect();
        let off = self.off(n);
        self.seams.site(
            &mut self.m,
            &mach::Site {
                place: i32::try_from(8 * above).map_err(|_| Refusal::Emit)?,
                first: l.frame.receiver - 8,
                callee: l.frame.slot(site.callee),
                this,
                args: &args,
                limit,
                off,
                vector: self.data.then_some(l.function.vector),
            },
        )
    }

    /// The sync and the step entry of `n`, with the accumulator of its state.
    fn step_call(&mut self, n: NodeId, entry: StepEntry) -> Result<(), Refusal> {
        self.sync(n)?;
        let arg = if self.g.node(n).ins.is_empty() {
            RtArg::Imm(self.l.values.undefined)
        } else {
            RtArg::Reg(self.gp(n, 0)?)
        };
        let entry = match entry {
            StepEntry::Step1 => self.l.rt.step1,
            StepEntry::Number => self.l.rt.family_number,
            StepEntry::Access => self.l.rt.family_access,
        };
        let used = self.used(n)?;
        self.enter_frames(n, &used)?;
        self.m.call_rt(entry, self.off(n), arg)?;
        self.poison_registers(n)
    }

    // ---- cold blocks ----

    fn cold_block(&mut self, c: Cold) -> Result<(), Refusal> {
        match c {
            Cold::Zero { label, off } => {
                self.m.bind(label)?;
                self.seams.out(&mut self.m, Way::Published(off))
            }
            Cold::Throw { label, off } => {
                self.m.bind(label)?;
                self.seams.out(&mut self.m, Way::Throw(off))
            }
            Cold::Jumped { label, n } => {
                self.m.bind(label)?;
                let node = self.g.node(n);
                let to = self.g.block(node.block).succs[1];
                let leave = self.m.new_label();
                let [a, b] = self.machine.seam;
                self.m.load64(a, Place::Cx(self.l.cx.out_fp))?;
                self.m
                    .br_eq64(a, Src64::Reg(self.machine.vm_fp), false, leave)?;
                self.seams
                    .function_word(&mut self.m, b, self.l.function.code)?;
                self.m.add_imm(b, self.g.block(to).bc)?;
                self.m.load64(a, Place::Cx(self.l.cx.out_pc))?;
                self.m.br_eq64(a, Src64::Reg(b), false, leave)?;
                self.m.jmp(self.blocks[to.index()])?;
                self.m.bind(leave)?;
                self.seams.out(&mut self.m, Way::Published(node.bc))
            }
            Cold::Poll { label, n, back } => {
                self.m.bind(label)?;
                let node = self.g.node(n);
                let (slot, held) = match node.op {
                    Op::Poll { slot } => (slot, None),
                    Op::BudgetPoll { slot } | Op::ChunkPoll { slot } => (slot, Some(self.out(n)?)),
                    _ => return Err(Refusal::Emit),
                };
                let budget = Place::Cx(self.l.cx.budget);
                if let Some(held) = held {
                    self.m.store64(held, budget)?;
                }
                self.moves(&self.alloc(n).saves)?;
                self.sync(n)?;
                let arg = RtArg::Imm(u64::from(slot) | self.l.runtime.poll_bit);
                self.enter_frames(n, &[])?;
                self.m.call_rt(self.l.rt.poll_loop, self.off(n), arg)?;
                let threw = self.m.new_label();
                self.m
                    .br_eq64(self.machine.acc, Src64::Imm(0), true, threw)?;
                self.cold.push(Cold::Throw {
                    label: threw,
                    off: self.off(n),
                });
                self.leave_frames(n)?;
                self.restore(n)?;
                if let Some(held) = held {
                    self.m.load64(held, budget)?;
                }
                Ok(self.m.jmp(back)?)
            }
            Cold::Site {
                slow,
                spent,
                back,
                n,
            } => {
                let site = self.g.site(n).ok_or(Refusal::Emit)?;
                let inline = self.g.frame_of(n).and_then(|s| s.inline);
                let inline = inline.and_then(|i| self.g.inlines.get(i as usize));
                let registers = inline.map_or(self.g.register_count, |f| f.registers);
                self.m.bind(spent)?;
                self.m.budget_inc(self.l.cx.budget)?;
                self.m.bind(slow)?;
                self.site_way(n, site, registers)?;
                Ok(self.m.jmp(back)?)
            }
            Cold::Lost { label, n } => {
                self.m.bind(label)?;
                let Op::AddField { next, .. } = self.g.node(n).op else {
                    return Err(Refusal::Emit);
                };
                // The step is done, and the frames are whole.
                let up = self.up(n)?;
                self.m.add_signed(self.machine.vm_fp, up)?;
                self.m.imm64(self.machine.acc, self.l.values.undefined)?;
                self.seams.out(&mut self.m, Way::At(next))
            }
            Cold::SelfTarget {
                label,
                back,
                n,
                cell,
            } => {
                self.m.bind(label)?;
                let (a, (t, u), exit) = (self.gp(n, 0)?, self.temps(n)?, self.exit(n)?);
                let o = self.l.object;
                if !cell {
                    self.m.check_cell(a, exit)?;
                }
                self.m
                    .br_byte(near(a, o.kind)?, o.function_kind, false, exit)?;
                self.m.load64(t, Place::Frame(self.l.frame.function_info))?;
                self.m.load64(u, near(a, o.function_info)?)?;
                self.m.br_eq64(u, Src64::Reg(t), false, exit)?;
                Ok(self.m.jmp(back)?)
            }
            Cold::Memory { label, arm } => {
                self.m.bind(label)?;
                self.memory_arm(arm)
            }
        }
    }

    /// The registers of `saves` again, after the call of a cold block.
    fn restore(&mut self, n: NodeId) -> Result<(), Refusal> {
        debug_assert_eq!(self.g.node(n).op.safepoint(), Safepoint::Cold);
        self.poison_registers(n)?;
        for m in &self.alloc(n).saves {
            self.move_value(m.value, m.to, m.from)?;
        }
        Ok(())
    }
}

/// The stores of the safepoint `n`: the value, its place, and the slot as a [`Loc::Home`].
fn stores(g: &Graph, passed: &Passed, alloc: &Allocation, n: NodeId) -> Vec<(NodeId, Loc, Loc)> {
    let missing = passed.sync.unsynced(n);
    let places = &alloc.nodes[n.index()].state;
    let regs = g.frame_of(n).map_or(&[][..], |s| &s.regs);
    // Both lists are in the order of the registers.
    let mut out = Vec::with_capacity(missing.len());
    let mut left = missing.iter().peekable();
    for (&(r, v), &from) in regs.iter().zip(places) {
        if left.next_if_eq(&&(r, v)).is_some() {
            out.push((v, from, Loc::Home(r)));
        }
    }
    out
}

/// True if some list of parallel moves needs one more native slot.
fn extra_slot(g: &Graph, passed: &Passed, alloc: &Allocation) -> bool {
    let cycle = |list: &[Move]| {
        let ends: Vec<(Loc, Loc)> = list.iter().map(|m| (m.from, m.to)).collect();
        needs_slot(&ends)
    };
    alloc.nodes.iter().any(|a| cycle(&a.before))
        || alloc.at_start.iter().chain(&alloc.at_end).any(|l| cycle(l))
        || g.order().any(|n| {
            let safepoint = g.node(n).op.safepoint() != Safepoint::None;
            safepoint && {
                let list = stores(g, passed, alloc, n);
                let ends: Vec<(Loc, Loc)> = list.iter().map(|&(_, a, b)| (a, b)).collect();
                needs_slot(&ends)
            }
        })
}

/// The register whose slot has the accumulator of the store `n`, if the stores of its slow arm write another
/// value there.
fn acc_below(g: &Graph, passed: &Passed, alloc: &Allocation, n: NodeId) -> Option<Register> {
    let state = g.frame_of(n).filter(|s| s.acc.is_some())?;
    let from = alloc.nodes[n.index()].state.get(state.acc_place()?);
    let Some(&Loc::Home(r)) = from else {
        return None;
    };
    let mut written = passed.sync.unsynced(n).iter();
    written.any(|w| w.0 == r).then_some(r)
}

/// True if some store needs one more native slot for that accumulator.
fn acc_slot(g: &Graph, passed: &Passed, alloc: &Allocation) -> bool {
    let store = |n: NodeId| g.node(n).op.is_effect() && g.node(n).op.safepoint() == Safepoint::Cold;
    g.order()
        .any(|n| store(n) && acc_below(g, passed, alloc, n).is_some())
}

/// The word at `offset` of the cell in `r`.
fn near(r: Gp, offset: u32) -> Result<Place, Refusal> {
    let offset = i32::try_from(offset).map_err(|_| Refusal::Emit)?;
    Ok(Place::At(r, offset))
}

/// The condition that is true for the numbers at or above a limit.
const NOT_BELOW: Cond = Cond::Ge;

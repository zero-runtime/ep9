//! What the bytecode says about the state at the start of each instruction, so that a template
//! leaves out a load or a test that an instruction before it did.
//!
//! ```text
//!  a fact                         comes from                          ends at
//!  the accumulator = register r   `Star r`, `Ldar r`, a `Star` form   a write of r or of the accumulator
//!  the accumulator is an int32    `LdaSmi`, `LdaZero`, a bit operator a write of the accumulator
//!                                 or a shift with a constant
//!  the receiver is a cell         a named access of the receiver      never (no write of it in the function)
//!  a context chain is there       a context load or store through it  a write of its register, `PushContext`,
//!                                                                     `PopContext`
//! ```
//!
//! **On every way.** A fact holds on the hit path and after each miss, each step call and each jump:
//! [`Block::new`] walks the bytecode until nothing changes, and where 2 ways meet it keeps what both
//! have. So the text needs no second entry of an instruction.
//!
//! - The context chain: a context access that comes to its end has found each context and the slot
//!   (for a bad one the frame goes on in T0). The kind, the slot count and the outer context of a
//!   CONTEXT cell never change, and only `PushContext` and `PopContext` write the current context of a
//!   frame. The first access tests for the highest slot that the function uses ([`needs`]), so a later
//!   one with a higher slot needs no test.
//! - The receiver: the first named access of it goes to T0 for a receiver that is no cell
//!   ([`Emitter::prove_receiver`]), and T0 runs the rest of that frame. This is a guard that no frame
//!   takes: the facts are for sloppy code and class constructors only, which get an object
//!   ([`object_receiver`]). Other strict code can get a number or a boolean. There a guard would
//!   send such a call to T0, up to a poll of its next loop, so each access keeps its test, and a number
//!   takes the miss of the access.
//!
//! **At the start of a frame.** The walk starts with no fact at offset 0. A generator comes in there too:
//! its text goes to the resume point by a switch.
//!
//! **At a loop header, from T0** (`templates/loop_entry.rs`). T0 proves nothing: it reads a receiver and a
//! context as they come, with no test of the highest slot. So [`Emitter::loop_needs`] gives the facts of the
//! header with its entry, and the VM tests them on the frame before the jump. With that the entry is one more
//! way to the header on which they hold. The accumulator is no fact there: a back edge brings none.
//!
//! **The jump after a compare** ([`Emitter::moved_jump`]). A `JumpIfTrue` or `JumpIfFalse` that only
//! the miss of its compare reaches has its plain template in a cold block, and the compare falls
//! through to the instruction after it. The compare then writes the accumulator only when an
//! instruction on the 2 ways can read it ([`Emitter::acc_dead`]); else it keeps its Value.

use ep9_bytecode::{
    AccUse, Constant, Handler, Instruction, Instructions, OPCODE_COUNT, OPCODES, Opcode,
    OpcodeFlags, OperandKind, decode_at,
};
use ep9_masm::Label;

use super::{Cold, Emitter};
use crate::ops::R;
use crate::request::{CompileRequest, Refusal, flags};
use crate::translate::{ContextNeed, LoopNeeds};

/// The register operand of the receiver.
const RECEIVER: i32 = -1;

/// [`Chain::from`] of the current context (no register operand has this number).
const CURRENT: i32 = i32::MIN;

/// The most rounds over the bytecode; a function that needs more gets no facts.
const ROUNDS: usize = 8;

/// The most registers with a context that [`needs`] looks at.
const REGISTERS: usize = 8;

/// The most instructions that [`Emitter::acc_dead`] reads on 1 way.
const LOOK: usize = 4;

/// The opcodes that write a register: the walk asks this for each instruction.
static WRITES: [bool; OPCODE_COUNT] = {
    let mut t = [false; OPCODE_COUNT];
    let mut op = 0;
    while op < OPCODE_COUNT {
        let mut k = 0;
        while k < OPCODES[op].operands.len() {
            t[op] |= matches!(
                OPCODES[op].operands[k].kind,
                OperandKind::RegOut
                    | OperandKind::RegInOut
                    | OperandKind::RegOutPair
                    | OperandKind::RegOutTriple
                    | OperandKind::RegOutList
            );
            k += 1;
        }
        op += 1;
    }
    t
};

/// A context `depth` hops out from the register `from`, with at least `slots` slots (0: no chain).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Chain {
    from: i32,
    depth: i32,
    slots: i32,
}

/// What holds at the start of an instruction.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Facts {
    /// The register operand whose value the accumulator has.
    pub(super) acc: Option<i32>,
    /// The accumulator is an int32.
    pub(super) int32: bool,
    /// The receiver is a cell.
    pub(super) receiver: bool,
    chains: [Chain; 3],
}

impl Facts {
    /// What holds when `self` or `other` holds.
    fn meet(self, other: Facts) -> Facts {
        Facts {
            acc: self.acc.filter(|_| self.acc == other.acc),
            int32: self.int32 && other.int32,
            receiver: self.receiver && other.receiver,
            chains: self.chains.map(|c| Chain {
                slots: c.slots.min(other.slots(c.from, c.depth)),
                ..c
            }),
        }
    }

    /// The slots that the context `depth` hops out from `from` has for sure.
    fn slots(&self, from: i32, depth: i32) -> i32 {
        let mut known = self.chains.iter();
        known
            .find(|c| c.slots > 0 && c.from == from && c.depth == depth)
            .map_or(0, |c| c.slots)
    }

    /// The context `depth` hops out from `from` has `slots` slots.
    fn chain(&mut self, from: i32, depth: i32, slots: i32) {
        if self.slots(from, depth) >= slots {
            return;
        }
        let same = |c: &Chain| c.slots > 0 && c.from == from && c.depth == depth;
        let at = self.chains.iter().position(same);
        let at = at.or_else(|| self.chains.iter().position(|c| c.slots == 0));
        // With no free place the oldest chain goes.
        let at = at.unwrap_or_else(|| {
            self.chains.rotate_left(1);
            self.chains.len() - 1
        });
        self.chains[at] = Chain { from, depth, slots };
    }

    /// The contexts from `from` on that are there for sure: `Some(d)` for those up to `d` hops out.
    fn hops(&self, from: i32) -> Option<i32> {
        let known = self.chains.iter().filter(|c| c.slots > 0);
        known.filter(|c| c.from == from).map(|c| c.depth).max()
    }

    /// Ends the chains that start at `from`.
    fn drop_chains(&mut self, from: impl Fn(i32) -> bool) {
        for c in &mut self.chains {
            if c.slots > 0 && from(c.from) {
                *c = Chain::default();
            }
        }
    }

    /// What holds after `insn`; `proves`: it proves that the receiver is a cell.
    fn after(mut self, insn: &Instruction<'_>, proves: bool, need: Option<i32>) -> Facts {
        use Opcode as O;
        if insn.opcode.info().acc.writes() {
            (self.acc, self.int32) = (None, false);
        }
        let register = WRITES[insn.opcode as usize];
        if register {
            self.acc = self.acc.filter(|&r| !writes(insn, r));
            self.drop_chains(|r| r != CURRENT && writes(insn, r));
        }
        self.receiver |= proves;
        if let Some((from, i, depth, _)) = Emitter::context_operands(insn) {
            // The operands of the bytecode have 32 bits at most.
            if let (Ok(depth), Ok(slots)) = (depth.try_into(), i.saturating_add(1).try_into()) {
                let from = from.map_or(CURRENT, |r| r as i32);
                // An access that finds its slot known does no test, and so it proves no other slot.
                if self.slots(from, depth) < slots {
                    self.chain(from, depth, need.unwrap_or(slots).max(slots));
                }
            }
            // The `Star` form can write the register of its context.
            if register {
                self.drop_chains(|r| r != CURRENT && writes(insn, r));
            }
        }
        match insn.opcode {
            O::Star | O::Ldar => self.acc = Some(insn.operand(0) as i32),
            O::LdaCurrentContextSlotStar => self.acc = Some(insn.operand(1) as i32),
            O::GetNamedPropertyStar | O::LdaContextSlotStar => {
                self.acc = Some(insn.operand(3) as i32);
            }
            // The result of a bit operator with a Number constant: a BigInt on the other side throws. (A
            // `>>>` can give a double.)
            O::LdaSmi
            | O::LdaZero
            | O::BitwiseAndSmi
            | O::BitwiseOrSmi
            | O::BitwiseXorSmi
            | O::ShiftLeftSmi
            | O::ShiftRightSmi => self.int32 = true,
            O::PushContext | O::PopContext => self.drop_chains(|r| r == CURRENT),
            _ => {}
        }
        self
    }
}

/// True if `insn` writes the register operand `r`.
fn writes(insn: &Instruction<'_>, r: i32) -> bool {
    let r = i64::from(r);
    (0..insn.operand_count()).any(|k| {
        let n = match insn.operand_kind(k) {
            OperandKind::RegOut | OperandKind::RegInOut => 1,
            OperandKind::RegOutPair => 2,
            OperandKind::RegOutTriple => 3,
            OperandKind::RegOutList => insn.operand(k + 1),
            _ => 0,
        };
        let first = insn.operand(k);
        n > 0 && (first..first.saturating_add(n)).contains(&r)
    })
}

/// True for a named access of the receiver.
fn receiver_access(insn: &Instruction<'_>) -> bool {
    use Opcode as O;
    matches!(
        insn.opcode,
        O::GetNamedProperty
            | O::GetNamedPropertyStar
            | O::SetNamedProperty
            | O::DefineNamedOwnProperty
    ) && insn.operand(0) == i64::from(RECEIVER)
}

/// True if the call gives the function an object as its receiver, and no instruction writes it: sloppy
/// code (OrdinaryCallBindThis) and a class constructor (a derived one writes it).
fn object_receiver(req: &CompileRequest<'_>, insns: &[Instruction<'_>]) -> bool {
    let strict = req.flags & flags::STRICT != 0 && req.flags & flags::CLASS_CONSTRUCTOR == 0;
    let write = |i: &Instruction<'_>| WRITES[i.opcode as usize] && writes(i, RECEIVER);
    !strict && !insns.iter().any(write)
}

/// An offset where a jump, a switch or a handler goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Join {
    at: u32,
    /// A back edge goes there.
    head: bool,
}

/// The tests that a context access has to do ([`Emitter::context_proof`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Proof {
    /// The contexts up to this many hops out are there (-1: none).
    pub(super) hops: i64,
    /// The slots that the last context has to have.
    pub(super) slots: i64,
}

/// The slots that the first access of a context has to prove, so that the later ones need no test: for
/// each context access of `insns`, in bytecode order, the highest slot (+ 1) of all accesses of the same
/// context. "The same" is a guess that only the tests of the text make sure of: a register that is
/// written 1 time at most, or the current context at 2 places with a way between them that has no
/// `PushContext` and no `PopContext`. In code of the front end each place has the context of 1 scope,
/// whatever way comes to it (`ctx_check.rs` of `ep9_frontend` tests this), so the guess holds. A wrong
/// guess gives right results, but each call of the function then ends in T0
/// (`TestControls::context_trap`).
fn needs(req: &CompileRequest<'_>, insns: &[Instruction<'_>]) -> Vec<(u32, i32)> {
    let access = |i: &Instruction<'_>| {
        let (from, slot, depth, _) = Emitter::context_operands(i)?;
        let slots = i32::try_from(slot).ok()?.checked_add(1)?;
        Some((from.map(|r| r as i32), i32::try_from(depth).ok()?, slots))
    };
    // The registers that hold a context, and whether each one is written 2 times.
    let mut registers: Vec<(i32, u32)> = Vec::new();
    for r in insns.iter().filter_map(|i| access(i)?.0) {
        if registers.len() < REGISTERS && !registers.iter().any(|x| x.0 == r) {
            registers.push((r, 0));
        }
    }
    for i in insns.iter().filter(|i| WRITES[i.opcode as usize]) {
        for r in &mut registers {
            r.1 += u32::from(writes(i, r.0));
        }
    }
    // Each access: its context (the register or the current one, the area, the depth), its slots, and
    // its place in `needs`.
    let mut needs: Vec<(u32, i32)> = Vec::new();
    let mut all: Vec<((i32, u32, i32), i32, usize)> = Vec::new();
    let mut areas = None;
    for (k, i) in insns.iter().enumerate() {
        let Some((from, depth, slots)) = access(i) else {
            continue;
        };
        let context = match from {
            // Each access of another register has an area of its own.
            Some(r) if registers.contains(&(r, 0)) || registers.contains(&(r, 1)) => (r, 0, depth),
            Some(r) => (r, k as u32 + 1, depth),
            None => {
                let areas = areas.get_or_insert_with(|| self::areas(req, insns));
                (CURRENT, area(areas, k as u32), depth)
            }
        };
        all.push((context, slots, needs.len()));
        needs.push((i.offset, slots));
    }
    all.sort_unstable();
    for same in all.chunk_by(|a, b| a.0 == b.0) {
        // In a group the slots rise.
        let most = same.last().map_or(0, |a| a.1);
        for a in same {
            needs[a.2].1 = most;
        }
    }
    needs
}

/// The areas of the instructions between which the current context stays the same: `[k]` is another
/// instruction of the area of instruction `k`, or `k` ([`area`]). The switch to the resume points of an
/// async function or a generator is no such way: each point gets the context of its suspend back.
fn areas(req: &CompileRequest<'_>, insns: &[Instruction<'_>]) -> Vec<u32> {
    let mut all: Vec<u32> = (0..insns.len() as u32).collect();
    for (k, i) in insns.iter().enumerate() {
        if matches!(i.opcode, Opcode::PushContext | Opcode::PopContext) {
            continue;
        }
        let mut join = |to: usize| {
            if to < insns.len() {
                let (a, b) = (area(&mut all, k as u32), area(&mut all, to as u32));
                all[a.max(b) as usize] = a.min(b);
            }
        };
        if !i.opcode.info().flags.contains(OpcodeFlags::TERMINATOR) {
            join(k + 1);
        }
        if i.opcode == Opcode::SwitchOnGeneratorState {
            continue;
        }
        targets(req, i, |at| {
            if let Ok(to) = insns.binary_search_by_key(&at, |i| i.offset) {
                join(to);
            }
        });
    }
    all
}

/// The first instruction of the area of `k`.
fn area(all: &mut [u32], mut k: u32) -> u32 {
    while all[k as usize] != k {
        let up = all[all[k as usize] as usize];
        all[k as usize] = up;
        k = up;
    }
    k
}

/// The facts of a function.
#[derive(Debug, Default)]
pub(super) struct Block {
    /// The slots that each context access proves ([`needs`]), in bytecode order.
    needs: Vec<(u32, i32)>,
    /// In bytecode order: the start of each instruction, and what holds there.
    facts: Vec<(u32, Facts)>,
    /// In bytecode order, each offset 1 time.
    joins: Vec<Join>,
    /// The place in `facts` of the last question.
    at: usize,
    /// A named access of the receiver proves that it is a cell: [`object_receiver`], and a later access
    /// needs it.
    prove: bool,
}

impl Block {
    pub(super) fn new(req: &CompileRequest<'_>) -> Block {
        let mut insns = Vec::with_capacity(req.bytecode.len() / 3);
        insns.extend(Instructions::new(req.bytecode).map_while(Result::ok));
        let handler = |h: &Handler| Join {
            at: h.target,
            head: false,
        };
        let mut joins: Vec<Join> = req.handlers.iter().map(handler).collect();
        for insn in &insns {
            targets(req, insn, |at| {
                let head = at <= insn.offset;
                joins.push(Join { at, head });
            });
        }
        joins.sort_unstable();
        joins.dedup_by(|b, a| {
            let same = a.at == b.at;
            a.head |= same && b.head;
            same
        });
        let mut b = Block {
            needs: needs(req, &insns),
            joins,
            prove: object_receiver(req, &insns),
            ..Block::default()
        };
        if !b.rounds(req, &insns) {
            b.facts.clear();
        }
        // The other facts do not depend on the proof, so no second walk without it.
        b.prove = b.receiver_again(&insns);
        b
    }

    /// True if `insn` proves that the receiver is a cell.
    fn proves(&self, insn: &Instruction<'_>) -> bool {
        self.prove && receiver_access(insn)
    }

    /// The slots that the context access `insn` proves when it does its tests.
    fn need(&self, insn: &Instruction<'_>) -> Option<i32> {
        if self.needs.is_empty() || !Emitter::context_inline(insn) {
            return None;
        }
        let at = self.needs.binary_search_by_key(&insn.offset, |n| n.0);
        Some(self.needs[at.ok()?].1)
    }

    /// The place in `joins` of the offset `at`.
    fn join(&self, at: u32) -> Option<usize> {
        self.joins.binary_search_by_key(&at, |j| j.at).ok()
    }

    /// True if a named access finds a receiver that an access before it proved.
    fn receiver_again(&self, insns: &[Instruction<'_>]) -> bool {
        let mut all = insns.iter().zip(&self.facts);
        all.any(|(i, (_, f))| f.receiver && receiver_access(i))
    }

    /// The walk over the bytecode until the facts at each loop head hold at its back edges too.
    /// False when they still change after the last round.
    fn rounds(&mut self, req: &CompileRequest<'_>, insns: &[Instruction<'_>]) -> bool {
        // What the ways to each join bring; `back`: the back edges of the rounds before.
        let mut back: Vec<Option<Facts>> = vec![None; self.joins.len()];
        let join = |to: &mut Option<Facts>, f: Facts| *to = Some(to.map_or(f, |g| g.meet(f)));
        self.facts.reserve(insns.len());
        for h in req.handlers {
            if let Some(j) = self.join(h.target) {
                back[j] = Some(Facts::default());
            }
        }
        for _ in 0..ROUNDS {
            let mut into = back.clone();
            self.facts.clear();
            let (mut state, mut changed, mut j) = (Some(Facts::default()), false, 0);
            for insn in insns {
                let at = insn.offset;
                while self.joins.get(j).is_some_and(|to| to.at < at) {
                    j += 1;
                }
                let here = self.joins.get(j).filter(|to| to.at == at);
                // No way in: the facts of a function start.
                let mut f = match (state, here.and_then(|_| into[j])) {
                    (Some(a), Some(b)) => a.meet(b),
                    (a, b) => a.or(b).unwrap_or_default(),
                };
                // `JumpLoop` leaves no value in the accumulator: known before the back edge comes.
                if here.is_some_and(|to| to.head) {
                    (f.acc, f.int32) = (None, false);
                }
                self.facts.push((at, f));
                let out = f.after(insn, self.proves(insn), self.need(insn));
                targets(req, insn, |to| {
                    let Some(k) = self.join(to) else {
                        return;
                    };
                    if to > at {
                        join(&mut into[k], out);
                        return;
                    }
                    let head = self.facts.binary_search_by_key(&to, |&(o, _)| o);
                    let head = head.map_or_else(|_| Facts::default(), |i| self.facts[i].1);
                    if head.meet(out) != head {
                        join(&mut back[k], out);
                        changed = true;
                    }
                });
                let ends = insn.opcode.info().flags.contains(OpcodeFlags::TERMINATOR);
                state = (!ends).then_some(out);
            }
            if !changed {
                return true;
            }
        }
        false
    }

    /// The loop headers, by offset, each with what the text takes for true there.
    fn heads(&self) -> impl Iterator<Item = (u32, Facts)> {
        self.joins.iter().filter(|j| j.head).map(|j| {
            let at = self.facts.binary_search_by_key(&j.at, |&(o, _)| o);
            let mut f = at.map_or_else(|_| Facts::default(), |i| self.facts[i].1);
            f.receiver &= self.prove;
            (j.at, f)
        })
    }

    /// What holds at the start of the instruction at `off`. The questions come in bytecode order.
    fn at(&mut self, off: u32) -> Facts {
        while self.facts.get(self.at).is_some_and(|&(o, _)| o < off) {
            self.at += 1;
        }
        let f = self.facts.get(self.at).filter(|&&(o, _)| o == off);
        let mut f = f.map_or_else(Facts::default, |&(_, f)| f);
        f.receiver &= self.prove;
        f
    }
}

/// Calls `to` with each offset where `insn` can go, but for the next instruction.
fn targets(req: &CompileRequest<'_>, insn: &Instruction<'_>, mut to: impl FnMut(u32)) {
    let table = match insn.opcode {
        Opcode::SwitchOnSmi => insn.operand(0),
        Opcode::SwitchOnGeneratorState => insn.operand(1),
        _ => return insn.jump_target().into_iter().for_each(to),
    };
    let table = usize::try_from(table)
        .ok()
        .and_then(|k| req.constants.get(k));
    if let Some(Constant::JumpTable(t)) = table {
        // The distance 0 is a hole of the table.
        let all = t.iter().filter(|&&d| d != 0);
        all.filter_map(|&d| insn.offset.checked_add(d))
            .for_each(&mut to);
    }
}

impl Emitter<'_, '_> {
    /// At the start of `insn`: what the op set and the templates know there.
    pub(super) fn know(&mut self, insn: &Instruction<'_>) -> Result<(), Refusal> {
        let f = self.block.at(insn.offset);
        self.facts = f;
        let receiver = self.slot(i64::from(RECEIVER));
        let acc = f.acc.map(|r| self.slot(i64::from(r)));
        self.known.set(acc, f.receiver.then_some(receiver));
        if !f.receiver && self.block.proves(insn) {
            self.prove_receiver(insn, receiver)?;
        }
        Ok(())
    }

    /// The loop headers, by offset, each with what a frame of T0 has to show before it goes on there.
    pub(super) fn loop_needs(&self) -> Vec<(u32, LoopNeeds)> {
        let needs = |(at, f): (u32, Facts)| {
            debug_assert!(
                f.acc.is_none() && !f.int32,
                "a back edge brings no accumulator"
            );
            let known = f.chains.iter().filter(|c| c.slots > 0);
            let contexts = known.map(|c| ContextNeed {
                from: (c.from != CURRENT).then_some(c.from),
                depth: c.depth.unsigned_abs(),
                slots: c.slots.unsigned_abs(),
            });
            let contexts = contexts.collect();
            let receiver = f.receiver;
            (at, LoopNeeds { receiver, contexts })
        };
        self.block.heads().map(needs).collect()
    }

    /// The first named access of the receiver on some way: T0 = the receiver, a cell. For another
    /// receiver the frame goes on in T0 from here.
    fn prove_receiver(&mut self, insn: &Instruction<'_>, slot: i64) -> Result<(), Refusal> {
        let label = self.leave_block(insn, false);
        self.ops.ld_slot(R::T0, slot)?;
        self.ops
            .is_cell(R::T0, self.req.layout.values.not_cell_mask, label)?;
        self.known.cell(slot);
        Ok(())
    }

    /// The tests of the context access `insn` of slot `i`, `depth` hops out from the register `from`
    /// (`None`: the current context). `None`: no test, for an access before it did them on every way.
    pub(super) fn context_proof(
        &self,
        insn: &Instruction<'_>,
        from: Option<i64>,
        i: i64,
        depth: i64,
    ) -> Option<Proof> {
        let from = from.map_or(CURRENT, |r| r as i32);
        let bias = i64::from(self.req.tests.slot_bias / 8);
        // (`Emitter::context_inline`: the depth and the index are small.)
        if i64::from(self.facts.slots(from, depth as i32)) > i + bias {
            return None;
        }
        let need = self.block.need(insn).map_or(0, i64::from);
        Some(Proof {
            hops: self.facts.hops(from).map_or(-1, i64::from),
            slots: need.max(i + 1) + bias,
        })
    }

    /// True if no instruction reads the accumulator that the way to `off` brings.
    pub(super) fn acc_dead(&self, mut off: u32) -> bool {
        for _ in 0..LOOK {
            let Ok(insn) = decode_at(self.req.bytecode, off) else {
                return false;
            };
            let info = insn.opcode.info();
            match info.acc {
                AccUse::Write => return true,
                AccUse::Read | AccUse::ReadWrite => return false,
                AccUse::None => {}
            }
            off = match insn.opcode {
                Opcode::Jump => match insn.jump_target() {
                    Some(to) => to,
                    None => return false,
                },
                Opcode::Mov | Opcode::PopContext => insn.next_offset(),
                _ => return false,
            };
        }
        false
    }

    /// True if a jump, a switch or a handler goes to the instruction at `off`.
    pub(super) fn is_join(&self, off: u32) -> bool {
        self.block.join(off).is_some()
    }

    /// Takes the jump at `off`, right after the compare that jumps for it, out of the body, when
    /// only the miss of the compare goes there. True if it did: then the body goes on at the
    /// instruction after the jump.
    pub(super) fn move_jump(&mut self, off: u32) -> bool {
        if !self.is_join(off) {
            self.moved = Some(off);
        }
        self.moved == Some(off)
    }

    /// The cold block of a jump that [`Emitter::move_jump`] took, at its place in the bytecode.
    pub(super) fn moved_jump(&mut self, insn: &Instruction<'_>) -> Result<bool, Refusal> {
        if self.moved != Some(insn.offset) {
            return Ok(false);
        }
        let label = self.label(insn.offset)?;
        self.cold.push(Cold::Jump {
            label,
            off: insn.offset,
        });
        Ok(true)
    }

    /// The block of [`Cold::Jump`]: the plain template, then the jump to the next instruction.
    pub(super) fn jump_block(&mut self, off: u32) -> Result<(), Refusal> {
        let insn = decode_at(self.req.bytecode, off).map_err(|_| Refusal::Bytecode(off))?;
        // A ToBoolean jump comes here from the miss of `x & imm` only ([`Emitter::mask_test`]).
        self.facts.int32 = matches!(
            insn.opcode,
            Opcode::JumpIfToBooleanTrue | Opcode::JumpIfToBooleanFalse
        );
        self.inline(&insn, crate::classes::Miss::None)?;
        let next: Label = self.label(insn.next_offset())?;
        Ok(self.ops.jmp(next)?)
    }
}

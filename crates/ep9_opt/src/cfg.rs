//! The control flow of the bytecode, and the live registers before each instruction.
//!
//! ```text
//!  bytecode ─decode all─> instructions ─leaders─> blocks ─┬─> flow: every edge that T0 can take
//!                                                         │     (jumps, switch tables, the code
//!                                                         │     after a leave)
//!                                                         │        └─backward, to a fixed point─> liveness
//!                                                         └─> succs: the edges that stay in the
//!                                                               compiled code
//!                                                                  └─from offset 0─> `compiled`
//!
//!  dense index   0 = the receiver   1..=P = a0..   P+1.. = r0..   last = the accumulator
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | C1 | The liveness is that of the whole function in T0, not only of the compiled blocks: after a leave, an exit or a throw T0 goes on with the same frame |
//! | C2 | A throw in a try range goes to the innermost handler. So its live registers, and its context register, are live before **each** instruction of the range. The accumulator is not: it gets the exception |
//! | C3 | A block that only a handler or the code after a leave reaches is not compiled ([`BcBlock::compiled`]). A handler always runs in T0 |
//! | C4 | A leave ends its block, and has no successor. `TestControls::leave_at` makes a leave of any instruction |
//! | C6 | The successors of a `SwitchOnSmi` are the next instruction, then its cases. One with more than [`MOST_CASES`] is a leave |
//! | C5 | Only `JumpLoop` goes back, and its target dominates it; any other flow is `Refusal::Bytecode` |
//!
//! Code for a frame that is in a loop already ([`CompileRequest::osr`]): the header of loop 2 below, in loop 1.
//!
//! ```text
//!  bytecode     | before | header 1 .. | loop 2 | .. JumpLoop 1 | after |
//!  the blocks   | entry | loop 2 | .. JumpLoop 1 | header 1 .. loop 2 .. JumpLoop 1 | after |
//!                         the rest of the round     the whole loop 1
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | L1 | Block 0 is the entry: it has no instruction, and goes to the loop of the frame. The blocks before that loop are not there |
//! | L2 | Each loop around it is there twice: the rest of the round that the frame is in, then the whole loop. So each loop still has one way in, and each forward edge goes to a later block |
//! | L3 | An edge out of a part goes to the next part that has its target |
//! | L4 | The instructions are there once: a copy of a block has the same range of [`Cfg::insns`], and [`BcBlock::copy`] says which one it is |

use core::ops::Range;
use std::collections::BTreeSet;

use ep9_bytecode::{Constant, Instruction, Instructions, Opcode, OpcodeFlags, Register, decode_at};

use crate::effects::{self, Fallback, FrameReads};
use crate::ir::analysis::{BitSet, dominates, dominators};
use crate::request::{CompileRequest, Refusal};

/// The most cases of a switch in the compiled code (rule C6).
pub const MOST_CASES: usize = 8;

/// One instruction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Insn {
    /// Its offset (of its prefix, if it has one).
    pub offset: u32,
    /// The offset after it.
    pub next: u32,
    /// Its opcode.
    pub opcode: Opcode,
    /// The target of a jump.
    pub target: Option<u32>,
    /// The generic form: the row of the opcode, or a leave by the test switch.
    pub fallback: Fallback,
}

/// A basic block of the bytecode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BcBlock {
    /// The offset of its first instruction.
    pub start: u32,
    /// Its instructions, as indexes of [`Cfg::insns`].
    pub insns: Range<usize>,
    /// Where the compiled code goes on: block indexes. For a conditional jump the next instruction,
    /// then the target. Empty after a return and after a leave.
    pub succs: Vec<usize>,
    /// The compiled blocks that go here, in block order.
    pub preds: Vec<usize>,
    /// True if the compiled code can reach the block.
    pub compiled: bool,
    /// True for the target of a compiled `JumpLoop`.
    pub loop_header: bool,
    /// The copies of this block before this one (rule L4).
    pub copy: u32,
}

/// The blocks and the liveness of one function.
#[derive(Clone, Debug)]
pub struct Cfg {
    /// Every instruction of the function, in offset order.
    pub insns: Vec<Insn>,
    /// The blocks, in offset order. A forward edge goes to a larger index.
    pub blocks: Vec<BcBlock>,
    parameter_count: u32,
    register_count: u32,
    /// One set for each instruction: the dense indexes that are live before it.
    live: Vec<BitSet>,
}

impl Cfg {
    /// The dense index of `r`; `None` if the function has no such register.
    pub fn index(&self, r: Register) -> Option<usize> {
        index(self.parameter_count, self.register_count, r)
    }

    /// The dense index of the accumulator, and so the number of registers.
    pub fn acc(&self) -> usize {
        width(self.parameter_count, self.register_count) - 1
    }

    /// The register of a dense index; `None` for the accumulator.
    pub fn register(&self, i: usize) -> Option<Register> {
        let p = self.parameter_count as usize;
        match i {
            0 => Some(Register::RECEIVER),
            _ if i <= p => Some(Register::parameter((i - 1) as u32)),
            _ if i < self.acc() => Some(Register::local((i - 1 - p) as u32)),
            _ => None,
        }
    }

    /// The live registers before instruction `i`, in the order of a frame state.
    pub fn live_before(&self, i: usize) -> impl Iterator<Item = Register> + '_ {
        self.live[i].iter().filter_map(|x| self.register(x))
    }

    /// True if `r` is live before instruction `i`.
    pub fn is_live(&self, i: usize, r: Register) -> bool {
        self.index(r).is_some_and(|x| self.live[i].contains(x))
    }

    /// True if the accumulator is live before instruction `i`.
    pub fn acc_is_live(&self, i: usize) -> bool {
        self.live[i].contains(self.acc())
    }

    /// The block that starts at `offset`.
    pub fn block_at(&self, offset: u32) -> Option<usize> {
        self.blocks.binary_search_by_key(&offset, |b| b.start).ok()
    }

    /// The instruction at `offset`, as an index of [`Cfg::insns`].
    pub fn insn_at(&self, offset: u32) -> Option<usize> {
        self.insns.binary_search_by_key(&offset, |x| x.offset).ok()
    }
}

fn width(params: u32, regs: u32) -> usize {
    2 + params as usize + regs as usize
}

fn index(params: u32, regs: u32, r: Register) -> Option<usize> {
    match (r.local_index(), r.parameter_index()) {
        (Some(i), _) if i < regs => Some(1 + params as usize + i as usize),
        (_, Some(k)) if k < params => Some(1 + k as usize),
        _ if r.is_receiver() => Some(0),
        _ => None,
    }
}

/// The instruction at `offset`, with its operands.
pub fn decode<'a>(req: &CompileRequest<'a>, offset: u32) -> Result<Instruction<'a>, Refusal> {
    decode_at(req.bytecode, offset).map_err(|_| Refusal::Bytecode(offset))
}

/// The blocks and the liveness of the function of `req`.
pub fn build(req: &CompileRequest<'_>) -> Result<Cfg, Refusal> {
    let (params, regs) = (req.parameter_count, req.register_count);
    let width = width(params, regs);
    let acc = width - 1;
    let len = req.bytecode.len() as u32;

    // The instructions, with what each one reads and writes.
    let mut insns: Vec<Insn> = Vec::new();
    let mut uses: Vec<(BitSet, BitSet)> = Vec::new();
    let mut tables: Vec<(usize, Vec<u32>)> = Vec::new();
    let mut at = 0;
    for insn in Instructions::new(req.bytecode) {
        let insn = insn.map_err(|_| Refusal::Bytecode(at))?;
        at = insn.next_offset();
        let bad = Refusal::Bytecode(insn.offset);
        let row = effects::row(insn.opcode);
        let mut fallback = match row.fallback {
            Fallback::Refuse => return Err(Refusal::MappedArguments),
            _ if req.tests.leave_at == Some(insn.offset) => Fallback::Leave,
            f => f,
        };
        let (mut reads, mut writes) = (BitSet::new(width), BitSet::new(width));
        let mut fits = true;
        effects::for_each_read(&insn, |r| match index(params, regs, r) {
            Some(x) => {
                reads.insert(x);
            }
            None => fits = false,
        });
        for r in effects::writes(&insn).iter() {
            writes.insert(index(params, regs, r).ok_or(bad)?);
        }
        if !fits {
            return Err(bad);
        }
        let all = match row.frame {
            FrameReads::Operands => 0..0,
            FrameReads::Parameters => 1..1 + params as usize,
            FrameReads::All => 0..acc,
        };
        for x in all {
            reads.insert(x);
        }
        if effects::reads_acc(insn.opcode) {
            reads.insert(acc);
        }
        if effects::writes_acc(insn.opcode) {
            writes.insert(acc);
        }
        let flags = insn.opcode.info().flags;
        if flags.contains(OpcodeFlags::SWITCH) {
            // `SwitchOnSmi`: operand 0 is the table. The generator switch is in no function that
            // gets here.
            let table = match (insn.opcode, req.constants) {
                (Opcode::SwitchOnSmi, c) => c.get(insn.unsigned(0) as usize),
                _ => None,
            };
            let Some(Constant::JumpTable(t)) = table else {
                return Err(bad);
            };
            let targets = t.iter().map(|&d| insn.offset.saturating_add(d)).collect();
            if t.len() > MOST_CASES {
                fallback = Fallback::Leave;
            }
            tables.push((insns.len(), targets));
        }
        insns.push(Insn {
            offset: insn.offset,
            next: insn.next_offset(),
            opcode: insn.opcode,
            target: insn.jump_target(),
            fallback,
        });
        uses.push((reads, writes));
    }
    if insns.is_empty() {
        return Err(Refusal::Bytecode(0));
    }

    // The blocks.
    let ends = |x: &Insn| {
        x.target.is_some()
            || x.opcode.info().flags.contains(OpcodeFlags::TERMINATOR)
            || x.fallback == Fallback::Switch
            || x.fallback == Fallback::Leave
    };
    let mut leaders = BTreeSet::from([0u32]);
    for x in &insns {
        leaders.extend(x.target);
        if ends(x) {
            leaders.insert(x.next);
        }
    }
    leaders.extend(tables.iter().flat_map(|(_, t)| t.iter().copied()));
    leaders.extend(req.handlers.iter().map(|h| h.target));
    leaders.remove(&len);
    let mut blocks: Vec<BcBlock> = Vec::new();
    for (i, x) in insns.iter().enumerate() {
        if leaders.remove(&x.offset) {
            blocks.push(BcBlock {
                start: x.offset,
                insns: i..i,
                succs: Vec::new(),
                preds: Vec::new(),
                compiled: false,
                loop_header: false,
                copy: 0,
            });
        }
        if let Some(b) = blocks.last_mut() {
            b.insns.end = i + 1;
        }
    }
    // A target that is no instruction start.
    if let Some(&t) = leaders.first() {
        return Err(Refusal::Bytecode(t));
    }
    let block_of = |offset: u32| blocks.binary_search_by_key(&offset, |b| b.start).ok();

    // The edges: `flow` for the liveness, `succs` for the compiled code.
    let mut flow: Vec<Vec<usize>> = Vec::new();
    let mut succs: Vec<Vec<usize>> = Vec::new();
    for b in &blocks {
        let last = b.insns.end - 1;
        let x = &insns[last];
        let mut out = Vec::new();
        if !x.opcode.info().flags.contains(OpcodeFlags::TERMINATOR) {
            out.push(block_of(x.next).ok_or(Refusal::Bytecode(x.offset))?);
        }
        if let Some(t) = x.target {
            if (t <= x.offset) != (x.opcode == Opcode::JumpLoop) {
                return Err(Refusal::Bytecode(x.offset));
            }
            out.push(block_of(t).ok_or(Refusal::Bytecode(x.offset))?);
        }
        if let Ok(k) = tables.binary_search_by_key(&last, |t| t.0) {
            for &t in &tables[k].1 {
                out.push(block_of(t).ok_or(Refusal::Bytecode(x.offset))?);
            }
        }
        succs.push(if x.fallback == Fallback::Leave {
            Vec::new()
        } else {
            out.clone()
        });
        flow.push(out);
    }

    // The innermost handler of each instruction: the last entry whose range holds it.
    let mut handlers: Vec<Option<(usize, usize)>> = Vec::with_capacity(insns.len());
    for x in &insns {
        let h = req
            .handlers
            .iter()
            .rev()
            .find(|h| h.start <= x.offset && x.offset < h.end);
        handlers.push(match h {
            Some(h) => {
                let bad = Refusal::Bytecode(h.target);
                let block = block_of(h.target).ok_or(bad)?;
                Some((block, index(params, regs, h.context).ok_or(bad)?))
            }
            None => None,
        });
    }

    // The liveness. The sets of the blocks only grow, so it ends.
    let mut live = vec![BitSet::new(width); insns.len()];
    let mut live_in = vec![BitSet::new(width); blocks.len()];
    let mut changed = true;
    while changed {
        changed = false;
        for (bi, b) in blocks.iter().enumerate().rev() {
            let mut now = BitSet::new(width);
            for &s in &flow[bi] {
                now.union_with(&live_in[s]);
            }
            for i in b.insns.clone().rev() {
                for w in uses[i].1.iter() {
                    now.remove(w);
                }
                now.union_with(&uses[i].0);
                if let Some((block, context)) = handlers[i] {
                    let had = now.contains(acc);
                    now.union_with(&live_in[block]);
                    if !had {
                        now.remove(acc);
                    }
                    now.insert(context);
                }
                live[i].clone_from(&now);
            }
            changed |= live_in[bi].union_with(&now);
        }
    }

    if let Some(header) = req.osr {
        let t = block_of(header).ok_or(Refusal::Bytecode(header))?;
        (blocks, succs) = from_loop(&blocks, &succs, t).ok_or(Refusal::Bytecode(header))?;
    }

    // The compiled blocks.
    let mut work = vec![0];
    while let Some(b) = work.pop() {
        if !blocks[b].compiled {
            blocks[b].compiled = true;
            work.extend(succs[b].iter().copied());
        }
    }
    for (b, out) in succs.into_iter().enumerate() {
        if blocks[b].compiled {
            for &s in &out {
                blocks[s].preds.push(b);
                blocks[s].loop_header |= s <= b;
            }
            blocks[b].succs = out;
        }
    }
    let preds: Vec<Vec<usize>> = blocks.iter().map(|b| b.preds.clone()).collect();
    let idom = dominators(&preds);
    for (b, block) in blocks.iter().enumerate() {
        for &s in &block.succs {
            if s <= b && !dominates(&idom, s, b) {
                return Err(Refusal::Bytecode(insns[block.insns.end - 1].offset));
            }
        }
    }

    Ok(Cfg {
        insns,
        blocks,
        parameter_count: params,
        register_count: regs,
        live,
    })
}

/// The blocks and the edges for a frame at the header of the loop that starts with block `t` (rules L1 to L4);
/// `None` if two loops overlap.
#[allow(clippy::type_complexity)]
fn from_loop(
    blocks: &[BcBlock],
    succs: &[Vec<usize>],
    t: usize,
) -> Option<(Vec<BcBlock>, Vec<Vec<usize>>)> {
    // The last block that goes back to each block.
    let mut last: Vec<Option<usize>> = vec![None; blocks.len()];
    for (b, out) in succs.iter().enumerate() {
        for &s in out.iter().filter(|&&s| s <= b) {
            last[s] = Some(b);
        }
    }
    // The parts, as ranges of old blocks. The loop has no back edge if its `JumpLoop` is a leave (a test).
    let mut end = last[t].map_or(t, |e| e + 1);
    let mut parts = Vec::new();
    if end > t {
        parts.push(t..end);
    }
    for h in (0..t).rev() {
        let Some(e) = last[h].filter(|&e| e >= t) else {
            continue;
        };
        if e + 1 < end {
            return None;
        }
        parts.push(end..e + 1);
        parts.push(h..e + 1);
        end = e + 1;
    }
    parts.push(end..blocks.len());

    let first = &blocks[t];
    let mut out = vec![BcBlock {
        insns: first.insns.start..first.insns.start,
        ..first.clone()
    }];
    let mut edges = vec![vec![1]];
    // The index of the first block of each part.
    let mut starts = Vec::with_capacity(parts.len());
    let mut copies = vec![0; blocks.len()];
    for part in &parts {
        starts.push(out.len());
        for b in part.clone() {
            let copy = copies[b];
            copies[b] += 1;
            out.push(BcBlock {
                copy,
                ..blocks[b].clone()
            });
            edges.push(Vec::new());
        }
    }
    for (i, part) in parts.iter().enumerate() {
        for b in part.clone() {
            for &s in &succs[b] {
                let j = (i..parts.len()).find(|&j| parts[j].contains(&s))?;
                edges[starts[i] + b - part.start].push(starts[j] + s - parts[j].start);
            }
        }
    }
    Some((out, edges))
}

//! The output of [`crate::compile`]: one code object as plain values. The caller finalizes the code,
//! registers the unwind rows and installs the deopt bytes.
//!
//! ```text
//!  Product
//!    desc    one instruction stream with relocations ──> finalize_jit
//!    deopt   the H29 bytes: one exit record for each guard and for each added field ──> the side table of the isolate
//!    unwind  the rows of the native record and of the spill area ──> DWARF CFI or Win64 codes
//!    osr     (bytecode offset, text offset): 1 for a request with a loop header, else empty
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | R1 | The same request gives the same product, but for the times in [`Stats`] |
//! | R2 | `exits` is the number of guards. Record k of `deopt` is guard k of the graph, sorted by the text offset of its stub: the stubs are in guard order. The records below them are those of the added fields that need one |

use ep9_masm::CodeDesc;

use crate::ir::Asked;

/// The code of one function.
#[derive(Clone, Debug)]
pub struct Product {
    /// The stream. Its relocations are `Local`, `Runtime`, `IcCell` and, with live ids, `HeapConst`: index k
    /// is the cell k of [`LiveIds::holders`](crate::request::LiveIds::holders).
    pub desc: CodeDesc,
    /// The deopt table in the H29 byte form.
    pub deopt: Vec<u8>,
    /// The links that the code of a unit reads, sorted (rule I9 of [`LiveIds`](crate::request::LiveIds)); empty
    /// for the code of the JIT.
    pub links: Vec<u32>,
    /// The unwind rows, in text order.
    pub unwind: Vec<UnwindRow>,
    /// The loop entries for a running frame: bytecode offset, text offset.
    pub osr: Vec<(u32, u32)>,
    /// The number of exit stubs.
    pub exits: u32,
    /// The number of native spill slots.
    pub spills: u32,
    /// Counts and times, for the tier report.
    pub stats: Stats,
}

/// Counts and times of one compile.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    /// Bytes of bytecode.
    pub bytecode: u32,
    /// Blocks of the final graph.
    pub blocks: u32,
    /// Live nodes of the final graph.
    pub nodes: u32,
    /// Guards.
    pub guards: u32,
    /// Generic steps.
    pub steps: u32,
    /// Nested calls.
    pub calls: u32,
    /// Places where T0 takes over.
    pub leaves: u32,
    /// What the property instructions ask for (`build`).
    pub asked: Asked,
    /// What of it is in the code.
    pub left: Asked,
    /// Int32 operations with fewer checks, by the ranges of their inputs.
    pub free: u32,
    /// Element ops with no test by the length.
    pub inside: u32,
    /// Loops.
    pub loops: u32,
    /// Bytes of text.
    pub text: u32,
    /// The parts of the compile time.
    pub times: Times,
}

/// The parts of the compile time, in nanoseconds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Times {
    /// `cfg` and `build`.
    pub build: u64,
    /// `pass`.
    pub pass: u64,
    /// `regalloc`.
    pub regalloc: u64,
    /// `lower`.
    pub lower: u64,
}

impl Stats {
    /// The counts of a graph.
    pub fn of(g: &crate::ir::Graph, loops: usize, bytecode: usize) -> Stats {
        use crate::ir::Op;
        let mut s = Stats {
            bytecode: bytecode as u32,
            blocks: g.blocks.len() as u32,
            loops: loops as u32,
            asked: g.asked,
            ..Stats::default()
        };
        for n in g.order() {
            let op = g.node(n).op;
            s.nodes += 1;
            s.guards += u32::from(op.is_guard());
            match op {
                Op::Step { .. } | Op::StepBranch { .. } => s.steps += 1,
                Op::CallAny => s.calls += 1,
                Op::LeaveT0 => s.leaves += 1,
                Op::CheckShape { .. } | Op::CheckShapes(_) | Op::StoreCases { .. } => {
                    s.left.shapes += 1;
                }
                Op::LoadCases(_) => {
                    s.left.shapes += 1;
                    s.left.loads += 1;
                }
                Op::Int32(op) => s.free += u32::from(op != op.checked()),
                Op::LoadElement { inside, .. } | Op::StoreElement { inside, .. } => {
                    s.inside += u32::from(inside);
                }
                Op::CheckValid { .. } => s.left.chains += 1,
                Op::LoadField { .. } | Op::LoadSlotsField { .. } => s.left.loads += 1,
                _ => {}
            }
        }
        s
    }
}

/// A register of an unwind row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UnwindReg {
    /// aarch64 x26.
    X26,
    /// aarch64 x27.
    X27,
    /// aarch64 x28.
    X28,
    /// aarch64 x29.
    X29,
    /// aarch64 x30.
    X30,
    /// aarch64 sp.
    Sp,
    /// x86-64 rbp.
    Rbp,
    /// x86-64 r13.
    R13,
    /// x86-64 r14.
    R14,
    /// x86-64 r15.
    R15,
    /// x86-64 rsp.
    Rsp,
}

/// One unwind row. `at` is the text offset from which it holds: the end of the instruction that makes
/// it true. The rows are those of `ep9_baseline::UnwindRow` and [`UnwindRow::Frame`], which T1 does not
/// need: its stack pointer has one place in the whole body. The tier maps both in one place.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UnwindRow {
    /// The CFA is `reg + off`.
    Cfa {
        /// The text offset.
        at: u32,
        /// The base register.
        reg: UnwindReg,
        /// The offset.
        off: u32,
    },
    /// The caller's value of `reg` is at `CFA - off`.
    Saved {
        /// The text offset.
        at: u32,
        /// The register.
        reg: UnwindReg,
        /// The distance below the CFA.
        off: u32,
    },
    /// `reg` has the caller's value again.
    Restored {
        /// The text offset.
        at: u32,
        /// The register.
        reg: UnwindReg,
    },
    /// Keep the rows: an epilogue starts.
    Remember {
        /// The text offset.
        at: u32,
    },
    /// Take the kept rows again: the code after an epilogue.
    RestoreState {
        /// The text offset.
        at: u32,
    },
    /// Win64 only: a push of a register in the prologue.
    Push {
        /// The end of the push.
        at: u32,
        /// The register.
        reg: UnwindReg,
    },
    /// Win64 only: a stack allocation in the prologue. The spill area of T2 is one.
    Alloc {
        /// The end of the instruction.
        at: u32,
        /// The bytes.
        size: u32,
    },
    /// Win64 only: `reg` is the frame register (`UWOP_SET_FPREG`). `reg - off` is the stack pointer of
    /// this place, so the codes before this row hold wherever the stack pointer is later: also below
    /// the dumps of an exit.
    Frame {
        /// The text offset.
        at: u32,
        /// The frame register.
        reg: UnwindReg,
        /// The distance: a multiple of 16, at most 240.
        off: u32,
    },
}

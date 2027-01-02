//! The optimizing tier T2: a function with its facts in, machine code and the deopt bytes out. It
//! holds no VM type, makes no code-space call and never panics on a verified function.
//!
//! ```text
//!  CompileRequest
//!     │ request::check ──────────────────────────────────────────────> Refusal
//!     v
//!  cfg ──> build ──> pass ──────────────────────────────> regalloc ──> lower ──> Product
//!  blocks  Graph     repr hoist gvn dce worth verify sync  Allocation   Mach a64 | x64
//!  live    guards,   └── front half ────────────────────┘ └── back half ────────┘
//!  regs    steps
//! ```
//!
//! | Module | Holds |
//! |---|---|
//! | [`request`] | the input, the VM layout as data, the refusals |
//! | [`product`] | the output |
//! | [`effects`] | one row for each opcode: what it reads, its generic form |
//! | [`mod@cfg`] | blocks and register liveness of the bytecode |
//! | [`ir`] | the graph, its rules, its text, its meaning (`eval`) |
//! | [`build`] | bytecode to graph, one file for each op family |
//! | [`pass`] | `repr`, `hoist`, `gvn`, `dce`, `worth`, `verify`, `sync` |
//! | [`regalloc`] | linear scan and its check |
//! | [`lower`] | graph and allocation to code, the seams, the exits, the deopt bytes |
//! | [`mach`] | the trait [`mach::Mach`] and its two forms, the register files, the encodings that `ep9_masm` lacks |
//!
//! | Rule of the crate | Text |
//! |---|---|
//! | L1 | Its dependencies are `ep9_masm` (with no finalizer), `ep9_bytecode` and `ep9_facts`. It has no feature gate |
//! | L2 | A refusal is a value. What the request does not have is [`Refusal::Missing`], so no caller gets wrong code |
//! | L3 | Same request, same bytes. No hash order, no address and no time is in the output but [`product::Times`] |
//! | L4 | No `unsafe` |

#![forbid(unsafe_code)]

pub mod build;
pub mod cfg;
pub mod effects;
pub mod ir;
pub mod lower;
pub mod mach;
pub mod pass;
pub mod product;
pub mod regalloc;
pub mod request;

use std::time::Instant;

pub use product::Product;
pub use request::{CompileRequest, OptLayout, Part, Refusal};

use ir::Graph;
use product::{Stats, Times};

/// Compiles one function.
pub fn compile(req: &CompileRequest<'_>) -> Result<Product, Refusal> {
    request::check(req)?;
    let start = Instant::now();
    let cfg = cfg::build(req)?;
    let mut g = build::build(req, &cfg)?;
    let built = nanos(start);
    let start = Instant::now();
    let passed = pass::run(&mut g, req);
    let passed = passed?;
    let times = Times {
        build: built,
        pass: nanos(start),
        ..Times::default()
    };
    back(req, &g, &passed, times)
}

/// An instruction that stays generic in the graph of a function: a table step, a nested call or a leave.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Generic {
    /// The offset of the instruction.
    pub at: u32,
    /// The loops around it.
    pub depth: u32,
}

/// Why a function is [`Refusal::NotWorth`], or what is still slow in its code: its generic instructions, in
/// the order of the graph. For the report of a compiler; no code is made.
pub fn generic(req: &CompileRequest<'_>) -> Result<Vec<Generic>, Refusal> {
    let req = &CompileRequest {
        force: true,
        ..*req
    };
    request::check(req)?;
    let mut g = build::build(req, &cfg::build(req)?)?;
    let passed = pass::run(&mut g, req)?;
    let list = g.order().filter_map(|n| {
        let node = g.node(n);
        let generic = matches!(
            node.op,
            ir::Op::Step { .. } | ir::Op::StepBranch { .. } | ir::Op::CallAny | ir::Op::LeaveT0
        );
        generic.then(|| Generic {
            at: node.bc,
            depth: passed.analysis.depth(node.block),
        })
    });
    Ok(list.collect())
}

/// The back half for a graph that is made by hand: `verify`, `sync`, `regalloc` and `lower`. Only tests
/// use it; the bytecode of `req` still gives the prologue and the exits.
pub fn compile_graph(req: &CompileRequest<'_>, g: &Graph) -> Result<Product, Refusal> {
    request::check(req)?;
    let passed = pass::prepare(g)?;
    back(req, g, &passed, Times::default())
}

fn back(
    req: &CompileRequest<'_>,
    g: &Graph,
    passed: &pass::Passed,
    mut times: Times,
) -> Result<Product, Refusal> {
    let start = Instant::now();
    let machine = mach::machine(req.arch);
    let alloc = regalloc::allocate(g, passed, machine)?;
    if cfg!(debug_assertions) || req.tests.check_alloc {
        regalloc::verify::verify(g, passed, machine, &alloc)
            .map_err(|_| Refusal::Verify(ir::Rule::Alloc))?;
    }
    times.regalloc = nanos(start);
    let start = Instant::now();
    let mut product = lower::lower(req, g, passed, &alloc)?;
    // The rows of `live` are the one source of a cell in the text, and unit text has none (`request::check`).
    let cell = |r: &ep9_masm::Reloc| r.code == ep9_masm::RelocKind::HeapConst.code();
    if req.target != request::Target::Jit && product.desc.relocs.iter().any(cell) {
        return Err(Refusal::Emit);
    }
    times.lower = nanos(start);
    let mut stats = Stats::of(g, passed.analysis.loops.len(), req.bytecode.len());
    stats.text = product.desc.text.len() as u32;
    stats.times = times;
    product.stats = stats;
    Ok(product)
}

fn nanos(start: Instant) -> u64 {
    u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX)
}

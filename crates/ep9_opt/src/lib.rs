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
    let passed = pass::run(&mut g, req)?;
    let times = Times {
        build: built,
        pass: nanos(start),
        ..Times::default()
    };
    back(req, &g, &passed, times)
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

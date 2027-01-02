//! Optimized code for a unit (`ep9c build --opt --facts <file>`; stage A4, first form).
//!
//! ```text
//!  the facts of a run (ep9 --facts-out) ─┐
//!  VerifiedUnit, one function ───────────┼─> ep9_opt::compile (target Unit, links for ids)
//!                                        │     ├─ Refusal ─> counted by cause; the function has its other code
//!                                        │     └─ Product ─> finalize_unit (0 text relocations, checked)
//!                                        └─> One { text, H29 bytes, unwind rows }
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | O1 | The data register of the text is the FEEDBACK cell of the function, as in the JIT: a check of a shape reads the inline cache that T0 fills. So the text names no shape, no cell and no word of the unit data. What the JIT has as a number is a link (`links.rs`) |
//! | O2 | A fact is a guess with a check. A check that fails leaves to T0 in the same frame, by a record of the H29 bytes. So wrong facts cost time, and never give a wrong result |
//! | O3 | The facts of another build of the file (another hash, another bytecode ABI) are dropped as a whole, and the build goes on without them |
//! | O4 | The same file, facts and `ep9c` give the same bytes |
//! | O5 | A function has a code for each of its loops too. Only a frame that left by a check, or that was in T0 from the start, goes into it, at the header; a check that fails there leaves as in O2 |
//! | O6 | The code of a function and the codes of its loops read one vector, so they have one list of links: each link that one of them reads, with one number |

use std::cmp::Reverse;
use std::collections::BTreeMap;

use ep9_baseline::ops::UnwindRow;
use ep9_bytecode::{Function, Instructions, Opcode, VerifiedUnit};
use ep9_facts::FactSnapshot;
use ep9_masm::finalize_unit;
use ep9_opt::request::{Control, GuardTable, Inlinee, Lowering, Signature, Target, TestControls};
use ep9_opt::{CompileRequest, OptLayout, Product, Refusal};
use ep9_unit::CodegenOptions;
use ep9_vm::Cx;

use crate::links::{Links, Source};
use crate::native::{Env, HOST};
use crate::t2_facts;

/// Why a function with a place in the profile has no optimized code: the count by [`Refusal::cause`]; the last
/// one: the text did not pass the check of unit text.
pub type Refused = [usize; Refusal::LAST_CAUSE as usize + 2];

/// The optimized code of one function.
#[derive(Clone, Debug)]
pub struct One {
    /// The text, finalized.
    pub text: Vec<u8>,
    /// The H29 bytes.
    pub deopt: Vec<u8>,
    /// The unwind rows, in the form of the baseline.
    pub unwind: Vec<UnwindRow>,
    /// The guards of the text.
    pub guards: u32,
    /// Its generic steps and calls.
    pub generic: u32,
    /// For code that starts in a loop: the bytecode offset of the header, and where a frame comes in.
    pub way_in: Option<(u32, u32)>,
    /// What the links are that the codes of the function read: at the code of the whole function only.
    pub links: Vec<u32>,
}

impl One {
    /// The code `product` of the function `index`, checked and with no links.
    fn new(index: usize, product: Product) -> Result<One, usize> {
        let code = finalize_unit(&product.desc, &Env).map_err(|e| {
            debug_assert!(false, "function {index}: {e:?}");
            usize::from(Refusal::LAST_CAUSE) + 1
        })?;
        Ok(One {
            text: code.text().to_vec(),
            deopt: product.deopt,
            unwind: t2_facts::rows(&product.unwind),
            guards: product.stats.guards,
            generic: product.stats.steps + product.stats.calls,
            way_in: product.osr.first().copied(),
            links: Vec::new(),
        })
    }
}

/// The most loops of a function with code of their own.
const MAX_LOOPS: usize = 12;

/// Which functions of the facts get optimized code.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Take {
    /// The ones whose typed work weighs more than their generic work (`ep9_opt`, `pass/worth.rs`).
    #[default]
    Worth,
    /// Every one that the optimizer can compile, as `--force-tier=opt` of `ep9`: for tests.
    All,
}

/// What a call needs of `f`.
pub(crate) fn signature(f: &Function) -> Signature {
    Signature {
        parameter_count: f.parameter_count,
        register_count: f.register_count,
        flags: Cx::unit_function_flags(f),
    }
}

/// What the optimizer needs beside the function.
#[derive(Clone, Debug)]
pub struct Optimizer<'a> {
    unit: &'a VerifiedUnit,
    /// The facts, of this unit.
    facts: &'a FactSnapshot,
    take: Take,
    /// By function: what a call needs of it.
    signatures: Vec<Signature>,
    layout: OptLayout,
    control: Control,
}

impl<'a> Optimizer<'a> {
    /// The optimizer of a unit with the facts `facts`.
    pub fn new(
        unit: &'a VerifiedUnit,
        facts: &'a FactSnapshot,
        options: &CodegenOptions,
        take: Take,
    ) -> Optimizer<'a> {
        Optimizer {
            unit,
            facts,
            take,
            signatures: unit.unit().functions.iter().map(signature).collect(),
            layout: t2_facts::layout(),
            control: if options.threaded {
                Control::Threaded
            } else {
                Control::Nested
            },
        }
    }

    fn source(&self) -> Source<'_> {
        Source {
            unit: self.unit,
            facts: self.facts,
            layout: &self.layout,
        }
    }

    /// The request for the function `f` with the number `index`, whose live ids are `links`, from its first
    /// instruction or from a loop.
    fn request<'r>(
        &'r self,
        index: usize,
        f: &'r Function,
        header: Option<u32>,
        links: &'r Links,
        inlinees: &'r [Inlinee<'r>],
    ) -> CompileRequest<'r> {
        CompileRequest {
            function: index as u32,
            bytecode: &f.bytecode,
            handlers: &f.handlers,
            constants: &f.constants,
            slot_kinds: &f.feedback_slots,
            register_count: f.register_count,
            parameter_count: f.parameter_count,
            flags: Cx::unit_function_flags(f),
            debug: false,
            osr: header,
            // The loader gives a function its code when it gets its vector.
            has_vector: true,
            force: self.take == Take::All,
            facts: self.facts,
            exited: &[],
            live: links.live(),
            inlinees,
            signatures: &self.signatures,
            arch: HOST,
            control: self.control,
            target: Target::Unit { slot: 0 },
            lowering: Lowering::Jitless,
            guards: GuardTable::AOT,
            layout: &self.layout,
            tests: TestControls::OFF,
        }
    }

    /// The codes of the function `f` with the number `index`: first the one of the whole function, then the ones
    /// of its loops, for a frame of T0 that left the first one. T0 fills the inline cache that the check found
    /// empty, so a function that is called once and loops leaves at each cache of its first round, and goes on in
    /// the code of the loop. Else the index of the cause in [`Refused`].
    pub fn optimize(&self, index: usize, f: &Function) -> Result<Vec<One>, usize> {
        let source = self.source();
        let compile = |links: &Links, header| {
            let inlinees = source.inlinees(links);
            let request = self.request(index, f, header, links, &inlinees);
            ep9_opt::compile(&request).map_err(|r| usize::from(r.cause()))
        };
        let mut links = source.links(index);
        let mut whole = compile(&links, None)?;
        let mut headers: Vec<u32> = Instructions::new(&f.bytecode)
            .filter_map(Result::ok)
            .filter(|i| i.opcode == Opcode::JumpLoop)
            .filter_map(|i| i.jump_target())
            .collect();
        headers.sort_unstable();
        headers.dedup();
        headers.truncate(MAX_LOOPS);
        let loops = |links: &Links| -> Vec<Product> {
            let one = |&h: &u32| compile(links, Some(h)).ok();
            headers.iter().filter_map(one).collect()
        };
        let mut in_loops = loops(&links);
        // Each link is a slot of the one vector of the function. So there are the ones that a code of it reads,
        // and no other, with the same numbers in all of them (rule O6).
        let mut used: Vec<u32> = whole.links.clone();
        used.extend(in_loops.iter().flat_map(|p| &p.links));
        used.sort_unstable();
        used.dedup();
        if used.len() < links.count() {
            links = links.only(&used);
            whole = compile(&links, None)?;
            in_loops = loops(&links);
        }
        let mut out = vec![One::new(index, whole)?];
        out[0].links = links.words();
        out.extend(in_loops.into_iter().filter_map(|p| One::new(index, p).ok()));
        Ok(out)
    }

    /// The generic instructions of `f`, for the report: each opcode with the count and the deepest loop, those
    /// in the deepest loops first.
    pub fn generic(&self, index: usize, f: &Function) -> String {
        let source = self.source();
        let links = source.links(index);
        let inlinees = source.inlinees(&links);
        let list = match ep9_opt::generic(&self.request(index, f, None, &links, &inlinees)) {
            Ok(list) => list,
            Err(why) => return format!("{why:?}"),
        };
        let mut all: BTreeMap<(Reverse<u32>, String), usize> = BTreeMap::new();
        let names: BTreeMap<u32, String> = Instructions::new(&f.bytecode)
            .filter_map(Result::ok)
            .map(|i| (i.offset, format!("{:?}", i.opcode)))
            .collect();
        for g in list {
            let name = names.get(&g.at).cloned().unwrap_or_default();
            *all.entry((Reverse(g.depth), name)).or_default() += 1;
        }
        let each = all
            .iter()
            .map(|((depth, name), n)| format!("{name} x{n} @{}", depth.0));
        each.collect::<Vec<_>>().join(", ")
    }
}

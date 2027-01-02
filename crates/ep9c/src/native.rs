//! The native part of a unit (`ep9c build --baseline`; 05-aot.md stage A3).
//!
//! ```text
//!  VerifiedUnit --the functions that gain (`choice`), in pieces of 64 KiB of text-->
//!     ep9_baseline::translate_shared  the T1 text of the JIT, the data register holds the FEEDBACK cell
//!     ep9_baseline::piece             the routines that these functions call, then the functions: 1 text
//!     ep9_masm::finalize_unit         0 text relocations, checked
//!     the unwind data                 for each function, and 1 record for the routines (unix)
//!     the function table              1 entry per function: the digest of its bytecode, its variants
//!  --opt: `crate::opt` makes a second text for the functions of the profile that are worth it, in pieces behind
//!     the ones of the baseline, and a text for each of their loops. The loader takes them first
//! ```
//!
//! | Question | Answer |
//! |---|---|
//! | Inline caches | A site reads the FEEDBACK cell of its function, as in JIT text: the interpreter and the native code of a function have one set of caches. So a unit has no RW template and names no unit-data slot |
//! | Site tables | Not in the unit: no reader of native unit code needs one (a frame keeps its bytecode offset) |
//! | Literals | Each literal site keeps its own boilerplate constant: the bytecode is the one of `--bytecode` |
//! | CPU | The text of the baseline needs no CPU bit past the target's own |
//! | The facts of the VM | `crate::facts`, the file of the JIT |

use ep9_baseline::ops::{UnwindReg, UnwindRow};
use ep9_baseline::piece::{Piece, PieceFacts, Wanted, piece, routines_len};
use ep9_baseline::{
    Arch, CompileRequest, Control, DataReg, SiteTexts, TestControls, Translation, translate_shared,
};
use ep9_bytecode::{Function, VerifiedUnit};
use ep9_facts::{FactSnapshot, FactSource};
use ep9_masm::{UnitEnv, finalize_unit};
use ep9_unit::functions::{
    Entry, LoopContext, LoopEntry, NO_META, TEXT_PIECE, Variant, VariantKind, lowering, tag,
};
use ep9_unit::{CodegenOptions, blob};
use ep9_vm::{Cx, layout};

use crate::choice::{Choice, Run};
use crate::opt::{self, Optimizer, Refused, Take};

/// The target of the code: the host.
pub(crate) const HOST: Arch = if cfg!(target_arch = "aarch64") {
    Arch::A64
} else {
    Arch::X64
};

/// The native part of one unit.
#[derive(Clone, Debug, Default)]
pub struct Native {
    /// The text section.
    pub text: Vec<u8>,
    /// The function table.
    pub functions: Vec<Entry>,
    /// The deopt tables of the optimized code, behind the function table.
    pub deopt: Vec<u8>,
    /// The unwind section.
    pub unwind: Vec<u8>,
    /// What went in.
    pub counts: Counts,
}

/// The counts of one unit.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// A facts file of a run is of this text and goal.
    pub known: bool,
    /// The choice knew what a run of this unit did.
    pub run: bool,
    /// The functions of the unit.
    pub functions: usize,
    /// The functions with native code.
    pub native: usize,
    /// The functions that the translator or the finalizer refused.
    pub refused: usize,
    /// The bytecode bytes of the functions with native code.
    pub bytecode: usize,
    /// Their code bytes, with no padding.
    pub code: usize,
    /// The bytes of the code that they share.
    pub shared: usize,
    /// The optimized code.
    pub opt: OptCounts,
}

/// The counts of the optimized code of one unit.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OptCounts {
    /// The facts file has the unit.
    pub facts: bool,
    /// The functions with optimized code.
    pub functions: usize,
    /// The bytes of their bytecode.
    pub bytecode: usize,
    /// The bytes of their text.
    pub code: usize,
    /// The codes that start in one of their loops.
    pub loops: usize,
    /// The bytes of the text of those.
    pub loop_code: usize,
    /// The bytes of the deopt tables of both.
    pub deopt: usize,
    /// Their checks.
    pub guards: usize,
    /// Their generic steps and calls.
    pub generic: usize,
    /// The functions that the optimizer refused, by cause.
    pub refused: Refused,
    /// A line for each function of the profile, if [`Request::explain`] asks for it.
    pub lines: Vec<String>,
}

impl Native {
    /// The sections for the unit writer.
    pub fn sections(&self) -> blob::NativeSections<'_> {
        blob::NativeSections {
            text: &self.text,
            functions: &self.functions,
            deopt: &self.deopt,
            unwind: &self.unwind,
        }
    }
}

/// What a unit writer asks for.
#[derive(Clone, Copy, Debug)]
pub struct Request<'a> {
    /// The options of the text: the key of the unit.
    pub options: CodegenOptions,
    /// Which functions get code.
    pub choice: Choice,
    /// The facts of runs (`ep9 --facts-out`): the choice reads the ones of the unit, by its content hash.
    pub facts: &'a [FactSnapshot],
    /// Optimized code too.
    pub opt: Option<Optimize<'a>>,
}

impl Request<'_> {
    /// True if the native part reads facts, so that the unit needs the hash that they name.
    pub fn asks(&self) -> bool {
        self.opt.is_some() || !self.facts.is_empty()
    }
}

/// The optimized code that a unit writer asks for.
#[derive(Clone, Copy, Debug)]
pub struct Optimize<'a> {
    /// What the code may guess: the facts of runs, or of the whole program (`crate::link`) joined with them.
    pub facts: &'a [FactSnapshot],
    /// Which functions get it.
    pub take: Take,
    /// Lines for the report: what is generic in each function.
    pub explain: bool,
}

/// The facts among `all` that are of `unit`: with its hash and this bytecode ABI. A record that does not fit the
/// unit is left out.
fn facts_for(unit: &VerifiedUnit, all: &[FactSnapshot]) -> Option<FactSnapshot> {
    if all.is_empty() {
        return None;
    }
    let hash = unit.unit().content_hash();
    let mine = all.iter().find(|f| f.header().unit_hash == hash)?;
    mine.clone()
        .validate(unit.unit())
        .ok()
        .map(|(kept, _)| kept)
}

/// What the text knows of the VM, with the limits and the form of `options`.
fn facts_of(options: &CodegenOptions) -> PieceFacts {
    let mut layout = crate::facts::layout();
    layout.ic.cell_max = options.ic_cell_max;
    layout.ic.sites_max = options.ic_sites_max;
    layout.shared.own_sites = options.own_sites;
    PieceFacts {
        arch: HOST,
        control: if options.threaded {
            Control::Threaded
        } else {
            Control::Nested
        },
        layout,
        texts: if options.site_texts && options.threaded {
            crate::facts::site_texts()
        } else {
            SiteTexts::default()
        },
    }
}

/// The native part of `unit`.
pub fn native_part(unit: &VerifiedUnit, request: &Request<'_>) -> Native {
    let Request {
        options, choice, ..
    } = request;
    let of_a_run = facts_for(unit, request.facts);
    let run = of_a_run.as_ref().and_then(Run::new);
    let opt_facts = request.opt.and_then(|o| facts_for(unit, o.facts));
    let extra = run
        .is_none()
        .then(|| {
            opt_facts
                .as_ref()
                .or_else(|| {
                    of_a_run
                        .as_ref()
                        .filter(|f| f.header().source == FactSource::Hinted)
                })
                .map(crate::choice::weights)
        })
        .flatten();
    let facts = facts_of(options);
    let digests = Cx::unit_function_digests(unit);
    let mut out = Native::default();
    let mut unwind = Unwind::default();
    out.counts.functions = unit.functions.len();
    out.counts.known = of_a_run.is_some();
    out.counts.run = run.is_some();
    let mut picked = choice.pick_with(&unit.functions, options, run.as_ref(), extra.as_ref());
    let optimized = match (request.opt, opt_facts.as_ref()) {
        (Some(o), Some(facts)) => {
            optimize(unit, &o, facts, options, run.as_ref(), &mut out.counts.opt)
        }
        _ => Vec::new(),
    };
    for (i, _) in &optimized {
        // The second path of optimized code: a loop that left it goes on in this one.
        picked[*i].get_or_insert_with(|| crate::choice::facts(&unit.functions[*i], options));
    }
    let mut all = Vec::new();
    for (i, (f, why)) in unit.functions.iter().zip(picked).enumerate() {
        let Some(why) = why else { continue };
        match One::new(i, f, why.loops, &facts) {
            Some(one) => all.push(one),
            None => out.counts.refused += 1,
        }
    }
    let mut rest = &all[..];
    // The start of the last piece, once there is one.
    let mut last = None;
    while !rest.is_empty() {
        let Some((n, text, code)) = next_piece(rest, &facts) else {
            // Each function has a text alone, so this one is the first of a set that has none.
            out.counts.refused += 1;
            rest = &rest[1..];
            continue;
        };
        let at = out.text.len().next_multiple_of(TEXT_PIECE);
        last = Some(at);
        pad(&mut out.text, at);
        out.text.extend_from_slice(&text);
        unwind.routines(at, code.shared as usize);
        out.counts.shared += code.shared as usize;
        for (one, &start) in rest[..n].iter().zip(&code.functions) {
            let entry = at + start as usize;
            unwind.function(&mut out.text, at, entry, one.len, &one.code.unwind);
            out.counts.native += 1;
            out.counts.bytecode += one.bytecode;
            out.counts.code += one.len;
            let threaded = if options.threaded { tag::THREADED } else { 0 };
            out.functions.push(Entry {
                function: one.index as u32,
                digest: digests[one.index],
                variants: vec![Variant {
                    kind: VariantKind::AotBaseline,
                    lowering: lowering::JITLESS,
                    tag: threaded | if one.loops { tag::LOOP } else { 0 },
                    entry: entry as u32,
                    text_len: one.len as u32,
                    meta: NO_META,
                    meta_len: 0,
                    fuse_refs: 0,
                    fuse_count: 0,
                    cpu_required: 0,
                    loops: one.code.loops.iter().map(loop_entry).collect(),
                    links: Vec::new(),
                }],
            });
        }
        rest = &rest[n..];
    }
    place_optimized(
        unit,
        &optimized,
        &digests,
        options,
        &mut out,
        &mut unwind,
        last,
    );
    out.unwind = unwind.finish();
    out
}

/// The optimized code of the functions of `unit`, by index: of those with facts, and with a `run` of this unit
/// only of those that it needed. Behind the code of a function there are the codes of its loops.
fn optimize(
    unit: &VerifiedUnit,
    request: &Optimize<'_>,
    facts: &FactSnapshot,
    options: &CodegenOptions,
    run: Option<&Run>,
    counts: &mut OptCounts,
) -> Vec<(usize, opt::One)> {
    counts.facts = true;
    let optimizer = Optimizer::new(unit, facts, options, request.take);
    let mut out = Vec::new();
    let mut with_facts: Vec<u32> = facts.records().map(|(k, _)| k.function).collect();
    with_facts.dedup();
    for i in with_facts {
        if run.is_some_and(|r| !r.ran(i)) {
            continue;
        }
        let i = i as usize;
        let f = &unit.functions[i];
        let one = optimizer.optimize(i, f);
        if request.explain {
            let name = f.name.map_or_else(String::new, |n| {
                String::from_utf16_lossy(&unit.string(n).to_utf16())
            });
            let end = match &one {
                Ok(all) => format!("{} B, {} checks", all[0].text.len(), all[0].guards),
                Err(cause) => format!("refused, cause {cause}"),
            };
            let generic = optimizer.generic(i, f);
            (counts.lines).push(format!("function {i} {name}: {end}; generic: {generic}"));
        }
        match one {
            Ok(all) => out.extend(all.into_iter().map(|one| (i, one))),
            Err(cause) => counts.refused[cause] += 1,
        }
    }
    out
}

/// Puts the optimized code `all` behind the text of the baseline, first in the free end of its last piece, which
/// starts at `piece`; and a variant for each one before the variant of the baseline: the whole function, then its
/// loops.
fn place_optimized(
    unit: &VerifiedUnit,
    all: &[(usize, opt::One)],
    digests: &[[u8; 16]],
    options: &CodegenOptions,
    out: &mut Native,
    unwind: &mut Unwind,
    mut piece: Option<usize>,
) {
    // The function whose own code has no place. Its loops go with it: they read the links that it names.
    let mut none = None;
    for (index, one) in all {
        if none == Some(*index) {
            continue;
        }
        let len = one.text.len();
        let Some(room) = Unwind::room(len, &one.unwind) else {
            if one.way_in.is_none() {
                out.counts.opt.refused[Refused::default().len() - 1] += 1;
                none = Some(*index);
            }
            continue;
        };
        let next = out.text.len().next_multiple_of(ep9_baseline::piece::PLACE);
        let at = match piece {
            Some(at) if next + room <= at + TEXT_PIECE => at,
            _ => out.text.len().next_multiple_of(TEXT_PIECE),
        };
        piece = Some(at);
        let entry = next.max(at);
        pad(&mut out.text, entry);
        out.text.extend_from_slice(&one.text);
        pad(&mut out.text, entry + room);
        unwind.function(&mut out.text, at, entry, len, &one.unwind);
        let c = &mut out.counts.opt;
        c.deopt += one.deopt.len();
        if one.way_in.is_some() {
            c.loops += 1;
            c.loop_code += len;
        } else {
            c.functions += 1;
            c.bytecode += unit.functions[*index].bytecode.len();
            c.code += len;
            c.guards += one.guards as usize;
            c.generic += one.generic as usize;
        }
        let threaded = if options.threaded { tag::THREADED } else { 0 };
        let in_loop = if one.way_in.is_some() {
            tag::IN_LOOP
        } else {
            0
        };
        let loops = crate::choice::facts(&unit.functions[*index], options).loops;
        let variant = Variant {
            kind: VariantKind::AotOpt,
            lowering: lowering::JITLESS,
            tag: threaded | in_loop | if loops { tag::LOOP } else { 0 },
            entry: entry as u32,
            text_len: len as u32,
            // From the start of the tables, until the length of the function table is there.
            meta: out.deopt.len() as u32,
            meta_len: one.deopt.len() as u32,
            fuse_refs: 0,
            fuse_count: 0,
            cpu_required: 0,
            loops: (one.way_in.iter())
                .map(|&(off, at)| LoopEntry {
                    off,
                    at,
                    ..LoopEntry::default()
                })
                .collect(),
            links: one.links.clone(),
        };
        out.deopt.extend_from_slice(&one.deopt);
        let function = *index as u32;
        match (out.functions).binary_search_by_key(&function, |e| e.function) {
            Ok(i) => {
                let all = &mut out.functions[i].variants;
                let first = |v: &Variant| v.kind == VariantKind::AotBaseline;
                all.insert(all.iter().position(first).unwrap_or(all.len()), variant);
            }
            Err(i) => out.functions.insert(
                i,
                Entry {
                    function,
                    digest: digests[*index],
                    variants: vec![variant],
                },
            ),
        }
    }
    let table = ep9_unit::functions::encode(&out.functions).len() as u32;
    let variants = out.functions.iter_mut().flat_map(|e| &mut e.variants);
    for v in variants.filter(|v| v.meta != NO_META) {
        v.meta += table;
    }
}

/// The row of a loop entry.
fn loop_entry(l: &ep9_baseline::LoopEntry) -> LoopEntry {
    let contexts = l.needs.contexts.iter().map(|c| LoopContext {
        from: c.from,
        depth: c.depth,
        slots: c.slots,
    });
    LoopEntry {
        off: l.off,
        at: l.at,
        receiver: l.needs.receiver,
        contexts: contexts.collect(),
    }
}

/// A function that gets code.
struct One {
    index: usize,
    /// The bytes of its bytecode.
    bytecode: usize,
    loops: bool,
    /// Its text; behind it there is room for its unwind data ([`Unwind::room`]).
    code: Translation,
    /// The length of the text.
    len: usize,
}

impl One {
    /// The code of `f`; `None` if the translator refuses it, or if its text does not fit the unit form.
    fn new(index: usize, f: &Function, loops: bool, facts: &PieceFacts) -> Option<One> {
        let request = CompileRequest {
            bytecode: &f.bytecode,
            handlers: &f.handlers,
            constants: &f.constants,
            register_count: f.register_count,
            parameter_count: f.parameter_count,
            flags: Cx::unit_function_flags(f),
            has_vector: true,
            debug: false,
            arch: facts.arch,
            control: facts.control,
            data: DataReg::Vector,
            count: false,
            layout: facts.layout,
            tests: TestControls::default(),
        };
        let mut code = translate_shared(&request).ok()?;
        let len = code.desc.text.len();
        let room = Unwind::room(len, &code.unwind)?;
        pad(&mut code.desc.text, room);
        let one = One {
            index,
            bytecode: f.bytecode.len(),
            loops,
            code,
            len,
        };
        text_of(&[&one.code], facts).map(|_| one)
    }
}

/// The text of a piece with the functions `all`.
fn text_of(all: &[&Translation], facts: &PieceFacts) -> Option<(Vec<u8>, Piece)> {
    let p = piece(facts, all).ok()?;
    let code = finalize_unit(&p.desc, &Env).ok()?;
    Some((code.text().to_vec(), p))
}

/// The next piece: the first functions of `all`, as many as fit, and their number. A function that is larger than
/// a piece has a text alone, which starts at a piece.
fn next_piece(all: &[One], facts: &PieceFacts) -> Option<(usize, Vec<u8>, Piece)> {
    let mut wanted = Wanted::default();
    let (mut n, mut routines, mut sum) = (0, 0, 0);
    while let Some(one) = all.get(n) {
        if wanted.add(&one.code) {
            routines = routines_len(facts, &wanted).ok()?;
        }
        sum += one
            .code
            .desc
            .text
            .len()
            .next_multiple_of(ep9_baseline::piece::PLACE);
        if n > 0 && routines.next_multiple_of(ep9_baseline::piece::PLACE) + sum > TEXT_PIECE {
            break;
        }
        n += 1;
    }
    let codes: Vec<&Translation> = all[..n].iter().map(|f| &f.code).collect();
    let (text, piece) = text_of(&codes, facts)?;
    Some((n, text, piece))
}

/// Fills `text` up to `at` with an instruction that traps.
fn pad(text: &mut Vec<u8>, at: usize) {
    // `udf #0` is 0 on aarch64; `int3` on x86-64.
    text.resize(at, if HOST == Arch::A64 { 0 } else { 0xCC });
}

/// Where the text finds what is not in it: RuntimeTable entry i is at `CX_RT_INLINE + 8i` of the
/// isolate register, and IC word c is word `FEEDBACK_SLOTS / 8 + c` of the FEEDBACK cell in the data
/// register (the same as `ep9_tier::t1`).
pub(crate) struct Env;

impl UnitEnv for Env {
    fn stub_link(&self, _: u32) -> Option<u32> {
        None
    }
    fn runtime_slot(&self, id: u32) -> Option<i64> {
        ((id as usize) < layout::RT_INLINE_CAP)
            .then(|| (layout::CX_RT_INLINE + 8 * id as usize) as i64)
    }
    fn link_word(&self, _: u32) -> Option<u32> {
        None
    }
    fn ic_word(&self, c: u32) -> Option<u32> {
        Some(layout::FEEDBACK_SLOTS / 8 + c)
    }
    fn root_slot(&self, _: u32) -> Option<i64> {
        None
    }
    fn deopt_slot(&self) -> i64 {
        0
    }
}

// ---- unwind data (the counterpart of `ep9_tier::t1::unwind_spec`) ------------------------------------

/// The `.eh_frame` section of the text: one CIE, then one FDE for the routines of each piece and one for each
/// function.
#[cfg(unix)]
struct Unwind(ep9_platform::unwind::cfi::EhFrameBuilder);

#[cfg(unix)]
impl Default for Unwind {
    fn default() -> Unwind {
        use ep9_platform::unwind::cfi::{Cie, EhFrameBuilder};
        Unwind(EhFrameBuilder::new(&Cie::host()))
    }
}

#[cfg(unix)]
impl Unwind {
    /// The length of a text of `len` bytes with the room behind it.
    fn room(len: usize, _: &[UnwindRow]) -> Option<usize> {
        Some(len)
    }

    /// The routines of the piece at `at`: leaves, which the first rules of the CIE describe.
    fn routines(&mut self, at: usize, len: usize) {
        if len != 0 {
            self.0
                .add_fde(at, len, &ep9_platform::unwind::cfi::CfiProgram::new());
        }
    }

    /// The function of `len` bytes at `entry`.
    fn function(&mut self, _: &mut [u8], _: usize, entry: usize, len: usize, rows: &[UnwindRow]) {
        self.0.add_fde(entry, len, &cfi(rows));
    }

    fn finish(self) -> Vec<u8> {
        self.0.finish().bytes().to_vec()
    }
}

/// The DWARF rows of `rows`, after the rules of `Cie::host()`.
#[cfg(unix)]
fn cfi(rows: &[UnwindRow]) -> ep9_platform::unwind::cfi::CfiProgram {
    let dwarf = |r: UnwindReg| -> u16 {
        match r {
            UnwindReg::X26 => 26,
            UnwindReg::X27 => 27,
            UnwindReg::X28 => 28,
            UnwindReg::X29 => 29,
            UnwindReg::X30 => 30,
            UnwindReg::Sp => 31,
            UnwindReg::Rbp => 6,
            UnwindReg::R13 => 13,
            UnwindReg::R14 => 14,
            UnwindReg::R15 => 15,
            UnwindReg::Rsp => 7,
        }
    };
    let unit: u32 = if HOST == Arch::A64 { 4 } else { 1 };
    let mut p = ep9_platform::unwind::cfi::CfiProgram::new();
    let mut pc = 0u32;
    for row in rows {
        let at = match *row {
            UnwindRow::Cfa { at, .. }
            | UnwindRow::Saved { at, .. }
            | UnwindRow::Restored { at, .. }
            | UnwindRow::Remember { at }
            | UnwindRow::RestoreState { at } => at,
            // Win64 only.
            UnwindRow::Push { .. }
            | UnwindRow::Alloc { .. }
            | UnwindRow::Frame { .. }
            | UnwindRow::Pad { .. }
            | UnwindRow::Leaf { .. } => continue,
        };
        if at > pc {
            p.advance_loc((at - pc) / unit);
            pc = at;
        }
        match *row {
            UnwindRow::Cfa { reg, off, .. } => {
                p.def_cfa(dwarf(reg), u64::from(off));
            }
            UnwindRow::Saved { reg, off, .. } => {
                p.offset(dwarf(reg), u64::from(off / 8));
            }
            UnwindRow::Restored { reg, .. } => {
                p.restore(dwarf(reg));
            }
            UnwindRow::Remember { .. } => {
                p.remember_state();
            }
            UnwindRow::RestoreState { .. } => {
                p.restore_state();
            }
            _ => {}
        }
    }
    p
}

/// The RUNTIME_FUNCTION entries of the text. The UNWIND_INFO of a function is right behind its text. The
/// routines have no entry: the rule of a leaf holds in them.
#[cfg(windows)]
#[derive(Default)]
struct Unwind(Vec<u8>);

/// The parts of the unwind data of a text with the rows `rows`: the UNWIND_INFO of its prologue, its pads, its
/// leaf routines.
#[cfg(windows)]
type Parts = (
    Vec<u8>,
    Vec<std::ops::Range<u32>>,
    Vec<std::ops::Range<u32>>,
);

#[cfg(windows)]
fn parts(rows: &[UnwindRow]) -> Option<Parts> {
    use ep9_platform::unwind::win64::{UnwindInfoBuilder, reg};
    let number = |r| match r {
        UnwindReg::Rbp => Some(reg::RBP),
        UnwindReg::R13 => Some(reg::R13),
        UnwindReg::R14 => Some(reg::R14),
        UnwindReg::R15 => Some(reg::R15),
        _ => None,
    };
    let byte = |n: u32| u8::try_from(n).ok();
    let mut b = UnwindInfoBuilder::new();
    let (mut pads, mut leaves) = (Vec::new(), Vec::new());
    for row in rows {
        match *row {
            UnwindRow::Push { at, reg } => {
                b.push_nonvol(byte(at)?, number(reg)?);
            }
            UnwindRow::Alloc { at, size } => {
                b.alloc(byte(at)?, size);
            }
            UnwindRow::Frame { at, reg, off } => {
                b.set_fpreg(byte(at)?, number(reg)?, byte(off)?);
            }
            UnwindRow::Pad { at, end } => pads.push(at..end),
            UnwindRow::Leaf { at, end } => leaves.push(at..end),
            _ => {}
        }
    }
    Some((b.encode(), pads, leaves))
}

#[cfg(windows)]
impl Unwind {
    /// The length of a text of `len` bytes with the rows `rows` and the room behind it.
    fn room(len: usize, rows: &[UnwindRow]) -> Option<usize> {
        let (info, pads, leaves) = parts(rows)?;
        // A row that the table does not take refuses the function here.
        ep9_platform::unwind::win64::function_table(0, len, &info, &pads, &leaves)?;
        let data = ep9_platform::unwind::win64::data_len(&info, &pads, &leaves);
        Some(len.next_multiple_of(4) + data)
    }

    fn routines(&mut self, _: usize, _: usize) {}

    /// The function of `len` bytes at `entry` of the text, in the piece at `at`. The offsets in the data count from the
    /// start of the piece, which the loader maps alone; the ones of the section count from the start of the text.
    fn function(
        &mut self,
        text: &mut [u8],
        at: usize,
        entry: usize,
        len: usize,
        rows: &[UnwindRow],
    ) {
        let table = parts(rows).and_then(|(info, pads, leaves)| {
            ep9_platform::unwind::win64::function_table(entry - at, len, &info, &pads, &leaves)
        });
        let (entries, data) = table.expect("`room` made this table");
        let place = (entry + len).next_multiple_of(4);
        text[place..place + data.len()].copy_from_slice(&data);
        for e in entries {
            for v in [e.begin, e.end, e.unwind_info] {
                self.0.extend_from_slice(&(at as u32 + v).to_le_bytes());
            }
        }
    }

    fn finish(self) -> Vec<u8> {
        self.0
    }
}

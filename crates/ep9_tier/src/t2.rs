//! T2, the optimizer, over T1: the hook tables of `--tier=opt` and `--force-tier=opt`, the request of a
//! compile and its publish, and what happens when checks fail.
//!
//! ```text
//! --tier=opt        T0 ──crate::t1, as with --tier=baseline──> T1 ──HOT samples in T1 code──> T2
//!                    ^                                          ^                              │
//!                    │ this frame                               └──── the calls from now on ───┤ too many
//!                    └──────────────── a check fails ──────────────────────────────────────────┘ exits
//! --force-tier=opt  T0 ──FIRST samples──> T2, and T0 again after too many exits
//!
//! compile:  TierCx::facts ──> ep9_opt::compile ──> finalize_jit ──> vm::publish_opt
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | P1 | A function gets T2 code after [`HOT`] samples in its T1 code: the records of its feedback slots are whole then |
//! | P2 | The code loses the slot after [`SITE`] exits at one feedback slot, or [`CODE`] exits in all. The next compile has the new records, so the check that failed has a wider form |
//! | P3 | A slot whose check failed in 2 codes of the function has no check in the next one. The second code must be newer than the first failure: an older one has the record of that time too, and says nothing about the wider form |
//! | P4 | A function gets [`MAX`] codes at most; then it stays in T1 (in T0 with a forced tier) |
//! | P6 | A frame that is still in a loop when its function has T2 code gets code of its own for that loop, in form T: it goes on there at the header ([`LoopCode`]). An exit goes to T0. The next poll of the loop goes into the T1 code, whose steps leave the record of the new case, and the one after it into T2 code again |
//! | P5 | A refusal is for ever, but the one for no room in the code memory |

use core::ops::Range;
use core::sync::atomic::Ordering;
use std::collections::HashMap;
use std::time::Instant;

use ep9_baseline::ops::{UnwindReg, UnwindRow};
use ep9_opt::request::{
    ArrayFacts, ContextFacts, CxFacts, FeedbackFacts, FrameFacts, FunctionFacts, GuardTable,
    Inlinee, Lowering, ObjectFacts, RtFacts, RuntimeFacts, Target, TestControls, ValueBits,
};
use ep9_opt::{CompileRequest, OptLayout, Product, Refusal};
use ep9_vm::layout;
use ep9_vm::tier::{
    CellRoots, CodeForm, FunctionRef, HotReason, LiveCells, SlotCode, TierCx, TierHooks, TierState,
};
use ep9_vm::{CodeEntry, Value};

mod live;

use crate::exec::OPT;
use crate::space::Closed;
use crate::t1::{self, Env, HOST};
use crate::vm::{Held, IsolateTier, publish_opt};
use ep9_baseline::Control;

/// The samples in T1 code before the first compile (rule P1). A sample comes each 10,000 units (`BUDGET`).
const HOT: u32 = 3;
/// The samples of a function in T0 before the compile of a forced tier: its first run has made the records.
const FIRST: u32 = 2;
/// Rule P2.
const SITE: u64 = GuardTable::JIT.site_budget as u64;
/// Rule P2.
const CODE: u64 = GuardTable::JIT.function_budget as u64;
/// Rule P4.
const MAX: u32 = 5;
/// The most codes of a function for frames in loops.
const MAX_LOOPS: u32 = 12;

/// The causes behind those of `ep9_opt` (1 to 12): no room in the code memory.
const SPACE: u8 = Refusal::LAST_CAUSE + 1;
/// `finalize_jit` refused the stream, or its relocations.
const FINALIZE: u8 = SPACE + 1;
/// The write of the text or of the unwind info.
const WRITE: u8 = FINALIZE + 1;
/// The VM refused the code.
const PUBLISH: u8 = WRITE + 1;
/// The process permit has no T2.
const PERMIT: u8 = PUBLISH + 1;
/// The tier slot holds a state of another manager.
const STATE: u8 = PERMIT + 1;
/// The function is of no unit.
const FACTS: u8 = STATE + 1;
/// Rule P4 (a forced tier).
const RETIRED: u8 = FACTS + 1;
/// The cause in the tier word of a function that a forced tier refuses is this one plus the cause here: T1 has
/// the numbers below it.
const WORD: u8 = 20;
const _: () = assert!(t1::CAUSE_PERMIT < WORD && WORD + RETIRED < ep9_vm::tier::ENDED);
const _: () = assert!((RETIRED as usize) < OPT.refused.len());

/// What T2 knows of the functions of an isolate.
#[derive(Debug, Default)]
pub(crate) struct Functions {
    /// By [`FunctionRef::id`].
    by: HashMap<usize, Function>,
    /// The roots of the cells that the text of each code names, by its start: rule I2 of `ep9_opt::LiveIds`.
    roots: Vec<(usize, CellRoots)>,
    /// Those of codes that are not mapped any more.
    ended: Vec<CellRoots>,
}

impl Functions {
    /// The code memory `gone` goes back: the codes in it with their roots.
    pub(crate) fn leave(&mut self, gone: &Range<usize>) {
        let ended = self.roots.extract_if(.., |r| gone.contains(&r.0));
        self.ended.extend(ended.map(|r| r.1));
        for f in self.by.values_mut() {
            f.before.take_if(|s| gone.contains(&s.start()));
            if gone.contains(&f.code) {
                f.code = 0;
            }
            f.loops.retain(|l| !gone.contains(&l.start));
        }
    }

    /// Ends the roots of the codes that left.
    pub(crate) fn unroot(&mut self, cx: &mut TierCx<'_>) {
        for r in self.ended.drain(..) {
            cx.drop_cells(r);
        }
    }
}

#[derive(Debug, Default)]
struct Function {
    /// The samples in T1 code since it got the slot.
    samples: u32,
    /// The T1 code that the T2 code took the slot from.
    before: Option<SlotCode>,
    /// The start of the T2 code with the slot; 0: none.
    code: usize,
    /// The codes so far.
    codes: u32,
    /// The exits by feedback slot when the last code was made.
    base: Vec<(u32, u64)>,
    /// The feedback slots whose check failed in 1 code, each with [`Function::made`] at that time.
    once: Vec<(u32, u32)>,
    /// The ones whose check failed in more (rule P3), sorted.
    exited: Vec<u32>,
    /// No more compiles.
    done: bool,
    /// The codes for frames that are in a loop (rule P6).
    loops: Vec<LoopCode>,
    /// How many there were.
    loop_codes: u32,
    /// The codes of both kinds so far: the number of the next one.
    made: u32,
    /// The number of the code with the slot.
    number: u32,
}

/// Code that starts at the header of a loop.
#[derive(Debug)]
struct LoopCode {
    /// The bytecode offset of the header.
    header: u32,
    /// The first byte of the code; 0: `ep9_opt` refused the loop.
    start: usize,
    /// Its marker, where a frame comes in.
    at: usize,
    /// As [`Function::base`].
    base: Vec<(u32, u64)>,
    /// As [`Function::number`].
    number: u32,
}

/// The table of `--tier=opt` for form N code.
static SAMPLED: TierHooks = TierHooks {
    on_hot: |cx, f, reason| on_hot(cx, f, reason, Control::Nested),
    on_osr: |_, _, _| 0,
    on_invalidate: |cx, code| exited(cx, code, false),
};

/// [`SAMPLED`] for form T code.
static SAMPLED_T: TierHooks = TierHooks {
    on_hot: |cx, f, reason| on_hot(cx, f, reason, Control::Threaded),
    on_osr: enter_loop,
    on_invalidate: |cx, code| exited(cx, code, false),
};

/// The table of `--force-tier=opt` for form N code.
static FORCED: TierHooks = TierHooks {
    on_hot: |cx, f, _| forced(cx, f, Control::Nested),
    on_osr: |_, _, _| 0,
    on_invalidate: |cx, code| exited(cx, code, true),
};

/// [`FORCED`] for form T code.
static FORCED_T: TierHooks = TierHooks {
    on_hot: |cx, f, _| forced(cx, f, Control::Threaded),
    on_osr: |cx, f, header| {
        let at = loop_code(cx, f, header, true);
        OPT.loops[1].fetch_add(u64::from(at != 0), Ordering::Relaxed);
        at
    },
    on_invalidate: |cx, code| exited(cx, code, true),
};

/// The hook table of `crate::exec` for a run with T2.
pub(crate) fn hooks(force: bool, control: Control) -> &'static TierHooks {
    match (force, control) {
        (false, Control::Nested) => &SAMPLED,
        (false, Control::Threaded) => &SAMPLED_T,
        (true, Control::Nested) => &FORCED,
        (true, Control::Threaded) => &FORCED_T,
    }
}

/// The state of the tier in `cx`, if there is one.
fn tier<'c>(cx: &'c mut TierCx<'_>) -> Option<&'c mut IsolateTier> {
    cx.state().as_deref_mut()?.downcast_mut()
}

/// A sample with the sampled tier: T1 for a function with no code, and T2 for one that is hot in T1 code.
fn on_hot(cx: &mut TierCx<'_>, f: FunctionRef<'_>, reason: HotReason, control: Control) {
    if f.tier().state() != TierState::Installed {
        return t1::on_hot_sampled(cx, f, reason, control);
    }
    let polled = matches!(
        reason,
        HotReason::LoopPoll | HotReason::CallPoll | HotReason::DispatchCall
    );
    let (Some(slot), true) = (cx.slot(f), polled) else {
        return;
    };
    // The frame runs T2 code: there is nothing above it.
    if reason == HotReason::LoopPoll && cx.in_optimized() {
        return;
    }
    let in_text = cx.in_text();
    let Some(tier) = tier(cx) else { return };
    let known = tier.opt.by.entry(f.id()).or_default();
    if known.done {
        return;
    }
    if known.code == slot.start() {
        // The function has T2 code, and this frame is in a loop of other code (rule P6). A frame of T0 goes into
        // T1 code first (`enter_loop`): after an exit the record of the new case comes from there.
        let from = known.before.is_none() || in_text;
        let in_loop = from && reason == HotReason::LoopPoll && control == Control::Threaded;
        if let Some(header) = in_loop.then(|| cx.loop_header(f)).flatten() {
            let at = loop_code(cx, f, header, false);
            if at != 0 {
                OPT.loops[1].fetch_add(1, Ordering::Relaxed);
                // SAFETY: `at` is the marker of code of `f` for this header, which has the contract (`place`).
                unsafe { cx.go_on_at(at) };
            }
        }
        return;
    }
    known.samples += 1;
    if known.samples < HOT {
        return;
    }
    known.samples = 0;
    if let Err(cause) = compile(cx, f, control, false, Way::Slot(Some(slot)))
        && let Some(tier) = self::tier(cx)
    {
        tier.opt.by.entry(f.id()).or_default().done = cause != SPACE;
    }
}

/// A sample with the forced tier: T2 at once, but not before the function has records.
fn forced(cx: &mut TierCx<'_>, f: FunctionRef<'_>, control: Control) {
    let word = f.tier();
    if word.state() != TierState::Idle || word.hotness() < FIRST || !f.has_vector() {
        return;
    }
    if let Err(cause) = compile(cx, f, control, true, Way::Slot(None)) {
        cx.refuse(f, WORD + cause);
    }
}

/// The marker of the code of `f` for the loop at `header`, made now if there is none; 0: none.
fn loop_code(cx: &mut TierCx<'_>, f: FunctionRef<'_>, header: u32, force: bool) -> usize {
    if let Some(at) = known_loop(cx, f, header) {
        return at;
    }
    let slot = cx.slot(f).map(|s| s.start());
    let Some(tier) = tier(cx) else { return 0 };
    let known = tier.opt.by.entry(f.id()).or_default();
    if known.done || known.loop_codes >= MAX_LOOPS || Some(known.code) != slot {
        return 0;
    }
    match compile(cx, f, Control::Threaded, force, Way::Loop(header)) {
        Ok(()) => known_loop(cx, f, header).unwrap_or(0),
        Err(cause) => {
            if cause != SPACE
                && let Some(tier) = self::tier(cx)
            {
                let known = tier.opt.by.entry(f.id()).or_default();
                known.loops.push(LoopCode {
                    header,
                    start: 0,
                    at: 0,
                    base: Vec::new(),
                    number: 0,
                });
            }
            0
        }
    }
}

/// The marker of the code of `f` for the loop at `header`, if there is one: 0 for a loop that was refused.
fn known_loop(cx: &mut TierCx<'_>, f: FunctionRef<'_>, header: u32) -> Option<usize> {
    let known = tier(cx)?.opt.by.get(&f.id())?;
    let code = known.loops.iter().find(|l| l.header == header)?;
    let (start, at) = (code.start, code.at);
    if start == 0 || cx.has_code(f, start) {
        return Some(at);
    }
    // A round ended it.
    let known = tier(cx)?.opt.by.get_mut(&f.id())?;
    known.loops.retain(|l| l.start != start);
    None
}

/// `TierHooks::on_osr` with the sampled tier and form T code: a frame of T0 in a loop goes on in T2 code for
/// that loop, or else in T1 code. If
/// T2 code has the slot, the T1 code is the one before it: this frame left the T2 code.
fn enter_loop(cx: &mut TierCx<'_>, f: FunctionRef<'_>, header: u32) -> usize {
    if let Some(at @ 1..) = known_loop(cx, f, header) {
        OPT.loops[1].fetch_add(1, Ordering::Relaxed);
        return at;
    }
    let Some(slot) = cx.slot(f) else { return 0 };
    let known = tier(cx).and_then(|t| t.opt.by.get(&f.id()));
    let start = match known {
        Some(Function {
            code,
            before: Some(before),
            ..
        }) if *code == slot.start() => before.start(),
        _ => slot.start(),
    };
    t1::enter_loop_of(cx, start, header)
}

/// `TierHooks::on_invalidate`: the code `code` left by a check (rules P2 to P4).
fn exited(cx: &mut TierCx<'_>, code: CodeEntry, force: bool) {
    let [exits, replaced, retired] = &OPT.exits;
    exits.fetch_add(1, Ordering::Relaxed);
    let Some(f) = cx.function_of(&code) else {
        return;
    };
    let in_slot = cx.slot(f).map(|s| s.start()) == Some(code.start);
    let all = cx.exits(code.start);
    let slots = cx.exited_slots(f);
    let Some(tier) = tier(cx) else { return };
    let known = tier.opt.by.entry(f.id()).or_default();
    let in_loop = known.loops.iter().position(|l| l.start == code.start);
    let (base, number) = match in_loop {
        Some(i) => (&known.loops[i].base, known.loops[i].number),
        None if in_slot => (&known.base, known.number),
        // Code that lost the slot before: a frame that ran it then.
        None => return,
    };
    let here: Vec<(u32, u64)> = (slots.iter())
        .map(|&(slot, n)| {
            let base = base.iter().find(|b| b.0 == slot);
            (slot, n - base.map_or(0, |b| b.1))
        })
        .filter(|s| s.1 > 0)
        .collect();
    if all < CODE && here.iter().all(|s| s.1 < SITE) {
        return;
    }
    for (slot, _) in here {
        match known.once.iter().find(|o| o.0 == slot) {
            None => known.once.push((slot, known.made)),
            Some(&(_, then)) if number >= then => {
                if let Err(at) = known.exited.binary_search(&slot) {
                    known.exited.insert(at, slot);
                }
            }
            Some(_) => {}
        }
    }
    if let Some(i) = in_loop {
        // The next poll in the loop makes the next one.
        known.loops.remove(i);
        replaced.fetch_add(1, Ordering::Relaxed);
        return;
    }
    known.code = 0;
    known.done = known.codes >= MAX;
    // The records of the exits are there: the next sample makes the next code.
    known.samples = HOT - 1;
    let (done, before) = (known.done, known.before.take());
    replaced.fetch_add(1, Ordering::Relaxed);
    retired.fetch_add(u64::from(done), Ordering::Relaxed);
    if before.is_some_and(|t1| cx.restore(f, t1)) {
        return;
    }
    cx.to_t0(f);
    if force && done {
        cx.refuse(f, WORD + RETIRED);
    }
}

/// Which way goes into a code.
#[derive(Clone, Copy, Debug)]
enum Way {
    /// The slot of the function, which has this code now.
    Slot(Option<SlotCode>),
    /// The loop at this header.
    Loop(u32),
}

/// Compiles `f` in the form `control` for `way`; else the cause.
fn compile(
    cx: &mut TierCx<'_>,
    f: FunctionRef<'_>,
    control: Control,
    force: bool,
    way: Way,
) -> Result<(), u8> {
    let from = Instant::now();
    let mut held = Held::take(cx).map_err(|e| match t1::no_state(e) {
        t1::CAUSE_STATE => STATE,
        _ => SPACE,
    })?;
    let r = compile_in(&mut held, cx, f, control, force, way);
    let [made, text, bytecode, ns] = &OPT.made;
    let time = u64::try_from(from.elapsed().as_nanos()).unwrap_or(u64::MAX);
    ns.fetch_add(time, Ordering::Relaxed);
    let r = match r {
        Ok((start, p)) => {
            let known = held.opt.by.entry(f.id()).or_default();
            let base = cx.exited_slots(f);
            let number = known.made;
            known.made += 1;
            match way {
                Way::Slot(before) => {
                    known.code = start;
                    known.before = before;
                    known.codes += 1;
                    known.base = base;
                    known.number = number;
                }
                Way::Loop(header) => {
                    OPT.loops[0].fetch_add(1, Ordering::Relaxed);
                    known.loop_codes += 1;
                    let marker = p.osr.first().map_or(0, |o| o.1 as usize);
                    known.loops.push(LoopCode {
                        header,
                        start,
                        at: start + marker,
                        base,
                        number,
                    });
                }
            }
            made.fetch_add(1, Ordering::Relaxed);
            text.fetch_add(u64::from(p.stats.text), Ordering::Relaxed);
            bytecode.fetch_add(u64::from(p.stats.bytecode), Ordering::Relaxed);
            let s = &p.stats;
            for (to, n) in OPT.has.iter().zip([s.guards, s.steps, s.calls, s.leaves]) {
                to.fetch_add(u64::from(n), Ordering::Relaxed);
            }
            Ok(())
        }
        Err(cause) => {
            if let Some(n) = OPT.refused.get(usize::from(cause)) {
                n.fetch_add(1, Ordering::Relaxed);
            }
            Err(cause)
        }
    };
    held.put_back(cx);
    r
}

fn compile_in(
    held: &mut Held,
    cx: &mut TierCx<'_>,
    f: FunctionRef<'_>,
    control: Control,
    force: bool,
    way: Way,
) -> Result<(usize, Product), u8> {
    if !crate::permit::permit().allows_t2() {
        return Err(PERMIT);
    }
    let mut cells = LiveCells::default();
    let exited = |f: FunctionRef<'_>| {
        let known = held.opt.by.get(&f.id());
        known.map_or(Vec::new(), |k| k.exited.clone())
    };
    let parts = live::parts(cx, f, exited, &mut cells).ok_or(FACTS)?;
    let (own, bodies) = parts.split_first().ok_or(FACTS)?;
    let inlinees: Vec<Inlinee<'_>> = bodies.iter().map(live::Part::inlinee).collect();
    let layout = layout();
    let p = ep9_opt::compile(&CompileRequest {
        function: f.function_id(),
        bytecode: f.bytecode(),
        handlers: f.handlers(),
        constants: f.constants(),
        slot_kinds: f.slot_kinds(),
        register_count: f.register_count(),
        parameter_count: f.parameter_count(),
        flags: f.flags(),
        debug: false,
        osr: match way {
            Way::Slot(_) => None,
            Way::Loop(header) => Some(header),
        },
        has_vector: f.has_vector(),
        force,
        facts: &own.facts,
        exited: &own.exited,
        live: Some(&own.live),
        inlinees: &inlinees,
        arch: HOST,
        control: match control {
            Control::Nested => ep9_opt::request::Control::Nested,
            Control::Threaded => ep9_opt::request::Control::Threaded,
        },
        target: Target::Jit,
        lowering: Lowering::Jit,
        guards: GuardTable::JIT,
        layout: &layout,
        tests: controls(f),
    })
    .map_err(|r| {
        // These are faults of T2, not of the program.
        let fault = matches!(
            r,
            Refusal::Bytecode(_) | Refusal::Emit | Refusal::Verify(_) | Refusal::Missing(_)
        );
        debug_assert!(!fault, "T2: {r:?} in the function {}", f.function_id());
        r.cause()
    })?;
    let start = place(held, cx, f, &p, control, &cells, way)?;
    // No GC ran since the rows were read: a hook is no GC point.
    let roots = cx.keep_cells(&cells);
    held.opt.roots.push((start, roots));
    Ok((start, p))
}

/// Writes the code of `p` and publishes it for `f`: the address of its first byte.
fn place(
    held: &mut Held,
    cx: &mut TierCx<'_>,
    f: FunctionRef<'_>,
    p: &Product,
    control: Control,
    cells: &LiveCells,
    way: Way,
) -> Result<usize, u8> {
    // SAFETY: the rows and the text are of 1 product, and the reserved object gets this text.
    let spec = unsafe { t1::unwind_spec(&rows(&p.unwind)) }.ok_or(WRITE)?;
    let reserved =
        t1::reserve(held, cx, p.desc.text.len(), spec, f.tier().ends()).map_err(|_| SPACE)?;
    let start = reserved.addr();
    let env = Env {
        at: start as u64,
        split: (u32::MAX, 0),
        stubs: None,
        cells: cells.cells(),
    };
    let code = ep9_masm::finalize_jit(&p.desc, &env).map_err(|_| FINALIZE)?;
    let unwound = (reserved.write(&code.text))
        .and_then(Closed::register_unwind)
        .map_err(|_| WRITE)?;
    let form = match control {
        Control::Nested => CodeForm::Nested,
        Control::Threaded => CodeForm::Threaded,
    };
    // SAFETY: the code of `ep9_opt` has the ABI of its form, and in form T the DE pad where T1 code has it
    // (its tests compare both seams byte by byte with those of T1). It runs the bytecode of `f`, by its nodes, by a
    // table entry or by the leave to T0, and keeps the rules of the RuntimeTable. Each of its exits calls entry
    // 33 with the offset of its stub, and `p.deopt` has the record of that stub, whose values the code put
    // where the record says (`regalloc::verify`, `lower::exit`). It was finalized at the address that the space
    // reserved, which is in the state of the isolate (`t1::place_code` has the rest of this rule).
    let published =
        unsafe { publish_opt(unwound, cx, f, form, &p.deopt, matches!(way, Way::Slot(_))) };
    held.count(&published);
    published.map_err(|_| PUBLISH)?;
    Ok(start)
}

/// The unwind rows of T2 as those of T1. On Windows the codes behind the frame register say nothing that the
/// unwinder needs, and their place can be too far from the start for a code: they go.
fn rows(rows: &[ep9_opt::product::UnwindRow]) -> Vec<UnwindRow> {
    use ep9_opt::product::{UnwindReg as R, UnwindRow as Row};
    let reg = |r: R| match r {
        R::X26 => UnwindReg::X26,
        R::X27 => UnwindReg::X27,
        R::X28 => UnwindReg::X28,
        R::X29 => UnwindReg::X29,
        R::X30 => UnwindReg::X30,
        R::Sp => UnwindReg::Sp,
        R::Rbp => UnwindReg::Rbp,
        R::R13 => UnwindReg::R13,
        R::R14 => UnwindReg::R14,
        R::R15 => UnwindReg::R15,
        R::Rsp => UnwindReg::Rsp,
    };
    let mut framed = false;
    let mut out = Vec::with_capacity(rows.len());
    for &row in rows {
        out.push(match row {
            Row::Cfa { at, reg: r, off } => {
                let reg = reg(r);
                UnwindRow::Cfa { at, reg, off }
            }
            Row::Saved { at, reg: r, off } => {
                let reg = reg(r);
                UnwindRow::Saved { at, reg, off }
            }
            Row::Restored { at, reg: r } => UnwindRow::Restored { at, reg: reg(r) },
            Row::Remember { at } => UnwindRow::Remember { at },
            Row::RestoreState { at } => UnwindRow::RestoreState { at },
            Row::Push { .. } | Row::Alloc { .. } if framed => continue,
            Row::Push { at, reg: r } => UnwindRow::Push { at, reg: reg(r) },
            Row::Alloc { at, size } => UnwindRow::Alloc { at, size },
            Row::Frame { at, reg: r, off } => {
                framed = true;
                let reg = reg(r);
                UnwindRow::Frame { at, reg, off }
            }
        });
    }
    out
}

/// The VM facts of T2 code. It has the second feed of the offset of a native word into native code
/// (`FrameFacts::native_word_offset`; H25 Rules, extref-lint `NATIVE_FEED`): the entry decodes the FunctionInfo
/// word of the frame with it, and the return the 2 words of the caller. This function makes and decodes no word.
pub(crate) fn layout() -> OptLayout {
    let rt = |off: usize| (off / 8) as u32;
    OptLayout {
        cx: CxFacts {
            budget: layout::CX_BUDGET as u32,
            native_limit: layout::CX_NATIVE_LIMIT as u32,
            out_fp: layout::CX_OUT_FP as u32,
            out_pc: layout::CX_OUT_PC as u32,
            out_acc: layout::CX_OUT_ACC as u32,
            table: layout::CX_TABLE as u32,
            rt_inline: layout::CX_RT_INLINE as u32,
            heap: layout::CX_HEAP as u32,
            global_this: layout::CX_GLOBAL_THIS as u32,
            realm: layout::CX_REALM as u32,
        },
        frame: FrameFacts {
            caller_fp: layout::FP_CALLER_FP as i32,
            return_pc: layout::FP_RETURN_PC as i32,
            callee: layout::FP_CALLEE as i32,
            function_info: layout::FP_FUNCTION_INFO as i32,
            new_target: layout::FP_NEW_TARGET as i32,
            context: layout::FP_CONTEXT as i32,
            bytecode_offset: layout::FP_BYTECODE_OFFSET as i32,
            receiver: layout::FP_RECEIVER as i32,
            header_words: layout::FRAME_HEADER_WORDS as u32,
            native_word_offset: layout::NATIVE_WORD_OFFSET,
        },
        function: FunctionFacts {
            vector: layout::FI_VECTOR as u32,
            code: layout::FI_CODE as u32,
            consts: layout::FI_CONSTS as u32,
            flag_generator: layout::FI_FLAG_GENERATOR,
            flag_async: layout::FI_FLAG_ASYNC,
            flag_async_generator: layout::FI_FLAG_ASYNC_GENERATOR,
            flag_class_constructor: layout::FI_FLAG_CLASS_CONSTRUCTOR,
            flag_strict: layout::FI_FLAG_STRICT,
        },
        rt: RtFacts {
            call_any: rt(layout::RT_CALL_ANY),
            stack_overflow: rt(layout::RT_STACK_OVERFLOW),
            unwind: rt(layout::RT_UNWIND),
            unwind_frame: rt(layout::RT_UNWIND_FRAME),
            step1: rt(layout::RT_STEP1),
            family_number: rt(layout::RT_FAMILY_NUMBER),
            family_access: rt(layout::RT_FAMILY_ACCESS),
            run_t0: rt(layout::RT_RUN_T0),
            poll_loop: rt(layout::RT_POLL_LOOP),
            deopt_code: rt(layout::RT_DEOPT_CODE),
            call_site: rt(layout::RT_CALL_SITE),
            construct_site: rt(layout::RT_CONSTRUCT_SITE),
        },
        values: ValueBits {
            undefined: Value::UNDEFINED.to_bits(),
            null: Value::NULL.to_bits(),
            true_: Value::TRUE.to_bits(),
            false_: Value::FALSE.to_bits(),
            hole: layout::HOLE,
            int32_tag: Value::int32(0).to_bits(),
            // As in `t1::layout`: 1 run of ones.
            not_cell_mask: Value::int32(1).to_bits() | Value::NULL.to_bits(),
            double_offset: Value::number(0.5).to_bits() - 0.5f64.to_bits(),
            nan: Value::number(f64::NAN).to_bits(),
        },
        object: ObjectFacts {
            shape_id: layout::SHAPE_ID_BYTE,
            kind: layout::KIND_BYTE,
            gc_state: layout::GC_STATE_BYTE,
            slots: layout::OBJECT_SLOTS,
            cage_align: layout::SHAPE_CAGE_ALIGN,
            shape_counts: layout::SHAPE_COUNTS,
            shape_kind_shift: layout::SHAPE_ELEMENTS_KIND_SHIFT,
            shape_flags: layout::SHAPE_FLAGS,
            frozen: layout::SHAPE_FLAG_FROZEN,
            fields: layout::OBJECT_FIELDS,
            slots_data: layout::SLOTS_DATA,
            slots_capacity: layout::SLOTS_CAPACITY,
            string_last: layout::KIND_STRING_LAST,
            first_object: layout::KIND_OBJECT,
            function_context: layout::FUNCTION_CONTEXT as u32,
            string_length: layout::STRING_CELL_LENGTH,
            bigint: layout::KIND_BIGINT,
            bigint_length: layout::BIGINT_CELL_LENGTH,
            validity_state: layout::VALIDITY_STATE,
            validity_valid: layout::VALIDITY_VALID,
            realm_lexical: layout::REALM_GLOBAL_LEXICAL,
        },
        array: ArrayFacts {
            kind: layout::KIND_ARRAY,
            length: layout::ARRAY_LENGTH,
            elements: layout::ARRAY_ELEMENTS,
            kind_values: layout::KIND_ELEMENTS,
            kind_doubles: layout::KIND_ELEMENTS_DOUBLE,
            capacity: layout::ELEMENTS_CAPACITY,
            data: layout::ELEMENTS_DATA,
            double_hole: layout::ELEMENTS_DOUBLE_HOLE,
        },
        context: ContextFacts {
            kind: layout::KIND_CONTEXT,
            previous: layout::CONTEXT_PREVIOUS,
            length: layout::CONTEXT_LENGTH,
            slots: layout::CONTEXT_SLOTS,
        },
        feedback: FeedbackFacts {
            slots: layout::FEEDBACK_SLOTS,
            slot_size: layout::FEEDBACK_SLOT_SIZE,
            key: layout::FEEDBACK_KEY,
            value: layout::FEEDBACK_VALUE,
            kind_mask: layout::SMI_KIND_MASK,
            shift: layout::SMI_SHIFT,
            in_object: layout::SMI_FIELD_IN_OBJECT,
            out_of_line: layout::SMI_FIELD_OUT_OF_LINE,
            array_length: layout::SMI_ARRAY_LENGTH,
            store_int32: layout::SMI_FIELD_INT32_IN_OBJECT,
            store_number: layout::SMI_FIELD_NUMBER_IN_OBJECT,
            store_heap: layout::SMI_FIELD_HEAP_IN_OBJECT,
        },
        runtime: RuntimeFacts {
            poll_bit: layout::POLL_OPTIMIZED,
            barrier_threshold: layout::HEAP_BARRIER_THRESHOLD as u32,
            dump_bytes: layout::DUMP_BYTES,
            site_argc_shift: layout::CALL_SITE_ARGC_SHIFT,
            site_low_bits: layout::CALL_SITE_LOW_BITS,
            construct_stub: layout::CONSTRUCT_FRAME_STUB as u32,
        },
        construct_text: layout::construct_text(),
    }
}

/// What a test asks of the T2 codes that its thread makes (`tests/t2_run.rs`, `tests/t2_random.rs`).
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OptTests {
    /// A bad Value in each slot and register that the code holds dead.
    pub poison: bool,
    /// The guard with this number fails in each run of each code.
    pub fail: Option<u32>,
    /// Another guard fails in each code: the first one in the first code, and so on, up to 40.
    pub fail_in_turn: bool,
    /// Another instruction of each code is a leave to T0.
    pub leave_in_turn: bool,
    /// The slow way of each added field takes the shape after its step for another one.
    pub lose_add: bool,
}

thread_local! {
    static TESTS: core::cell::Cell<(OptTests, u32)> = const {
        core::cell::Cell::new((
            OptTests { poison: false, fail: None, fail_in_turn: false, leave_in_turn: false, lose_add: false },
            0,
        ))
    };
}

/// The T2 codes that this thread makes from now on have these faults; the turns start again.
#[doc(hidden)]
pub fn set_opt_tests(t: OptTests) {
    TESTS.set((t, 0));
}

fn controls(f: FunctionRef<'_>) -> TestControls {
    let (t, turn) = TESTS.get();
    if t == OptTests::default() {
        return TestControls::OFF;
    }
    TESTS.set((t, turn + 1));
    let turn = turn as usize;
    let instruction = || {
        let all: Vec<u32> = f.instructions().map(|i| i.offset).collect();
        all.get(turn * 7 % all.len().max(1)).copied()
    };
    TestControls {
        poison: t.poison,
        // An int32: a collection reads the slot.
        poison_value: Some(Value::int32(0x0BAD_0BAD).to_bits()),
        fail_guard: t.fail.or(t.fail_in_turn.then_some(turn as u32 % 40)),
        leave_at: t.leave_in_turn.then(instruction).flatten(),
        check_alloc: true,
        lose_add: t.lose_add,
    }
}

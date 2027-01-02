//! T2, the optimizer, over T1: the hook tables of `--tier=opt` and `--force-tier=opt`, the request of a
//! compile and its publish, and what happens when checks fail.
//!
//! ```text
//! --tier=opt        T0 ──crate::t1, as with --tier=baseline──> T1 ──HOT samples in T1 code──> T2
//!                    ^                                          ^                              │
//!                    │ this frame                               └──── the calls from now on ───┤ too many
//!                    └──────────────── a check fails ──────────────────────────────────────────┘ exits
//! --force-tier=opt  T0 ──FIRST samples──> T2, and T0 again after too many exits
//! --hybrid          the baseline code of a unit is T1 code that is there from the start: T2 takes the slot from it
//!                   and gives it back. A function in the optimized code of its unit gives no sample, and leaves that
//!                   code only for a caller in T2 code that takes its body (`compile_in`)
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
//! | P7 | A function whose T1 text does not pay by itself gets it all the same if T2 can do it better (`choose::pays_in_t2`): one with elements of typed arrays, which T2 code reads inline, or one that is still in T0 after many samples. The steps of its T1 text leave the records that T2 needs, and T0 leaves few of them. If T2 refuses it, it goes back to T0 |
//! | P5 | A refusal is for ever, but the one for no room in the code memory |
//! | P8 | T0 keeps no record of a double, and T1 code does. So a compile that takes the body of a function with no code gives that function T1 code and waits for one sample (once per code). Without the records a double looks like an int32: the check in the body fails, and the call that failed has no body in any later code |
//! | P9 | The optimized code of a unit writes no records, and a body in it looks like one that never ran. So a compile that takes the body of a function in such code moves that function to the baseline code of its unit, or to rule P8, and waits for one sample |

use core::ops::Range;
use core::sync::atomic::Ordering;
use std::collections::HashMap;
use std::time::Instant;

use ep9_opt::request::{GuardTable, Inlinee, Lowering, Target, TestControls};
use ep9_opt::{CompileRequest, Product, Refusal};
use ep9_vm::tier::{
    CellRoots, CodeForm, FunctionRef, HotReason, LiveCells, SlotCode, TierCx, TierHooks, TierState,
};
use ep9_vm::{CodeEntry, Value};

mod live;

use crate::exec::OPT;
use crate::space::Closed;
use crate::t1::{self, Env, HOST};
use crate::t2_facts::{layout, rows};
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
const MAX: u32 = 8;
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
/// Rule P8: the next sample asks again. It is no refusal.
const LATER: u8 = RETIRED + 1;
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
    /// Its T1 code is there for its T2 code only (rule P7).
    for_t2: bool,
    /// Rule P8: a compile waited for records since the last exit.
    waited: bool,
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

/// [`tier`], made now if there is none: no T1 code was made before a function with the code of a unit is hot.
fn tier_or_new<'c>(cx: &'c mut TierCx<'_>) -> Option<&'c mut IsolateTier> {
    if cx.state().is_none()
        && let Ok(new) = Held::take(cx)
    {
        new.put_back(cx);
    }
    tier(cx)
}

/// A sample with the sampled tier: T1 for a function with no code, and T2 for one that is hot in T1 code.
fn on_hot(cx: &mut TierCx<'_>, f: FunctionRef<'_>, reason: HotReason, control: Control) {
    let polled = matches!(
        reason,
        HotReason::LoopPoll | HotReason::CallPoll | HotReason::DispatchCall
    );
    if f.tier().state() != TierState::Installed {
        // Rule P7.
        let known = tier(cx).and_then(|t| t.opt.by.get(&f.id()));
        let t2 = known.is_none_or(|k| !k.done);
        if t1::on_hot_sampled(cx, f, reason, control, t2)
            && let Some(tier) = tier(cx)
        {
            tier.opt.by.entry(f.id()).or_default().for_t2 = true;
        }
        return;
    }
    let (Some(slot), true) = (cx.slot(f), polled) else {
        return;
    };
    // The frame runs T2 code: there is nothing above it.
    if reason == HotReason::LoopPoll && cx.in_optimized() {
        return;
    }
    let in_text = cx.in_text();
    let Some(tier) = tier_or_new(cx) else { return };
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
    let Err(cause) = compile(cx, f, control, false, Way::Slot(Some(slot))) else {
        return;
    };
    let done = !matches!(cause, SPACE | LATER);
    let Some(tier) = self::tier(cx) else { return };
    let known = tier.opt.by.entry(f.id()).or_default();
    known.done = done;
    if cause == LATER {
        known.samples = HOT - 1;
    }
    // Its T1 text was there for T2 only (rule P7). The baseline code of a unit is T1 text too, and the choice of T1
    // never saw it: now it is the last code of the function, and T0 is faster than T1 in some loops (those of a typed
    // array): 1.2 to 1.4 times in 3 programs.
    let for_t2 = known.for_t2;
    if done && (for_t2 || f.has_unit_code() && !crate::choose::keeps(cx, f, control)) {
        cx.to_t0(f);
    }
}

/// A sample with the forced tier: T2 at once, but not before the function has records.
fn forced(cx: &mut TierCx<'_>, f: FunctionRef<'_>, control: Control) {
    let word = f.tier();
    let unit = f.has_unit_code();
    if !unit && word.state() != TierState::Idle || word.hotness() < FIRST || !f.has_vector() {
        return;
    }
    if unit
        && tier(cx)
            .and_then(|t| t.opt.by.get(&f.id()))
            .is_some_and(|k| k.done)
    {
        return;
    }
    let before = cx.slot(f).filter(|_| unit);
    if let Err(cause) = compile(cx, f, control, true, Way::Slot(before)) {
        if !unit {
            return cx.refuse(f, WORD + cause);
        }
        // It keeps the code of its unit.
        if let Some(tier) = tier(cx) {
            tier.opt.by.entry(f.id()).or_default().done = true;
        }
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
            if !matches!(cause, SPACE | LATER)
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
/// that loop, or else in T1 code. If T2 code has the slot, the T1 code is the one before it, of the JIT or of the
/// unit: this frame left the T2 code.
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
    match t1::enter_loop_of(cx, start, header) {
        0 => cx.unit_loop(f, header),
        at => at,
    }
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
        known.waited = false;
        // The next poll in the loop makes the next one.
        known.loops.remove(i);
        replaced.fetch_add(1, Ordering::Relaxed);
        return;
    }
    known.waited = false;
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
    let mut wants = Vec::new();
    let r = compile_in(&mut held, cx, f, control, force, way, &mut wants);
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
        Err(LATER) => Err(LATER),
        Err(cause) => {
            if let Some(n) = OPT.refused.get(usize::from(cause)) {
                n.fetch_add(1, Ordering::Relaxed);
            }
            Err(cause)
        }
    };
    held.put_back(cx);
    for b in wants {
        t1::offer(cx, b, control);
    }
    r
}

fn compile_in<'t>(
    held: &mut Held,
    cx: &mut TierCx<'_>,
    f: FunctionRef<'t>,
    control: Control,
    force: bool,
    way: Way,
    wants: &mut Vec<FunctionRef<'t>>,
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
    // Rule P9. (A forced tier does not wait.)
    let mut left = false;
    for body in bodies {
        left |= cx.leave_unit(body.f);
    }
    if !force {
        if !held.opt.by.get(&f.id()).is_some_and(|k| k.waited) {
            let idle = bodies.iter().map(|p| p.f);
            wants.extend(idle.filter(|f| f.tier().state() == TierState::Idle));
            if !wants.is_empty() {
                held.opt.by.entry(f.id()).or_default().waited = true;
                for b in wants {
                    held.opt.by.entry(b.id()).or_default().for_t2 = true;
                }
                return Err(LATER);
            }
        }
        if left {
            return Err(LATER);
        }
    }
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
        signatures: &[],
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
        ..TestControls::OFF
    }
}

//! The places where the program can pause, and the pause.
//!
//! | Hook | Called by | It can pause for |
//! |---|---|---|
//! | [`trap`] | the byte `OP_DEBUG_TRAP` of a debug copy (`interp/dsl.rs`) | a breakpoint, a `debugger` statement, a step; a request that waited for a call from Rust ([`twin::to_serve`]) |
//! | [`at_poll`] | the 2 interrupt polls of bytecode (`interp/slow`), the poll of a T1 call | a request or a step, when the top frame runs no copy |
//! | [`at_throw`] | the start of `error::unwind` | a throw |
//!
//! After [`at_poll`] the polling function calls [`pc_after_poll`] or [`leave::call_after_poll`]: a
//! breakpoint or a step of the host can have given the top frame a copy, and then it goes on there.

use core::sync::atomic::Ordering;
use std::rc::Rc;

use ep9_bytecode::{Constant, HandlerKind, Instructions, Opcode, RuntimeId, UnitString, decode_at};

use crate::abi::{self, Local};
use crate::error::{self, FrameRef};
use crate::frame::UNDEFINED;
use crate::interp::{self, Cx, interrupt};
use crate::jobs::PromiseFields;
use crate::runtime::Runtime;
use crate::unit::FunctionInfo;

use super::condition::Condition;
use super::frames::{self, RawFrame};
use super::twin::{self, Twin};
use super::{DebugCx, DebugState, StepWhy, Why, leave, state, step};

/// No pause with less native stack than this: the host and an evaluation need it.
const PAUSE_ROOM: usize = 256 << 10;

/// The armed instruction at `pc` of the top frame `fp`: pauses if it must, then runs the instruction.
/// Gives the next state as the cold functions of the dispatch do: `Cx::out_fp`, `Cx::out_pc` and the
/// accumulator (0: a throw left the run). GC point; runs JS.
///
/// # Safety
/// `pc` is an instruction start of the debug copy that the live top frame `fp` runs, or the return pc of
/// a caller that left its T1 code ([`leave`]).
#[cold]
#[inline(never)]
pub(crate) unsafe fn trap(cx: &mut Cx, pc: *const u8, fp: *mut u64, acc: u64) -> u64 {
    crate::native::no_call_mark(cx);
    if leave::is_back(pc) {
        // SAFETY: a callee of `fp`, which waited in T1 code, returned (`leave::waiting_frames`).
        return unsafe { leave::back(cx, fp, acc) };
    }
    let rt = cx.rt();
    rt.enter(fp, pc);
    let info = FrameRef(fp).info();
    let t = Twin::of(info).expect("only a debug copy has the trap byte");
    let offset = info.offset_of(pc).expect("a pc of the copy");
    let d = state(rt).expect("a debugger made the copy");
    if t.arms_at(offset) & twin::POLL != 0 {
        twin::disarm(d, t.origin(), offset, twin::POLL);
        if poll_now(cx) == 0 {
            return error::unwind(cx, fp, pc);
        }
    }
    if d.connected.get() && !d.busy.get() && !at_location(cx, d, t, offset, fp) {
        return error::unwind(cx, fp, pc);
    }
    let size = decode_at(t.original(), offset)
        .expect("verified code")
        .size();
    let end = pc.wrapping_add(size as usize);
    t.start(offset);
    // SAFETY: caller contract; the byte at `pc` is the one of the verified instruction now, and
    // `Runtime::enter` published the frame.
    let r = unsafe { interp::step_one::step(cx, pc, fp, acc) };
    t.finish(offset);
    // The step result rule (`interp::dsl::step_result`).
    if r == 0 {
        return cx.tier.out_acc;
    }
    (cx.out_fp, cx.out_pc) = (fp, end);
    r
}

/// The pause of the armed location `offset`, if it has a reason. False: the isolate terminates (the
/// exception is pending).
fn at_location(cx: &mut Cx, d: &DebugState, t: &Twin, offset: u32, fp: *mut u64) -> bool {
    let rt = cx.rt();
    let arms = t.arms_at(offset);
    let mut why = None;
    if d.active.get() {
        if arms & twin::USER != 0 {
            let hits = hits(cx, d, t.origin(), offset);
            if rt.terminating.get() {
                rt.throw_value(UNDEFINED);
                return false;
            }
            if !hits.is_empty() {
                why = Some(Why::Breakpoints(hits));
            }
        }
        if why.is_none() && arms & twin::STATEMENT != 0 {
            why = Some(Why::DebuggerStatement);
        }
    }
    if why.is_none()
        && let Some(s) = d.step.get()
        && (arms & twin::STEP != 0 || (arms & twin::STEP_CALL != 0 && fp.addr() != s.fp))
        && step::ends(d, &s, fp)
    {
        why = Some(reason(s.why));
    }
    match why {
        Some(why) => pause(cx, d, &why, None),
        None => true,
    }
}

fn reason(why: StepWhy) -> Why {
    match why {
        StepWhy::Step => Why::Step,
        StepWhy::Start => Why::Start,
        StepWhy::Request => Why::Request,
    }
}

/// The breakpoints at `offset` of `function` whose condition holds. Runs JS.
fn hits(cx: &mut Cx, d: &DebugState, function: &FunctionInfo, offset: u32) -> Vec<u32> {
    let here: Vec<_> = d
        .breakpoints
        .borrow()
        .iter()
        .filter(|(_, b)| core::ptr::eq(b.function, function) && b.offset == offset)
        .map(|(&id, b)| (id, b.condition.clone()))
        .collect();
    let mut hits = Vec::new();
    for (id, condition) in here {
        if condition.is_none_or(|c| holds(cx, d, &c)) {
            hits.push(id);
        }
    }
    hits
}

/// Whether `condition` is truthy in the top frame. A throw is false.
fn holds(cx: &mut Cx, d: &DebugState, condition: &Rc<Condition>) -> bool {
    if !room(cx.rt()) {
        return false;
    }
    d.busy.set(true);
    // (only the top frame: a condition in a deep recursion does not walk the stack)
    let frames = frames::collect(cx.rt(), d, 1);
    let holds = condition.with(d, || {
        let mut acx = abi::Cx::new(cx);
        let mut cx = DebugCx {
            cx: &mut acx,
            frames,
            exception: None,
        };
        match cx.evaluate_in_frame(0, &condition.text) {
            Ok(v) => cx.cx.to_boolean(v),
            Err(_) => false,
        }
    });
    client_ended(cx, d);
    holds
}

/// The host ran code, or a pause was on. A poll of that code gave a full budget, took `REQUEST` and served
/// nobody: if a request waits, the next call or `JumpLoop` of the program polls first and serves it. No unit
/// is left: a call with the last one goes on with no poll, and then the condition of a breakpoint in the
/// callee would take the poll, at each level of a recursion again.
fn client_ended(cx: &mut Cx, d: &DebugState) {
    d.busy.set(false);
    if super::is_asked(cx.rt()) {
        cx.budget = 0;
    }
}

fn room(rt: &Runtime) -> bool {
    ep9_platform::stack_pointer() > rt.native_limit + PAUSE_ROOM
}

/// The program is paused until the host says how it goes on. False: the isolate terminates (the
/// exception is pending). GC point; runs JS.
fn pause(cx: &mut Cx, d: &DebugState, why: &Why, exception: Option<u64>) -> bool {
    let rt = cx.rt();
    let Some(host) = d.host().filter(|_| room(rt)) else {
        return true;
    };
    // After a pause at a throw a step goes on, unless the client starts another one; a request is
    // served by any pause.
    if exception.is_none() || d.step.get().is_some_and(|s| s.why == StepWhy::Request) {
        step::end(rt, d);
    }
    let frames = frames::collect(rt, d, usize::MAX);
    let top: Option<RawFrame> = frames.first().copied();
    let alone = frames.len() <= 1;
    d.busy.set(true);
    let go = {
        let mut acx = abi::Cx::new(cx);
        let mut cx = DebugCx {
            cx: &mut acx,
            frames,
            exception: exception.map(Local::from_bits),
        };
        host.paused(&mut cx, why)
    };
    client_ended(cx, d);
    if rt.terminating.get() {
        rt.throw_value(UNDEFINED);
        return false;
    }
    if d.connected.get()
        && let Some(top) = top
    {
        step::begin(rt, d, go, &top, alone);
    }
    true
}

/// A poll of bytecode in the top frame, after `slow::interrupt`: serves the requests of the client.
/// Gives 0 if the isolate terminates, as `slow::interrupt` does. GC point; runs JS.
#[inline(always)]
pub(crate) fn at_poll(cx: &mut Cx) -> u64 {
    if state(cx.rt()).is_none() {
        return crate::frame::TRUE;
    }
    poll_now(cx)
}

#[cold]
#[inline(never)]
pub(super) fn poll_now(cx: &mut Cx) -> u64 {
    let rt = cx.rt();
    let Some(d) = state(rt).filter(|d| !d.busy.get()) else {
        return crate::frame::TRUE;
    };
    d.served.set(false);
    let asked = rt.terminate.load(Ordering::Relaxed) & interrupt::DEBUG != 0
        && rt.terminate.fetch_and(!interrupt::DEBUG, Ordering::AcqRel) & interrupt::DEBUG != 0;
    if asked && let Some(host) = d.host() {
        d.busy.set(true);
        {
            let mut acx = abi::Cx::new(cx);
            host.poll(&mut DebugCx {
                cx: &mut acx,
                frames: Vec::new(),
                exception: None,
            });
        }
        client_ended(cx, d);
        d.served.set(true);
        if rt.terminating.get() {
            return rt.throw_value(UNDEFINED);
        }
    }
    if d.connected.get()
        && let Some(why) = pause_at_poll(rt, d)
        && !pause(cx, d, &why, None)
    {
        return 0;
    }
    crate::frame::TRUE
}

/// The reason to pause at this poll: a step that no trap can end, because the top frame runs no copy
/// and cannot move to one (optimized code), or because it stays in a loop with no break location.
fn pause_at_poll(rt: &Runtime, d: &DebugState) -> Option<Why> {
    let mut s = d.step.get()?;
    let top = FrameRef(rt.stack().fp());
    if top.is_null() || !frames::is_program(d, top.info()) {
        return None;
    }
    if !step::ends(d, &s, top.0) {
        return None;
    }
    let info = top.info();
    if info.is_debug_twin() || frames::can_move(d, info) {
        if s.why == StepWhy::Step {
            return None;
        }
        if !s.polled {
            s.polled = true;
            d.step.set(Some(s));
            return None;
        }
    }
    Some(reason(s.why))
}

/// Where the top frame `fp` goes on after a poll or a throw that `pc` handles: at `pc`, or at the same
/// instruction of its debug copy.
#[inline(always)]
pub(crate) fn pc_after_poll(cx: &Cx, fp: *mut u64, pc: *const u8) -> *const u8 {
    let rt = cx.rt();
    match state(rt) {
        None => pc,
        Some(d) => frames::top_to_copy(rt, d, fp, pc),
    }
}

/// The start of an unwind with the pending exception, for a throw at `pc` of the top frame `fp`.
/// GC point; runs JS.
#[inline(always)]
pub(crate) fn at_throw(cx: &mut Cx, fp: *mut u64, pc: *const u8) {
    if state(cx.rt()).is_some_and(|d| d.throws.get() != super::PauseOnThrow::None) {
        at_throw_now(cx, fp, pc);
    }
}

#[cold]
#[inline(never)]
fn at_throw_now(cx: &mut Cx, fp: *mut u64, pc: *const u8) {
    let rt = cx.rt();
    let d = state(rt).expect("tested by the caller");
    let exception = rt.pending();
    if !d.connected.get() || d.busy.get() || rt.terminating.get() || exception == 0 {
        return;
    }
    // The throw that left the run below goes on here, or a `finally` or an `await` throws again: not a
    // new one.
    let known = d.unwinding.replace(0) == exception;
    let info = FrameRef(fp).info();
    // SAFETY: `pc` is in the code of the live top frame, or no code at all (then `offset_of` is
    // `None`).
    let again = info.offset_of(pc).is_some_and(|o| throws_again(info, o));
    let p = prediction(d, fp, pc, known || again);
    if p.leaves {
        d.unwinding.set(exception);
    }
    let wanted = match d.throws.get() {
        super::PauseOnThrow::None => false,
        super::PauseOnThrow::Uncaught => !p.caught,
        super::PauseOnThrow::All => true,
    };
    if known || again || !wanted || !frames::is_program(d, FrameRef(fp).info()) {
        return;
    }
    rt.enter(fp, pc);
    let shared = &rt.shared;
    let (site, message) = (shared.throw_site.get(), shared.pending_message.get());
    rt.take_pending();
    let why = Why::Exception {
        uncaught: !p.caught,
        rejects: p.rejects,
    };
    if pause(cx, d, &why, Some(exception)) {
        rt.throw_value(exception);
        shared.throw_site.set(site);
        shared.pending_message.set(message);
    }
}

/// Whether the instruction at `offset` gives on an exception that was thrown before: the end of a
/// `finally`, or the way of an `await` whose promise is rejected (V8 has `ReThrow` for both):
///
/// ```text
///   CallRuntime GeneratorGetResumeMode; SwitchOnSmi [next]; Ldar; Throw     await
///   CallRuntime GeneratorGetResumeMode; SwitchOnSmi [next, return]; ...     yield: a new throw
/// ```
fn throws_again(info: &FunctionInfo, offset: u32) -> bool {
    let Some(code) = twin::pristine_of(info) else {
        return false;
    };
    match Opcode::from_u8(code[offset as usize]) {
        Some(Opcode::ReThrow) => return true,
        Some(Opcode::Throw) => {}
        _ => return false,
    }
    let Some(unit) = info.loaded_unit() else {
        return false;
    };
    let constants = &unit.unit.functions[info.function_id as usize].constants;
    // The instructions since the last `GeneratorGetResumeMode`.
    let mut since = None;
    for insn in Instructions::new(code).map_while(Result::ok) {
        since = match (insn.opcode, since) {
            (Opcode::CallRuntime, _)
                if insn.unsigned(0) == RuntimeId::GeneratorGetResumeMode as u32 =>
            {
                Some(0)
            }
            (Opcode::SwitchOnSmi, Some(0)) => match &constants[insn.unsigned(0) as usize] {
                Constant::JumpTable(t) if t.len() == 1 => Some(1),
                _ => None,
            },
            (Opcode::Ldar, Some(1)) => since,
            (Opcode::Throw, Some(1)) if insn.offset == offset => return true,
            _ => None,
        };
        if insn.offset >= offset {
            break;
        }
    }
    false
}

/// Where a throw goes, for a client.
#[derive(Clone, Copy, Default)]
struct Prediction {
    /// A `catch` of the program gets it, or it rejects a promise that has a handler now. (A handler
    /// that comes later does not count: node sees the `await` or the `catch` of a caller that still
    /// runs.)
    caught: bool,
    /// It rejects a promise.
    rejects: bool,
    /// It leaves this dispatch run.
    leaves: bool,
}

/// The [`Prediction`] of a throw at `pc` of the frame `fp`. `known`: nobody asks where it goes, only
/// whether it leaves this dispatch run; so a throw that leaves many runs, one for each builtin that calls
/// back, walks each frame once.
fn prediction(d: &DebugState, fp: *mut u64, pc: *const u8, known: bool) -> Prediction {
    let mut f = FrameRef(fp);
    let mut offset = f.info().offset_of(pc);
    // Whether the exception, and not a promise that it rejects, leaves this dispatch run.
    let mut leaves = None;
    let mut rejects = false;
    let end = |caught, rejects, leaves: Option<bool>| Prediction {
        caught,
        rejects,
        leaves: leaves == Some(true),
    };
    'frames: loop {
        let kinds = offset.map_or_else(Vec::new, |o| handlers_at(f.info(), o));
        let (caller, ret) = (f.caller(), f.return_pc());
        let is_last = core::ptr::eq(ret, crate::interp::EXIT_STUB.as_ptr());
        if !kinds.is_empty() {
            leaves.get_or_insert(false);
        }
        if known && (is_last || leaves.is_some()) {
            return end(false, false, Some(leaves.is_none()));
        }
        for kind in kinds {
            match kind {
                HandlerKind::Caught => return end(true, rejects, leaves),
                // It throws again.
                HandlerKind::Uncaught => {}
                HandlerKind::Promise | HandlerKind::AsyncAwait => {
                    rejects = true;
                    let g = step::generator(f.0);
                    let promise = (g != 0).then(|| crate::generator::rejected_by(g)).flatten();
                    if promise.is_some_and(has_handler) {
                        return end(true, rejects, leaves);
                    }
                    if is_last || caller.is_null() {
                        return end(false, rejects, leaves);
                    }
                    let call = frames::offset_below(caller, ret);
                    match use_of_result(caller.info(), call) {
                        UseOfResult::Catch => return end(true, rejects, leaves),
                        UseOfResult::Other => return end(false, rejects, leaves),
                        // The caller throws it again.
                        UseOfResult::Await => (f, offset) = (caller, Some(call)),
                    }
                    continue 'frames;
                }
            }
        }
        if is_last {
            leaves.get_or_insert(true);
        }
        f = caller;
        if f.is_null() {
            let promise = d.job.get();
            return end(has_handler(promise), rejects || is_promise(promise), leaves);
        }
        offset = Some(frames::offset_below(f, ret));
    }
}

/// What the code does first with the result of a call.
enum UseOfResult {
    /// `await f()`
    Await,
    /// `f().catch`
    Catch,
    Other,
}

/// The [`UseOfResult`] of the call at `offset`. (V8 looks at the code after a call too.)
fn use_of_result(info: &FunctionInfo, offset: u32) -> UseOfResult {
    let (Some(code), Some(unit)) = (twin::pristine_of(info), info.loaded_unit()) else {
        return UseOfResult::Other;
    };
    let next = Instructions::new(code)
        .map_while(Result::ok)
        .skip_while(|i| i.offset <= offset)
        .find(|i| !matches!(i.opcode, Opcode::Star | Opcode::Mov));
    let constants = &unit.unit.functions[info.function_id as usize].constants;
    match next {
        Some(i) if i.opcode == Opcode::CallRuntime => {
            let awaits = [
                RuntimeId::AsyncFunctionAwait,
                RuntimeId::AsyncGeneratorAwait,
            ];
            if awaits.iter().any(|&id| i.unsigned(0) == id as u32) {
                return UseOfResult::Await;
            }
        }
        Some(i)
            if matches!(
                i.opcode,
                Opcode::GetNamedProperty | Opcode::GetNamedPropertyStar
            ) =>
        {
            if let Constant::String(name) = constants[i.unsigned(1) as usize]
                && *unit.unit.string(name) == UnitString::new("catch")
            {
                return UseOfResult::Catch;
            }
        }
        _ => {}
    }
    UseOfResult::Other
}

fn is_promise(p: u64) -> bool {
    PromiseFields::find(p).is_some()
}

fn has_handler(p: u64) -> bool {
    PromiseFields::find(p).is_some_and(PromiseFields::is_handled)
}

/// A promise job starts whose function rejects `promise` when it throws (undefined: no such job, or it
/// ended). The job holds the promise.
pub(crate) fn job_runs(rt: &Runtime, promise: u64) {
    if let Some(d) = state(rt) {
        d.job.set(promise);
    }
}

/// The kinds of the handlers that cover `offset`, the innermost first.
fn handlers_at(info: &FunctionInfo, offset: u32) -> Vec<HandlerKind> {
    let Some(unit) = info.loaded_unit().filter(|_| info.is_bytecode()) else {
        return Vec::new();
    };
    let handlers = &unit.unit.functions[info.function_id as usize].handlers;
    handlers
        .iter()
        .rev()
        .filter(|h| h.start <= offset && offset < h.end)
        .map(|h| h.kind)
        .collect()
}

/// Rust code took the pending exception (`Cx::catch_exception`): the next throw of the same value is
/// a new one.
#[inline(always)]
pub(crate) fn caught(rt: &Runtime) {
    if let Some(d) = state(rt) {
        d.unwinding.set(0);
    }
}

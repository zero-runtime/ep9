//! Generator objects (§27.5; owner P1-GEN-VM): the GENERATOR cell (kind 23, `object::genf`),
//! `%GeneratorFunction%`, `%GeneratorPrototype%` and its `next`/`return`/`throw`, and the
//! lazy `prototype` of generator functions. One cell kind serves async functions and async
//! generators too (the mode field, month 3).
//!
//! ```text
//! function* g() {}       FunctionInfo flag GENERATOR (fi_flags), [[Prototype]]
//!                        %GeneratorFunction.prototype% (object::new_function)
//! g.prototype            exotic::function_prototype -> lazy_prototype_kind(fi)
//!                          Ordinary:            {constructor: g}      (MakeConstructor)
//!                          Instances(%GeneratorPrototype%): {} with that [[Prototype]]
//! g()                    a normal call: the prologue runs CreateGeneratorObject (runtime id
//!                        19), then SuspendGenerator gives the generator to the caller
//! it.next(v)             resume: call::run_resumed -> call::push_resume_frame (fp-3 = the
//!                        generator object), dispatch from the first instruction:
//!                        SwitchOnGeneratorState jumps to the suspend point
//! ```
//!
//! The V8 model (M2-P1-GEN-NUMBERS): a `yield` builds its `{value, done: false}` in bytecode
//! (runtime id 3) and suspends with it in the accumulator, which [`resume`] returns as it is;
//! `yield*` passes the inner result object through. When the frame returns (or throws) the
//! generator is completed, and only then does [`resume`] wrap the value as
//! `{value, done: true}`.
//!
//! | State (`genf::STATE`) | `next(v)` | `return(v)` | `throw(v)` |
//! |---|---|---|---|
//! | suspended (id >= 0; also the start) | resume, mode next | resume, mode return | resume, mode throw |
//! | executing (-2) | TypeError | TypeError | TypeError |
//! | closed (-1) | `{undefined, true}` | `{v, true}` | throw `v` |
//!
//! A suspended-start generator resumed with return or throw is completed at once and runs no
//! frame (GeneratorResumeAbrupt, §27.5.3.4 step 2; M2-P1-X3-DEFER closed in M3-P1), so it
//! needs no VM stack. An async function object (mode `MODE_ASYNC_FUNCTION`) is resumed only
//! by its await closures ([`resume_async_function`], `interp/slow/async_fn.rs`).

use ep9_value::{JsResult, Throw};

use ep9_bytecode::Constant;
use ep9_heap::{CellPtr, Slot};

use crate::abi::{Args, Cx as HostCx, Local};
use crate::arguments::InitStores;
use crate::builtins::IntrinsicId;
use crate::call;
use crate::conv::{self, Res};
use crate::dispatch::DispatchKind;
use crate::error::{FrameRef, throw_error};
use crate::frame::{UNDEFINED, int32_bits, slot};
use crate::function_info::fi_flags;
use crate::interp::dsl::{Count, K, R, RList};
use crate::interp::{self, Cx, EXIT_STUB, Flow, St};
use crate::kinds;
use crate::object::{self, elems, genf};
use crate::property;
use crate::runtime::{Atom, ErrorKind, Runtime, frame_top, val};
use crate::unit::FunctionInfo;

/// What the lazy `prototype` of a function is made from (`exotic::function_prototype`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LazyPrototype {
    /// §10.2.5 MakeConstructor: a new ordinary object with a `constructor` link back.
    Ordinary,
    /// A generator (or async generator) function (§15.5.4, §15.6.4): a new ordinary object
    /// whose `[[Prototype]]` is this intrinsic, with no `constructor`.
    Instances(IntrinsicId),
}

/// The lazy `prototype` the function `fi` has, if any: `exotic::is_lazy_prototype` and
/// `exotic::function_prototype` ask this. A constructor gets an ordinary one, a generator
/// function one that inherits from %GeneratorPrototype%, an async generator function one that
/// inherits from %AsyncGeneratorPrototype% (§15.6.4). Hot: inlined into every property lookup
/// on a function, so it tests flag bits only (no unit pointer chase).
#[inline(always)]
pub(crate) fn lazy_prototype_kind(fi: &FunctionInfo) -> Option<LazyPrototype> {
    if fi.flags & (fi_flags::CONSTRUCTOR | fi_flags::GENERATOR | fi_flags::ASYNC_GENERATOR) == 0 {
        return None;
    }
    Some(if fi.is_generator() {
        LazyPrototype::Instances(IntrinsicId::GeneratorPrototype)
    } else if fi.is_async_generator() {
        LazyPrototype::Instances(IntrinsicId::AsyncGeneratorPrototype)
    } else {
        LazyPrototype::Ordinary
    })
}

/// True if `g` is a GENERATOR cell.
#[inline]
pub(crate) fn is_generator(g: u64) -> bool {
    kinds::cell_kind(g) == kinds::GENERATOR.get()
}

/// Completes the generator `g`: state closed, and its saved values are dropped (nothing can
/// resume it again).
#[inline]
pub(crate) fn close(rt: &Runtime, g: u64) {
    debug_assert!(is_generator(g));
    // An int32 is no cell: no barrier (E1).
    put(object::cell(g), genf::STATE, int32_bits(genf::STATE_CLOSED));
    object::gen_release(rt, g);
}

/// CreateIteratorResultObject(value, done) (§7.4.14). GC point: `value` lives in a Rust local.
fn iter_result(rt: &Runtime, value: u64, done: bool) -> u64 {
    // ITER-RESULT-SHAPE: every native maker of `{ value, done }` (this file, `natives.rs`,
    // the runtime call of `yield`, `abi/iter.rs` for the builtin crates) takes one function. It
    // gives the object the kept shape of the current realm; with the human fast paths off, or
    // with no free place in the shape tree, it defines the 2 properties as the spec does.
    object::new_iter_result(rt, value, done)
}

/// GeneratorResume / GeneratorResumeAbrupt (§27.5.3.3, §27.5.3.4) for the receiver `g` of
/// `%GeneratorPrototype%.<method>` with resume mode `mode` (`genf::RESUME_*`) and the
/// value `v`. See the module table. A suspended generator gets `v` as its sent value and
/// `mode` as its resume mode, then its frame runs ([`resume_frame`]) until it suspends
/// again (the accumulator is the result as it is) or completes (closed; a return gives
/// `{value, done: true}`, a throw propagates). A suspended-start generator resumed with
/// return or throw is completed first and runs no frame (§27.5.3.4 step 2,
/// M2-P1-X3-DEFER). An error before the frame runs (a full stack) leaves the generator
/// suspended. [`run_direct`] runs the frame of the usual case, [`resume_checked`] has the rest.
pub(crate) fn resume(cx: &mut Cx, g: u64, mode: i32, v: u64, method: &str) -> Res<u64> {
    resume_inline(cx, g, mode, v, method)
}

/// [`resume`], inline in the 3 natives: a `next` makes no other Rust call before its frame runs.
#[inline(always)]
fn resume_inline(cx: &mut Cx, g: u64, mode: i32, v: u64, method: &str) -> Res<u64> {
    // A return or a throw at the start runs no frame (step 2 below); id 0 is the start.
    let first = i32::from(mode != genf::RESUME_NEXT);
    match run_direct(cx, g, genf::MODE_SYNC, first, mode, v) {
        // Suspended again: the iterator result the bytecode built (or `yield*`'s inner one).
        Some(acc) if acc != 0 && object::gen_get_i32(g, genf::STATE) >= 0 => Ok(acc),
        Some(acc) => {
            let r = if acc == 0 { Err(Throw) } else { Ok(acc) };
            finish(cx.rt(), g, r)
        }
        None => resume_checked(cx, g, mode, v, method),
    }
}

/// [`resume`] with every check and every error, for what [`run_direct`] does not take.
#[cold]
#[inline(never)]
fn resume_checked(cx: &mut Cx, g: u64, mode: i32, v: u64, method: &str) -> Res<u64> {
    // GeneratorValidate (§27.5.3.2): a sync GENERATOR (brand empty).
    if !is_generator(g) || object::gen_get_i32(g, genf::MODE) != genf::MODE_SYNC {
        let msg = format!(
            "Method [Generator].prototype.{method} called on incompatible receiver {}",
            crate::site_text::shown(cx, g)
        );
        return Err(throw_error(cx, ErrorKind::TypeError, &msg));
    }
    let rt = cx.rt();
    let mut state = object::gen_get_i32(g, genf::STATE);
    if state == genf::STATE_EXECUTING {
        return Err(throw_error(
            cx,
            ErrorKind::TypeError,
            "Generator is already running",
        ));
    }
    if state == SUSPENDED_START && mode != genf::RESUME_NEXT {
        // §27.5.3.4 step 2: a suspended-start generator is completed before the abrupt
        // completion is handled, so its body (and its prologue's resume point) never runs.
        close(rt, g);
        state = genf::STATE_CLOSED;
    }
    if state < 0 {
        // Completed (§27.5.3.3 step 4, §27.5.3.4 step 3).
        return match mode {
            genf::RESUME_THROW => {
                rt.throw_value(v);
                Err(Throw)
            }
            genf::RESUME_RETURN => Ok(iter_result(rt, v, true)),
            _ => Ok(iter_result(rt, UNDEFINED, true)),
        };
    }
    let r = resume_frame::<false>(cx, g, mode, v);
    finish(rt, g, r)
}

/// What the call that resumed the generator `g` gives for the result `r` of its frame run
/// (§27.5.3.3 steps 9-11). GC point.
#[inline(never)]
fn finish(rt: &Runtime, g: u64, r: Res<u64>) -> Res<u64> {
    let state = object::gen_get_i32(g, genf::STATE);
    match r {
        // Suspended again.
        Ok(acc) if state >= 0 => Ok(acc),
        // Returned (executing, or closed by `GeneratorClose`): §27.5.3.3 step 9 via
        // GeneratorStart step 4.g-j.
        Ok(acc) => {
            close(rt, g);
            Ok(iter_result(rt, acc, true))
        }
        Err(Throw) => {
            if state < 0 {
                // The body threw: the generator is completed.
                close(rt, g);
            }
            Err(Throw)
        }
    }
}

/// The usual case of [`resume_frame`], with no other Rust call before the dispatch run: `g` is in
/// mode `want` (`genf::MODE_*`) and suspended at an id of at least `first`, its function runs T0
/// bytecode of the current realm (T1 code: [`run_direct_native`]), no poll is due, and both stacks have
/// room (H14 Calls table: a resumed frame with the `Exit` stub as its return pc, one dispatch run,
/// checked). Gives the accumulator of the `SuspendGenerator` or `Return` that left the frame, 0 for a
/// throw. `None`: one of these does not hold, and nothing changed. GC point; runs JS.
#[inline(always)]
fn run_direct(cx: &mut Cx, g: u64, want: i32, first: i32, mode: i32, v: u64) -> Option<u64> {
    if !is_generator(g)
        || object::gen_get_i32(g, genf::MODE) != want
        || object::gen_get_i32(g, genf::STATE) < first
    {
        return None;
    }
    let (f, regs) = (
        object::gen_get(g, genf::FUNCTION),
        object::gen_get(g, genf::REGS),
    );
    if regs == UNDEFINED || !kinds::is_function(f) {
        return None;
    }
    let fi = object::function_info(f);
    if fi.slot.kind_byte() != DispatchKind::Interp as u8 {
        core::hint::cold_path();
        return run_direct_native(cx, g, mode, v);
    }
    // SAFETY: the function of `f` is a bytecode function whose slot is T0 (a generator object ran it).
    unsafe { run_saved::<false>(cx, g, (f, fi), regs, mode, v) }
}

/// [`run_direct`] of a generator whose function has another dispatch slot than T0. T1 code runs from its
/// start, and its `SwitchOnGeneratorState` goes to the suspend point; so does the code of a unit, which is T1
/// text. `None` for every other kind. Out of line: a resume in T0 pays 1 test for it.
#[inline(never)]
fn run_direct_native(cx: &mut Cx, g: u64, mode: i32, v: u64) -> Option<u64> {
    let f = object::gen_get(g, genf::FUNCTION);
    let regs = object::gen_get(g, genf::REGS);
    let fi = object::function_info(f);
    let k = fi.slot.kind_byte();
    if k != DispatchKind::Baseline as u8 && k != DispatchKind::AotBaseline as u8 {
        return None;
    }
    // SAFETY: `run_direct` made the tests of `g`, and the slot of the function of `f` has T1 text.
    unsafe { run_saved::<true>(cx, g, (f, fi), regs, mode, v) }
}

/// The part of [`run_direct`] after the tests of `g` itself.
///
/// # Safety
/// `g` is a suspended GENERATOR with the function `f` (its FunctionInfo is `fi`) and the REGS cell
/// `regs`, and the dispatch slot of `fi` is T1 with `NATIVE`, else T0.
#[inline(always)]
unsafe fn run_saved<const NATIVE: bool>(
    cx: &mut Cx,
    g: u64,
    (f, fi): (u64, &FunctionInfo),
    regs: u64,
    mode: i32,
    v: u64,
) -> Option<u64> {
    let rt = cx.rt();
    let params = fi.parameter_count;
    let caller = rt.stack().fp();
    if params as usize >= object::list_len(regs)
        || object::function_realm(f) != cx.realm
        || cx.budget <= 1
        || !rt.stack().scratch_top().is_null()
        || !rt.native_stack_ok()
    {
        return None;
    }
    debug_assert!(fi.is_bytecode(), "the function of a generator object ran");
    let base = if caller.is_null() {
        rt.stack().base()
    } else {
        frame_top(caller)
    };
    let regs = object::cell(regs);
    // SAFETY: `base` is the first free slot above the top frame (there is no scratch area), the
    // limit is the stack end, and slot `1 + i` of the REGS cell is a Value (`params < len`).
    let fp = unsafe {
        call::push_resume_frame(
            base,
            cx.stack_limit,
            fi,
            f,
            object::gen_get(g, genf::RECEIVER),
            params,
            |i| object::rd(regs, elems::DATA + 8 * (1 + i as usize)),
            caller,
            EXIT_STUB.as_ptr(),
            object::gen_get(g, genf::CONTEXT),
            g,
        )
    }?;
    note_hot(Hot::Direct);
    // The frame is there, so the body runs. No GC point since the checks.
    object::wr(&rt.heap, regs, elems::DATA + 8 * genf::REGS_INPUT, v);
    put(object::cell(g), genf::RESUME_MODE, int32_bits(mode));
    rt.stack().set_fp(fp);
    cx.budget -= 1;
    // SAFETY: `fp` is a frame for `fi` that `push_resume_frame` just wrote; its code is verified,
    // and its dispatch slot is the one of `NATIVE` (caller contract, no GC point and no JS since).
    let r = unsafe {
        if NATIVE {
            crate::native::run_resumed_native(cx, fi, fp)
        } else {
            interp::run(cx, fi.code, fp)
        }
    };
    rt.stack().set_fp(caller);
    rt.stack().clear_scratch();
    if r == 0 {
        drop_input(rt, g);
    }
    Some(r)
}

/// After a throw of the frame of `g`: a frame that ended before `SwitchOnGeneratorState` left `g`
/// suspended, so its input goes away ([`resume_frame`]).
#[cold]
#[inline(never)]
fn drop_input(rt: &Runtime, g: u64) {
    if object::gen_get_i32(g, genf::STATE) >= 0
        && let Some(regs) = object::gen_regs(g)
    {
        regs.set(rt, genf::REGS_INPUT, UNDEFINED);
    }
}

/// The suspend id of a sync generator before its first `next` (the initial suspend,
/// `bytecodegen/generator.rs`): GeneratorState suspended-start (§27.5).
const SUSPENDED_START: i32 = 0;

/// Runs the frame of the suspended generator or async function object `g` (state >= 0) with
/// resume mode `mode` and the sent value `v`: the frame is pushed with the saved parameters,
/// `this` and context (`call::run_resumed`) and runs until it suspends again or leaves.
/// Returns the accumulator of that `SuspendGenerator` or `Return`. An error before the frame
/// runs (a full stack, an interrupt) leaves `g` suspended, with no input. GC point; runs JS.
///
/// `ASYNC` only makes one copy per caller: each copy has its own closure type, so each gets
/// its own `call::run_resumed`, which LLVM inlines into the sync `resume` as before (t0-gen;
/// one shared copy was not inlined and cost about 0.4% there).
#[inline(always)]
fn resume_frame<const ASYNC: bool>(cx: &mut Cx, g: u64, mode: i32, v: u64) -> Res<u64> {
    let rt = cx.rt();
    let f = object::gen_get(g, genf::FUNCTION);
    let regs = object::gen_regs(g).filter(|r| {
        kinds::is_function(f) && (object::function_info(f).parameter_count as usize) < r.len()
    });
    let Some(regs) = regs else {
        return Err(throw_error(
            cx,
            ErrorKind::Error,
            "ep9 internal error: a suspended generator without its saved values",
        ));
    };
    regs.set(rt, genf::REGS_INPUT, v);
    object::gen_set(rt, g, genf::RESUME_MODE, int32_bits(mode));
    let this = object::gen_get(g, genf::RECEIVER);
    let context = object::gen_get(g, genf::CONTEXT);
    let params = object::function_info(f).parameter_count;
    // GC points in `run_resumed` before the frame push (the interrupt poll): `g` and the
    // values it holds live in Rust locals and in the native's frame; `regs` is a view of a
    // cell that `g` holds, and cells do not move.
    let r = call::run_resumed(
        cx,
        f,
        this,
        params,
        |i| regs.get(1 + i as usize),
        context,
        g,
    );
    if r.is_err() {
        // A frame that never ran left `g` suspended.
        drop_input(rt, g);
    }
    r
}

/// Resumes the suspended async function object `g` (`genf::MODE_ASYNC_FUNCTION`) from an
/// await closure (`interp/slow/async_fn.rs`): mode next with the fulfilled value, or throw
/// with the rejection reason (§27.7.5.3 Await steps 3.c-f, 5.c-f). The frame runs until its
/// next `await` or its end, where `AsyncFunctionResolve` or `AsyncFunctionReject` completed
/// `g`. An `Err` means that the frame never ran or that a throw left it (the caller rejects).
pub(crate) fn resume_async_function(cx: &mut Cx, g: u64, mode: i32, v: u64) -> Res<()> {
    debug_assert!(
        is_generator(g) && object::gen_get_i32(g, genf::MODE) == genf::MODE_ASYNC_FUNCTION
    );
    if object::gen_get_i32(g, genf::STATE) < 0 {
        return Err(throw_error(
            cx,
            ErrorKind::Error,
            "ep9 internal error: an async function resumed while it is not suspended",
        ));
    }
    let r = run_direct(cx, g, genf::MODE_ASYNC_FUNCTION, 0, mode, v);
    async_function_left(cx, g, mode, v, r)
}

/// The usual resume of the job of an `await` (`abi::Cx::await_job_in_place`): [`run_direct`] for an
/// async function object. Any `g` that `await_object` takes. `None`: nothing changed.
#[inline(always)]
pub(crate) fn run_async_function(cx: &mut Cx, g: u64, mode: i32, v: u64) -> Option<u64> {
    run_direct(cx, g, genf::MODE_ASYNC_FUNCTION, 0, mode, v)
}

/// True if the frame of the async function object `g` left with the accumulator `r`
/// ([`run_async_function`]) as it should: it waits again, or it settled its promise.
#[inline(always)]
pub(crate) fn async_function_ran(g: u64, r: u64) -> bool {
    r != 0 && object::gen_get_i32(g, genf::STATE) != genf::STATE_EXECUTING
}

/// The steps of [`resume_async_function`] after [`run_direct`] gave `r`.
pub(crate) fn async_function_left(
    cx: &mut Cx,
    g: u64,
    mode: i32,
    v: u64,
    r: Option<u64>,
) -> Res<()> {
    match r {
        Some(0) => return Err(Throw),
        Some(_) => {}
        None => {
            resume_frame::<true>(cx, g, mode, v)?;
        }
    }
    if object::gen_get_i32(g, genf::STATE) == genf::STATE_EXECUTING {
        // The frame left without settling the promise (a BytecodeGen bug).
        return Err(throw_error(
            cx,
            ErrorKind::Error,
            "ep9 internal error: an async function returned without settling its promise",
        ));
    }
    Ok(())
}

/// `v` if it is an async function object or an async generator object: what a reaction or an
/// AWAIT job holds in place of the two closures of an `await` (ASYNC-AWAIT-FAST,
/// `abi::Cx::perform_await`). Neither is callable, so a handler slot that holds one was
/// filled by an `await`. Any Value; not a GC point.
#[inline]
pub(crate) fn await_object(v: u64) -> Option<u64> {
    (is_generator(v)
        && matches!(
            object::gen_get_i32(v, genf::MODE),
            genf::MODE_ASYNC_FUNCTION | genf::MODE_ASYNC_GENERATOR
        ))
    .then_some(v)
}

/// True if a program can hold `g`, an object that an `await` suspends ([`await_object`]): an async
/// generator, or the body of a module (the module's environment holds it, `module::env::EVALUATE`; it
/// is its own receiver). Nothing that a program can reach holds the object of an async function call.
/// Not a GC point.
#[inline(always)]
pub(crate) fn is_reachable_by_programs(g: u64) -> bool {
    is_async_generator(g) || object::gen_get(g, genf::RECEIVER) == g
}

/// The host side of `next`/`return`/`throw`.
#[inline(always)]
fn resume_native<'s>(
    cx: &mut HostCx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    mode: i32,
    method: &str,
) -> JsResult<Local<'s>> {
    let v = args.get(0).bits();
    resume_inline(cx.inner(), this.bits(), mode, v, method).map(Local::from_bits)
}

/// `GeneratorFunction(...params, body)` (§27.3.1.1): CreateDynamicFunction with kind
/// generator, through the compiler hook like `Function` (`abi/script.rs`, P3-EVAL-VM).
pub(crate) fn generator_function<'s>(
    cx: &mut HostCx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    cx.create_dynamic_function(args, nt, ep9_bytecode::FunctionCtorKind::Generator)
}

/// `%GeneratorPrototype%.next(value)` (§27.5.1.2): GeneratorResume(this, value).
pub(crate) fn generator_next<'s>(
    cx: &mut HostCx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    resume_native(cx, this, args, genf::RESUME_NEXT, "next")
}

/// `%GeneratorPrototype%.return(value)` (§27.5.1.3): GeneratorResumeAbrupt(this, return
/// completion of value).
pub(crate) fn generator_return<'s>(
    cx: &mut HostCx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    resume_native(cx, this, args, genf::RESUME_RETURN, "return")
}

/// `%GeneratorPrototype%.throw(exception)` (§27.5.1.4): GeneratorResumeAbrupt(this, throw
/// completion of exception).
pub(crate) fn generator_throw<'s>(
    cx: &mut HostCx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    resume_native(cx, this, args, genf::RESUME_THROW, "throw")
}

/// `AsyncFunction(...params, body)` (§27.7.1.1): CreateDynamicFunction with kind async,
/// through the compiler hook like `Function` and `GeneratorFunction` (`abi/script.rs`).
pub(crate) fn async_function<'s>(
    cx: &mut HostCx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    cx.create_dynamic_function(args, nt, ep9_bytecode::FunctionCtorKind::Async)
}

// ---- async generators (§27.6; M3-P2 ASYNCGEN) ----------------------------------------------

/// The async generator record: an ELEMENTS list (plan rule 8: a heap cell, never a Rust
/// buffer) in `genf::ASYNC` of a GENERATOR in mode `genf::MODE_ASYNC_GENERATOR`. It holds
/// `[[AsyncGeneratorState]]` and `[[AsyncGeneratorQueue]]` as a singly linked list of request
/// cells (each an ELEMENTS list of [`agf::REQUEST_LEN`]).
///
/// ```text
/// record:  [STATE (int32), HEAD (request or undefined), TAIL (request or undefined),
///           RESULT (the body's completion value), RESULT_KIND (int32, or undefined)]
/// request: [MODE (int32 genf::RESUME_*), VALUE, PROMISE (its capability's promise), NEXT]
/// ```
///
/// The record's state is the spec state. `genf::STATE` stays the frame's resume point: an
/// async generator that waits in an `await` is spec state executing with a suspend id in
/// `genf::STATE`.
pub(crate) mod agf {
    /// `[[AsyncGeneratorState]]` (int32: one of the `STATE_*` values).
    pub const STATE: usize = 0;
    /// The first request of the queue, or undefined.
    pub const HEAD: usize = 1;
    /// The last request of the queue, or undefined.
    pub const TAIL: usize = 2;
    /// The completion value of the body, from runtime id 39 or 40 until the runner settles
    /// it after the frame left (`async_generator_run`, X-AG2); else undefined.
    pub const RESULT: usize = 3;
    /// [`RESULT_NORMAL`] or [`RESULT_THROW`] (int32) while [`RESULT`] waits; else undefined.
    pub const RESULT_KIND: usize = 4;
    pub const RECORD_LEN: usize = 5;
    /// [`RESULT_KIND`]: the body returned (normal or return completion).
    pub const RESULT_NORMAL: i32 = 0;
    /// [`RESULT_KIND`]: the body threw.
    pub const RESULT_THROW: i32 = 1;
    /// suspended-start (§27.6.2: the body has not run).
    pub const STATE_SUSPENDED_START: i32 = 0;
    /// suspended-yield: the frame waits at a `yield`.
    pub const STATE_SUSPENDED_YIELD: i32 = 1;
    /// executing: the frame runs, or waits in an `await`.
    pub const STATE_EXECUTING: i32 = 2;
    /// draining-queue (ES2024; "awaiting-return" before): the body completed and the queue
    /// is being settled.
    pub const STATE_DRAINING: i32 = 3;
    /// completed.
    pub const STATE_COMPLETED: i32 = 4;
    /// A request's completion type (int32 `genf::RESUME_NEXT`, `RESUME_RETURN`, `RESUME_THROW`).
    pub const MODE: usize = 0;
    /// A request's completion value.
    pub const VALUE: usize = 1;
    /// A request's promise (NewPromiseCapability(%Promise%): the VM settles the promise
    /// itself, so the capability needs no resolving functions).
    pub const PROMISE: usize = 2;
    /// The next request, or undefined.
    pub const NEXT: usize = 3;
    pub const REQUEST_LEN: usize = 4;
}

/// `genf::MODE` of an async-from-sync iterator object (§27.1.6): a GENERATOR cell that runs no
/// frame. It holds the sync Iterator Record: the iterator in `genf::RECEIVER` and its `next`
/// method in `genf::FUNCTION`. JS code never sees one (§27.1.6.1 NOTE); its prototype is
/// %AsyncFromSyncIteratorPrototype%.
pub(crate) const MODE_ASYNC_FROM_SYNC: i32 = 3;

/// True if `g` is an async generator object.
#[inline]
pub(crate) fn is_async_generator(g: u64) -> bool {
    is_generator(g) && object::gen_get_i32(g, genf::MODE) == genf::MODE_ASYNC_GENERATOR
}

/// A new async generator record in state suspended-start, with an empty queue. GC point.
pub(crate) fn new_async_generator_record(rt: &Runtime) -> u64 {
    // The order of the constants of `agf`.
    let state = int32_bits(agf::STATE_SUSPENDED_START);
    let fields: [u64; agf::RECORD_LEN] = [state, UNDEFINED, UNDEFINED, UNDEFINED, UNDEFINED];
    object::new_list_of(rt, fields)
}

/// A list cell of `N` entries behind one check: an async generator record ([`agf::RECORD_LEN`]) or a
/// request ([`agf::REQUEST_LEN`]). Only the functions here make and store one.
#[derive(Clone, Copy)]
struct AgList<const N: usize>(CellPtr);

impl<const N: usize> AgList<N> {
    /// Panics in every build for a list of another length: then each entry is inside its cell.
    #[inline(always)]
    fn of(list: u64) -> AgList<N> {
        assert!(object::list_len(list) == N, "an async generator list");
        AgList(object::cell(list))
    }

    #[inline(always)]
    fn get(self, i: usize) -> u64 {
        debug_assert!(i < N);
        object::rd(self.0, elems::DATA + 8 * i)
    }

    /// Stores any Value.
    #[inline(always)]
    fn set(self, rt: &Runtime, i: usize, v: u64) {
        debug_assert!(i < N);
        object::wr(&rt.heap, self.0, elems::DATA + 8 * i, v);
    }

    /// Stores a value that is no cell (E1: no barrier).
    #[inline(always)]
    fn put(self, i: usize, v: u64) {
        debug_assert!(i < N);
        put(self.0, elems::DATA + 8 * i, v);
    }
}

type AgRecord = AgList<{ agf::RECORD_LEN }>;
type AgRequest = AgList<{ agf::REQUEST_LEN }>;

/// The record of the async generator `g`.
#[inline(always)]
fn ag_record(g: u64) -> AgRecord {
    debug_assert!(is_async_generator(g));
    AgList::of(object::gen_get(g, genf::ASYNC))
}

/// `[[AsyncGeneratorState]]` of `g`.
#[inline(always)]
pub(crate) fn ag_state(g: u64) -> i32 {
    crate::frame::int32_of(ag_record(g).get(agf::STATE))
}

/// Sets `[[AsyncGeneratorState]]` of `g`.
#[inline(always)]
pub(crate) fn set_ag_state(g: u64, state: i32) {
    ag_record(g).put(agf::STATE, int32_bits(state));
}

/// The first request of the queue of `g`, if any.
#[inline(always)]
fn ag_head(g: u64) -> Option<AgRequest> {
    let h = ag_record(g).get(agf::HEAD);
    (h != UNDEFINED).then(|| AgList::of(h))
}

/// The promise of the first request of the async generator `g`, or undefined.
pub(crate) fn ag_first_promise(g: u64) -> u64 {
    ag_head(g).map_or(UNDEFINED, |h| h.get(agf::PROMISE))
}

/// The completion of the first request of `g`: (mode, value).
#[inline(always)]
fn ag_head_completion(g: u64) -> Option<(i32, u64)> {
    ag_head(g).map(|h| (crate::frame::int32_of(h.get(agf::MODE)), h.get(agf::VALUE)))
}

/// AsyncGeneratorEnqueue (§27.6.3.3): appends a request (`mode`, `value`, `promise`) to the
/// queue of `g`. GC point: the values live in Rust locals.
#[inline(always)]
pub(crate) fn ag_enqueue(rt: &Runtime, g: u64, mode: i32, value: u64, promise: u64) {
    // The order of the constants of `agf`.
    let fields: [u64; agf::REQUEST_LEN] = [int32_bits(mode), value, promise, UNDEFINED];
    let req = object::new_list_of(rt, fields);
    let record = ag_record(g);
    let tail = record.get(agf::TAIL);
    if tail == UNDEFINED {
        record.set(rt, agf::HEAD, req);
    } else {
        AgRequest::of(tail).set(rt, agf::NEXT, req);
    }
    record.set(rt, agf::TAIL, req);
}

/// Removes the first request of `g` and returns its promise. Not a GC point.
#[inline(always)]
pub(crate) fn ag_dequeue(rt: &Runtime, g: u64) -> Option<u64> {
    let record = ag_record(g);
    let head = ag_head(g)?;
    let next = head.get(agf::NEXT);
    if next == UNDEFINED {
        record.put(agf::HEAD, UNDEFINED);
        record.put(agf::TAIL, UNDEFINED);
    } else {
        record.set(rt, agf::HEAD, next);
    }
    Some(head.get(agf::PROMISE))
}

/// %Promise% of the current realm, or not implemented (an embedder without ep9_builtins).
fn promise_constructor(cx: &mut Cx, what: &str) -> Res<u64> {
    let c = crate::builtins::intrinsic(cx.rt(), IntrinsicId::Promise);
    if kinds::is_object(c) {
        Ok(c)
    } else {
        Err(crate::error::not_implemented(
            cx,
            &format!("{what} without %Promise%"),
        ))
    }
}

/// A new pending promise of %Promise% (NewPromiseCapability(%Promise%): only the VM settles
/// it). GC point.
#[inline(always)]
fn new_pending_promise(cx: &mut Cx, what: &str) -> Res<u64> {
    match HostCx::new(cx).pending_in_place() {
        Some(p) => Ok(p),
        None => first_pending_promise(cx, what),
    }
}

/// [`new_pending_promise`] for the first promise of a realm, or a realm with no %Promise%.
#[cold]
#[inline(never)]
fn first_pending_promise(cx: &mut Cx, what: &str) -> Res<u64> {
    promise_constructor(cx, what)?;
    let proto = crate::builtins::intrinsic(cx.rt(), IntrinsicId::PromisePrototype);
    Ok(HostCx::new(cx)
        .new_promise(Local::<crate::abi::JsValue>::from_bits(proto))
        .bits())
}

/// Rejects the pending promise `p` with `reason` (a promise only the VM settles).
fn reject_pending(cx: &mut Cx, p: u64, reason: u64) {
    let mut acx = HostCx::new(cx);
    let p = Local::<crate::abi::JsObject>::from_bits(p);
    if acx.promise_state(p).ok() == Some(crate::abi::PromiseState::Pending) {
        acx.reject_promise(p, Local::<crate::abi::JsValue>::from_bits(reason));
    }
}

/// Resolves the pending promise `p` with `value` (the resolve function's steps: a thenable
/// takes a job, a throwing `then` getter rejects). GC point; may run JS (a `then` getter).
#[inline(always)]
fn resolve_pending(cx: &mut Cx, p: u64, value: u64) -> Res<()> {
    let mut acx = HostCx::new(cx);
    if acx.fulfill_in_place(p, value) {
        return Ok(());
    }
    resolve_pending_steps(cx, p, value)
}

/// [`resolve_pending`] with the lookup of `then`.
#[inline(never)]
fn resolve_pending_steps(cx: &mut Cx, p: u64, value: u64) -> Res<()> {
    let mut acx = HostCx::new(cx);
    let p = Local::<crate::abi::JsObject>::from_bits(p);
    if acx.promise_state(p).ok() == Some(crate::abi::PromiseState::Pending) {
        acx.resolve_promise_once(p, Local::<crate::abi::JsValue>::from_bits(value))?;
    }
    Ok(())
}

/// AsyncGeneratorCompleteStep(generator, completion, done) (§27.6.3.4): removes the first
/// request and settles its promise: a throw completion (`throw`) rejects it with `value`, a
/// normal one resolves it with CreateIterResultObject(value, done) of the current realm.
/// The realm of each caller is the one the spec names (X-AG2):
///
/// | Caller | Spec realm | ep9 |
/// |---|---|---|
/// | AsyncGeneratorStart step 4 (the body completed; ids 39, 40) | the running context after the generator context is removed: the resumer's (a `next`/`return`/`throw` builtin, or an await closure, which the generator's realm made) | [`async_generator_run`] settles after the frame left, so `call::run_resumed` restored the resumer's realm |
/// | AsyncGeneratorYield step 11 (id 38) | `previousRealm`: the resumer's | inside the frame, in the generator's realm. The same realm: every `yield` first awaits its operand (`yield*` awaits each inner result), so its resumer is an await closure of the generator's realm |
/// | AsyncGeneratorDrainQueue, AsyncGeneratorAwaitReturn closures | the current realm | the current realm |
///
/// GC point; may run JS (a `then` getter on %Object.prototype%).
#[inline(always)]
fn ag_complete_step(cx: &mut Cx, g: u64, throw: bool, value: u64, done: bool) -> Res<()> {
    let rt = cx.rt();
    let Some(p) = ag_dequeue(rt, g) else {
        return Ok(());
    };
    if throw {
        reject_pending(cx, p, value);
        Ok(())
    } else {
        let r = iter_result(rt, value, done);
        resolve_pending(cx, p, r)
    }
}

/// AsyncGeneratorDrainQueue (§27.6.3.10): settles the queued requests of the completed `g`
/// (state draining-queue) in order: a return request awaits its value
/// ([`ag_await_return`], which drains the rest later), a throw request rejects, a next
/// request gets `{undefined, true}`. Then the state is completed. GC point; may run JS.
fn ag_drain_queue(cx: &mut Cx, g: u64) -> Res<()> {
    debug_assert_eq!(ag_state(g), agf::STATE_DRAINING);
    loop {
        let Some((mode, value)) = ag_head_completion(g) else {
            set_ag_state(g, agf::STATE_COMPLETED);
            return Ok(());
        };
        match mode {
            genf::RESUME_RETURN => {
                if ag_await_return(cx, g)? {
                    return Ok(());
                }
            }
            genf::RESUME_THROW => ag_complete_step(cx, g, true, value, true)?,
            _ => ag_complete_step(cx, g, false, UNDEFINED, true)?,
        }
    }
}

/// AsyncGeneratorAwaitReturn (§27.6.3.9) for the first request of `g` (a return request):
/// PromiseResolve(%Promise%, value), then the closures that complete the request with the
/// settled value. Returns true when it subscribed (the closures drain the rest), false
/// when PromiseResolve threw and the request was rejected now (the caller drains on). GC
/// point; may run JS (a `constructor` getter of a promise).
fn ag_await_return(cx: &mut Cx, g: u64) -> Res<bool> {
    let Some((_, value)) = ag_head_completion(g) else {
        return Ok(false);
    };
    let c = promise_constructor(cx, "async generators")?;
    let mut acx = HostCx::new(cx);
    // 5. Let promiseCompletion be Completion(PromiseResolve(%Promise%, completion.[[Value]])).
    let promise = match acx.promise_to_return(c, value, ag_first_promise(g)) {
        Ok(p) => p,
        Err(t) => {
            // 6. An abrupt completion: complete the step with it.
            let e = acx.catch_exception(t)?.bits();
            ag_complete_step(cx, g, true, e, true)?;
            return Ok(false);
        }
    };
    let Some(promise) = promise.as_object() else {
        return Err(throw_error(
            cx,
            ErrorKind::Error,
            "ep9 internal error: PromiseResolve gave a non-object",
        ));
    };
    // 9-13. The closures (length 1, name "") complete the step and drain the queue.
    let data = Local::<crate::abi::JsValue>::from_bits(g);
    let on_fulfilled = acx.new_builtin_closure(await_return_fulfilled, "", 1, data);
    let on_rejected = acx.new_builtin_closure(await_return_rejected, "", 1, data);
    let capability = acx.await_capability(promise);
    acx.perform_promise_then(promise, on_fulfilled, on_rejected, capability);
    Ok(true)
}

/// AsyncGeneratorAwaitReturn step 9 (fulfilledClosure).
fn await_return_fulfilled<'s>(
    cx: &mut HostCx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    await_return_settled(cx, args, false)
}

/// AsyncGeneratorAwaitReturn step 11 (rejectedClosure).
fn await_return_rejected<'s>(
    cx: &mut HostCx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    await_return_settled(cx, args, true)
}

/// The two closures of [`ag_await_return`]: complete the first request with the settled
/// value (`throw` for a rejection), then drain the queue. Returns undefined.
fn await_return_settled<'s>(
    cx: &mut HostCx<'s>,
    args: Args<'s>,
    throw: bool,
) -> JsResult<Local<'s>> {
    let g = cx.closure_data(args.callee()).bits();
    let v = args.get(0).bits();
    if !is_async_generator(g) || ag_state(g) != agf::STATE_DRAINING {
        return Err(throw_error(
            cx.inner(),
            ErrorKind::Error,
            "ep9 internal error: an await-return closure without its draining async generator",
        ));
    }
    ag_complete_step(cx.inner(), g, throw, v, true)?;
    ag_drain_queue(cx.inner(), g)?;
    Ok(Local::undefined())
}

/// The body of `g` completed (AsyncGeneratorStart step 4, §27.6.3.2): the frame is dropped,
/// the state is draining-queue, the first request completes with the body's result (`throw`:
/// a throw completion of `value`; else `{value, done: true}`), then the queue drains. Called
/// when no frame of `g` runs: by [`async_generator_run`] after the frame left (the result
/// that ids 39 and 40 kept, [`async_generator_body_done`]) and for a frame that could not
/// run. GC point; may run JS.
pub(crate) fn async_generator_complete(cx: &mut Cx, g: u64, throw: bool, value: u64) -> Res<()> {
    close(cx.rt(), g);
    set_ag_state(g, agf::STATE_DRAINING);
    ag_complete_step(cx, g, throw, value, true)?;
    ag_drain_queue(cx, g)
}

/// Runtime ids 39 (done) and 40, from the frame's last instructions (`AsyncGeneratorResolve`
/// or `AsyncGeneratorReject`, then `Return`): the body of `g` completed with `value`
/// (`throw`: a throw completion). The frame is dropped and the state is draining-queue (a
/// request that comes now waits in the queue), and the record keeps the completion in
/// [`agf::RESULT`]. Nothing is settled here: AsyncGeneratorStart step 4 removes the
/// generator's context first, so [`async_generator_run`] settles the request and drains
/// the queue after the frame returned, in the resumer's realm (X-AG2). Not a GC point.
pub(crate) fn async_generator_body_done(rt: &Runtime, g: u64, throw: bool, value: u64) {
    close(rt, g);
    set_ag_state(g, agf::STATE_DRAINING);
    let record = ag_record(g);
    let kind = if throw {
        agf::RESULT_THROW
    } else {
        agf::RESULT_NORMAL
    };
    record.set(rt, agf::RESULT, value);
    record.put(agf::RESULT_KIND, int32_bits(kind));
}

/// Takes the completion that [`async_generator_body_done`] kept for `g`, if any: (throw,
/// value). Not a GC point.
#[inline(always)]
fn ag_take_result(g: u64) -> Option<(bool, u64)> {
    let record = ag_record(g);
    let kind = record.get(agf::RESULT_KIND);
    if kind == UNDEFINED {
        return None;
    }
    let value = record.get(agf::RESULT);
    record.put(agf::RESULT, UNDEFINED);
    record.put(agf::RESULT_KIND, UNDEFINED);
    Some((crate::frame::int32_of(kind) == agf::RESULT_THROW, value))
}

/// AsyncGeneratorYield (§27.6.3.8) steps 5-12.a for `value`, run by runtime id 38 inside the
/// frame: the first request completes with `{value, done: false}`, then the state is
/// suspended-yield and the frame suspends. When the queue is not empty, the runner resumes
/// the frame at once with the next request ([`async_generator_run`]): nothing runs between
/// the suspend and that resume, so this is the spec's "execution continues without
/// suspending" (step 11). GC point; may run JS.
pub(crate) fn async_generator_yield(cx: &mut Cx, g: u64, value: u64) -> Res<()> {
    ag_complete_step(cx, g, false, value, false)?;
    set_ag_state(g, agf::STATE_SUSPENDED_YIELD);
    Ok(())
}

/// A throw left the frame of `g` (the frame could not be pushed: a full stack, an interrupt;
/// or a BytecodeGen bug): the body completes with that throw (the queue settles). A
/// termination passes on.
fn ag_frame_failed(cx: &mut Cx, g: u64, t: Throw) -> Res<()> {
    let e = HostCx::new(cx).catch_exception(t)?.bits();
    async_generator_complete(cx, g, true, e)
}

/// AsyncGeneratorResume (§27.6.3.6) and the await resumption of `g`: runs its frame with
/// resume mode `mode` and the value `v` until it waits in an `await`, suspends at a `yield`
/// or completes. A `yield` with requests queued resumes the frame again with the next one
/// (AsyncGeneratorYield step 11), in this loop: one Rust level per resume, never one per
/// request. When the body completed (ids 39, 40), the first request settles and the queue
/// drains here, after the frame left: in the realm of this function's caller (X-AG2).
/// Throws only a termination (any other throw settles the queue). GC point; runs JS.
pub(crate) fn async_generator_run(cx: &mut Cx, g: u64, mode: i32, v: u64) -> Res<()> {
    let (mut mode, mut v) = (mode, v);
    loop {
        if object::gen_get_i32(g, genf::STATE) < 0 {
            return Err(throw_error(
                cx,
                ErrorKind::Error,
                "ep9 internal error: an async generator resumed while it is not suspended",
            ));
        }
        set_ag_state(g, agf::STATE_EXECUTING);
        let r = match run_direct(cx, g, genf::MODE_ASYNC_GENERATOR, 0, mode, v) {
            Some(0) => Err(Throw),
            Some(_) => Ok(()),
            None => resume_frame::<true>(cx, g, mode, v).map(|_| ()),
        };
        // AsyncGeneratorStart step 4: the generator context is gone (`run_resumed`
        // restored the resumer's realm); then CompleteStep and DrainQueue.
        if let Some((throw, value)) = ag_take_result(g) {
            debug_assert!(r.is_ok(), "a throw after the body completed");
            debug_assert_eq!(ag_state(g), agf::STATE_DRAINING);
            ag_complete_step(cx, g, throw, value, true)?;
            ag_drain_queue(cx, g)?;
            return r;
        }
        if let Err(t) = r {
            return ag_frame_failed(cx, g, t);
        }
        if ag_state(g) != agf::STATE_SUSPENDED_YIELD {
            // Waits in an `await` (executing), or completed (draining or completed).
            return Ok(());
        }
        match ag_head_completion(g) {
            Some((m, x)) => (mode, v) = (m, x),
            None => return Ok(()),
        }
    }
}

/// The steps that `%AsyncGeneratorPrototype%.next`, `return` and `throw` share (§27.6.1.2-4):
/// a new promise; AsyncGeneratorValidate (a wrong receiver rejects it); then the request.
fn async_generator_request(cx: &mut Cx, g: u64, mode: i32, v: u64, method: &str) -> Res<u64> {
    // 2. Let promiseCapability be ! NewPromiseCapability(%Promise%).
    let p = new_pending_promise(cx, "async generators")?;
    // 3. AsyncGeneratorValidate (§27.6.3.2); IfAbruptRejectPromise.
    if !is_async_generator(g) {
        let msg = format!(
            "Method [AsyncGenerator].prototype.{method} called on incompatible receiver {}",
            crate::site_text::shown(cx, g)
        );
        let e = crate::error::new_error(cx, ErrorKind::TypeError, &msg);
        reject_pending(cx, p, e);
        return Ok(p);
    }
    let rt = cx.rt();
    let mut state = ag_state(g);
    match mode {
        genf::RESUME_THROW if state == agf::STATE_SUSPENDED_START => {
            // throw step 5: a suspended-start generator is completed first.
            close(rt, g);
            set_ag_state(g, agf::STATE_COMPLETED);
            state = agf::STATE_COMPLETED;
        }
        _ => {}
    }
    if state == agf::STATE_COMPLETED {
        match mode {
            // next step 5: `{undefined, true}`.
            genf::RESUME_NEXT => {
                let r = iter_result(rt, UNDEFINED, true);
                resolve_pending(cx, p, r)?;
                return Ok(p);
            }
            // throw step 6: reject with the value.
            genf::RESUME_THROW => {
                reject_pending(cx, p, v);
                return Ok(p);
            }
            // return: enqueue, then await the value (step 8).
            _ => {}
        }
    }
    // AsyncGeneratorEnqueue.
    ag_enqueue(cx.rt(), g, mode, v, p);
    match (mode, state) {
        (genf::RESUME_NEXT, agf::STATE_SUSPENDED_START | agf::STATE_SUSPENDED_YIELD)
        | (genf::RESUME_RETURN | genf::RESUME_THROW, agf::STATE_SUSPENDED_YIELD) => {
            async_generator_run(cx, g, mode, v)?;
        }
        (genf::RESUME_RETURN, agf::STATE_SUSPENDED_START | agf::STATE_COMPLETED) => {
            // return step 8: draining-queue, then AsyncGeneratorAwaitReturn.
            if state == agf::STATE_SUSPENDED_START {
                close(cx.rt(), g);
            }
            set_ag_state(g, agf::STATE_DRAINING);
            if !ag_await_return(cx, g)? {
                ag_drain_queue(cx, g)?;
            }
        }
        // Executing or draining-queue: the request waits in the queue.
        _ => {}
    }
    Ok(p)
}

/// The host side of the async generator `next`/`return`/`throw`.
fn async_generator_method<'s>(
    cx: &mut HostCx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    mode: i32,
    method: &str,
) -> JsResult<Local<'s>> {
    let v = args.get(0).bits();
    async_generator_request(cx.inner(), this.bits(), mode, v, method).map(Local::from_bits)
}

/// `%AsyncGeneratorPrototype%.next(value)` (§27.6.1.2).
pub(crate) fn async_generator_next<'s>(
    cx: &mut HostCx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    async_generator_method(cx, this, args, genf::RESUME_NEXT, "next")
}

/// `%AsyncGeneratorPrototype%.return(value)` (§27.6.1.3).
pub(crate) fn async_generator_return<'s>(
    cx: &mut HostCx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    async_generator_method(cx, this, args, genf::RESUME_RETURN, "return")
}

/// `%AsyncGeneratorPrototype%.throw(exception)` (§27.6.1.4).
pub(crate) fn async_generator_throw<'s>(
    cx: &mut HostCx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    async_generator_method(cx, this, args, genf::RESUME_THROW, "throw")
}

/// `AsyncGeneratorFunction(...params, body)` (§27.4.1.1): CreateDynamicFunction with kind
/// async generator, through the compiler hook like `Function` (`abi/script.rs`).
pub(crate) fn async_generator_function<'s>(
    cx: &mut HostCx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    cx.create_dynamic_function(args, nt, ep9_bytecode::FunctionCtorKind::AsyncGenerator)
}

/// `%AsyncIteratorPrototype%[@@asyncIterator]()` (§27.1.3.1): returns the `this` value.
pub(crate) fn async_iterator_iterator<'s>(
    _cx: &mut HostCx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(this)
}

// ---- async-from-sync iterators (§27.1.6) ----------------------------------------------------

/// CreateAsyncFromSyncIterator (§27.1.6.1) of the sync Iterator Record (`iterator`, `next`):
/// a new async-from-sync iterator object ([`MODE_ASYNC_FROM_SYNC`]). GC point.
pub(crate) fn new_async_from_sync_iterator(rt: &Runtime, iterator: u64, next: u64) -> u64 {
    let proto = crate::builtins::intrinsic(rt, IntrinsicId::AsyncFromSyncIteratorPrototype);
    let proto = if kinds::is_object(proto) {
        proto
    } else {
        crate::frame::NULL
    };
    let o = object::new_generator(
        rt,
        proto,
        next,
        iterator,
        UNDEFINED,
        MODE_ASYNC_FROM_SYNC,
        1,
    );
    // It runs no frame: no saved values, never resumed.
    close(rt, o);
    o
}

/// The sync iterator and its `next` method of the async-from-sync iterator `o`, if it is one.
fn sync_iterator_record(o: u64) -> Option<(u64, u64)> {
    (is_generator(o) && object::gen_get_i32(o, genf::MODE) == MODE_ASYNC_FROM_SYNC).then(|| {
        (
            object::gen_get(o, genf::RECEIVER),
            object::gen_get(o, genf::FUNCTION),
        )
    })
}

/// GetMethod(v, key) (§7.3.10): undefined for undefined or null, else the callable value;
/// TypeError for any other value. GC point; may run JS (a getter).
fn get_method(cx: &mut Cx, v: u64, key: u64) -> Res<u64> {
    let m = crate::property::get(cx, v, key)?;
    if m == UNDEFINED || m == crate::frame::NULL {
        return Ok(UNDEFINED);
    }
    if !kinds::is_callable(m) {
        let msg = format!("{} is not a function", crate::site_text::value_text(m));
        return Err(throw_error(cx, ErrorKind::TypeError, &msg));
    }
    Ok(m)
}

/// IteratorClose(iteratorRecord, completion) (§7.4.11) of the sync iterator `iter`, for a
/// normal completion (`throw` false: errors of `return` and a non-object result throw) or a
/// throw completion (`throw` true: they are ignored; the caller keeps its own throw).
pub(crate) fn sync_iterator_close(cx: &mut Cx, iter: u64, throw: bool) -> Res<()> {
    let r = (|| {
        let key = crate::atoms::intern_str(cx.rt(), "return");
        let m = get_method(cx, iter, key)?;
        if m == UNDEFINED {
            return Ok(None);
        }
        call::call_function(cx, m, iter, &[]).map(Some)
    })();
    if throw {
        if let Err(t) = r {
            // A termination passes on; any other throw is dropped.
            HostCx::new(cx).catch_exception(t)?;
        }
        return Ok(());
    }
    match r? {
        Some(res) if !kinds::is_object(res) => {
            let shown = crate::site_text::shown(cx, res);
            let msg = format!("Iterator result {shown} is not an object");
            Err(throw_error(cx, ErrorKind::TypeError, &msg))
        }
        _ => Ok(()),
    }
}

/// The promise `p` rejected with the pending throw `t` (IfAbruptRejectPromise); a
/// termination passes on.
fn reject_with_throw(cx: &mut Cx, p: u64, t: Throw) -> Res<u64> {
    let e = HostCx::new(cx).catch_exception(t)?.bits();
    reject_pending(cx, p, e);
    Ok(p)
}

/// `value` and `done` of the iterator result `result`, if it has the shape of the VM's own results
/// (`object::new_iter_result`): the 2 Gets of data properties. GC point (the first result of a realm).
#[inline(always)]
fn own_iter_result(rt: &Runtime, result: u64) -> Option<(u64, bool)> {
    let s = crate::shape::iter_result_shape(rt)?;
    (kinds::is_object(result) && crate::shape::shape_of(result) == s).then(|| {
        let field = |i: usize| object::rd(object::cell(result), object::obj::FIXED + 8 * i);
        (field(0), conv::to_boolean(field(1)))
    })
}

/// Step 6 to the end of AsyncFromSyncIteratorContinuation (§27.1.6.4) with no function
/// (`abi::Cx::sync_step`), for the promise `p` of the step.
fn async_from_sync_step(
    cx: &mut Cx,
    p: u64,
    (value, done): (u64, bool),
    iter: u64,
    close_on_rejection: bool,
) -> Res<u64> {
    let closes = !done && close_on_rejection;
    let close = if closes { iter } else { UNDEFINED };
    if let Err(t) = HostCx::new(cx).sync_step(p, value, done, close) {
        // 7. Not done and closeOnRejection: IteratorClose(syncIteratorRecord, valueWrapper) keeps
        // the throw. 8. IfAbruptRejectPromise.
        let e = HostCx::new(cx).catch_exception(t)?.bits();
        if closes {
            sync_iterator_close(cx, iter, true)?;
        }
        reject_pending(cx, p, e);
    }
    Ok(p)
}

/// AsyncFromSyncIteratorContinuation(result, promiseCapability, syncIteratorRecord,
/// closeOnRejection) (§27.1.6.4). `result` is an object. With no `functions` (the resolving functions
/// of `p`) it makes none ([`async_from_sync_step`]). GC point; may run JS.
fn async_from_sync_continuation(
    cx: &mut Cx,
    result: u64,
    p: u64,
    functions: Option<(u64, u64)>,
    iter: u64,
    close_on_rejection: bool,
) -> Res<u64> {
    let rt = cx.rt();
    if functions.is_none()
        && let Some(step) = own_iter_result(rt, result)
    {
        return async_from_sync_step(cx, p, step, iter, close_on_rejection);
    }
    // 2-3. done = Completion(IteratorComplete(result)); IfAbruptRejectPromise.
    let done = match crate::property::get(cx, result, rt.atom(Atom::Done)) {
        Ok(d) => conv::to_boolean(d),
        Err(t) => return reject_with_throw(cx, p, t),
    };
    // 4-5. value = Completion(IteratorValue(result)); IfAbruptRejectPromise.
    let value = match crate::property::get(cx, result, rt.atom(Atom::ValueKey)) {
        Ok(v) => v,
        Err(t) => return reject_with_throw(cx, p, t),
    };
    let Some((resolve, reject)) = functions else {
        return async_from_sync_step(cx, p, (value, done), iter, close_on_rejection);
    };
    // 6. valueWrapper = Completion(PromiseResolve(%Promise%, value)).
    let c = promise_constructor(cx, "async-from-sync iterators")?;
    let wrapper = HostCx::new(cx).promise_resolve(
        Local::<crate::abi::JsObject>::from_bits(c),
        Local::<crate::abi::JsValue>::from_bits(value),
    );
    let wrapper = match wrapper {
        Ok(w) => w.bits(),
        Err(t) => {
            // 7. Not done and closeOnRejection: IteratorClose(syncIteratorRecord,
            // valueWrapper) keeps the throw. 8. IfAbruptRejectPromise.
            let e = HostCx::new(cx).catch_exception(t)?.bits();
            if !done && close_on_rejection {
                sync_iterator_close(cx, iter, true)?;
            }
            reject_pending(cx, p, e);
            return Ok(p);
        }
    };
    let mut acx = HostCx::new(cx);
    // 9-10. onFulfilled: CreateIterResultObject(v, done) (length 1, name "").
    let on_fulfilled = acx.new_builtin_closure(async_from_sync_unwrap, "", 1, Local::boolean(done));
    // 12-13. onRejected: undefined, or the closure that closes the sync iterator.
    let on_rejected: Local<'_> = if done || !close_on_rejection {
        Local::undefined()
    } else {
        acx.new_builtin_closure(
            async_from_sync_close,
            "",
            1,
            Local::<crate::abi::JsValue>::from_bits(iter),
        )
        .into()
    };
    // 14. PerformPromiseThen(valueWrapper, onFulfilled, onRejected, promiseCapability).
    let Some(wrapper) = Local::<crate::abi::JsValue>::from_bits(wrapper).as_object() else {
        return Err(throw_error(
            acx.inner(),
            ErrorKind::Error,
            "ep9 internal error: PromiseResolve gave a non-object",
        ));
    };
    let cap = crate::abi::PromiseCapability {
        promise: Local::from_bits(p),
        resolve: Local::from_bits(resolve),
        reject: Local::from_bits(reject),
    };
    acx.perform_promise_then(wrapper, on_fulfilled, on_rejected, Some(cap));
    Ok(p)
}

/// AsyncFromSyncIteratorContinuation step 9 (unwrap): `{v, done}`.
fn async_from_sync_unwrap<'s>(
    cx: &mut HostCx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let done = cx.closure_data(args.callee()).as_bool() == Some(true);
    let v = args.get(0).bits();
    let rt = cx.inner().rt();
    Ok(Local::from_bits(iter_result(rt, v, done)))
}

/// AsyncFromSyncIteratorContinuation step 13.a (closeIterator): IteratorClose of the sync
/// iterator with a throw completion of `error`, which it then throws.
fn async_from_sync_close<'s>(
    cx: &mut HostCx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let iter = cx.closure_data(args.callee()).bits();
    let error = args.get(0);
    sync_iterator_close(cx.inner(), iter, true)?;
    Err(cx.throw(error))
}

/// The steps that `%AsyncFromSyncIteratorPrototype%.next`, `return` and `throw` share
/// (§27.1.6.2.1-3).
fn async_from_sync_method<'s>(
    cx: &mut HostCx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    mode: i32,
) -> JsResult<Local<'s>> {
    let present = !args.is_empty();
    let value = args.get(0).bits();
    let o = this.bits();
    let cx = cx.inner();
    // 2. Let promiseCapability be ! NewPromiseCapability(%Promise%). Its functions are for the
    // reaction of the last step, which needs none in the home realm.
    let (p, functions) = if HostCx::new(cx).in_home_realm() {
        (new_pending_promise(cx, "async-from-sync iterators")?, None)
    } else {
        let c = promise_constructor(cx, "async-from-sync iterators")?;
        let c = Local::<crate::abi::JsValue>::from_bits(c);
        let cap = HostCx::new(cx).new_promise_capability(c)?;
        let functions = (cap.resolve.bits(), cap.reject.bits());
        (cap.promise.bits(), Some(functions))
    };
    // 1. Assert: O has a [[SyncIteratorRecord]] internal slot (JS never sees O).
    let Some((iter, next)) = sync_iterator_record(o) else {
        let msg = format!(
            "Method [AsyncFromSyncIterator].prototype method called on incompatible receiver {}",
            conv::describe(o)
        );
        let e = crate::error::new_error(cx, ErrorKind::TypeError, &msg);
        reject_pending(cx, p, e);
        return Ok(Local::from_bits(p));
    };
    let args1 = [value];
    let call_args: &[u64] = if present { &args1 } else { &[] };
    if mode == genf::RESUME_NEXT
        && functions.is_none()
        && let Some(step) = crate::abi::iter::step_builtin(cx.rt(), iter, next)
    {
        // The result object of the built-in `next` has 2 data properties: nobody sees it.
        return async_from_sync_step(cx, p, step, iter, true).map(Local::from_bits);
    }
    let result = match mode {
        genf::RESUME_NEXT => {
            // 4-5. IteratorNext(syncIteratorRecord, value); IfAbruptRejectPromise.
            match call::call_function(cx, next, iter, call_args) {
                Ok(r) if kinds::is_object(r) => r,
                Ok(r) => {
                    let shown = crate::site_text::shown(cx, r);
                    let msg = format!("Iterator result {shown} is not an object");
                    let e = crate::error::new_error(cx, ErrorKind::TypeError, &msg);
                    reject_pending(cx, p, e);
                    return Ok(Local::from_bits(p));
                }
                Err(t) => return reject_with_throw(cx, p, t).map(Local::from_bits),
            }
        }
        _ => {
            let name = if mode == genf::RESUME_RETURN {
                "return"
            } else {
                "throw"
            };
            // 5-6. GetMethod(syncIterator, name); IfAbruptRejectPromise.
            let key = crate::atoms::intern_str(cx.rt(), name);
            let m = match get_method(cx, iter, key) {
                Ok(m) => m,
                Err(t) => return reject_with_throw(cx, p, t).map(Local::from_bits),
            };
            if m == UNDEFINED {
                if mode == genf::RESUME_RETURN {
                    // return step 7: `{value, true}`.
                    let r = iter_result(cx.rt(), value, true);
                    resolve_pending(cx, p, r)?;
                } else {
                    // throw step 7: close the sync iterator (a normal completion), then a
                    // TypeError for the protocol violation.
                    if let Err(t) = sync_iterator_close(cx, iter, false) {
                        return reject_with_throw(cx, p, t).map(Local::from_bits);
                    }
                    let e = crate::error::new_error(
                        cx,
                        ErrorKind::TypeError,
                        "The iterator does not provide a 'throw' method",
                    );
                    reject_pending(cx, p, e);
                }
                return Ok(Local::from_bits(p));
            }
            // 8-10. Call(method, syncIterator, « value »); IfAbruptRejectPromise; an object.
            match call::call_function(cx, m, iter, call_args) {
                Ok(r) if kinds::is_object(r) => r,
                Ok(r) => {
                    let shown = crate::site_text::shown(cx, r);
                    let msg = format!("Iterator result {shown} is not an object");
                    let e = crate::error::new_error(cx, ErrorKind::TypeError, &msg);
                    reject_pending(cx, p, e);
                    return Ok(Local::from_bits(p));
                }
                Err(t) => return reject_with_throw(cx, p, t).map(Local::from_bits),
            }
        }
    };
    // 11. AsyncFromSyncIteratorContinuation(result, promiseCapability, syncIteratorRecord,
    // closeOnRejection: true for next and throw, false for return).
    let close = mode != genf::RESUME_RETURN;
    async_from_sync_continuation(cx, result, p, functions, iter, close).map(Local::from_bits)
}

/// `%AsyncFromSyncIteratorPrototype%.next(value)` (§27.1.6.2.1).
pub(crate) fn async_from_sync_next<'s>(
    cx: &mut HostCx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    async_from_sync_method(cx, this, args, genf::RESUME_NEXT)
}

/// `%AsyncFromSyncIteratorPrototype%.return(value)` (§27.1.6.2.2).
pub(crate) fn async_from_sync_return<'s>(
    cx: &mut HostCx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    async_from_sync_method(cx, this, args, genf::RESUME_RETURN)
}

/// `%AsyncFromSyncIteratorPrototype%.throw(value)` (§27.1.6.2.3).
pub(crate) fn async_from_sync_throw<'s>(
    cx: &mut HostCx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    async_from_sync_method(cx, this, args, genf::RESUME_THROW)
}

// ---- the hot bodies of the generator opcodes (T0) --------------------------------------------
//
// The 3 opcodes of a resume and a suspend, and 3 runtime functions of a generator body, take
// these bodies first. Each one tests what it needs and changes nothing before the last test:
//
// ```text
// opcode                              hot when                                    else
// SwitchOnGeneratorState g, table     g undefined (the first call), or suspended  slow/generator.rs
// ResumeGenerator g, regs, n          g is the generator of the running closure,  slow/generator.rs
//                                     and n is at most `HOT_LIST`
// SuspendGenerator g, regs, n, id     the same, it runs, and no store needs the   slow/generator.rs
//                                     barrier's slow path (x86-64: tested in the
//                                     cold block)
// CallRuntime GeneratorGetResumeMode  g is a GENERATOR                            slow/runtime.rs
// CallRuntime CreateIterResultObject  2 arguments ([`yield_result`], a call)      slow/runtime.rs
// CallRuntime CreateGeneratorObject   2 arguments ([`create`], a call)            slow/runtime.rs
// ```
//
// The slow functions have every check and the internal errors. The first 4 are no GC point, call
// nothing and throw nothing, so they publish no frame (`Runtime::enter`).

const _: () = assert!(genf::REGS_INPUT == 0, "`fast_resume` takes the first slot");

#[cfg(test)]
thread_local! {
    /// Tests: the runs of the direct ways on this thread, in the order of [`Hot`].
    pub(crate) static HOT_RUNS: [core::cell::Cell<u32>; 5] = const { [const { core::cell::Cell::new(0) }; 5] };
}

/// The direct ways that the tests count (`HOT_RUNS`).
#[derive(Clone, Copy)]
enum Hot {
    /// [`fast_switch`] of a resumed frame.
    Switch,
    /// [`fast_resume`].
    Resume,
    /// [`fast_suspend`].
    Suspend,
    /// [`fast_resume_mode`].
    Mode,
    /// [`run_direct`].
    Direct,
}

/// Counts a run of `_way` in a test build.
#[inline(always)]
fn note_hot(_way: Hot) {
    #[cfg(test)]
    HOT_RUNS.with(|h| h[_way as usize].set(h[_way as usize].get() + 1));
}

/// Stores `v` in the Value slot `off` of the live cell `c` with no barrier: `v` is not a cell
/// (E1), or the caller made the test of `ep9_heap::Slot::set` for `c` and there was no GC point
/// since.
#[inline(always)]
fn put(c: CellPtr, off: usize, v: u64) {
    // SAFETY: `c` is live and `off` is the offset of a Value slot of its layout (callers).
    unsafe { c.slot(off) }.init(val(v));
}

/// `SwitchOnGeneratorState(generator, table)`: `slow::switch_on_generator_state`. A state below 0
/// (executing, closed) is past the end of every table. `inline(always)`: a handler body.
#[inline(always)]
pub(crate) fn fast_switch(st: &mut St<'_>, generator: R, table: K) -> Flow {
    let g = st.reg(generator);
    if g == UNDEFINED {
        return Flow::Next;
    }
    if !is_generator(g) {
        return Flow::Cold;
    }
    // The state is read after the table is found: one value less to keep (x86-64 has 5 registers
    // for a handler with no save on entry).
    let Some(table) = jump_table(st.info(), table) else {
        return Flow::Cold;
    };
    let state = object::gen_get_i32(g, genf::STATE) as u32;
    let Some(&off) = table.get(state as usize) else {
        return Flow::Cold;
    };
    note_hot(Hot::Switch);
    let running = int32_bits(genf::STATE_EXECUTING);
    put(object::cell(g), genf::STATE, running);
    Flow::Jump(st.pc.wrapping_add(off as usize))
}

/// The jump table that constant `k` of `fi` is, if it is one.
#[inline(always)]
pub(crate) fn jump_table(fi: &FunctionInfo, k: K) -> Option<&[u32]> {
    let functions = &fi.loaded_unit()?.unit.functions;
    let f = functions.get(fi.function_id as usize)?;
    match f.constants.get(k.0 as usize)? {
        Constant::JumpTable(t) => Some(t),
        _ => None,
    }
}

/// The REGS cell of the generator `g` of the running frame, if `g` is a generator of the frame's
/// closure that has one. The maker of `g` ([`create_object`], `slow::async_fn`, `slow::async_gen`,
/// `module.rs`) sized the cell for the function of `g`: the input, each parameter, each register.
/// So it has room for the parameters and for every register list of the function (the verifier
/// checked that a list lies in the registers), and the bodies below test no length.
/// (`slow/generator.rs` `frame_generator` tests it, and it takes a generator of another closure of
/// the same function too.)
#[inline(always)]
fn own_regs(st: &St<'_>, g: u64) -> Option<CellPtr> {
    if !is_generator(g) || object::gen_get(g, genf::FUNCTION) != st.hdr(slot::CALLEE) {
        return None;
    }
    // Undefined once it was released.
    let regs = CellPtr::from_value(val(object::gen_get(g, genf::REGS)))?;
    debug_assert!({
        let fi = st.info();
        let n = 1 + fi.parameter_count as usize + fi.register_count as usize;
        object::list_len(regs.to_value().to_bits()) == n
    });
    Some(regs)
}

/// The longest register list that [`fast_resume`] and [`fast_suspend`] copy. Their loops move one
/// word per turn ([`first_slot`]); the loops of `slow/generator.rs` move several, which pays for a
/// long list. Measured on x86-64 with `yield` in a loop: with 70 registers both take the same time,
/// with 130 the loops here made the whole step up to 1.2 times as long as before, with 260 up to 1.3.
pub(crate) const HOT_LIST: u32 = 64;

/// The first slot (the input) of the REGS cell `regs`, for the copy loops of the 2 bodies below.
/// They move one word per turn up to an end pointer, so LLVM makes no unrolled or vector copy of
/// them (`call::write_call_args` has the same reason): that code needs saved registers, and most
/// generators save a few words ([`HOT_LIST`]).
#[inline(always)]
fn first_slot(regs: CellPtr) -> *const Slot {
    regs.as_ptr()
        .cast::<u8>()
        .wrapping_add(elems::DATA)
        .cast::<Slot>()
}

/// `ResumeGenerator(generator, registers, count)`: `slow::resume_generator`. `inline(always)`: a
/// handler body.
#[inline(always)]
pub(crate) fn fast_resume(st: &mut St<'_>, generator: R, registers: RList, count: Count) -> Flow {
    if count.0 > HOT_LIST {
        return Flow::Cold;
    }
    let g = st.reg(generator);
    let Some(regs) = own_regs(st, g) else {
        return Flow::Cold;
    };
    note_hot(Hot::Resume);
    let params = st.info().parameter_count as usize;
    // SAFETY: the REGS cell has the input, `params` and `count` slots, and the register list lies
    // in the frame ([`own_regs`]). Undefined is no cell (E1).
    unsafe {
        let mut p = first_slot(regs);
        let mid = p.wrapping_add(1 + params);
        st.acc = (*p).bits();
        // The input and the parameters.
        while p < mid {
            (*p).init(val(UNDEFINED));
            p = p.wrapping_add(1);
        }
        // From `p`, not `mid`: one register less on x86-64.
        let end = p.wrapping_add(count.0 as usize);
        let mut to = st.fp.wrapping_offset(registers.0);
        while p < end {
            to.write_volatile((*p).bits());
            (*p).init(val(UNDEFINED));
            (p, to) = (p.wrapping_add(1), to.wrapping_add(1));
        }
    }
    Flow::Next
}

/// The work of `SuspendGenerator(generator, registers, count, id)` before its `Return`:
/// `slow::suspend_generator`. False: nothing changed, the slow path does it. A cell that the
/// barrier would log (an old one with no log entry since the last GC) goes there, and that logs
/// it, so the next suspends come here again. Only a REGS cell in large object space (more than
/// 8 KiB) never does once it is old: the barrier logs its cards, not the cell
/// (`ep9_heap/src/remembered.rs`). `inline(always)`: a handler body, on x86-64 the cold one (it
/// needs more registers than a handler with no save on entry has).
#[inline(always)]
pub(crate) fn fast_suspend(
    st: &mut St<'_>,
    generator: R,
    registers: RList,
    count: Count,
    id: u32,
) -> bool {
    if count.0 > HOT_LIST {
        return false;
    }
    let g = st.reg(generator);
    let Some(regs) = own_regs(st, g) else {
        return false;
    };
    let c = object::cell(g);
    let limit = st.rt().heap.barrier().threshold();
    // SAFETY: both cells are live: a register holds `g`, and `g` holds its REGS cell.
    let logged = unsafe { c.header().gc_state() <= limit || regs.header().gc_state() <= limit };
    let running = object::gen_get_i32(g, genf::STATE) == genf::STATE_EXECUTING;
    if logged || !running || id > i32::MAX as u32 {
        return false;
    }
    note_hot(Hot::Suspend);
    // No GC point below, so the test above holds for each store.
    put(c, genf::STATE, int32_bits(id as i32));
    put(c, genf::CONTEXT, st.hdr(slot::CONTEXT));
    if object::gen_get_i32(g, genf::MODE) == genf::MODE_ASYNC_FUNCTION {
        // The caller gets the promise (`slow::suspend_generator`).
        st.acc = object::gen_get(g, genf::ASYNC);
    }
    let params = st.info().parameter_count as usize;
    // SAFETY: the REGS cell has the input, `params` and `count` slots, and the register list lies
    // in the frame ([`own_regs`]); a frame has at least `parameter_count` argument slots, downward
    // from `PARAM0` (`call::push_frame`).
    unsafe {
        let mut p = first_slot(regs).wrapping_add(1);
        let mid = p.wrapping_add(params);
        let mut from = st.fp.wrapping_offset(slot::PARAM0);
        while p < mid {
            (*p).init(val(from.read_volatile()));
            (p, from) = (p.wrapping_add(1), from.wrapping_sub(1));
        }
        let end = p.wrapping_add(count.0 as usize);
        let mut from = st.fp.wrapping_offset(registers.0);
        while p < end {
            (*p).init(val(from.read_volatile()));
            (p, from) = (p.wrapping_add(1), from.wrapping_add(1));
        }
    }
    true
}

/// `CallRuntime GeneratorGetResumeMode(g)`: the mode of the resume, a field of `g`.
/// `inline(always)`: a handler body.
#[inline(always)]
pub(crate) fn fast_resume_mode(st: &mut St<'_>, args: RList, argc: Count) -> Flow {
    if argc.0 == 0 {
        return Flow::Cold;
    }
    let g = st.list(args, 0);
    if !is_generator(g) {
        return Flow::Cold;
    }
    note_hot(Hot::Mode);
    st.acc = object::gen_get(g, genf::RESUME_MODE);
    Flow::Next
}

/// `CallRuntime CreateIterResultObject(value, done)` with its 2 arguments at `fp + first`: the
/// result of a `yield`. The arm of `slow/runtime.rs` with no call of the runtime table. GC point.
#[inline(never)]
pub(crate) fn yield_result(cx: &Cx, fp: *mut u64, pc: *const u8, first: isize) -> u64 {
    let rt = cx.rt();
    rt.enter(fp, pc);
    // SAFETY: the verifier checked that the 2 argument registers lie in the frame `fp`.
    let (value, done) = unsafe { (*fp.offset(first), *fp.offset(first + 1)) };
    iter_result(rt, value, conv::to_boolean(done))
}

/// `CallRuntime CreateGeneratorObject(function, receiver)` with its 2 arguments at `fp + first`.
/// The arm of `slow/runtime.rs` with no call of the runtime table. 0: an exception is pending. GC
/// point.
#[inline(never)]
pub(crate) fn create(cx: &mut Cx, fp: *mut u64, pc: *const u8, first: isize) -> u64 {
    cx.rt().enter(fp, pc);
    // SAFETY: the verifier checked that the 2 argument registers lie in the frame `fp`.
    let (function, receiver) = unsafe { (*fp.offset(first), *fp.offset(first + 1)) };
    create_object(cx, fp, function, receiver).unwrap_or(0)
}

/// `CreateGeneratorObject(function, receiver)` (runtime id 19): the generator object of the
/// running generator function `function` in frame `fp`, with `receiver` as its `this`
/// (§15.5.2 EvaluateGeneratorBody steps 2-4: OrdinaryCreateFromConstructor(functionObject,
/// "%GeneratorPrototype%")). Its REGS cell has room for the input, the parameters and every
/// register of the frame; the context is the frame's current one. The new generator is
/// executing until the first `SuspendGenerator`. GC point.
#[inline]
pub(crate) fn create_object(cx: &mut Cx, fp: *mut u64, function: u64, receiver: u64) -> Res<u64> {
    let fi = FrameRef(fp).info();
    if !fi.is_generator()
        || !kinds::is_function(function)
        || !crate::debug::runs(fi, object::function_info(function))
    {
        return Err(throw_error(
            cx,
            ErrorKind::Error,
            "ep9 internal error: CreateGeneratorObject outside its generator function",
        ));
    }
    let p = function_prototype(cx, function)?;
    let rt = cx.rt();
    let proto = if kinds::is_object(p) {
        p
    } else {
        crate::builtins::intrinsic(rt, IntrinsicId::GeneratorPrototype)
    };
    let n = 1 + fi.parameter_count as usize + fi.register_count as usize;
    // SAFETY: header slot of the live frame `fp`.
    let context = unsafe { *fp.offset(slot::CONTEXT) };
    Ok(new_sync(rt, proto, function, receiver, context, n))
}

/// Get(`function`, "prototype") of a generator function or an async generator function (§10.1.14
/// GetPrototypeFromConstructor): a data property ({w}, made lazily), so this runs no JS. The storage
/// has it after the first read; before, the general Get makes it (GC point).
#[inline(always)]
pub(crate) fn function_prototype(cx: &mut Cx, function: u64) -> Res<u64> {
    let rt = cx.rt();
    let key = rt.atom(Atom::Prototype);
    match property::stored_get(rt, function, key) {
        Some((p, a)) if a & object::attr::ACCESSOR == 0 => Ok(p),
        _ => property::get(cx, function, key),
    }
}

/// A new sync generator ([`new_in_place`] in mode `genf::MODE_SYNC`) with the prototype `proto`. GC
/// point.
#[inline(always)]
fn new_sync(
    rt: &Runtime,
    proto: u64,
    function: u64,
    receiver: u64,
    context: u64,
    regs: usize,
) -> u64 {
    // GC point: the values live in Rust locals (CSS).
    let shape = crate::shape::initial_shape(rt, proto, kinds::GENERATOR, 0);
    let mode = genf::MODE_SYNC;
    new_in_place(
        rt, shape, mode, function, receiver, context, regs, UNDEFINED,
    )
}

/// The object of a call of the async function `function` with the pending `promise`, for `regs`
/// saved values (`slow::async_fn` id 32). JS never sees it: its prototype is null. GC point.
#[inline(always)]
pub(crate) fn new_async_function_object(
    rt: &Runtime,
    function: u64,
    receiver: u64,
    context: u64,
    regs: usize,
    promise: u64,
) -> u64 {
    let shape = crate::jobs::generator_shape(rt, crate::frame::NULL);
    let mode = genf::MODE_ASYNC_FUNCTION;
    new_in_place(rt, shape, mode, function, receiver, context, regs, promise)
}

/// The object of a call of the async generator function `function` with the prototype `proto` (an
/// object or null) and a new `record`, for `regs` saved values (`slow::async_gen` id 36). GC point.
#[inline(always)]
pub(crate) fn new_async_generator(
    rt: &Runtime,
    proto: u64,
    function: u64,
    receiver: u64,
    context: u64,
    regs: usize,
) -> u64 {
    // GC points: the values live in Rust locals (CSS).
    let record = new_async_generator_record(rt);
    let shape = crate::shape::initial_shape(rt, proto, kinds::GENERATOR, 0);
    let mode = genf::MODE_ASYNC_GENERATOR;
    new_in_place(rt, shape, mode, function, receiver, context, regs, record)
}

/// A new GENERATOR of the shape `shape` (`object::new_generator`) inside its caller, with `own` in
/// `genf::ASYNC`. The REGS cell gets no fill: a new cell holds undefined, and a suspend writes the
/// slots that its resume reads. GC point.
#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn new_in_place(
    rt: &Runtime,
    shape: u64,
    mode: i32,
    function: u64,
    receiver: u64,
    context: u64,
    regs: usize,
    own: u64,
) -> u64 {
    // GC points: the REGS cell, then the object; the values live in Rust locals (CSS).
    let r = rt.alloc(kinds::ELEMENTS, elems::DATA + 8 * regs);
    InitStores::new().init(r, elems::CAPACITY, int32_bits(regs as i32));
    let g = object::alloc_from_shape(rt, kinds::GENERATOR, shape);
    let to = InitStores::new();
    to.init(g, genf::STATE, int32_bits(genf::STATE_EXECUTING));
    to.init(g, genf::MODE, int32_bits(mode));
    to.init(g, genf::FUNCTION, function);
    to.init(g, genf::RECEIVER, receiver);
    to.init(g, genf::CONTEXT, context);
    to.init(g, genf::REGS, r.to_value().to_bits());
    to.init(g, genf::RESUME_MODE, int32_bits(genf::RESUME_NEXT));
    // A new cell holds undefined.
    if own != UNDEFINED {
        to.init(g, genf::ASYNC, own);
    }
    g.to_value().to_bits()
}

/// (`debug/trap.rs`) The promise that the async function or async generator `g` rejects when its body
/// throws now: its own one, or the one of the first request.
pub(crate) fn rejected_by(g: u64) -> Option<u64> {
    match object::gen_get_i32(g, genf::MODE) {
        genf::MODE_ASYNC_FUNCTION => Some(object::gen_get(g, genf::ASYNC)),
        genf::MODE_ASYNC_GENERATOR => ag_head(g).map(|r| r.get(agf::PROMISE)),
        _ => None,
    }
}

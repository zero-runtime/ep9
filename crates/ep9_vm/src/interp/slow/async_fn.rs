//! Async functions (§27.7; owner M3-P1 ASYNC): the runtime ids 32-35 of ABI 5 and the
//! resume closures of `await`. `runtime.rs` routes the ids here (since P0-VM3 step 2). The
//! lowering is in the front end (`bytecodegen/async_fn.rs`).
//!
//! | Id | Name | Args | Result |
//! |---|---|---|---|
//! | 32 | `AsyncFunctionEnter` | closure, receiver | the async function object (a GENERATOR in mode `MODE_ASYNC_FUNCTION`, its promise in `genf::ASYNC`), or the promise alone for a body with no await point (ASYNC-NO-AWAIT) |
//! | 33 | `AsyncFunctionAwait` | async object, value | undefined; it subscribes the resume |
//! | 34 | `AsyncFunctionResolve` | what id 32 gave, value | the promise |
//! | 35 | `AsyncFunctionReject` | what id 32 gave, reason | the promise |
//!
//! ```text
//! f(args)          the frame runs: Enter makes the object and a pending promise, or only the
//!                  promise (ASYNC-NO-AWAIT, below)
//! await v          Await: promise = PromiseResolve(%Promise%, v); PerformPromiseThen(promise,
//!                  onFulfilled, onRejected) with two builtin closures whose data is the object
//!                  (no extra job for a native promise: the ES2019 await rule); then
//!                  SuspendGenerator pops the frame and gives the caller the promise. With the
//!                  human fast paths on, no closures: the reaction (or, for a settled promise,
//!                  the job) holds the object (`abi::Cx::perform_await`, ASYNC-AWAIT-FAST)
//! a reaction job   onFulfilled(x) / onRejected(e), or the job itself: resume_after_await,
//!                  generator::resume_async_function, mode next / throw: one resumed frame,
//!                  one Rust level per job (never one per `await`), until the next `await` or
//!                  the end
//! return v         Resolve: the object (if there is one) is closed, then the promise's
//!                  resolve steps (a thenable takes a job, §27.2.1.3.2)
//! throw e          the body's Promise handler: Reject
//! ```
//!
//! The object, its saved registers and its promise are heap cells (plan rule 8); the closures
//! hold the object in their context word (`Cx::new_builtin_closure`).
//!
//! **ASYNC-NO-AWAIT.** Only a suspend needs the object: it holds what a resume reads. A body
//! with no await point never suspends, so its call makes no GENERATOR and no register cell. The
//! promise stands in the object's register, and ids 34 and 35 settle it. JS never sees that
//! register, so the promise, its resolve steps and the order of the jobs are the same.
//!
//! ```text
//! first opcode         the body                                   Enter gives
//! LdaCurrentFunction   no await point (one in a nested function   the promise   2 cells
//!                      is not a point of this body)
//! LdaNewTarget         an await point                             the object    4 cells
//! LdaCurrentContext    either: a function that keeps its entry    the object    4 cells
//!                      context, before one of the two above
//! ```
//!
//! | `LdaCurrentFunction` first proves it, because | Where |
//! |---|---|
//! | It is the first instruction of the prologue only when the count of await points is 0. With 1 or more, the prologue starts with `LdaNewTarget; Star; SwitchOnGeneratorState`, since a resume enters the function at its start | `bytecodegen/async_fn.rs` `async_body` |
//! | A wrong count cannot give a suspend with no switch: each suspend takes its label from the table of that switch, and the compile fails when the table has no entry left | `bytecodegen/generator.rs` `suspend` |
//! | The register optimizer keeps both opcodes in their place: it moves and leaves out only `Ldar`, `Star` and `Mov`. Neither has an operand, so no prefix can stand first | `bytecodegen/regopt.rs` |
//! | The code that is read is the code that runs: the bytecode of a FunctionInfo never changes. T1 and unit code run a frame of the same info. A stub of a lazy unit never runs: its closure gets the info of the compiled function first | `function_info.rs`, `lazy_eval.rs` Z1 |
//!
//! Any other first opcode takes the object, so a new prologue instruction is slower, not wrong.
//! Hand-made bytecode with an `await` after `LdaCurrentFunction` gets the internal error of id
//! 33: a promise is no async object.

use ep9_bytecode::Opcode;
use ep9_value::{JsResult, Throw};

use crate::abi::{self, Args, JsObject, JsValue, Local};
use crate::builtins::{IntrinsicId, intrinsic};
use crate::conv::Res;
use crate::error::{not_implemented, throw_error};
use crate::exotic::probe;
use crate::frame::UNDEFINED;
use crate::function_info::FunctionInfo;
use crate::generator::is_generator;
use crate::interp::Cx;
use crate::kinds;
use crate::object::{self, genf};
use crate::runtime::ErrorKind;

use super::{context, info};

/// Throws the internal error `ep9 internal error: <msg>` (a BytecodeGen or VM bug).
fn internal(cx: &mut Cx, msg: &str) -> Throw {
    throw_error(cx, ErrorKind::Error, &format!("ep9 internal error: {msg}"))
}

/// True if `g` is the object of an async function (a GENERATOR in async-function mode).
fn is_async_object(g: u64) -> bool {
    is_generator(g) && object::gen_get_i32(g, genf::MODE) == genf::MODE_ASYNC_FUNCTION
}

/// The object `g` of ids 33-35, or the internal error.
fn async_object(cx: &mut Cx, g: u64, id: &str) -> Res<u64> {
    if is_async_object(g) {
        Ok(g)
    } else {
        Err(internal(
            cx,
            &format!("{id} of a non-async-function object"),
        ))
    }
}

/// ASYNC-NO-AWAIT (the module comment): true only if the body of the async function `fi`, which
/// runs now, has no await point.
fn never_suspends(fi: &FunctionInfo) -> bool {
    debug_assert!(fi.is_bytecode() && fi.code_len > 0);
    // SAFETY: a bytecode FunctionInfo's code is its unit function's bytecode, which the unit
    // keeps at this address while the info lives (`FunctionInfo::bytecode`), and the verifier
    // refuses a function with no instruction, so byte 0 is an opcode.
    unsafe { *fi.code == Opcode::LdaCurrentFunction as u8 }
}

/// The promise that ids 34 and 35 settle, from `object`, what id 32 gave: a promise
/// (ASYNC-NO-AWAIT), or the async function object, which is completed first. The promise alone
/// is pending, since only the body settles it, once. A settled one is the internal error, as any
/// other value: its fields have another meaning, so a second settle must not run.
fn take_promise(cx: &mut Cx, object: u64, id: &str) -> Res<u64> {
    if !is_async_object(object) {
        let mut acx = abi::Cx::new(cx);
        let p = Local::<JsValue>::from_bits(object);
        if acx.is_promise(p) && acx.promise_state(p).ok() == Some(abi::PromiseState::Pending) {
            return Ok(object);
        }
    }
    let g = async_object(cx, object, id)?;
    let p = object::gen_get(g, genf::ASYNC);
    crate::generator::close(cx.rt(), g);
    Ok(p)
}

/// `%Promise%` of the current realm; not implemented without it (an embedder with no
/// ep9_builtins tables).
fn promise_constructor(cx: &mut Cx) -> Res<u64> {
    let c = intrinsic(cx.rt(), IntrinsicId::Promise);
    if kinds::is_object(c) {
        Ok(c)
    } else {
        Err(not_implemented(cx, "async functions without %Promise%"))
    }
}

/// Id 32: AsyncFunctionEnter(closure, receiver) (§15.8.4 EvaluateAsyncFunctionBody step 1,
/// §27.7.5.1 AsyncFunctionStart): the async function object of the running async function
/// `closure` in frame `fp`, with `receiver` as its `this`, and its promise (NewPromiseCapability
/// of %Promise%: the promise alone, since only the body resolves it). Its REGS cell has room for
/// the input, the parameters and every register of the frame. Executing until the first
/// `await`. The object is never visible to JS (null prototype). For a body with no await point:
/// the promise and no object (ASYNC-NO-AWAIT). GC point.
pub(crate) fn async_function_enter(
    cx: &mut Cx,
    fp: *mut u64,
    closure: u64,
    receiver: u64,
) -> Res<u64> {
    probe::note("async_fn AsyncFunctionEnter");
    let fi = info(fp);
    if !fi.is_async_function()
        || !kinds::is_function(closure)
        || !core::ptr::eq(object::function_info(closure), fi)
    {
        is_in_copy(cx, fi, closure)?;
    }
    // GC points: the promise, then the object; the values live in Rust locals (CSS).
    let p = match abi::Cx::new(cx).pending_in_place() {
        Some(p) => p,
        // The first promise of the realm, or a realm with no %Promise%.
        None => {
            promise_constructor(cx)?;
            let proto = intrinsic(cx.rt(), IntrinsicId::PromisePrototype);
            abi::Cx::new(cx)
                .new_promise(Local::<JsValue>::from_bits(proto))
                .bits()
        }
    };
    if never_suspends(fi) {
        return Ok(p);
    }
    let n = 1 + fi.parameter_count as usize + fi.register_count as usize;
    Ok(crate::generator::new_async_function_object(
        cx.rt(),
        closure,
        receiver,
        context(fp),
        n,
        p,
    ))
}

/// The frame of the async function `closure` runs the debug copy of it (`debug/`); else the error of
/// [`async_function_enter`].
#[cold]
#[inline(never)]
fn is_in_copy(cx: &mut Cx, fi: &FunctionInfo, closure: u64) -> Res<()> {
    if fi.is_async_function()
        && kinds::is_function(closure)
        && crate::debug::runs(fi, object::function_info(closure))
    {
        return Ok(());
    }
    let what = "AsyncFunctionEnter outside its async function";
    Err(internal(cx, what))
}

// ASYNC-DIRECT: ids 32 to 34 as `slow::call_runtime` calls them, with their 2 arguments at
// `fp + first`. Each one publishes the frame, tries the short form of its steps and else runs the
// function of the id. 0: an exception is pending. GC points.

/// The 2 arguments of ids 32 to 34.
#[inline(always)]
pub(super) fn two(fp: *mut u64, first: isize) -> (u64, u64) {
    // SAFETY: the verifier checked that the 2 argument registers lie in the frame `fp`.
    unsafe { (*fp.offset(first), *fp.offset(first + 1)) }
}

/// Id 32 ([`async_function_enter`]).
#[inline(never)]
pub(crate) fn enter_at(cx: &mut Cx, fp: *mut u64, pc: *const u8, first: isize) -> u64 {
    super::enter(cx, fp, pc);
    let (closure, receiver) = two(fp, first);
    super::ret(async_function_enter(cx, fp, closure, receiver))
}

/// Id 33 ([`async_function_await`]): `abi::Cx::await_in_place`, else the function.
#[inline(never)]
pub(crate) fn await_at(cx: &mut Cx, fp: *mut u64, pc: *const u8, first: isize) -> u64 {
    super::enter(cx, fp, pc);
    let (g, v) = two(fp, first);
    if is_async_object(g) && abi::Cx::new(cx).await_in_place(g, v) {
        return UNDEFINED;
    }
    super::ret(async_function_await(cx, g, v))
}

/// Id 34 ([`async_function_resolve`]): `abi::Cx::fulfill_in_place`, else the function.
#[inline(never)]
pub(crate) fn resolve_at(cx: &mut Cx, fp: *mut u64, pc: *const u8, first: isize) -> u64 {
    super::enter(cx, fp, pc);
    let (o, v) = two(fp, first);
    let suspends = is_async_object(o);
    let p = if suspends {
        object::gen_get(o, genf::ASYNC)
    } else {
        o
    };
    if abi::Cx::new(cx).fulfill_in_place(p, v) {
        if suspends {
            // No JS ran since the body ended, so nothing saw the object between the two steps.
            crate::generator::close(cx.rt(), o);
        }
        return p;
    }
    super::ret(async_function_resolve(cx, o, v))
}

/// Id 33: AsyncFunctionAwait(object, value): Await(value) (§27.7.5.3) steps 2-7. A throw of
/// PromiseResolve (a `constructor` getter of a promise) is a throw at the `await`. GC point;
/// may run JS.
pub(crate) fn async_function_await(cx: &mut Cx, object: u64, value: u64) -> Res<u64> {
    probe::note("async_fn AsyncFunctionAwait");
    let g = async_object(cx, object, "AsyncFunctionAwait")?;
    let c = promise_constructor(cx)?;
    let mut acx = abi::Cx::new(cx);
    if acx.await_hooked(g, value, object::gen_get(g, genf::ASYNC))? {
        return Ok(UNDEFINED);
    }
    // 2. Let promise be ? PromiseResolve(%Promise%, value).
    let promise = acx.promise_resolve(
        Local::<JsObject>::from_bits(c),
        Local::<JsValue>::from_bits(value),
    )?;
    let Some(promise) = promise.as_object() else {
        return Err(internal(acx.inner(), "PromiseResolve gave a non-object"));
    };
    if crate::call::human_fast_paths(acx.inner().rt()) {
        // 3-7 with no closures (ASYNC-AWAIT-FAST): the job resumes `g` itself.
        crate::call::fast_hit!(19);
        acx.perform_await(promise, g);
        return Ok(UNDEFINED);
    }
    // 3-6. The closures that resume the async context (length 1, name "").
    let data = Local::<JsValue>::from_bits(g);
    let on_fulfilled = acx.new_builtin_closure(await_fulfilled, "", 1, data);
    let on_rejected = acx.new_builtin_closure(await_rejected, "", 1, data);
    // 7. Perform PerformPromiseThen(promise, onFulfilled, onRejected).
    acx.perform_promise_then(promise, on_fulfilled, on_rejected, None);
    Ok(UNDEFINED)
}

/// Id 34: AsyncFunctionResolve(object, value) (§27.7.5.2 AsyncBlockStart step 3.f): the
/// object (if there is one, [`take_promise`]) is completed, then
/// `Call(promiseCapability.[[Resolve]], undefined, « value »)`. Returns the promise. GC point;
/// may run JS (a `then` getter).
pub(crate) fn async_function_resolve(cx: &mut Cx, object: u64, value: u64) -> Res<u64> {
    probe::note("async_fn AsyncFunctionResolve");
    let p = take_promise(cx, object, "AsyncFunctionResolve")?;
    abi::Cx::new(cx).resolve_promise_once(
        Local::<JsObject>::from_bits(p),
        Local::<JsValue>::from_bits(value),
    )?;
    Ok(p)
}

/// Id 35: AsyncFunctionReject(object, reason) (§27.7.5.2 step 3.g): the object (if there is
/// one) is completed, then `Call(promiseCapability.[[Reject]], undefined, « reason »)`. Returns
/// the promise.
pub(crate) fn async_function_reject(cx: &mut Cx, object: u64, reason: u64) -> Res<u64> {
    probe::note("async_fn AsyncFunctionReject");
    let p = take_promise(cx, object, "AsyncFunctionReject")?;
    reject_once(&mut abi::Cx::new(cx), p, reason);
    Ok(p)
}

/// Rejects the async function's promise `p` with `reason` if it is still pending (only the
/// body settles it, so it is pending unless a resume failed after a settle).
fn reject_once(acx: &mut abi::Cx<'_>, p: u64, reason: u64) {
    let p = Local::<JsObject>::from_bits(p);
    if acx.promise_state(p).ok() == Some(abi::PromiseState::Pending) {
        acx.reject_promise(p, Local::<JsValue>::from_bits(reason));
    }
}

/// Await step 3 (fulfilledClosure): resume the async context with a normal completion.
fn await_fulfilled<'s>(
    cx: &mut abi::Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    resume(cx, args, genf::RESUME_NEXT)
}

/// Await step 5 (rejectedClosure): resume the async context with a throw completion.
fn await_rejected<'s>(
    cx: &mut abi::Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    resume(cx, args, genf::RESUME_THROW)
}

/// Resumes the object of the closure `args.callee()` with `mode` and `args[0]`
/// ([`resume_after_await`]). Returns undefined: the reaction has no capability, so the
/// closure must not throw.
fn resume<'s>(cx: &mut abi::Cx<'s>, args: Args<'s>, mode: i32) -> JsResult<Local<'s>> {
    let g = cx.closure_data(args.callee()).bits();
    let v = args.get(0).bits();
    resume_after_await(cx, g, mode, v)?;
    Ok(Local::undefined())
}

/// Resumes the async function object `g` after an `await` with `mode` and the value `v`: the
/// call of an await closure, or the reaction job that stands for it (ASYNC-AWAIT-FAST,
/// `abi::Cx::resume_await`). A throw that leaves the resume (the frame could not be pushed:
/// a full stack, or an interrupt) rejects the promise and completes the object; only a
/// termination gives `Err`.
pub(crate) fn resume_after_await(cx: &mut abi::Cx<'_>, g: u64, mode: i32, v: u64) -> JsResult<()> {
    if !is_async_object(g) {
        return Err(internal(
            cx.inner(),
            "an await closure without its async function",
        ));
    }
    let r = crate::generator::resume_async_function(cx.inner(), g, mode, v);
    resumed(cx, g, r)
}

/// The steps of [`resume_after_await`] after the resume gave `r`.
fn resumed(cx: &mut abi::Cx<'_>, g: u64, r: Res<()>) -> JsResult<()> {
    if let Err(t) = r {
        let e = cx.catch_exception(t)?;
        let p = object::gen_get(g, genf::ASYNC);
        crate::generator::close(cx.inner().rt(), g);
        reject_once(cx, p, e.bits());
    }
    Ok(())
}

/// [`resume_after_await`] after `generator::run_async_function` gave `r`, which
/// `generator::async_function_ran` refused: a throw left the frame (0), or the frame did not settle
/// the promise.
#[cold]
#[inline(never)]
pub(crate) fn resume_failed(cx: &mut abi::Cx<'_>, g: u64, r: u64) -> JsResult<()> {
    let r =
        crate::generator::async_function_left(cx.inner(), g, genf::RESUME_NEXT, UNDEFINED, Some(r));
    resumed(cx, g, r)
}

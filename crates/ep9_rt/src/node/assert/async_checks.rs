// Copyright Joyent, Inc. and other Node contributors.
//
// Permission is hereby granted, free of charge, to any person obtaining a
// copy of this software and associated documentation files (the
// "Software"), to deal in the Software without restriction, including
// without limitation the rights to use, copy, modify, merge, publish,
// distribute, sublicense, and/or sell copies of the Software, and to permit
// persons to whom the Software is furnished to do so, subject to the
// following conditions:
//
// The above copyright notice and this permission notice shall be included
// in all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS
// OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
// MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN
// NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
// DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
// OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE
// USE OR OTHER DEALINGS IN THE SOFTWARE.
//
// Ported for ep9 from Node.js lib/assert.js (`rejects`, `doesNotReject`, `waitForActual`,
// `checkIsPromise`, v24.22.1).

//! Asynchronous assertion methods (`assert.rejects`, `assert.doesNotReject`) implemented via
//! `crate::flow` (F2: `Cx::await_host`).

use ep9_vm::{Args, Cx, IntrinsicId, JsResult, Local};

use super::checks::{expects_error, expects_no_error};
use super::{Data, Item};
use crate::flow::{self, Flow, FlowState, Got, Next};
use crate::node::errors;

/// Flow state item indices.
const DATA: u32 = 0;
const PROMISE_FN: u32 = 1;
const ERROR_ARG: u32 = 2;
const MESSAGE_ARG: u32 = 3;
const CALLER_ARGC: u32 = 4;
const IS_REJECTS: u32 = 5;
const RESULT_VAL: u32 = 6;
const HAS_RESULT: u32 = 7;

struct RejectsFlow;

fn start_wait_for_actual<'s>(cx: &mut Cx<'s>, promise_fn: Local<'s>) -> JsResult<Local<'s>> {
    if promise_fn.is_callable() {
        let r = cx.call(promise_fn, Local::undefined(), &[])?;
        if !check_is_promise(cx, r)? {
            return Err(errors::invalid_return_value(
                cx,
                "instance of Promise",
                "promiseFn",
                r,
            ));
        }
        Ok(r)
    } else if check_is_promise(cx, promise_fn)? {
        Ok(promise_fn)
    } else {
        Err(errors::invalid_arg_type(
            cx,
            &"promiseFn".into(),
            &["Function".into(), "Promise".into()],
            promise_fn,
        ))
    }
}

impl Flow for RejectsFlow {
    fn step<'s>(
        cx: &mut Cx<'s>,
        state: FlowState<'s>,
        at: u32,
        got: Got<'s>,
    ) -> JsResult<Next<'s>> {
        match at {
            0 => {
                // Stage 0: synchronous body of `waitForActual(promiseFn)`.
                // If validation or `promiseFn()` throws, `waitForActual` rejects immediately,
                // and the outer `await waitForActual(...)` in `rejects`/`doesNotReject` observes
                // that rejection one microtask later (stage 3).
                let promise_fn = state.get(cx, PROMISE_FN);
                match start_wait_for_actual(cx, promise_fn) {
                    Ok(result_promise) => Ok(flow::wait(result_promise, 1)),
                    Err(t) => {
                        let err = cx.catch_exception(t)?;
                        state.set(cx, RESULT_VAL, err);
                        Ok(flow::wait(Local::undefined(), 3))
                    }
                }
            }
            1 => {
                // Stage 1: `await resultPromise` inside `waitForActual` settled. Returning `e`
                // from `async function waitForActual` adopts any Promise/thenable reason before
                // the outer `await waitForActual(promiseFn)` resumes (stage 2).
                match got {
                    Got::Fulfilled(_) => {
                        state.set(cx, HAS_RESULT, Local::boolean(false));
                        Ok(flow::wait(Local::undefined(), 2))
                    }
                    Got::Rejected(e) => {
                        state.set(cx, HAS_RESULT, Local::boolean(true));
                        if e.is_object() {
                            // Returning `e` from `async function waitForActual` settles its
                            // promise via Promise Resolve Functions (§27.2.1.3.2), which reads
                            // `e.then` even for a same-realm Promise with an overridden `then`.
                            let p = cx.new_promise(cx.intrinsic(IntrinsicId::PromisePrototype));
                            cx.resolve_pending(p, e)?;
                            Ok(flow::wait(p, 2))
                        } else {
                            Ok(flow::wait(e, 2))
                        }
                    }
                }
            }
            2 => {
                let Some(data) = Data::from_local(state.get(cx, DATA)) else {
                    return Err(cx.throw_type_error("ep9_rt: missing assert flow state"));
                };
                let actual = if state.get(cx, HAS_RESULT).as_bool() == Some(true) {
                    match got {
                        Got::Fulfilled(adopted) => Some(adopted),
                        Got::Rejected(inner_err) => return Err(cx.throw(inner_err)),
                    }
                } else {
                    None
                };
                let error_arg = state.get(cx, ERROR_ARG);
                let message_arg = state.get(cx, MESSAGE_ARG);
                let is_rejects = state.get(cx, IS_REJECTS).as_bool() == Some(true);
                if is_rejects {
                    let caller_argc = state
                        .get(cx, CALLER_ARGC)
                        .as_int32()
                        .and_then(|n| usize::try_from(n).ok())
                        .unwrap_or(0);
                    let fn_val = data.get(cx, Item::RejectsFn);
                    expects_error(
                        cx,
                        data,
                        fn_val,
                        actual,
                        error_arg,
                        message_arg,
                        caller_argc,
                    )?;
                } else {
                    let fn_val = data.get(cx, Item::DoesNotRejectFn);
                    expects_no_error(cx, data, fn_val, actual, error_arg, message_arg)?;
                }
                Ok(flow::done(Local::undefined()))
            }
            _ => Err(cx.throw(state.get(cx, RESULT_VAL))),
        }
    }
}

/// Node's `checkIsPromise(obj)`: native Promise, or non-null non-function object with callable
/// `.then` and `.catch`.
fn check_is_promise<'s>(cx: &mut Cx<'s>, obj: Local<'s>) -> JsResult<bool> {
    if cx.is_promise(obj) {
        return Ok(true);
    }
    if !obj.is_object() || obj.is_callable() {
        return Ok(false);
    }
    if !cx.get_v(obj, "then")?.is_callable() {
        return Ok(false);
    }
    Ok(cx.get_v(obj, "catch")?.is_callable())
}

fn start_flow<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    is_rejects: bool,
) -> JsResult<Local<'s>> {
    let data_local = cx.closure_data(args.callee());
    let items: [Local<'s>; 8] = [
        data_local,
        args.get(0),
        args.get(1),
        args.get(2),
        Local::int32(args.len().min(i32::MAX as usize) as i32),
        Local::boolean(is_rejects),
        Local::undefined(),
        Local::boolean(false),
    ];
    let promise = flow::start::<RejectsFlow>(cx, (args.callee(), this), &items)?;
    Ok(promise.into())
}

/// `Assert.prototype.rejects(promiseFn, ...args)` (non-constructible async host method).
pub(super) fn rejects_fn<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    start_flow(cx, this, args, true)
}

/// `Assert.prototype.doesNotReject(fn, ...args)` (non-constructible async host method).
pub(super) fn does_not_reject_fn<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    start_flow(cx, this, args, false)
}

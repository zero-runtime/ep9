//! Port of Node.js v24.22.1 `lib/internal/streams/pipeline.js`, `lib/internal/streams/from.js`,
//! `lib/stream/promises.js`, `finished()` of `lib/internal/streams/end-of-stream.js`, and
//! `isIterable()` of `lib/internal/streams/utils.js` (MIT: `THIRD-PARTY-LICENSE`, "Node.js";
//! pipeline originally ported from `mafintosh/pump`).
//!
//! ```text
//!  Stream.pipeline(...streams)       ─► popCallback ─► pipeline_impl
//!  stream/promises.pipeline(...)     ─► new Promise ─► pipeline_impl (resolves with value)
//!  stream/promises.finished(s, opts) ─► validate cleanup ─► new Promise ─► eos_call
//!  Readable.from(iterable, opts)     ─► string/Buffer fast path, sync loop, F2 Flow for async
//!  pumpToNode / pumpToWeb            ─► F2 Flow (crate::flow + get_async_iterator + close)
//!  fromReadable (legacy streams)     ─► lazy strict-TS `lib/stream_from.ts` via run_lib_ts (R2)
//! ```
//!
//! Every replaceable member (`on`, `once`, `off`, `removeListener`, `pipe`, `write`, `end`,
//! `push`, `destroy`, `_destroy`, `then`, `next`, `throw`, `return`, `getWriter`, `ready`,
//! `close`, `abort`, `process.nextTick`, `AbortController.prototype.abort`) is resolved
//! dynamically. Internal `AbortController` allocation in `pipeline_impl` is elided only when no
//! stage is a function and [`abort::controller_unmodified`] proves no user hook can observe it.

use ep9_vm::{
    Args, Cx, HostTable, IntrinsicId, JsArray, JsObject, JsResult, Local, PropAttrs,
    WellKnownSymbol,
};

use super::data::{
    K_CLOSED, K_DESTROYED, K_ERRORED, R_END_EMITTED, StreamData, StreamItem, aggregate_two_errors,
    call_method, closure_state, copy_data_properties, empty_object, invoke_key, is_buffer_instance,
    is_str_eq, make_code_error, make_literal, new_abort_error, next_tick, opt_read_key,
    opt_read_name, read_destroy, read_key, read_name, read_rstate, read_under_destroy, set_slot,
    slot, throw_arg_type, throw_code_error, truthy_key, write_key,
};
use super::destroy::destroyer_steps;
use super::eos::{
    PlainStream, eos_call, eos_internal, fast_on_ev_key, try_plain_stream_info,
    validate_abort_signal,
};
use super::utils::{
    is_node_stream, is_readable_finished_opt, is_readable_node_stream, is_readable_stream,
    is_readable_val, is_transform_stream, is_web_stream,
};
use crate::flow::{self, Flow, FlowState, Got, Next};
use crate::node::errors::{self, Code, validate};
use crate::node::{abort, get, run_lib_ts};

const FILE_PIPELINE: &str = "node:internal/streams/pipeline";
const STREAM_FROM_TS: &str = include_str!("../lib/stream_from.ts");

// ---- Small helpers -----------------------------------------------------------------------------

#[inline]
fn push_rec<'s>(cx: &mut Cx<'s>, list: Local<'s, JsArray>, item: Local<'s>) -> JsResult<()> {
    let idx = cx.array_length(list).unwrap_or(0);
    set_slot(cx, list, idx, item)
}

#[inline]
fn on_ev<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    target: Local<'s>,
    ev: StreamItem,
    listener: Local<'s>,
) -> JsResult<Local<'s>> {
    let ev_val = d.item(cx, ev);
    invoke_key(
        cx,
        d,
        target,
        StreamItem::KeyOn,
        "stream.on",
        &[ev_val, listener],
    )
}

#[inline]
fn once_ev<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    target: Local<'s>,
    ev: StreamItem,
    listener: Local<'s>,
) -> JsResult<Local<'s>> {
    let ev_val = d.item(cx, ev);
    invoke_key(
        cx,
        d,
        target,
        StreamItem::KeyOnce,
        "stream.once",
        &[ev_val, listener],
    )
}

// ---- isIterable & lazy fromReadable (lib/stream_from.ts) ---------------------------------------

/// `isIterable(obj, isAsync)` (`lib/internal/streams/utils.js`).
pub(super) fn is_iterable<'s>(
    cx: &mut Cx<'s>,
    obj: Local<'s>,
    is_async: Option<bool>,
) -> JsResult<bool> {
    if obj.is_undefined_or_null() {
        return Ok(false);
    }
    match is_async {
        Some(true) => {
            let sym = cx.well_known_symbol(WellKnownSymbol::ASYNC_ITERATOR);
            Ok(cx.read_prop(obj, sym.into())?.is_callable())
        }
        Some(false) => {
            let sym = cx.well_known_symbol(WellKnownSymbol::ITERATOR);
            Ok(cx.read_prop(obj, sym.into())?.is_callable())
        }
        None => {
            let async_sym = cx.well_known_symbol(WellKnownSymbol::ASYNC_ITERATOR);
            if cx.read_prop(obj, async_sym.into())?.is_callable() {
                return Ok(true);
            }
            let sync_sym = cx.well_known_symbol(WellKnownSymbol::ITERATOR);
            Ok(cx.read_prop(obj, sync_sym.into())?.is_callable())
        }
    }
}

#[cold]
fn stream_from_host_table(t: &mut HostTable) {
    t.file(FILE_PIPELINE);
    t.item("Readable", StreamItem::ReadableClass as u32)
        .attrs(PropAttrs::ALL);
}

#[cold]
#[inline(never)]
fn load_from_readable_ts<'s>(cx: &mut Cx<'s>, d: StreamData<'s>) -> JsResult<Local<'s>> {
    let host = cx.new_object();
    cx.define_host_members(host, stream_from_host_table, d.value())?;
    let factory = run_lib_ts(cx, FILE_PIPELINE, STREAM_FROM_TS)?;
    let from_fn = cx.call(factory, Local::undefined(), &[host.into()])?;
    d.put(cx, StreamItem::FromReadableFn, from_fn)?;
    Ok(from_fn)
}

/// `makeAsyncIterable(val)` (`lib/internal/streams/pipeline.js`), lazily loading
/// `lib/stream_from.ts` when `val` is a legacy non-iterable readable Node stream.
fn make_async_iterable<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    val: Local<'s>,
) -> JsResult<Local<'s>> {
    if is_iterable(cx, val, None)? {
        return Ok(val);
    }
    if is_readable_node_stream(cx, d, val, false)? {
        let mut from_fn = d.item(cx, StreamItem::FromReadableFn);
        if !from_fn.is_callable() {
            from_fn = load_from_readable_ts(cx, d)?;
        }
        return cx.call(from_fn, Local::undefined(), &[val]);
    }
    Err(throw_arg_type(
        cx,
        "val",
        &["Readable", "Iterable", "AsyncIterable"],
        val,
    ))
}

// ---- pumpToNode (F2 Flow) ----------------------------------------------------------------------

/// Shared mutable state for `pumpToNode`'s `resume` listener (`drain` + `eos`).
mod ptn {
    pub(super) const ERROR: u64 = 0;
    pub(super) const WAIT_PROMISE: u64 = 1;
}

/// Flow items for `PumpToNode`:
/// - `0`: `StreamData`
/// - `1`: `iterable`
/// - `2`: `writable`
/// - `3`: `finish` callback
/// - `4`: `end` (`bool`)
/// - `5`: `shared` (`[error, wait_promise]`)
/// - `6`: `resume` closure
/// - `7`: `cleanup` closure from `eos`
/// - `8`: async iterator object
/// - `9`: async iterator `next` method
/// - `10`: saved error across `AsyncIteratorClose`
struct PumpToNode;

fn ptn_resume<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(shared) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let err = args.get(0);
    if cx.to_boolean(err) {
        set_slot(cx, shared, ptn::ERROR, err)?;
    }
    let wait_p = slot(cx, shared, ptn::WAIT_PROMISE);
    if let Some(p) = wait_p.as_object() {
        set_slot(cx, shared, ptn::WAIT_PROMISE, Local::undefined())?;
        let cur_err = slot(cx, shared, ptn::ERROR);
        if cx.to_boolean(cur_err) {
            cx.reject_promise(p, cur_err);
        } else {
            cx.fulfill_promise(p, Local::undefined());
        }
    }
    Ok(Local::undefined())
}

fn ptn_make_wait<'s>(
    cx: &mut Cx<'s>,
    shared: Local<'s, JsArray>,
    next_step: u32,
) -> JsResult<Next<'s>> {
    let proto = cx.intrinsic(IntrinsicId::PromisePrototype);
    let p = cx.new_promise(proto);
    let cur_err = slot(cx, shared, ptn::ERROR);
    if cx.to_boolean(cur_err) {
        cx.reject_promise(p, cur_err);
        return Ok(flow::wait(p, next_step));
    }
    set_slot(cx, shared, ptn::WAIT_PROMISE, p.into())?;
    Ok(flow::wait(p, next_step))
}

fn ptn_finally<'s>(cx: &mut Cx<'s>, d: StreamData<'s>, state: FlowState<'s>) -> JsResult<()> {
    let cleanup = state.get(cx, 7);
    let writable = state.get(cx, 2);
    let resume = state.get(cx, 6);
    let call_cleanup = call_method(cx, cleanup, Local::undefined(), "cleanup", &[]);
    let drain_ev = d.item(cx, StreamItem::KeyDrain);
    match call_cleanup {
        Ok(_) => {
            invoke_key(
                cx,
                d,
                writable,
                StreamItem::KeyOff,
                "writable.off",
                &[drain_ev, resume],
            )?;
            Ok(())
        }
        Err(t) => {
            let e = cx.catch_exception(t)?;
            // `finally` body executes `cleanup(); writable.off(...)`; if `cleanup()` throws,
            // `writable.off` does not run and the throw propagates.
            Err(cx.throw(e))
        }
    }
}

fn ptn_catch_and_finally<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    state: FlowState<'s>,
    err: Local<'s>,
) -> JsResult<Next<'s>> {
    let Some(shared) = state.get(cx, 5).as_array() else {
        return Err(cx.throw_type_error("ep9_rt: pumpToNode state corrupted"));
    };
    let finish = state.get(cx, 3);
    let catch_res: JsResult<()> = (|| {
        let recorded = slot(cx, shared, ptn::ERROR);
        let combined = if !cx.is_strictly_equal(recorded, err) {
            aggregate_two_errors(cx, recorded, err)?
        } else {
            err
        };
        call_method(cx, finish, Local::undefined(), "finish", &[combined])?;
        Ok(())
    })();
    match catch_res {
        Ok(()) => {
            ptn_finally(cx, d, state)?;
            Ok(flow::done(Local::undefined()))
        }
        Err(t) => {
            let e = cx.catch_exception(t)?;
            ptn_finally(cx, d, state)?;
            Err(cx.throw(e))
        }
    }
}

fn ptn_try_end<'s>(cx: &mut Cx<'s>, d: StreamData<'s>, state: FlowState<'s>) -> JsResult<Next<'s>> {
    let writable = state.get(cx, 2);
    let end = state.get(cx, 4).as_bool() == Some(true);
    let Some(shared) = state.get(cx, 5).as_array() else {
        return Err(cx.throw_type_error("ep9_rt: pumpToNode state corrupted"));
    };
    if end {
        if let Err(t) = invoke_key(cx, d, writable, StreamItem::KeyEnd, "writable.end", &[]) {
            let err = cx.catch_exception(t)?;
            return ptn_catch_and_finally(cx, d, state, err);
        }
        return ptn_make_wait(cx, shared, 4);
    }
    ptn_try_finish(cx, d, state)
}

fn ptn_try_finish<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    state: FlowState<'s>,
) -> JsResult<Next<'s>> {
    let finish = state.get(cx, 3);
    if let Err(t) = call_method(cx, finish, Local::undefined(), "finish", &[]) {
        let err = cx.catch_exception(t)?;
        return ptn_catch_and_finally(cx, d, state, err);
    }
    ptn_finally(cx, d, state)?;
    Ok(flow::done(Local::undefined()))
}

impl Flow for PumpToNode {
    fn step<'s>(
        cx: &mut Cx<'s>,
        state: FlowState<'s>,
        at: u32,
        got: Got<'s>,
    ) -> JsResult<Next<'s>> {
        let d = StreamData::from_local(cx, state.get(cx, 0))?;
        match at {
            // Setup before `try`, then `if (writable.writableNeedDrain) await wait();`
            0 => {
                let writable = state.get(cx, 2);
                let shared = cx.new_record(&[Local::undefined(), Local::undefined()]);
                let resume: Local<'s> = cx.new_builtin_closure(ptn_resume, "", 1, shared).into();
                state.set(cx, 5, shared);
                state.set(cx, 6, resume);

                on_ev(cx, d, writable, StreamItem::KeyDrain, resume)?;
                let mut no_plain = None;
                let cleanup = eos_internal(
                    cx,
                    d,
                    writable,
                    Some(false),
                    None,
                    resume,
                    true,
                    false,
                    &mut no_plain,
                )?;
                state.set(cx, 7, cleanup);

                match truthy_key(cx, d, writable, StreamItem::KeyWritableNeedDrain) {
                    Ok(true) => ptn_make_wait(cx, shared, 1),
                    Ok(false) => {
                        let iterable = state.get(cx, 1);
                        if let Err(t) = state.iterate(cx, 8, iterable) {
                            let err = cx.catch_exception(t)?;
                            return ptn_catch_and_finally(cx, d, state, err);
                        }
                        match state.next(cx, 8, 2) {
                            Ok(next) => Ok(next),
                            Err(t) => {
                                let err = cx.catch_exception(t)?;
                                ptn_catch_and_finally(cx, d, state, err)
                            }
                        }
                    }
                    Err(t) => {
                        let err = cx.catch_exception(t)?;
                        ptn_catch_and_finally(cx, d, state, err)
                    }
                }
            }
            // After initial `writableNeedDrain` wait -> start `for await`
            1 => {
                if let Got::Rejected(err) = got {
                    return ptn_catch_and_finally(cx, d, state, err);
                }
                let iterable = state.get(cx, 1);
                if let Err(t) = state.iterate(cx, 8, iterable) {
                    let err = cx.catch_exception(t)?;
                    return ptn_catch_and_finally(cx, d, state, err);
                }
                match state.next(cx, 8, 2) {
                    Ok(next) => Ok(next),
                    Err(t) => {
                        let err = cx.catch_exception(t)?;
                        ptn_catch_and_finally(cx, d, state, err)
                    }
                }
            }
            // `for await (const chunk of iterable)` step result
            2 => match flow::step_value(cx, got) {
                Ok(Some(chunk)) => {
                    let writable = state.get(cx, 2);
                    match invoke_key(
                        cx,
                        d,
                        writable,
                        StreamItem::KeyWrite,
                        "writable.write",
                        &[chunk],
                    ) {
                        Ok(wrote) => {
                            if !cx.to_boolean(wrote) {
                                let Some(shared) = state.get(cx, 5).as_array() else {
                                    return Err(
                                        cx.throw_type_error("ep9_rt: pumpToNode state corrupted")
                                    );
                                };
                                ptn_make_wait(cx, shared, 3)
                            } else {
                                match state.next(cx, 8, 2) {
                                    Ok(next) => Ok(next),
                                    Err(t) => {
                                        let err = cx.catch_exception(t)?;
                                        ptn_catch_and_finally(cx, d, state, err)
                                    }
                                }
                            }
                        }
                        Err(t) => {
                            let err = cx.catch_exception(t)?;
                            state.set(cx, 10, err);
                            state.close(cx, 8, 5)
                        }
                    }
                }
                Ok(None) => ptn_try_end(cx, d, state),
                Err(t) => {
                    let err = cx.catch_exception(t)?;
                    ptn_catch_and_finally(cx, d, state, err)
                }
            },
            // After backpressure `await wait()` inside `for await` body
            3 => match got {
                Got::Fulfilled(_) => match state.next(cx, 8, 2) {
                    Ok(next) => Ok(next),
                    Err(t) => {
                        let err = cx.catch_exception(t)?;
                        ptn_catch_and_finally(cx, d, state, err)
                    }
                },
                Got::Rejected(err) => {
                    state.set(cx, 10, err);
                    state.close(cx, 8, 5)
                }
            },
            // After `writable.end(); await wait();`
            4 => match got {
                Got::Fulfilled(_) => ptn_try_finish(cx, d, state),
                Got::Rejected(err) => ptn_catch_and_finally(cx, d, state, err),
            },
            // After `AsyncIteratorClose` for a throw inside the `for await` body
            _ => {
                let saved = state.get(cx, 10);
                ptn_catch_and_finally(cx, d, state, saved)
            }
        }
    }
}

fn start_pump_to_node<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    iterable: Local<'s>,
    writable: Local<'s>,
    finish: Local<'s>,
    end: bool,
) -> JsResult<()> {
    let u = Local::undefined();
    let _p = flow::start::<PumpToNode>(
        cx,
        (u, u),
        &[
            d.value(),
            iterable,
            writable,
            finish,
            Local::boolean(end),
            u,
            u,
            u,
            u,
            u,
            u,
        ],
    )?;
    Ok(())
}

// ---- pumpToWeb (F2 Flow) -----------------------------------------------------------------------

/// Flow items for `PumpToWeb`:
/// - `0`: `StreamData`
/// - `1`: `readable`
/// - `2`: `writable` (then `writer`)
/// - `3`: `finish` callback
/// - `4`: `end` (`bool`)
/// - `5`: async iterator object
/// - `6`: async iterator `next` method
/// - `7`: current `chunk` / saved error across close or abort
struct PumpToWeb;

fn ptw_enter_catch<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    state: FlowState<'s>,
    err: Local<'s>,
) -> JsResult<Next<'s>> {
    state.set(cx, 7, err);
    let writer = state.get(cx, 2);
    match invoke_key(cx, d, writer, StreamItem::KeyAbort, "writer.abort", &[err]) {
        Ok(p) => Ok(flow::wait(p, 5)),
        Err(t) => {
            let abort_err = cx.catch_exception(t)?;
            let finish = state.get(cx, 3);
            call_method(cx, finish, Local::undefined(), "finish", &[abort_err])?;
            Ok(flow::done(Local::undefined()))
        }
    }
}

impl Flow for PumpToWeb {
    fn step<'s>(
        cx: &mut Cx<'s>,
        state: FlowState<'s>,
        at: u32,
        got: Got<'s>,
    ) -> JsResult<Next<'s>> {
        let d = StreamData::from_local(cx, state.get(cx, 0))?;
        match at {
            0 => {
                let mut writable = state.get(cx, 2);
                if is_transform_stream(cx, d, writable)? {
                    writable = read_key(cx, d, writable, StreamItem::KeyWritable)?;
                }
                let writer = invoke_key(
                    cx,
                    d,
                    writable,
                    StreamItem::KeyGetWriter,
                    "writable.getWriter",
                    &[],
                )?;
                state.set(cx, 2, writer);

                let readable = state.get(cx, 1);
                if let Err(t) = state.iterate(cx, 5, readable) {
                    let err = cx.catch_exception(t)?;
                    return ptw_enter_catch(cx, d, state, err);
                }
                match state.next(cx, 5, 1) {
                    Ok(next) => Ok(next),
                    Err(t) => {
                        let err = cx.catch_exception(t)?;
                        ptw_enter_catch(cx, d, state, err)
                    }
                }
            }
            // `for await (const chunk of readable)` step result
            1 => match flow::step_value(cx, got) {
                Ok(Some(chunk)) => {
                    state.set(cx, 7, chunk);
                    let writer = state.get(cx, 2);
                    match read_key(cx, d, writer, StreamItem::KeyReady) {
                        Ok(ready) => Ok(flow::wait(ready, 2)),
                        Err(t) => {
                            let err = cx.catch_exception(t)?;
                            state.set(cx, 7, err);
                            state.close(cx, 5, 6)
                        }
                    }
                }
                Ok(None) => {
                    let writer = state.get(cx, 2);
                    match read_key(cx, d, writer, StreamItem::KeyReady) {
                        Ok(ready) => Ok(flow::wait(ready, 3)),
                        Err(t) => {
                            let err = cx.catch_exception(t)?;
                            ptw_enter_catch(cx, d, state, err)
                        }
                    }
                }
                Err(t) => {
                    let err = cx.catch_exception(t)?;
                    ptw_enter_catch(cx, d, state, err)
                }
            },
            // After `await writer.ready` inside loop
            2 => match got {
                Got::Fulfilled(_) => {
                    let writer = state.get(cx, 2);
                    let chunk = state.get(cx, 7);
                    let nop = d.item(cx, StreamItem::NopFn);
                    let write_res: JsResult<()> = (|| {
                        let wp = invoke_key(
                            cx,
                            d,
                            writer,
                            StreamItem::KeyWrite,
                            "writer.write",
                            &[chunk],
                        )?;
                        invoke_key(
                            cx,
                            d,
                            wp,
                            StreamItem::KeyCatch,
                            "writer.write().catch",
                            &[nop],
                        )?;
                        Ok(())
                    })();
                    if let Err(t) = write_res {
                        let err = cx.catch_exception(t)?;
                        state.set(cx, 7, err);
                        return state.close(cx, 5, 6);
                    }
                    match state.next(cx, 5, 1) {
                        Ok(next) => Ok(next),
                        Err(t) => {
                            let err = cx.catch_exception(t)?;
                            ptw_enter_catch(cx, d, state, err)
                        }
                    }
                }
                Got::Rejected(err) => {
                    state.set(cx, 7, err);
                    state.close(cx, 5, 6)
                }
            },
            // After final `await writer.ready`
            3 => match got {
                Got::Fulfilled(_) => {
                    let end = state.get(cx, 4).as_bool() == Some(true);
                    if end {
                        let writer = state.get(cx, 2);
                        match invoke_key(cx, d, writer, StreamItem::KeyClose, "writer.close", &[]) {
                            Ok(p) => Ok(flow::wait(p, 4)),
                            Err(t) => {
                                let err = cx.catch_exception(t)?;
                                ptw_enter_catch(cx, d, state, err)
                            }
                        }
                    } else {
                        let finish = state.get(cx, 3);
                        if let Err(t) = call_method(cx, finish, Local::undefined(), "finish", &[]) {
                            let err = cx.catch_exception(t)?;
                            return ptw_enter_catch(cx, d, state, err);
                        }
                        Ok(flow::done(Local::undefined()))
                    }
                }
                Got::Rejected(err) => ptw_enter_catch(cx, d, state, err),
            },
            // After `await writer.close()`
            4 => match got {
                Got::Fulfilled(_) => {
                    let finish = state.get(cx, 3);
                    if let Err(t) = call_method(cx, finish, Local::undefined(), "finish", &[]) {
                        let err = cx.catch_exception(t)?;
                        return ptw_enter_catch(cx, d, state, err);
                    }
                    Ok(flow::done(Local::undefined()))
                }
                Got::Rejected(err) => ptw_enter_catch(cx, d, state, err),
            },
            // After `await writer.abort(err)`
            5 => {
                let finish = state.get(cx, 3);
                let out_err = match got {
                    Got::Fulfilled(_) => state.get(cx, 7),
                    Got::Rejected(abort_err) => abort_err,
                };
                call_method(cx, finish, Local::undefined(), "finish", &[out_err])?;
                Ok(flow::done(Local::undefined()))
            }
            // After `AsyncIteratorClose` for error inside `for await` body
            _ => {
                let saved = state.get(cx, 7);
                ptw_enter_catch(cx, d, state, saved)
            }
        }
    }
}

fn start_pump_to_web<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    readable: Local<'s>,
    writable: Local<'s>,
    finish: Local<'s>,
    end: bool,
) -> JsResult<()> {
    let u = Local::undefined();
    let _p = flow::start::<PumpToWeb>(
        cx,
        (u, u),
        &[
            d.value(),
            readable,
            writable,
            finish,
            Local::boolean(end),
            u,
            u,
            u,
        ],
    )?;
    Ok(())
}

// ---- pipeline & pipelineImpl -------------------------------------------------------------------

/// Slots of `PipelineState` record (`ps`).
mod ps {
    pub(super) const DATA: u64 = 0;
    pub(super) const CALLBACK: u64 = 1;
    pub(super) const AC: u64 = 2;
    pub(super) const OUTER_SIGNAL: u64 = 3;
    pub(super) const DISPOSABLE: u64 = 4;
    pub(super) const ERROR: u64 = 5;
    pub(super) const VAL: u64 = 6;
    pub(super) const DESTROYS: u64 = 7;
    pub(super) const DESTROY_CURSOR: u64 = 8;
    pub(super) const LAST_CLEANUP: u64 = 9;
    pub(super) const FINISH_COUNT: u64 = 10;
    pub(super) const INTERNAL_ABORTED: u64 = 11;
    pub(super) const FINISH_FN: u64 = 12;
    pub(super) const FINISH_ERR_FN: u64 = 13;
    pub(super) const SIGNAL: u64 = 14;
    pub(super) const SLOTS: usize = 15;
}

/// Slots of a pipeline destroyer entry (`[d, stream, finished_bool]`).
mod dest_st {
    pub(super) const STREAM: u64 = 1;
    pub(super) const FINISHED: u64 = 2;
}

/// Returns `true` when internal `AbortController` creation & `ac.abort()` can be elided
/// without any observable effect (structural checks cached per `prototype_changes()` epoch,
/// writable data properties and lazy `K.mods` presence checked live).
#[inline(never)]
pub(super) fn can_elide_abort_controller<'s>(cx: &mut Cx<'s>, d: StreamData<'s>) -> JsResult<bool> {
    let k = d.object(cx, StreamItem::Keep)?;
    let seen = d.item(cx, StreamItem::AbortElideEpoch);
    let Some(stamp) = abort::controller_unmodified(cx, k, seen)? else {
        return Ok(false);
    };
    let next = Local::number(stamp);
    if !next.is_same_bits(&seen) {
        d.put(cx, StreamItem::AbortElideEpoch, next)?;
    }
    Ok(true)
}

#[cold]
#[inline(never)]
fn abort_controller_ctor<'s>(cx: &mut Cx<'s>, d: StreamData<'s>) -> JsResult<Local<'s>> {
    let cached = d.item(cx, StreamItem::AbortControllerCtor);
    if cached.is_callable() {
        return Ok(cached);
    }
    let k = d.object(cx, StreamItem::Keep)?;
    let rec = get(cx, k, abort::RECORD)?;
    let ctor = read_name(cx, rec, "AbortController")?;
    d.put(cx, StreamItem::AbortControllerCtor, ctor)?;
    Ok(ctor)
}

fn destroyer_on_close<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(st) = cx.closure_data(args.callee()).as_array() {
        set_slot(cx, st, dest_st::FINISHED, Local::boolean(true))?;
    }
    Ok(Local::undefined())
}

fn destroyer_on_eos<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(st) = cx.closure_data(args.callee()).as_array() {
        let finished = !cx.to_boolean(args.get(0));
        set_slot(cx, st, dest_st::FINISHED, Local::boolean(finished))?;
    }
    Ok(Local::undefined())
}

#[allow(clippy::too_many_arguments)]
fn make_pipeline_destroyer<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    reading: bool,
    writing: bool,
    need_cleanup: bool,
    cleanup_on_mutate: bool,
    plain: &mut Option<PlainStream<'s>>,
) -> JsResult<(Local<'s, JsArray>, Local<'s>)> {
    let st = cx.new_record(&[d.value(), stream, Local::boolean(false)]);
    let on_close: Local<'s> = cx.new_builtin_closure(destroyer_on_close, "", 0, st).into();
    fast_on_ev_key(cx, d, stream, StreamItem::KeyClose, on_close, plain)?;
    let on_eos: Local<'s> = cx.new_builtin_closure(destroyer_on_eos, "", 1, st).into();
    let cleanup = eos_internal(
        cx,
        d,
        stream,
        Some(reading),
        Some(writing),
        on_eos,
        need_cleanup,
        cleanup_on_mutate,
        plain,
    )?;
    Ok((st, cleanup))
}

fn run_pipeline_destroyer<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    st: Local<'s, JsArray>,
    err: Local<'s>,
) -> JsResult<()> {
    let stream = slot(cx, st, dest_st::STREAM);
    set_slot(cx, st, dest_st::STREAM, Local::undefined())?;
    if slot(cx, st, dest_st::FINISHED).as_bool() == Some(true) {
        return Ok(());
    }
    set_slot(cx, st, dest_st::FINISHED, Local::boolean(true))?;
    let destroy_err = if cx.to_boolean(err) {
        err
    } else {
        make_code_error(cx, Code::StreamDestroyed, Some("pipe"))?
    };
    destroyer_steps(cx, d, stream, destroy_err)
}

fn finish_impl<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    s: Local<'s, JsArray>,
    err: Local<'s>,
    is_final: bool,
) -> JsResult<()> {
    let mut cur_err = slot(cx, s, ps::ERROR);
    if cx.to_boolean(err) {
        let should_replace = if !cx.to_boolean(cur_err) {
            true
        } else {
            let code = read_name(cx, cur_err, "code")?;
            if is_str_eq(cx, code, "ERR_STREAM_PREMATURE_CLOSE")? {
                true
            } else {
                let name = read_name(cx, cur_err, "name")?;
                is_str_eq(cx, name, "AbortError")?
            }
        };
        if should_replace {
            set_slot(cx, s, ps::ERROR, err)?;
            cur_err = err;
        }
    }

    if !cx.to_boolean(cur_err) && !is_final {
        return Ok(());
    }

    if let Some(destroys) = slot(cx, s, ps::DESTROYS).as_array() {
        loop {
            cx.poll_interrupt()?;
            let idx = slot(cx, s, ps::DESTROY_CURSOR).as_int32().unwrap_or(0) as u64;
            let len = cx.array_length(destroys).unwrap_or(0);
            if idx >= len {
                break;
            }
            set_slot(cx, s, ps::DESTROY_CURSOR, Local::int32((idx + 1) as i32))?;
            if let Some(entry) = slot(cx, destroys, idx).as_array() {
                set_slot(cx, destroys, idx, Local::undefined())?;
                let latest_err = slot(cx, s, ps::ERROR);
                run_pipeline_destroyer(cx, d, entry, latest_err)?;
            }
        }
    }

    let disposable = slot(cx, s, ps::DISPOSABLE);
    if !disposable.is_undefined_or_null() {
        let sym_dispose = cx.well_known_symbol(WellKnownSymbol::DISPOSE);
        let dispose_fn = cx.read_prop(disposable, sym_dispose.into())?;
        call_method(
            cx,
            dispose_fn,
            disposable,
            "disposable[Symbol.dispose]",
            &[],
        )?;
    }

    let ac = slot(cx, s, ps::AC);
    if ac.is_object() {
        invoke_key(cx, d, ac, StreamItem::KeyAbort, "ac.abort", &[])?;
    } else if !can_elide_abort_controller(cx, d)? {
        // User patched AbortController/EventTarget mid-pipeline: materialize preserving any
        // prior elided abort state without invoking late constructor/signal hooks, then invoke
        // live `ac.abort()` for this teardown.
        let k = d.object(cx, StreamItem::Keep)?;
        let was_aborted = slot(cx, s, ps::INTERNAL_ABORTED).as_bool() == Some(true);
        let (fresh_ac, fresh_sig) = abort::materialize_controller(cx, k, was_aborted)?;
        set_slot(cx, s, ps::AC, fresh_ac)?;
        set_slot(cx, s, ps::SIGNAL, fresh_sig)?;
        invoke_key(cx, d, fresh_ac, StreamItem::KeyAbort, "ac.abort", &[])?;
    } else {
        set_slot(cx, s, ps::INTERNAL_ABORTED, Local::boolean(true))?;
    }

    if is_final {
        let final_err = slot(cx, s, ps::ERROR);
        if !cx.to_boolean(final_err)
            && let Some(cleanups) = slot(cx, s, ps::LAST_CLEANUP).as_array()
        {
            let len = cx.array_length(cleanups).unwrap_or(0);
            for i in 0..len {
                cx.poll_interrupt()?;
                let item = slot(cx, cleanups, i);
                if item.is_callable() {
                    cx.call(item, Local::undefined(), &[])?;
                } else if let Some(pair) = item.as_array() {
                    let strm = slot(cx, pair, 0);
                    let listener = slot(cx, pair, 1);
                    let ev = d.item(cx, StreamItem::KeyError);
                    invoke_key(
                        cx,
                        d,
                        strm,
                        StreamItem::KeyRemoveListener,
                        "stream.removeListener",
                        &[ev, listener],
                    )?;
                }
            }
        }
        // Release upstream references so a retained destination's `error` listener cannot pin them.
        set_slot(cx, s, ps::DESTROYS, Local::undefined())?;
        set_slot(cx, s, ps::LAST_CLEANUP, Local::undefined())?;
        set_slot(cx, s, ps::DISPOSABLE, Local::undefined())?;
        set_slot(cx, s, ps::OUTER_SIGNAL, Local::undefined())?;
        let cb = slot(cx, s, ps::CALLBACK);
        let final_err = slot(cx, s, ps::ERROR);
        let final_val = slot(cx, s, ps::VAL);
        set_slot(cx, s, ps::VAL, Local::undefined())?;
        if cb.is_callable() {
            set_slot(cx, s, ps::CALLBACK, Local::undefined())?;
            next_tick(cx, d, cb, &[final_err, final_val])?;
        }
    }
    Ok(())
}

fn pipeline_finish_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some((s, d)) = closure_state(cx, &args)? else {
        return Ok(Local::undefined());
    };
    let count = slot(cx, s, ps::FINISH_COUNT).as_int32().unwrap_or(0) - 1;
    set_slot(cx, s, ps::FINISH_COUNT, Local::int32(count))?;
    finish_impl(cx, d, s, args.get(0), count == 0)?;
    Ok(Local::undefined())
}

fn pipeline_finish_err_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some((s, d)) = closure_state(cx, &args)? else {
        return Ok(Local::undefined());
    };
    finish_impl(cx, d, s, args.get(0), false)?;
    Ok(Local::undefined())
}

fn pipeline_on_error_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some((s, d)) = closure_state(cx, &args)? else {
        return Ok(Local::undefined());
    };
    let err = args.get(0);
    if cx.to_boolean(err) {
        let name = read_name(cx, err, "name")?;
        if !is_str_eq(cx, name, "AbortError")? {
            let code = read_name(cx, err, "code")?;
            if !is_str_eq(cx, code, "ERR_STREAM_PREMATURE_CLOSE")? {
                finish_impl(cx, d, s, err, false)?;
            }
        }
    }
    Ok(Local::undefined())
}

fn pipeline_abort_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some((s, d)) = closure_state(cx, &args)? else {
        return Ok(Local::undefined());
    };
    let outer = slot(cx, s, ps::OUTER_SIGNAL);
    let reason = opt_read_name(cx, outer, "reason")?;
    let err = new_abort_error(cx, d, Some(reason))?;
    finish_impl(cx, d, s, err, false)?;
    Ok(Local::undefined())
}

fn fn_dest_then_ful<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some((st, d)) = closure_state(cx, &args)? else {
        return Ok(Local::undefined());
    };
    let Some(s) = slot(cx, st, 1).as_array() else {
        return Ok(Local::undefined());
    };
    let pt = slot(cx, st, 2);
    let end = slot(cx, st, 3).as_bool() == Some(true);
    let val = args.get(0);
    set_slot(cx, s, ps::VAL, val)?;
    if !val.is_undefined_or_null() {
        invoke_key(cx, d, pt, StreamItem::KeyWrite, "pt.write", &[val])?;
    }
    if end {
        invoke_key(cx, d, pt, StreamItem::KeyEnd, "pt.end", &[])?;
    }
    let finish = slot(cx, s, ps::FINISH_FN);
    next_tick(cx, d, finish, &[])?;
    Ok(Local::undefined())
}

fn fn_dest_then_rej<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some((st, d)) = closure_state(cx, &args)? else {
        return Ok(Local::undefined());
    };
    let Some(s) = slot(cx, st, 1).as_array() else {
        return Ok(Local::undefined());
    };
    let pt = slot(cx, st, 2);
    let err = args.get(0);
    let f = read_destroy(cx, d, pt)?;
    call_method(cx, f, pt, "pt.destroy", &[err])?;
    let finish = slot(cx, s, ps::FINISH_FN);
    next_tick(cx, d, finish, &[err])?;
    Ok(Local::undefined())
}

// ---- pipe(src, dst, finish, finishOnlyHandleError, { end }) ------------------------------------

/// State shared between `dst`'s `close` listener and `src`'s `end` listener (holds NO reference
/// to `src` so a retained `dst` cannot pin completed upstream streams).
mod pipe_dst {
    pub(super) const DST: u64 = 1;
    pub(super) const FINISH_ERR: u64 = 2;
    pub(super) const ENDED: u64 = 3;
}

/// State attached solely to `src`'s `eos` listener (`[d, src, finish]`).
mod pipe_src {
    pub(super) const SRC: u64 = 1;
    pub(super) const FINISH: u64 = 2;
}

fn pipe_dst_on_close<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some((st, _d)) = closure_state(cx, &args)? else {
        return Ok(Local::undefined());
    };
    if slot(cx, st, pipe_dst::ENDED).as_bool() != Some(true) {
        let err = make_code_error(cx, Code::StreamPrematureClose, None)?;
        let finish_err = slot(cx, st, pipe_dst::FINISH_ERR);
        call_method(
            cx,
            finish_err,
            Local::undefined(),
            "finishOnlyHandleError",
            &[err],
        )?;
    }
    Ok(Local::undefined())
}

fn pipe_end_fn<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some((st, d)) = closure_state(cx, &args)? else {
        return Ok(Local::undefined());
    };
    set_slot(cx, st, pipe_dst::ENDED, Local::boolean(true))?;
    let dst = slot(cx, st, pipe_dst::DST);
    invoke_key(cx, d, dst, StreamItem::KeyEnd, "dst.end", &[])?;
    Ok(Local::undefined())
}

fn pipe_src_eos_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some((st, d)) = closure_state(cx, &args)? else {
        return Ok(Local::undefined());
    };
    let src = slot(cx, st, pipe_src::SRC);
    let finish = slot(cx, st, pipe_src::FINISH);
    let err = args.get(0);
    if cx.to_boolean(err) {
        let err_code = read_name(cx, err, "code")?;
        if is_str_eq(cx, err_code, "ERR_STREAM_PREMATURE_CLOSE")? {
            let r_state = read_rstate(cx, d, src)?;
            if !r_state.is_undefined_or_null()
                && truthy_key(cx, d, r_state, StreamItem::KeyEnded)?
                && !truthy_key(cx, d, r_state, StreamItem::KeyErrored)?
                && !truthy_key(cx, d, r_state, StreamItem::KeyErrorEmitted)?
            {
                let chained = once_ev(cx, d, src, StreamItem::KeyEnd, finish)?;
                once_ev(cx, d, chained, StreamItem::KeyError, finish)?;
                return Ok(Local::undefined());
            }
        }
    }
    call_method(cx, finish, Local::undefined(), "finish", &[err])?;
    Ok(Local::undefined())
}

#[allow(clippy::too_many_arguments)]
fn pipe_streams<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    src: Local<'s>,
    dst: Local<'s>,
    finish: Local<'s>,
    finish_err: Local<'s>,
    end: bool,
    is_last: bool,
    plain_dst: &mut Option<PlainStream<'s>>,
) -> JsResult<(Local<'s>, Option<PlainStream<'s>>)> {
    let dst_st = cx.new_record(&[d.value(), dst, finish_err, Local::boolean(false)]);
    let on_dst_close: Local<'s> = cx
        .new_builtin_closure(pipe_dst_on_close, "", 0, dst_st)
        .into();
    fast_on_ev_key(cx, d, dst, StreamItem::KeyClose, on_dst_close, plain_dst)?;

    let pipe_opts = make_literal(cx, d, StreamItem::EndOptLike, &[Local::boolean(false)])?;
    invoke_key(
        cx,
        d,
        src,
        StreamItem::KeyPipe,
        "src.pipe",
        &[dst, pipe_opts.into()],
    )?;

    // Re-snapshot `src` after `src.pipe` (which calls `resume()` / `_read()`).
    let mut plain_src_after = try_plain_stream_info(cx, d, src)?;

    if end {
        let end_fn: Local<'s> = cx.new_builtin_closure(pipe_end_fn, "", 0, dst_st).into();
        let src_finished = match plain_src_after {
            Some(PlainStream::Readable { bits, .. }) => {
                (bits & (R_END_EMITTED | K_ERRORED)) == R_END_EMITTED
            }
            _ => is_readable_finished_opt(cx, d, src, Local::undefined())?.unwrap_or(false),
        };
        if src_finished {
            next_tick(cx, d, end_fn, &[])?;
        } else {
            once_ev(cx, d, src, StreamItem::KeyEnd, end_fn)?;
            // `src.once` may invoke user `'newListener'` hooks; force fresh validation.
            plain_src_after = None;
        }
    } else {
        call_method(cx, finish, Local::undefined(), "finish", &[])?;
        plain_src_after = None;
    }

    let src_st = cx.new_record(&[d.value(), src, finish]);
    let on_src_eos: Local<'s> = cx
        .new_builtin_closure(pipe_src_eos_cb, "", 1, src_st)
        .into();
    eos_internal(
        cx,
        d,
        src,
        Some(true),
        Some(false),
        on_src_eos,
        false,
        false,
        &mut plain_src_after,
    )?;
    let mut plain_dst_after = try_plain_stream_info(cx, d, dst)?;
    let need_dst_cleanup =
        is_last && !matches!(plain_dst_after, Some(PlainStream::Writable { .. }));
    let cleanup = eos_internal(
        cx,
        d,
        dst,
        Some(false),
        Some(true),
        finish,
        need_dst_cleanup,
        is_last,
        &mut plain_dst_after,
    )?;
    Ok((cleanup, plain_dst_after))
}

/// Zero-allocation view over either immutable `Args` or a caller-owned array object.
#[derive(Clone, Copy)]
enum StreamList<'s> {
    Args(Args<'s>, u64),
    Obj(Local<'s, JsObject>),
}

impl<'s> StreamList<'s> {
    #[inline]
    fn len(self, cx: &mut Cx<'s>, d: StreamData<'s>) -> JsResult<u64> {
        match self {
            StreamList::Args(_, n) => Ok(n),
            StreamList::Obj(o) => {
                let v = read_key(cx, d, o.into(), StreamItem::KeyLength)?;
                cx.to_length(v)
            }
        }
    }

    #[inline]
    fn get(self, cx: &mut Cx<'s>, i: u64) -> JsResult<Local<'s>> {
        match self {
            StreamList::Args(a, _) => Ok(a.get(i as usize)),
            StreamList::Obj(o) => cx.get_index(o, i),
        }
    }

    /// True only for immutable VM arguments containing no callable stage. Caller-owned arrays
    /// (`StreamList::Obj`) always return `false` because a listener during setup can mutate a
    /// later slot into a function stage that requires a live `AbortSignal`.
    fn has_no_fn_immutable(self) -> bool {
        match self {
            StreamList::Args(a, n) => {
                for i in 0..n {
                    if a.get(i as usize).is_callable() {
                        return false;
                    }
                }
                true
            }
            StreamList::Obj(..) => false,
        }
    }
}

#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn pipeline_stage_fn<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    s: Local<'s, JsArray>,
    destroys: Local<'s, JsArray>,
    last_cleanup: Local<'s, JsArray>,
    stream: Local<'s>,
    mut ret: Local<'s>,
    signal: Local<'s>,
    finish_fn: Local<'s>,
    i: u64,
    reading: bool,
    end: bool,
    is_last: bool,
) -> JsResult<Local<'s>> {
    ret = if is_transform_stream(cx, d, ret)? {
        let r_prop = opt_read_key(cx, d, ret, StreamItem::KeyReadable)?;
        make_async_iterable(cx, d, r_prop)?
    } else {
        make_async_iterable(cx, d, ret)?
    };
    let sig_arg = make_literal(cx, d, StreamItem::SignalOptLike, &[signal])?;
    ret = cx.call(stream, Local::undefined(), &[ret, sig_arg.into()])?;

    if reading {
        if !is_iterable(cx, ret, Some(true))? {
            let label = format!("transform[{}]", i - 1);
            return Err(errors::invalid_return_value(
                cx,
                "AsyncIterable",
                &label,
                ret,
            ));
        }
        return Ok(ret);
    }

    let pt_ctor = d.item(cx, StreamItem::PassThroughClass);
    let pt_opts = make_literal(cx, d, StreamItem::ObjModeOptLike, &[Local::boolean(true)])?;
    let pt: Local<'s> = cx.construct(pt_ctor, &[pt_opts.into()], pt_ctor)?.into();

    // Read `then` ONCE per Promises/A+ spec.
    let then_fn = opt_read_key(cx, d, ret, StreamItem::KeyThen)?;
    if then_fn.is_callable() {
        let fc = slot(cx, s, ps::FINISH_COUNT).as_int32().unwrap_or(0) + 1;
        set_slot(cx, s, ps::FINISH_COUNT, Local::int32(fc))?;
        let then_st = cx.new_record(&[d.value(), s.into(), pt, Local::boolean(end)]);
        let on_ful: Local<'s> = cx
            .new_builtin_closure(fn_dest_then_ful, "", 1, then_st)
            .into();
        let on_rej: Local<'s> = cx
            .new_builtin_closure(fn_dest_then_rej, "", 1, then_st)
            .into();
        super::readable::call_via_fn_call(
            cx,
            d,
            then_fn,
            ret,
            "then.call",
            &[on_ful, on_rej],
            None,
        )?;
    } else if is_iterable(cx, ret, Some(true))? {
        let fc = slot(cx, s, ps::FINISH_COUNT).as_int32().unwrap_or(0) + 1;
        set_slot(cx, s, ps::FINISH_COUNT, Local::int32(fc))?;
        start_pump_to_node(cx, d, ret, pt, finish_fn, end)?;
    } else if is_readable_stream(cx, d, ret)? || is_transform_stream(cx, d, ret)? {
        let r_prop = read_key(cx, d, ret, StreamItem::KeyReadable)?;
        let to_read = if cx.to_boolean(r_prop) { r_prop } else { ret };
        let fc = slot(cx, s, ps::FINISH_COUNT).as_int32().unwrap_or(0) + 1;
        set_slot(cx, s, ps::FINISH_COUNT, Local::int32(fc))?;
        start_pump_to_node(cx, d, to_read, pt, finish_fn, end)?;
    } else {
        return Err(errors::invalid_return_value(
            cx,
            "AsyncIterable or Promise",
            "destination",
            ret,
        ));
    }

    ret = pt;
    let mut no_plain = None;
    let (dest_entry, cleanup) =
        make_pipeline_destroyer(cx, d, ret, false, true, is_last, false, &mut no_plain)?;
    push_rec(cx, destroys, dest_entry.into())?;
    if is_last {
        push_rec(cx, last_cleanup, cleanup)?;
    }
    Ok(ret)
}

#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn pipeline_stage_web<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    s: Local<'s, JsArray>,
    stream: Local<'s>,
    ret: Local<'s>,
    finish_fn: Local<'s>,
    end: bool,
) -> JsResult<Local<'s>> {
    if is_readable_node_stream(cx, d, ret, false)? {
        let fc = slot(cx, s, ps::FINISH_COUNT).as_int32().unwrap_or(0) + 1;
        set_slot(cx, s, ps::FINISH_COUNT, Local::int32(fc))?;
        let iter = make_async_iterable(cx, d, ret)?;
        start_pump_to_web(cx, d, iter, stream, finish_fn, end)?;
    } else if is_readable_stream(cx, d, ret)? || is_iterable(cx, ret, None)? {
        let fc = slot(cx, s, ps::FINISH_COUNT).as_int32().unwrap_or(0) + 1;
        set_slot(cx, s, ps::FINISH_COUNT, Local::int32(fc))?;
        start_pump_to_web(cx, d, ret, stream, finish_fn, end)?;
    } else if is_transform_stream(cx, d, ret)? {
        let r_prop = read_key(cx, d, ret, StreamItem::KeyReadable)?;
        let fc = slot(cx, s, ps::FINISH_COUNT).as_int32().unwrap_or(0) + 1;
        set_slot(cx, s, ps::FINISH_COUNT, Local::int32(fc))?;
        start_pump_to_web(cx, d, r_prop, stream, finish_fn, end)?;
    } else {
        return Err(throw_arg_type(
            cx,
            "val",
            &[
                "Readable",
                "Iterable",
                "AsyncIterable",
                "ReadableStream",
                "TransformStream",
            ],
            ret,
        ));
    }
    Ok(stream)
}

fn pipeline_impl<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    mut list: StreamList<'s>,
    callback: Local<'s>,
    opts: Local<'s>,
) -> JsResult<Local<'s>> {
    let mut len = list.len(cx, d)?;
    if len == 1 {
        let first = list.get(cx, 0)?;
        if first.is_object()
            && cx.is_array_or_throw(first)?
            && let Some(inner) = first.as_object()
        {
            list = StreamList::Obj(inner);
            len = list.len(cx, d)?;
        }
    }
    if len < 2 {
        return Err(errors::missing_args(cx, &["streams"]));
    }

    let outer_signal = opt_read_key(cx, d, opts, StreamItem::KeySignal)?;
    validate_abort_signal(cx, outer_signal, "options.signal")?;

    let elide_ac = list.has_no_fn_immutable() && can_elide_abort_controller(cx, d)?;
    let (ac, signal): (Local<'s>, Local<'s>) = if elide_ac {
        (Local::undefined(), Local::undefined())
    } else {
        let ac_ctor = abort_controller_ctor(cx, d)?;
        let ac: Local<'s> = cx.construct(ac_ctor, &[], ac_ctor)?.into();
        let sig = read_key(cx, d, ac, StreamItem::KeySignal)?;
        (ac, sig)
    };

    let destroys = cx.new_record(&[]);
    let last_cleanup = cx.new_record(&[]);
    let s = cx.new_record(&[Local::undefined(); ps::SLOTS]);
    set_slot(cx, s, ps::DATA, d.value())?;
    set_slot(cx, s, ps::CALLBACK, callback)?;
    set_slot(cx, s, ps::AC, ac)?;
    set_slot(cx, s, ps::SIGNAL, signal)?;
    set_slot(cx, s, ps::OUTER_SIGNAL, outer_signal)?;
    set_slot(cx, s, ps::DESTROYS, destroys.into())?;
    set_slot(cx, s, ps::DESTROY_CURSOR, Local::int32(0))?;
    set_slot(cx, s, ps::LAST_CLEANUP, last_cleanup.into())?;
    set_slot(cx, s, ps::FINISH_COUNT, Local::int32(0))?;
    set_slot(cx, s, ps::INTERNAL_ABORTED, Local::boolean(false))?;

    let finish_fn: Local<'s> = cx
        .new_builtin_closure(pipeline_finish_cb, "finish", 1, s)
        .into();
    let finish_err_fn: Local<'s> = cx
        .new_builtin_closure(pipeline_finish_err_cb, "finishOnlyHandleError", 1, s)
        .into();
    set_slot(cx, s, ps::FINISH_FN, finish_fn)?;
    set_slot(cx, s, ps::FINISH_ERR_FN, finish_err_fn)?;

    let mut abort_fn_opt: Option<Local<'s>> = None;
    if cx.to_boolean(outer_signal) {
        let abort_fn: Local<'s> = cx
            .new_builtin_closure(pipeline_abort_cb, "abort", 0, s)
            .into();
        abort_fn_opt = Some(abort_fn);
        let add_abort = d.item(cx, StreamItem::AddAbortListener);
        let disp = call_method(
            cx,
            add_abort,
            Local::undefined(),
            "addAbortListener",
            &[outer_signal, abort_fn],
        )?;
        set_slot(cx, s, ps::DISPOSABLE, disp)?;
    }

    let mut shared_on_err = Local::undefined();
    let mut ret = Local::undefined();
    let mut i = 0u64;
    while i < list.len(cx, d)? {
        cx.poll_interrupt()?;
        let stream = list.get(cx, i)?;
        let reading = i + 1 < list.len(cx, d)?;
        let writing = i > 0;
        let next = if i + 1 < list.len(cx, d)? {
            list.get(cx, i + 1)?
        } else {
            Local::null()
        };
        let end =
            reading || opt_read_key(cx, d, opts, StreamItem::KeyEnd)?.as_bool() != Some(false);
        let is_last = i + 1 == list.len(cx, d)?;

        let mut plain_stream = try_plain_stream_info(cx, d, stream)?;
        let is_node = plain_stream.is_some() || is_node_stream(cx, d, stream)?;
        if is_node {
            if !next.is_null() && !next.is_undefined() {
                let next_bad = if let Some(pn) = try_plain_stream_info(cx, d, next)? {
                    (pn.bits() & (K_CLOSED | K_DESTROYED)) != 0
                } else {
                    plain_stream = None;
                    truthy_key(cx, d, next, StreamItem::KeyClosed)?
                        || truthy_key(cx, d, next, StreamItem::KeyDestroyed)?
                };
                if next_bad {
                    return Err(throw_code_error(cx, Code::StreamUnableToPipe, None));
                }
            }

            if end {
                let need_clean =
                    is_last && !matches!(plain_stream, Some(PlainStream::Writable { .. }));
                let (dest_entry, cleanup) = make_pipeline_destroyer(
                    cx,
                    d,
                    stream,
                    reading,
                    writing,
                    need_clean,
                    is_last,
                    &mut plain_stream,
                )?;
                push_rec(cx, destroys, dest_entry.into())?;
                let is_r = match plain_stream {
                    Some(PlainStream::Writable { .. }) => false,
                    Some(PlainStream::Readable { .. }) if !is_last => false,
                    _ => {
                        plain_stream = None;
                        let rv = is_readable_val(cx, d, stream)?;
                        cx.to_boolean(rv)
                    }
                };
                if is_r && is_last {
                    push_rec(cx, last_cleanup, cleanup)?;
                }
            }

            if shared_on_err.is_undefined() {
                shared_on_err = cx
                    .new_builtin_closure(pipeline_on_error_cb, "onError", 1, s)
                    .into();
            }
            fast_on_ev_key(
                cx,
                d,
                stream,
                StreamItem::KeyError,
                shared_on_err,
                &mut plain_stream,
            )?;
            let is_r_err = match plain_stream {
                Some(PlainStream::Writable { .. }) => false,
                Some(PlainStream::Readable { .. }) if !is_last => false,
                _ => {
                    plain_stream = None;
                    let rv_err = is_readable_val(cx, d, stream)?;
                    cx.to_boolean(rv_err)
                }
            };
            if is_r_err && is_last {
                let pair = cx.new_record(&[stream, shared_on_err]);
                push_rec(cx, last_cleanup, pair.into())?;
            }
        }

        if i == 0 {
            if stream.is_callable() {
                let sig_arg = make_literal(cx, d, StreamItem::SignalOptLike, &[signal])?;
                ret = cx.call(stream, Local::undefined(), &[sig_arg.into()])?;
                if !is_iterable(cx, ret, None)? {
                    return Err(errors::invalid_return_value(
                        cx,
                        "Iterable, AsyncIterable or Stream",
                        "source",
                        ret,
                    ));
                }
            } else if (plain_stream.is_some_and(|p| p.is_readable_proto()) && {
                let async_sym = cx.well_known_symbol(WellKnownSymbol::ASYNC_ITERATOR);
                cx.kept_prop(stream, async_sym.into())
                    .is_some_and(|v| v.is_callable())
            }) || is_iterable(cx, stream, None)?
                || is_readable_node_stream(cx, d, stream, false)?
                || is_transform_stream(cx, d, stream)?
            {
                ret = stream;
            } else {
                ret = super::duplexify::duplexify(cx, d, stream, "body")?;
            }
        } else if stream.is_callable() {
            ret = pipeline_stage_fn(
                cx,
                d,
                s,
                destroys,
                last_cleanup,
                stream,
                ret,
                signal,
                finish_fn,
                i,
                reading,
                end,
                is_last,
            )?;
        } else if plain_stream.is_some() || is_node_stream(cx, d, stream)? {
            // Re-validate `ret` freshly so mutations in destination `newListener` hooks
            // (e.g., clearing `src.pipe = undefined`) take effect before choosing `pipe`.
            let is_ret_r = match try_plain_stream_info(cx, d, ret)? {
                Some(rp) => rp.is_readable_proto(),
                None => {
                    plain_stream = None;
                    is_readable_node_stream(cx, d, ret, false)?
                }
            };
            if is_ret_r {
                let fc = slot(cx, s, ps::FINISH_COUNT).as_int32().unwrap_or(0) + 2;
                set_slot(cx, s, ps::FINISH_COUNT, Local::int32(fc))?;
                let (cleanup, plain_dst_after) = pipe_streams(
                    cx,
                    d,
                    ret,
                    stream,
                    finish_fn,
                    finish_err_fn,
                    end,
                    is_last,
                    &mut plain_stream,
                )?;
                let is_r_after = match plain_dst_after {
                    Some(PlainStream::Writable { .. }) => false,
                    Some(PlainStream::Readable { .. }) if !is_last => false,
                    _ => {
                        let rv = is_readable_val(cx, d, stream)?;
                        cx.to_boolean(rv)
                    }
                };
                if is_r_after && is_last {
                    push_rec(cx, last_cleanup, cleanup)?;
                }
            } else if is_transform_stream(cx, d, ret)? || is_readable_stream(cx, d, ret)? {
                let r_prop = read_key(cx, d, ret, StreamItem::KeyReadable)?;
                let to_read = if cx.to_boolean(r_prop) { r_prop } else { ret };
                let fc = slot(cx, s, ps::FINISH_COUNT).as_int32().unwrap_or(0) + 1;
                set_slot(cx, s, ps::FINISH_COUNT, Local::int32(fc))?;
                start_pump_to_node(cx, d, to_read, stream, finish_fn, end)?;
            } else if is_iterable(cx, ret, None)? {
                let fc = slot(cx, s, ps::FINISH_COUNT).as_int32().unwrap_or(0) + 1;
                set_slot(cx, s, ps::FINISH_COUNT, Local::int32(fc))?;
                start_pump_to_node(cx, d, ret, stream, finish_fn, end)?;
            } else {
                return Err(throw_arg_type(
                    cx,
                    "val",
                    &[
                        "Readable",
                        "Iterable",
                        "AsyncIterable",
                        "ReadableStream",
                        "TransformStream",
                    ],
                    ret,
                ));
            }
            ret = stream;
        } else if is_web_stream(cx, d, stream)? {
            ret = pipeline_stage_web(cx, d, s, stream, ret, finish_fn, end)?;
        } else {
            ret = super::duplexify::duplexify(cx, d, stream, "body")?;
        }
        i += 1;
    }

    let ac = slot(cx, s, ps::AC);
    let sig_aborted = if ac.is_object() {
        let cur_sig = slot(cx, s, ps::SIGNAL);
        let ab = opt_read_name(cx, cur_sig, "aborted")?;
        cx.to_boolean(ab)
    } else if !can_elide_abort_controller(cx, d)? {
        // User patched AbortController/AbortSignal during stage setup: materialize internally
        // preserving any prior elided abort state (without invoking a late `.signal` getter or
        // replaying `ac.abort()` through a late hook), then check `signal.aborted`.
        let k = d.object(cx, StreamItem::Keep)?;
        let was_aborted = slot(cx, s, ps::INTERNAL_ABORTED).as_bool() == Some(true);
        let (fresh_ac, fresh_sig) = abort::materialize_controller(cx, k, was_aborted)?;
        set_slot(cx, s, ps::AC, fresh_ac)?;
        set_slot(cx, s, ps::SIGNAL, fresh_sig)?;
        let ab = opt_read_name(cx, fresh_sig, "aborted")?;
        cx.to_boolean(ab)
    } else {
        slot(cx, s, ps::INTERNAL_ABORTED).as_bool() == Some(true)
    };
    let need_abort = if sig_aborted {
        true
    } else {
        let outer_ab = opt_read_name(cx, outer_signal, "aborted")?;
        cx.to_boolean(outer_ab)
    };
    if need_abort {
        let abort_fn = match abort_fn_opt {
            Some(f) => f,
            None => cx
                .new_builtin_closure(pipeline_abort_cb, "abort", 0, s)
                .into(),
        };
        next_tick(cx, d, abort_fn, &[])?;
    }

    Ok(ret)
}

/// `pipeline(streams, callback)` for `compose`.
pub(super) fn pipeline_list<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    streams: Local<'s, JsObject>,
    callback: Local<'s>,
) -> JsResult<Local<'s>> {
    pipeline_impl(
        cx,
        d,
        StreamList::Obj(streams),
        callback,
        Local::undefined(),
    )
}

/// `stream.pipeline(...streams)` (`lib/internal/streams/pipeline.js`).
pub(super) fn pipeline_call<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let n = args.len();
    let last = if n == 0 {
        Local::undefined()
    } else {
        args.get(n - 1)
    };
    validate::function(cx, last, "streams[stream.length - 1]".into())?;
    let list = StreamList::Args(args, n.saturating_sub(1) as u64);
    pipeline_impl(cx, d, list, last, Local::undefined())
}

// ---- node:stream/promises.{finished, pipeline} -------------------------------------------------

fn promises_finished_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(st) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let auto_cleanup = slot(cx, st, 1).as_bool() == Some(true);
    if auto_cleanup {
        let cleanup = slot(cx, st, 2);
        if cleanup.is_callable() {
            cx.call(cleanup, Local::undefined(), &[])?;
        }
    }
    if slot(cx, st, 3).as_bool() == Some(true) {
        return Ok(Local::undefined());
    }
    set_slot(cx, st, 3, Local::boolean(true))?;
    if let Some(promise) = slot(cx, st, 0).as_object() {
        let err = args.get(0);
        if cx.to_boolean(err) {
            cx.reject_promise(promise, err);
        } else {
            cx.fulfill_promise(promise, Local::undefined());
        }
    }
    Ok(Local::undefined())
}

/// `stream/promises.finished(stream, opts)` (`lib/internal/streams/end-of-stream.js`).
pub(super) fn promises_finished_call<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    mut opts: Local<'s>,
) -> JsResult<Local<'s>> {
    let mut auto_cleanup = false;
    if opts.is_null() {
        opts = empty_object(cx, d)?;
    }
    if !opts.is_undefined() {
        let c1 = read_name(cx, opts, "cleanup")?;
        if cx.to_boolean(c1) {
            let c2 = read_name(cx, opts, "cleanup")?;
            validate::boolean(cx, c2, "cleanup".into())?;
            let c3 = read_name(cx, opts, "cleanup")?;
            auto_cleanup = cx.to_boolean(c3);
        }
    }
    let proto = cx.intrinsic(IntrinsicId::PromisePrototype);
    let promise = cx.new_promise(proto);
    let st = cx.new_record(&[
        promise.into(),
        Local::boolean(auto_cleanup),
        Local::undefined(),
        Local::boolean(false),
    ]);
    let cb: Local<'s> = cx
        .new_builtin_closure(promises_finished_cb, "", 1, st)
        .into();
    match eos_call(cx, d, stream, opts, cb, false) {
        Ok(cleanup) => {
            set_slot(cx, st, 2, cleanup)?;
        }
        Err(t) => {
            let err = cx.catch_exception(t)?;
            if slot(cx, st, 3).as_bool() != Some(true) {
                set_slot(cx, st, 3, Local::boolean(true))?;
                cx.reject_promise(promise, err);
            }
        }
    }
    Ok(promise.into())
}

fn promises_pipeline_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(st) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    if slot(cx, st, 1).as_bool() == Some(true) {
        return Ok(Local::undefined());
    }
    set_slot(cx, st, 1, Local::boolean(true))?;
    if let Some(promise) = slot(cx, st, 0).as_object() {
        let err = args.get(0);
        if cx.to_boolean(err) {
            cx.reject_promise(promise, err);
        } else {
            let val = args.get(1);
            if val.is_undefined() {
                cx.fulfill_promise(promise, Local::undefined());
            } else {
                cx.resolve_pending(promise, val)?;
            }
        }
    }
    Ok(Local::undefined())
}

/// `stream/promises.pipeline(...streams)` (`lib/stream/promises.js`).
pub(super) fn promises_pipeline_call<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let proto = cx.intrinsic(IntrinsicId::PromisePrototype);
    let promise = cx.new_promise(proto);
    let st = cx.new_record(&[promise.into(), Local::boolean(false)]);
    let cb: Local<'s> = cx
        .new_builtin_closure(promises_pipeline_cb, "", 2, st)
        .into();

    let run: JsResult<()> = (|| {
        let mut count = args.len();
        let mut opts_out = Local::undefined();
        if count > 0 {
            let last = args.get(count - 1);
            if last.is_object()
                && !last.is_callable()
                && try_plain_stream_info(cx, d, last)?.is_none()
                && !is_node_stream(cx, d, last)?
                && !is_iterable(cx, last, None)?
                && !is_web_stream(cx, d, last)?
            {
                count -= 1;
                let sig = read_key(cx, d, last, StreamItem::KeySignal)?;
                let end = read_key(cx, d, last, StreamItem::KeyEnd)?;
                let o = cx.new_object();
                let k_sig = d.key_here(cx, StreamItem::KeySignal)?;
                let k_end = d.key_here(cx, StreamItem::KeyEnd)?;
                cx.create_data_property_or_throw(o, k_sig, sig)?;
                cx.create_data_property_or_throw(o, k_end, end)?;
                opts_out = o.into();
            }
        }
        let list = StreamList::Args(args, count as u64);
        pipeline_impl(cx, d, list, cb, opts_out)?;
        Ok(())
    })();

    if let Err(t) = run {
        let err = cx.catch_exception(t)?;
        if slot(cx, st, 1).as_bool() != Some(true) {
            set_slot(cx, st, 1, Local::boolean(true))?;
            cx.reject_promise(promise, err);
        }
    }
    Ok(promise.into())
}

// ---- Readable.from(iterable, opts) (lib/internal/streams/from.js) ------------------------------

/// Slots of `FromState` record (`[d, readable, iterator, orig_destroy, flags]`).
mod fm {
    pub(super) const READABLE: u64 = 1;
    pub(super) const ITERATOR: u64 = 2;
    pub(super) const ORIG_DESTROY: u64 = 3;
    pub(super) const FLAGS: u64 = 4;

    pub(super) const F_IS_ASYNC: i32 = 1 << 0;
    pub(super) const F_READING: i32 = 1 << 1;
    pub(super) const F_ASYNC_VALS: i32 = 1 << 2;
}

fn from_str_read<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some((st, d)) = closure_state(cx, &args)? else {
        return Ok(Local::undefined());
    };
    let iterable = slot(cx, st, 1);
    invoke_key(cx, d, this, StreamItem::KeyPush, "this.push", &[iterable])?;
    invoke_key(
        cx,
        d,
        this,
        StreamItem::KeyPush,
        "this.push",
        &[Local::null()],
    )?;
    Ok(Local::undefined())
}

#[inline]
fn fm_flags(cx: &Cx<'_>, st: Local<'_, JsArray>) -> i32 {
    slot(cx, st, fm::FLAGS).as_int32().unwrap_or(0)
}

#[inline]
fn fm_set_flags<'s>(cx: &mut Cx<'s>, st: Local<'s, JsArray>, flags: i32) -> JsResult<()> {
    set_slot(cx, st, fm::FLAGS, Local::int32(flags))
}

#[inline]
fn fm_clear_reading<'s>(cx: &mut Cx<'s>, st: Local<'s, JsArray>) -> JsResult<()> {
    let f = fm_flags(cx, st) & !fm::F_READING;
    fm_set_flags(cx, st, f)
}

#[inline]
fn fm_destroy_readable<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    st: Local<'s, JsArray>,
    err: Local<'s>,
) -> JsResult<()> {
    let readable = slot(cx, st, fm::READABLE);
    let f = read_destroy(cx, d, readable)?;
    call_method(cx, f, readable, "readable.destroy", &[err])?;
    Ok(())
}

/// Reads `{ value, done }` in JS destructuring order (`value` first, then `done`).
#[inline]
fn read_step_value_done<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    step: Local<'s>,
) -> JsResult<(Local<'s>, bool)> {
    let val = read_key(cx, d, step, StreamItem::KeyValue)?;
    let done = read_key(cx, d, step, StreamItem::KeyDone)?;
    Ok((val, cx.to_boolean(done)))
}

#[inline]
fn is_thenable<'s>(cx: &mut Cx<'s>, d: StreamData<'s>, val: Local<'s>) -> JsResult<bool> {
    if !cx.to_boolean(val) {
        return Ok(false);
    }
    let then = read_key(cx, d, val, StreamItem::KeyThen)?;
    Ok(then.is_callable())
}

/// `nextSyncWithSyncValues()` (`lib/internal/streams/from.js:522-555`).
fn next_sync_with_sync_values<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    st: Local<'s, JsArray>,
) -> JsResult<()> {
    let readable = slot(cx, st, fm::READABLE);
    let iterator = slot(cx, st, fm::ITERATOR);
    loop {
        cx.poll_interrupt()?;
        let body: JsResult<Option<Local<'s>>> = (|| {
            let step = invoke_key(cx, d, iterator, StreamItem::KeyNext, "iterator.next", &[])?;
            let (val, done) = read_step_value_done(cx, d, step)?;
            if done {
                invoke_key(
                    cx,
                    d,
                    readable,
                    StreamItem::KeyPush,
                    "readable.push",
                    &[Local::null()],
                )?;
                return Ok(None);
            }
            if is_thenable(cx, d, val)? {
                return Ok(Some(val));
            }
            if val.is_null() {
                fm_clear_reading(cx, st)?;
                return Err(throw_code_error(cx, Code::StreamNullValues, None));
            }
            let pushed = invoke_key(
                cx,
                d,
                readable,
                StreamItem::KeyPush,
                "readable.push",
                &[val],
            )?;
            if cx.to_boolean(pushed) {
                return Ok(Some(Local::undefined()));
            }
            fm_clear_reading(cx, st)?;
            Ok(None)
        })();
        match body {
            Ok(Some(v)) if v.is_undefined() => continue,
            Ok(Some(thenable)) => {
                // Transition to async values (`changeToAsyncValues`).
                let _p = flow::start::<FromAsyncFlow>(
                    cx,
                    (Local::undefined(), Local::undefined()),
                    &[d.value(), st.into(), Local::int32(0), thenable],
                )?;
                return Ok(());
            }
            Ok(None) => return Ok(()),
            Err(t) => {
                let err = cx.catch_exception(t)?;
                fm_destroy_readable(cx, d, st, err)?;
                return Ok(());
            }
        }
    }
}

/// F2 Flow for `changeToAsyncValues` (mode 0), `nextSyncWithAsyncValues` (mode 1), and
/// `nextAsync` (mode 2).
///
/// Flow items:
/// - `0`: `StreamData`
/// - `1`: `FromState` (`st`)
/// - `2`: initial mode (`0` = changeToAsyncValues, `1` = nextSyncWithAsyncValues, `2` = nextAsync)
/// - `3`: initial thenable (for mode 0)
struct FromAsyncFlow;

/// Runs the synchronous portion of `nextSyncWithAsyncValues` until it awaits a thenable,
/// hits backpressure, finishes, or errors.
fn drive_sync_async_vals<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    st: Local<'s, JsArray>,
) -> JsResult<Next<'s>> {
    let readable = slot(cx, st, fm::READABLE);
    let iterator = slot(cx, st, fm::ITERATOR);
    loop {
        cx.poll_interrupt()?;
        let body: JsResult<Option<Local<'s>>> = (|| {
            let step = invoke_key(cx, d, iterator, StreamItem::KeyNext, "iterator.next", &[])?;
            let (val, done) = read_step_value_done(cx, d, step)?;
            if done {
                invoke_key(
                    cx,
                    d,
                    readable,
                    StreamItem::KeyPush,
                    "readable.push",
                    &[Local::null()],
                )?;
                return Ok(None);
            }
            if is_thenable(cx, d, val)? {
                return Ok(Some(val));
            }
            if val.is_null() {
                fm_clear_reading(cx, st)?;
                return Err(throw_code_error(cx, Code::StreamNullValues, None));
            }
            let pushed = invoke_key(
                cx,
                d,
                readable,
                StreamItem::KeyPush,
                "readable.push",
                &[val],
            )?;
            if cx.to_boolean(pushed) {
                return Ok(Some(Local::undefined()));
            }
            fm_clear_reading(cx, st)?;
            Ok(None)
        })();
        match body {
            Ok(Some(v)) if v.is_undefined() => continue,
            Ok(Some(thenable)) => return Ok(flow::wait(thenable, 2)),
            Ok(None) => return Ok(flow::done(Local::undefined())),
            Err(t) => {
                let err = cx.catch_exception(t)?;
                fm_destroy_readable(cx, d, st, err)?;
                return Ok(flow::done(Local::undefined()));
            }
        }
    }
}

fn push_resolved_async_val<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    st: Local<'s, JsArray>,
    got: Got<'s>,
) -> JsResult<Next<'s>> {
    let readable = slot(cx, st, fm::READABLE);
    let body: JsResult<bool> = (|| {
        let res = got.value(cx)?;
        if res.is_null() {
            fm_clear_reading(cx, st)?;
            return Err(throw_code_error(cx, Code::StreamNullValues, None));
        }
        let pushed = invoke_key(
            cx,
            d,
            readable,
            StreamItem::KeyPush,
            "readable.push",
            &[res],
        )?;
        if cx.to_boolean(pushed) {
            return Ok(true);
        }
        fm_clear_reading(cx, st)?;
        Ok(false)
    })();
    match body {
        Ok(true) => drive_sync_async_vals(cx, d, st),
        Ok(false) => Ok(flow::done(Local::undefined())),
        Err(t) => {
            let err = cx.catch_exception(t)?;
            fm_destroy_readable(cx, d, st, err)?;
            Ok(flow::done(Local::undefined()))
        }
    }
}

fn step_next_async_call<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    st: Local<'s, JsArray>,
) -> JsResult<Next<'s>> {
    let iterator = slot(cx, st, fm::ITERATOR);
    match invoke_key(cx, d, iterator, StreamItem::KeyNext, "iterator.next", &[]) {
        Ok(p) => Ok(flow::wait(p, 3)),
        Err(t) => {
            let err = cx.catch_exception(t)?;
            fm_destroy_readable(cx, d, st, err)?;
            Ok(flow::done(Local::undefined()))
        }
    }
}

impl Flow for FromAsyncFlow {
    fn step<'s>(
        cx: &mut Cx<'s>,
        state: FlowState<'s>,
        at: u32,
        got: Got<'s>,
    ) -> JsResult<Next<'s>> {
        let d = StreamData::from_local(cx, state.get(cx, 0))?;
        let Some(st) = state.get(cx, 1).as_array() else {
            return Err(cx.throw_type_error("ep9_rt: Readable.from state corrupted"));
        };
        match at {
            0 => match state.get(cx, 2).as_int32().unwrap_or(0) {
                0 => {
                    let f = fm_flags(cx, st) | fm::F_ASYNC_VALS;
                    fm_set_flags(cx, st, f)?;
                    Ok(flow::wait(state.get(cx, 3), 1))
                }
                1 => drive_sync_async_vals(cx, d, st),
                _ => step_next_async_call(cx, d, st),
            },
            // After `await value` in `changeToAsyncValues` or `nextSyncWithAsyncValues`
            1 | 2 => push_resolved_async_val(cx, d, st, got),
            // After `await iterator.next()` in `nextAsync`
            _ => {
                let readable = slot(cx, st, fm::READABLE);
                let body: JsResult<bool> = (|| {
                    let step = got.value(cx)?;
                    let (val, done) = read_step_value_done(cx, d, step)?;
                    if done {
                        invoke_key(
                            cx,
                            d,
                            readable,
                            StreamItem::KeyPush,
                            "readable.push",
                            &[Local::null()],
                        )?;
                        return Ok(false);
                    }
                    if val.is_null() {
                        fm_clear_reading(cx, st)?;
                        return Err(throw_code_error(cx, Code::StreamNullValues, None));
                    }
                    let pushed = invoke_key(
                        cx,
                        d,
                        readable,
                        StreamItem::KeyPush,
                        "readable.push",
                        &[val],
                    )?;
                    if cx.to_boolean(pushed) {
                        return Ok(true);
                    }
                    fm_clear_reading(cx, st)?;
                    Ok(false)
                })();
                match body {
                    Ok(true) => step_next_async_call(cx, d, st),
                    Ok(false) => Ok(flow::done(Local::undefined())),
                    Err(t) => {
                        let err = cx.catch_exception(t)?;
                        fm_destroy_readable(cx, d, st, err)?;
                        Ok(flow::done(Local::undefined()))
                    }
                }
            }
        }
    }
}

fn from_read_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some((st, d)) = closure_state(cx, &args)? else {
        return Ok(Local::undefined());
    };
    let flags = fm_flags(cx, st);
    if (flags & fm::F_READING) != 0 {
        return Ok(Local::undefined());
    }
    fm_set_flags(cx, st, flags | fm::F_READING)?;
    let u = Local::undefined();
    if (flags & fm::F_IS_ASYNC) != 0 {
        let _p =
            flow::start::<FromAsyncFlow>(cx, (u, u), &[d.value(), st.into(), Local::int32(2), u])?;
    } else if (flags & fm::F_ASYNC_VALS) != 0 {
        let _p =
            flow::start::<FromAsyncFlow>(cx, (u, u), &[d.value(), st.into(), Local::int32(1), u])?;
    } else {
        next_sync_with_sync_values(cx, d, st)?;
    }
    Ok(Local::undefined())
}

// ---- Readable.from `_destroy` & `close` (F2 Flow + fast path) ----------------------------------

/// Host step for `close(combinedError).then(() => process.nextTick(cb, combinedError))`
/// when `iterator` has neither `throw` (for errors) nor `return`.
fn from_close_settled_step<'s>(
    cx: &mut Cx<'s>,
    st: Local<'s, JsArray>,
    val: Local<'s>,
    rejected: bool,
) -> JsResult<()> {
    let d = StreamData::from_local(cx, slot(cx, st, 0))?;
    let cb = slot(cx, st, 1);
    let combined = slot(cx, st, 2);
    if rejected {
        let agg = aggregate_two_errors(cx, combined, val)?;
        next_tick(cx, d, cb, &[agg])
    } else {
        next_tick(cx, d, cb, &[combined])
    }
}

/// F2 Flow for `async function close(error)` (`lib/internal/streams/from.js:500-514`).
///
/// Flow items:
/// - `0`: `StreamData`
/// - `1`: `iterator`
/// - `2`: `error` (`combinedError`)
/// - `3`: `done` saved across `await value` after `iterator.throw(error)`
struct FromCloseFlow;

fn close_call_return<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    iterator: Local<'s>,
) -> JsResult<Next<'s>> {
    let ret_fn = read_key(cx, d, iterator, StreamItem::KeyReturn)?;
    if ret_fn.is_callable() {
        let res = invoke_key(
            cx,
            d,
            iterator,
            StreamItem::KeyReturn,
            "iterator.return",
            &[],
        )?;
        return Ok(flow::wait(res, 3));
    }
    Ok(flow::done(Local::undefined()))
}

impl Flow for FromCloseFlow {
    fn step<'s>(
        cx: &mut Cx<'s>,
        state: FlowState<'s>,
        at: u32,
        got: Got<'s>,
    ) -> JsResult<Next<'s>> {
        let d = StreamData::from_local(cx, state.get(cx, 0))?;
        let iterator = state.get(cx, 1);
        match at {
            0 => {
                let err = state.get(cx, 2);
                let had_error = !err.is_undefined_or_null();
                let throw_fn = read_key(cx, d, iterator, StreamItem::KeyThrow)?;
                if had_error && throw_fn.is_callable() {
                    let res = invoke_key(
                        cx,
                        d,
                        iterator,
                        StreamItem::KeyThrow,
                        "iterator.throw",
                        &[err],
                    )?;
                    return Ok(flow::wait(res, 1));
                }
                close_call_return(cx, d, iterator)
            }
            // After `await iterator.throw(error)`
            1 => {
                let step = got.value(cx)?;
                let (val, done) = read_step_value_done(cx, d, step)?;
                state.set(cx, 3, Local::boolean(done));
                Ok(flow::wait(val, 2))
            }
            // After `await value` of `throw` result
            2 => {
                let _ = got.value(cx)?;
                if state.get(cx, 3).as_bool() == Some(true) {
                    return Ok(flow::done(Local::undefined()));
                }
                close_call_return(cx, d, iterator)
            }
            // After `await iterator.return()`
            3 => {
                let step = got.value(cx)?;
                let val = read_key(cx, d, step, StreamItem::KeyValue)?;
                Ok(flow::wait(val, 4))
            }
            // After `await value` of `return` result
            _ => {
                let _ = got.value(cx)?;
                Ok(flow::done(Local::undefined()))
            }
        }
    }
}

fn from_destroy_after<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    st: Local<'s, JsArray>,
    orig_err: Local<'s>,
    destroy_err: Local<'s>,
    cb: Local<'s>,
) -> JsResult<()> {
    let combined = if cx.to_boolean(destroy_err) {
        destroy_err
    } else {
        orig_err
    };
    let iterator = slot(cx, st, fm::ITERATOR);

    // Side-effect-free fast path when `iterator` has neither `throw` nor `return` anywhere on
    // its prototype chain (e.g. ArrayIterator): skips allocating a Promise + Flow while keeping
    // the exact 1-microtask + `process.nextTick(cb, combinedError)` scheduling of `close()`.
    let skip_flow = if let Some(it_obj) = iterator.as_object()
        && let Some(k_throw) = cx.as_key(d.item(cx, StreamItem::KeyThrow))
        && let Some(k_ret) = cx.as_key(d.item(cx, StreamItem::KeyReturn))
    {
        cx.reads_undefined(it_obj, k_throw) && cx.reads_undefined(it_obj, k_ret)
    } else {
        false
    };
    let settle_st = cx.new_record(&[d.value(), cb, combined]);
    if skip_flow {
        cx.await_host(Local::undefined(), from_close_settled_step, settle_st)
    } else {
        let u = Local::undefined();
        let close_p = flow::start::<FromCloseFlow>(
            cx,
            (u, u),
            &[d.value(), iterator, combined, Local::boolean(false)],
        )?;
        cx.await_host(close_p, from_close_settled_step, settle_st)
    }
}

fn from_destroy_inner_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some((wrap, d)) = closure_state(cx, &args)? else {
        return Ok(Local::undefined());
    };
    let Some(st) = slot(cx, wrap, 1).as_array() else {
        return Ok(Local::undefined());
    };
    let orig_err = slot(cx, wrap, 2);
    let cb = slot(cx, wrap, 3);
    from_destroy_after(cx, d, st, orig_err, args.get(0), cb)?;
    Ok(Local::undefined())
}

fn from_destroy_cb<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some((st, d)) = closure_state(cx, &args)? else {
        return Ok(Local::undefined());
    };
    let error = args.get(0);
    let cb = args.get(1);
    let orig_destroy = slot(cx, st, fm::ORIG_DESTROY);
    // Direct path when `originalDestroy` is unmodified `Readable.prototype._destroy`
    // (which simply calls `cb(error)`) and `Function.prototype.call` is unmodified.
    let k_call = d.key_here(cx, StreamItem::KeyCall)?;
    if cx.runs_host(orig_destroy, super::readable::r_under_destroy)
        && cx
            .kept_prop(orig_destroy, k_call)
            .is_some_and(|c| cx.is_intrinsic(c, IntrinsicId::FunctionPrototypeCall))
    {
        from_destroy_after(cx, d, st, error, error, cb)?;
        return Ok(Local::undefined());
    }
    let wrap = cx.new_record(&[d.value(), st.into(), error, cb]);
    let inner_cb: Local<'s> = cx
        .new_builtin_closure(from_destroy_inner_cb, "", 1, wrap)
        .into();
    super::readable::call_via_fn_call(
        cx,
        d,
        orig_destroy,
        this,
        "originalDestroy.call",
        &[error, inner_cb],
        None,
    )?;
    Ok(Local::undefined())
}

/// `Readable.from(iterable, opts)` (`lib/internal/streams/from.js`).
pub(super) fn from_call<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    iterable: Local<'s>,
    opts: Local<'s>,
) -> JsResult<Local<'s>> {
    let class = d.item(cx, StreamItem::ReadableClass);
    from_class(cx, d, class, iterable, opts)
}

/// node's `from(Readable, iterable, opts)`: a stream of the class `readable_ctor`.
pub(super) fn from_class<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    readable_ctor: Local<'s>,
    iterable: Local<'s>,
    opts: Local<'s>,
) -> JsResult<Local<'s>> {
    if iterable.is_string() || is_buffer_instance(cx, d, iterable)?.0 {
        let opt_obj = make_literal(cx, d, StreamItem::ObjModeOptLike, &[Local::boolean(true)])?;
        copy_data_properties(cx, opt_obj, opts)?;
        let read_st = cx.new_record(&[d.value(), iterable]);
        let read_fn: Local<'s> = cx
            .new_builtin_closure(from_str_read, "read", 0, read_st)
            .into();
        let k_read = d.key_here(cx, StreamItem::KeyRead)?;
        cx.create_data_property_or_throw(opt_obj, k_read, read_fn)?;
        return Ok(cx
            .construct(readable_ctor, &[opt_obj.into()], readable_ctor)?
            .into());
    }

    let (is_async, iterator): (bool, Local<'s>) = if iterable.is_undefined_or_null() {
        return Err(throw_arg_type(cx, "iterable", &["Iterable"], iterable));
    } else {
        let async_sym = cx.well_known_symbol(WellKnownSymbol::ASYNC_ITERATOR);
        let async_kept = cx.kept_prop(iterable, async_sym.into());
        let async_m = match async_kept {
            Some(f) => f,
            None => cx.read_prop(iterable, async_sym.into())?,
        };
        if cx.to_boolean(async_m) {
            let m2 = match async_kept {
                Some(f) => f,
                None => cx.read_prop(iterable, async_sym.into())?,
            };
            let it = call_method(cx, m2, iterable, "iterable[Symbol.asyncIterator]", &[])?;
            (true, it)
        } else {
            let sync_sym = cx.well_known_symbol(WellKnownSymbol::ITERATOR);
            let sync_kept = cx.kept_prop(iterable, sync_sym.into());
            let sync_m = match sync_kept {
                Some(f) => f,
                None => cx.read_prop(iterable, sync_sym.into())?,
            };
            if cx.to_boolean(sync_m) {
                let m2 = match sync_kept {
                    Some(f) => f,
                    None => cx.read_prop(iterable, sync_sym.into())?,
                };
                let it = call_method(cx, m2, iterable, "iterable[Symbol.iterator]", &[])?;
                (false, it)
            } else {
                return Err(throw_arg_type(cx, "iterable", &["Iterable"], iterable));
            }
        }
    };

    let opt_obj = make_literal(
        cx,
        d,
        StreamItem::FromOptLike,
        &[Local::boolean(true), Local::int32(1)],
    )?;
    if !opts.is_undefined() {
        copy_data_properties(cx, opt_obj, opts)?;
    }
    let readable: Local<'s> = cx
        .construct(readable_ctor, &[opt_obj.into()], readable_ctor)?
        .into();
    let orig_destroy = read_under_destroy(cx, d, readable)?;
    let init_flags = if is_async { fm::F_IS_ASYNC } else { 0 };
    let st = cx.new_record(&[
        d.value(),
        readable,
        iterator,
        orig_destroy,
        Local::int32(init_flags),
    ]);
    let read_fn: Local<'s> = cx.new_builtin_closure(from_read_cb, "", 0, st).into();
    let destroy_fn: Local<'s> = cx.new_builtin_closure(from_destroy_cb, "", 2, st).into();
    write_key(cx, d, readable, StreamItem::KeyUnderRead, read_fn)?;
    write_key(cx, d, readable, StreamItem::KeyUnderDestroy, destroy_fn)?;
    Ok(readable)
}

//! Port of Node.js v24.22.1 `lib/internal/streams/end-of-stream.js` (MIT: `THIRD-PARTY-LICENSE`;
//! originally ported from `mafintosh/end-of-stream`).

use ep9_vm::{Args, Cx, JsArray, JsResult, Local, WellKnownSymbol};

use super::data::{
    SITE_READABLE_STATE, SITE_WRITABLE_STATE, StreamData, StreamItem, call_method, invoke_key,
    invoke_name, is_zero, make_code_error, new_abort_error, next_tick, once_wrap, read_key,
    read_name, read_site_cold, rest_to_array, set_slot, stream_old_members, throw_arg_type,
    truthy_key, truthy_name,
};
use super::utils::{
    is_closed_val, is_node_stream, is_readable_errored, is_readable_finished_opt,
    is_readable_node_stream, is_readable_stream, is_readable_val, is_writable_errored,
    is_writable_finished_opt, is_writable_node_stream, is_writable_stream, is_writable_val,
    will_emit_close_opt,
};
use crate::node::errors::{Code, validate};

/// `isAbortableRequest(stream)` (end-of-stream.js).
fn is_abortable_request<'s>(cx: &mut Cx<'s>, stream: Local<'s>) -> JsResult<bool> {
    if !truthy_name(cx, stream, "setHeader")? {
        return Ok(false);
    }
    Ok(read_name(cx, stream, "abort")?.is_callable())
}

/// `validateAbortSignal(v, name)`: undefined or non-callable object with `'aborted' in v`.
fn validate_abort_signal<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &str) -> JsResult<()> {
    if v.is_undefined() {
        return Ok(());
    }
    let ok = match v.as_object() {
        Some(obj) if !v.is_callable() => cx.has_property(obj, "aborted")?,
        _ => false,
    };
    if ok {
        Ok(())
    } else {
        Err(throw_arg_type(cx, name, &["AbortSignal"], v))
    }
}

/// `getEosErrored(stream)` (end-of-stream.js).
fn get_eos_errored<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
) -> JsResult<Local<'s>> {
    let w = is_writable_errored(cx, d, stream)?;
    let errored = if cx.to_boolean(w) {
        w
    } else {
        is_readable_errored(cx, d, stream)?
    };
    if errored.as_bool().is_none() && cx.to_boolean(errored) {
        Ok(errored)
    } else {
        Ok(Local::null())
    }
}

/// `getEosOnCloseError(stream, readable, readableFinished, writable, writableFinished)`.
fn get_eos_on_close_error<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    readable: bool,
    readable_finished: bool,
    writable: bool,
    writable_finished: bool,
) -> JsResult<Local<'s>> {
    let errored = get_eos_errored(cx, d, stream)?;
    if cx.to_boolean(errored) {
        return Ok(errored);
    }
    if readable
        && !readable_finished
        && is_readable_node_stream(cx, d, stream, true)?
        && !is_readable_finished_opt(cx, d, stream, Local::boolean(false))?.unwrap_or(false)
    {
        return make_code_error(cx, Code::StreamPrematureClose, None);
    }
    if writable
        && !writable_finished
        && !is_writable_finished_opt(cx, d, stream, Local::boolean(false))?.unwrap_or(false)
    {
        return make_code_error(cx, Code::StreamPrematureClose, None);
    }
    Ok(Local::null())
}

// ---- eos state record slots --------------------------------------------------------------------

mod st {
    pub(super) const DATA: u64 = 0;
    pub(super) const STREAM: u64 = 1;
    pub(super) const CB: u64 = 2;
    pub(super) const READABLE: u64 = 3;
    pub(super) const WRITABLE: u64 = 4;
    pub(super) const WILL_CLOSE: u64 = 5;
    pub(super) const W_FINISHED: u64 = 6;
    pub(super) const R_FINISHED: u64 = 7;
    pub(super) const ON_LEGACY_FINISH: u64 = 8;
    pub(super) const ON_FINISH: u64 = 9;
    pub(super) const ON_END: u64 = 10;
    pub(super) const ON_ERROR: u64 = 11;
    pub(super) const ON_CLOSE: u64 = 12;
    pub(super) const ON_REQUEST: u64 = 13;
    pub(super) const CLEANUP: u64 = 14;
    pub(super) const SIGNAL: u64 = 15;
    pub(super) const SLOTS: usize = 16;
}

#[inline(always)]
fn slot<'s>(cx: &Cx<'s>, s: Local<'s, JsArray>, i: u64) -> Local<'s> {
    cx.dense_element(s, i).unwrap_or(Local::undefined())
}

#[inline(always)]
fn slot_bool(cx: &Cx<'_>, s: Local<'_, JsArray>, i: u64) -> bool {
    cx.dense_element(s, i).and_then(|v| v.as_bool()) == Some(true)
}

#[inline(never)]
fn on_ev<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    target: Local<'s>,
    ev: &str,
    fn_val: Local<'s>,
) -> JsResult<()> {
    let ev = cx.new_string(ev)?;
    invoke_key(
        cx,
        d,
        target,
        StreamItem::KeyOn,
        "stream.on",
        &[ev.into(), fn_val],
    )?;
    Ok(())
}

#[inline(never)]
fn off_ev<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    target: Local<'s>,
    ev: &str,
    fn_val: Local<'s>,
) -> JsResult<()> {
    let ev = cx.new_string(ev)?;
    invoke_key(
        cx,
        d,
        target,
        StreamItem::KeyRemoveListener,
        "stream.removeListener",
        &[ev.into(), fn_val],
    )?;
    Ok(())
}

/// `eos(stream, options, callback)` (`Stream.finished`, end-of-stream.js).
pub(super) fn eos_call<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    mut options: Local<'s>,
    mut callback: Local<'s>,
    two_args: bool,
) -> JsResult<Local<'s>> {
    if two_args {
        callback = options;
        options = d.item(cx, StreamItem::KEmptyObject);
    } else if options.is_undefined_or_null() {
        options = d.item(cx, StreamItem::KEmptyObject);
    } else {
        validate::object(cx, options, "options".into(), 0)?;
    }
    validate::function(cx, callback, "callback".into())?;
    let signal = read_name(cx, options, "signal")?;
    validate_abort_signal(cx, signal, "options.signal")?;

    if is_readable_stream(cx, d, stream)? || is_writable_stream(cx, d, stream)? {
        return eos_web(cx, d, stream, options, callback);
    }
    if !is_node_stream(cx, d, stream)? {
        return Err(throw_arg_type(
            cx,
            "stream",
            &["ReadableStream", "WritableStream", "Stream"],
            stream,
        ));
    }

    let opt_r = read_key(cx, d, options, StreamItem::KeyReadable)?;
    let readable_val = if !opt_r.is_undefined_or_null() {
        opt_r
    } else {
        Local::boolean(is_readable_node_stream(cx, d, stream, false)?)
    };
    let opt_w = read_key(cx, d, options, StreamItem::KeyWritable)?;
    let writable_val = if !opt_w.is_undefined_or_null() {
        opt_w
    } else {
        Local::boolean(is_writable_node_stream(cx, d, stream)?)
    };
    let readable = cx.to_boolean(readable_val);
    let writable = cx.to_boolean(writable_val);

    let will_close = will_emit_close_opt(cx, d, stream)?.unwrap_or(false)
        && {
            let is_r_node = Local::boolean(is_readable_node_stream(cx, d, stream, false)?);
            cx.is_strictly_equal(is_r_node, readable_val)
        }
        && {
            let is_w_node = Local::boolean(is_writable_node_stream(cx, d, stream)?);
            cx.is_strictly_equal(is_w_node, writable_val)
        };

    let writable_finished =
        is_writable_finished_opt(cx, d, stream, Local::boolean(false))?.unwrap_or(false);
    let readable_finished =
        is_readable_finished_opt(cx, d, stream, Local::boolean(false))?.unwrap_or(false);

    let w_state = read_site_cold(
        cx,
        d,
        &SITE_WRITABLE_STATE,
        stream,
        StreamItem::KeyWritableState,
    )?;
    let r_state = read_site_cold(
        cx,
        d,
        &SITE_READABLE_STATE,
        stream,
        StreamItem::KeyReadableState,
    )?;

    let mut immediate_result: Option<Local<'s>> = None;
    let closed_v = is_closed_val(cx, d, stream)?;
    if cx.to_boolean(closed_v) {
        immediate_result = Some(get_eos_on_close_error(
            cx,
            d,
            stream,
            readable,
            readable_finished,
            writable,
            writable_finished,
        )?);
    } else if (!w_state.is_undefined_or_null()
        && truthy_key(cx, d, w_state, StreamItem::KeyErrorEmitted)?)
        || (!r_state.is_undefined_or_null()
            && truthy_key(cx, d, r_state, StreamItem::KeyErrorEmitted)?)
    {
        if !will_close {
            immediate_result = Some(get_eos_errored(cx, d, stream)?);
        }
    } else if (!readable
        && (!will_close || {
            let rv = is_readable_val(cx, d, stream)?;
            cx.to_boolean(rv)
        })
        && (writable_finished || is_writable_val(cx, d, stream)?.as_bool() == Some(false))
        && (w_state.is_undefined_or_null() || {
            let p = read_key(cx, d, w_state, StreamItem::KeyPendingcb)?;
            p.is_undefined() || is_zero(p)
        }))
        || (!writable
            && (!will_close || {
                let wv = is_writable_val(cx, d, stream)?;
                cx.to_boolean(wv)
            })
            && (readable_finished || is_readable_val(cx, d, stream)?.as_bool() == Some(false)))
        || (cx.to_boolean(r_state)
            && truthy_name(cx, stream, "req")?
            && truthy_name(cx, stream, "aborted")?)
    {
        immediate_result = Some(get_eos_errored(cx, d, stream)?);
    }

    if immediate_result.is_some() {
        let imm = immediate_result.unwrap_or(Local::null());
        let nop = d.item(cx, StreamItem::NopFn);
        let opt_err = read_key(cx, d, options, StreamItem::KeyError)?;
        let remove_err = opt_err.as_bool() != Some(false);
        let imm_state =
            cx.new_record(&[d.value(), stream, callback, imm, Local::boolean(remove_err)]);
        if remove_err {
            on_ev(cx, d, stream, "error", nop)?;
        }
        let cleanup: Local<'s> = cx
            .new_builtin_closure(eos_immediate_cleanup, "", 0, imm_state)
            .into();
        let tick_fn: Local<'s> = cx
            .new_builtin_closure(eos_immediate_tick, "", 0, imm_state)
            .into();
        next_tick(cx, d, tick_fn, &[])?;
        return Ok(cleanup);
    }

    // Check `options.signal?.aborted`
    let sig = read_name(cx, options, "signal")?;
    if !sig.is_undefined_or_null() && truthy_name(cx, sig, "aborted")? {
        let reason = read_name(cx, sig, "reason")?;
        let abort_err = new_abort_error(cx, d, Some(reason))?;
        let imm_state = cx.new_record(&[
            d.value(),
            stream,
            callback,
            abort_err,
            Local::boolean(false),
        ]);
        let cleanup: Local<'s> = cx
            .new_builtin_closure(eos_immediate_cleanup, "", 0, imm_state)
            .into();
        let tick_fn: Local<'s> = cx
            .new_builtin_closure(eos_immediate_tick, "", 0, imm_state)
            .into();
        next_tick(cx, d, tick_fn, &[])?;
        return Ok(cleanup);
    }

    let wrapped_cb = once_wrap(cx, callback);
    let state = cx.new_record(&[Local::undefined(); st::SLOTS]);
    set_slot(cx, state, st::DATA, d.value())?;
    set_slot(cx, state, st::STREAM, stream)?;
    set_slot(cx, state, st::CB, wrapped_cb)?;
    set_slot(cx, state, st::READABLE, Local::boolean(readable))?;
    set_slot(cx, state, st::WRITABLE, Local::boolean(writable))?;
    set_slot(cx, state, st::WILL_CLOSE, Local::boolean(will_close))?;
    set_slot(cx, state, st::W_FINISHED, Local::boolean(writable_finished))?;
    set_slot(cx, state, st::R_FINISHED, Local::boolean(readable_finished))?;

    let on_legacy: Local<'s> = cx
        .new_builtin_closure(eos_on_legacy_finish, "", 0, state)
        .into();
    let on_finish: Local<'s> = cx.new_builtin_closure(eos_on_finish, "", 0, state).into();
    let on_end: Local<'s> = cx.new_builtin_closure(eos_on_end, "", 0, state).into();
    let on_error: Local<'s> = cx.new_builtin_closure(eos_on_error, "", 1, state).into();
    let on_close: Local<'s> = cx.new_builtin_closure(eos_on_close, "", 0, state).into();
    let on_request: Local<'s> = cx.new_builtin_closure(eos_on_request, "", 0, state).into();
    let cleanup: Local<'s> = cx.new_builtin_closure(eos_cleanup, "", 0, state).into();

    set_slot(cx, state, st::ON_LEGACY_FINISH, on_legacy)?;
    set_slot(cx, state, st::ON_FINISH, on_finish)?;
    set_slot(cx, state, st::ON_END, on_end)?;
    set_slot(cx, state, st::ON_ERROR, on_error)?;
    set_slot(cx, state, st::ON_CLOSE, on_close)?;
    set_slot(cx, state, st::ON_REQUEST, on_request)?;
    set_slot(cx, state, st::CLEANUP, cleanup)?;

    if is_abortable_request(cx, stream)? {
        on_ev(cx, d, stream, "complete", on_finish)?;
        if !will_close {
            on_ev(cx, d, stream, "abort", on_close)?;
        }
        if truthy_name(cx, stream, "req")? {
            let req = read_name(cx, stream, "req")?;
            on_ev(cx, d, req, "finish", on_finish)?;
        } else {
            on_ev(cx, d, stream, "request", on_request)?;
        }
    } else if writable && !cx.to_boolean(w_state) {
        on_ev(cx, d, stream, "end", on_legacy)?;
        on_ev(cx, d, stream, "close", on_legacy)?;
    }

    if !will_close && read_name(cx, stream, "aborted")?.as_bool().is_some() {
        on_ev(cx, d, stream, "aborted", on_close)?;
    }

    on_ev(cx, d, stream, "end", on_end)?;
    on_ev(cx, d, stream, "finish", on_finish)?;
    if read_key(cx, d, options, StreamItem::KeyError)?.as_bool() != Some(false) {
        on_ev(cx, d, stream, "error", on_error)?;
    }
    on_ev(cx, d, stream, "close", on_close)?;

    let opt_sig = read_name(cx, options, "signal")?;
    if cx.to_boolean(opt_sig) {
        set_slot(cx, state, st::SIGNAL, opt_sig)?;
        let abort_fn: Local<'s> = cx.new_builtin_closure(eos_abort, "", 0, state).into();
        let add_abort = d.item(cx, StreamItem::AddAbortListener);
        let disposable = call_method(
            cx,
            add_abort,
            Local::undefined(),
            "addAbortListener",
            &[opt_sig, abort_fn],
        )?;
        let orig_cb = slot(cx, state, st::CB);
        let dispose_state = cx.new_record(&[stream, disposable, orig_cb]);
        let wrapped_dispose: Local<'s> = cx
            .new_builtin_closure(eos_dispose_wrapper, "", 0, dispose_state)
            .into();
        let once_dispose = once_wrap(cx, wrapped_dispose);
        set_slot(cx, state, st::CB, once_dispose)?;
    }

    Ok(cleanup)
}

fn eos_immediate_cleanup<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(s) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let d = StreamData::from_local(cx, slot(cx, s, 0))?;
    let nop = d.item(cx, StreamItem::NopFn);
    set_slot(cx, s, 2, nop)?;
    if slot_bool(cx, s, 4) {
        let stream = slot(cx, s, 1);
        off_ev(cx, d, stream, "error", nop)?;
    }
    Ok(Local::undefined())
}

fn eos_immediate_tick<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(s) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let stream = slot(cx, s, 1);
    let cb = slot(cx, s, 2);
    let res = slot(cx, s, 3);
    if res.is_null() {
        cx.call(cb, stream, &[])?;
    } else {
        cx.call(cb, stream, &[res])?;
    }
    Ok(Local::undefined())
}

fn eos_on_legacy_finish<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(s) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let d = StreamData::from_local(cx, slot(cx, s, st::DATA))?;
    let stream = slot(cx, s, st::STREAM);
    if !truthy_key(cx, d, stream, StreamItem::KeyWritable)? {
        eos_on_finish_steps(cx, d, s)?;
    }
    Ok(Local::undefined())
}

fn eos_on_finish<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(s) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let d = StreamData::from_local(cx, slot(cx, s, st::DATA))?;
    eos_on_finish_steps(cx, d, s)?;
    Ok(Local::undefined())
}

fn eos_on_finish_steps<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    s: Local<'s, JsArray>,
) -> JsResult<()> {
    set_slot(cx, s, st::W_FINISHED, Local::boolean(true))?;
    let stream = slot(cx, s, st::STREAM);
    if truthy_key(cx, d, stream, StreamItem::KeyDestroyed)? {
        set_slot(cx, s, st::WILL_CLOSE, Local::boolean(false))?;
    }
    let will_close = slot_bool(cx, s, st::WILL_CLOSE);
    let readable = slot_bool(cx, s, st::READABLE);
    if will_close && (!truthy_key(cx, d, stream, StreamItem::KeyReadable)? || readable) {
        return Ok(());
    }
    if !readable || slot_bool(cx, s, st::R_FINISHED) {
        let cb = slot(cx, s, st::CB);
        cx.call(cb, stream, &[])?;
    }
    Ok(())
}

fn eos_on_end<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(s) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let d = StreamData::from_local(cx, slot(cx, s, st::DATA))?;
    set_slot(cx, s, st::R_FINISHED, Local::boolean(true))?;
    let stream = slot(cx, s, st::STREAM);
    if truthy_key(cx, d, stream, StreamItem::KeyDestroyed)? {
        set_slot(cx, s, st::WILL_CLOSE, Local::boolean(false))?;
    }
    let will_close = slot_bool(cx, s, st::WILL_CLOSE);
    let writable = slot_bool(cx, s, st::WRITABLE);
    if will_close && (!truthy_key(cx, d, stream, StreamItem::KeyWritable)? || writable) {
        return Ok(Local::undefined());
    }
    if !writable || slot_bool(cx, s, st::W_FINISHED) {
        let cb = slot(cx, s, st::CB);
        cx.call(cb, stream, &[])?;
    }
    Ok(Local::undefined())
}

fn eos_on_error<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(s) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let stream = slot(cx, s, st::STREAM);
    let cb = slot(cx, s, st::CB);
    cx.call(cb, stream, &[args.get(0)])?;
    Ok(Local::undefined())
}

fn eos_on_close<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(s) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let d = StreamData::from_local(cx, slot(cx, s, st::DATA))?;
    let stream = slot(cx, s, st::STREAM);
    let err = get_eos_on_close_error(
        cx,
        d,
        stream,
        slot_bool(cx, s, st::READABLE),
        slot_bool(cx, s, st::R_FINISHED),
        slot_bool(cx, s, st::WRITABLE),
        slot_bool(cx, s, st::W_FINISHED),
    )?;
    let cb = slot(cx, s, st::CB);
    if err.is_null() {
        cx.call(cb, stream, &[])?;
    } else {
        cx.call(cb, stream, &[err])?;
    }
    Ok(Local::undefined())
}

fn eos_on_request<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(s) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let d = StreamData::from_local(cx, slot(cx, s, st::DATA))?;
    let stream = slot(cx, s, st::STREAM);
    let req = read_name(cx, stream, "req")?;
    let on_finish = slot(cx, s, st::ON_FINISH);
    on_ev(cx, d, req, "finish", on_finish)?;
    Ok(Local::undefined())
}

fn eos_cleanup<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(s) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let d = StreamData::from_local(cx, slot(cx, s, st::DATA))?;
    eos_cleanup_steps(cx, d, s)?;
    Ok(Local::undefined())
}

fn eos_cleanup_steps<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    s: Local<'s, JsArray>,
) -> JsResult<()> {
    set_slot(cx, s, st::CB, d.item(cx, StreamItem::NopFn))?;
    let stream = slot(cx, s, st::STREAM);
    let on_close = slot(cx, s, st::ON_CLOSE);
    let on_finish = slot(cx, s, st::ON_FINISH);
    let on_request = slot(cx, s, st::ON_REQUEST);
    let on_legacy = slot(cx, s, st::ON_LEGACY_FINISH);
    let on_end = slot(cx, s, st::ON_END);
    let on_error = slot(cx, s, st::ON_ERROR);

    off_ev(cx, d, stream, "aborted", on_close)?;
    off_ev(cx, d, stream, "complete", on_finish)?;
    off_ev(cx, d, stream, "abort", on_close)?;
    off_ev(cx, d, stream, "request", on_request)?;
    let req = read_name(cx, stream, "req")?;
    if cx.to_boolean(req) {
        off_ev(cx, d, req, "finish", on_finish)?;
    }
    off_ev(cx, d, stream, "end", on_legacy)?;
    off_ev(cx, d, stream, "close", on_legacy)?;
    off_ev(cx, d, stream, "finish", on_finish)?;
    off_ev(cx, d, stream, "end", on_end)?;
    off_ev(cx, d, stream, "error", on_error)?;
    off_ev(cx, d, stream, "close", on_close)?;
    Ok(())
}

fn eos_abort<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(s) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let d = StreamData::from_local(cx, slot(cx, s, st::DATA))?;
    let end_cb = slot(cx, s, st::CB);
    eos_cleanup_steps(cx, d, s)?;
    let stream = slot(cx, s, st::STREAM);
    let signal = slot(cx, s, st::SIGNAL);
    let reason = read_name(cx, signal, "reason")?;
    let err = new_abort_error(cx, d, Some(reason))?;
    cx.call(end_cb, stream, &[err])?;
    Ok(Local::undefined())
}

fn eos_dispose_wrapper<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(s) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let stream = slot(cx, s, 0);
    let disposable = slot(cx, s, 1);
    let orig_cb = slot(cx, s, 2);
    let dispose_sym = cx.well_known_symbol(WellKnownSymbol::DISPOSE);
    let dispose_fn = cx.get_v(disposable, dispose_sym)?;
    call_method(
        cx,
        dispose_fn,
        disposable,
        "disposable[Symbol.dispose]",
        &[],
    )?;
    cx.call_args(orig_cb, stream, args.rest(0))
}

// ---- eosWeb (end-of-stream.js:1126-1154) -------------------------------------------------------

fn eos_web<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    options: Local<'s>,
    callback: Local<'s>,
) -> JsResult<Local<'s>> {
    let wrapped = once_wrap(cx, callback);
    let signal = read_name(cx, options, "signal")?;
    // [d, stream, cb, isAborted, signal]
    let state = cx.new_record(&[d.value(), stream, wrapped, Local::boolean(false), signal]);

    if cx.to_boolean(signal) {
        let abort_fn: Local<'s> = cx.new_builtin_closure(eos_web_abort, "", 0, state).into();
        if truthy_name(cx, signal, "aborted")? {
            next_tick(cx, d, abort_fn, &[])?;
        } else {
            let add_abort = d.item(cx, StreamItem::AddAbortListener);
            let disposable = call_method(
                cx,
                add_abort,
                Local::undefined(),
                "addAbortListener",
                &[signal, abort_fn],
            )?;
            let orig_cb = slot(cx, state, 2);
            let dispose_state = cx.new_record(&[stream, disposable, orig_cb]);
            let wrapped_dispose: Local<'s> = cx
                .new_builtin_closure(eos_dispose_wrapper, "", 0, dispose_state)
                .into();
            let once_dispose = once_wrap(cx, wrapped_dispose);
            set_slot(cx, state, 2, once_dispose)?;
        }
    }

    let resolver: Local<'s> = cx
        .new_builtin_closure(eos_web_resolver, "", 0, state)
        .into();
    let closed_obj = read_key(cx, d, stream, StreamItem::KIsClosedPromise)?;
    let promise = read_name(cx, closed_obj, "promise")?;
    invoke_name(cx, promise, "then", "promise.then", &[resolver, resolver])?;
    Ok(d.item(cx, StreamItem::NopFn))
}

fn eos_web_abort<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(s) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    set_slot(cx, s, 3, Local::boolean(true))?;
    let d = StreamData::from_local(cx, slot(cx, s, 0))?;
    let stream = slot(cx, s, 1);
    let cb = slot(cx, s, 2);
    let signal = slot(cx, s, 4);
    let reason = read_name(cx, signal, "reason")?;
    let err = new_abort_error(cx, d, Some(reason))?;
    cx.call(cb, stream, &[err])?;
    Ok(Local::undefined())
}

fn eos_web_resolver<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(s) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    if slot_bool(cx, s, 3) {
        return Ok(Local::undefined());
    }
    let d = StreamData::from_local(cx, slot(cx, s, 0))?;
    let forwarded = rest_to_array(cx, args.rest(0))?;
    let tick_state = cx.new_record(&[s.into(), forwarded.into()]);
    let tick_fn: Local<'s> = cx
        .new_builtin_closure(eos_web_tick, "", 0, tick_state)
        .into();
    next_tick(cx, d, tick_fn, &[])?;
    Ok(Local::undefined())
}

fn eos_web_tick<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(ts) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let Some(s) = slot(cx, ts, 0).as_array() else {
        return Ok(Local::undefined());
    };
    let stream = slot(cx, s, 1);
    let cb = slot(cx, s, 2);
    let mut b = cx.args_builder();
    if let Some(arr) = slot(cx, ts, 1).as_array() {
        let len = cx.array_length(arr).unwrap_or(0);
        for i in 0..len {
            let v = cx.get_index(arr, i)?;
            b.push(cx, v)?;
        }
    }
    cx.call_built(cb, stream, b)?;
    Ok(Local::undefined())
}

// ---- exported host function --------------------------------------------------------------------

stream_old_members! {
    pub(super) host_eos = eos_body;
}

fn eos_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    eos_call(
        cx,
        d,
        args.get(0),
        args.get(1),
        args.get(2),
        args.len() == 2,
    )
}

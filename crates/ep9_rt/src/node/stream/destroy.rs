//! Port of Node.js v24.22.1 `lib/internal/streams/destroy.js` (MIT: `THIRD-PARTY-LICENSE`).
//!
//! `streamDestroy`, `_destroy`, `undestroy`, `errorOrDestroy`, `construct`, `destroyer` and their
//! nextTick helpers. Every public stream method (`_destroy`, `_construct`, `destroy`, `emit`,
//! `once`, `listenerCount`, `abort`, `close`) is read dynamically so user replacements run.

use ep9_vm::{Args, Cx, JsResult, Local};

use super::data::{
    K_AUTO_DESTROY, K_CLOSE_EMITTED, K_CLOSED, K_CONSTRUCTED, K_DESTROYED, K_EMIT_CLOSE,
    K_ERROR_EMITTED, K_ERRORED, StreamData, StreamItem, aggregate_two_errors, call_method,
    closure_state, emit, invoke_key, invoke_name, make_code_error, new_abort_error, next_tick,
    or_state_bits, read_destroy, read_key, read_name, read_rstate, read_under_construct,
    read_under_destroy, read_wstate, set_slot, shared_fn, slot, state_bits, stream_old_members,
    truthy_key, truthy_name, write_key,
};
use super::utils::{is_destroyed_opt, is_finished_opt, is_server_request};
use crate::node::errors::Code;

/// `checkError(err, w, r)` (destroy.js).
fn check_error<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    err: Local<'s>,
    w: Local<'s>,
    r: Local<'s>,
) -> JsResult<()> {
    if cx.to_boolean(err) {
        // Avoid V8 leak; also triggers any getter on `err.stack` as Node does.
        let _ = read_name(cx, err, "stack")?;
        if cx.to_boolean(w) && !truthy_key(cx, d, w, StreamItem::KeyErrored)? {
            write_key(cx, d, w, StreamItem::KeyErrored, err)?;
        }
        if cx.to_boolean(r) && !truthy_key(cx, d, r, StreamItem::KeyErrored)? {
            write_key(cx, d, r, StreamItem::KeyErrored, err)?;
        }
    }
    Ok(())
}

/// `streamDestroy(err, cb)` (destroy.js).
pub(super) fn stream_destroy_steps<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    err: Local<'s>,
    cb: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = read_rstate(cx, d, this)?;
    let w = read_wstate(cx, d, this)?;
    let has_w = cx.to_boolean(w);
    let has_r = cx.to_boolean(r);
    let s = if has_w { w } else { r };

    if (has_w && (state_bits(cx, d, w)? & K_DESTROYED) != 0)
        || (has_r && (state_bits(cx, d, r)? & K_DESTROYED) != 0)
    {
        if cb.is_callable() {
            cx.call(cb, Local::undefined(), &[])?;
        }
        return Ok(this);
    }

    check_error(cx, d, err, w, r)?;

    if has_w {
        or_state_bits(cx, d, w, K_DESTROYED)?;
    }
    if has_r {
        or_state_bits(cx, d, r, K_DESTROYED)?;
    }

    // If still constructing then defer calling _destroy.
    if (state_bits(cx, d, s)? & K_CONSTRUCTED) == 0 {
        let state = cx.new_record(&[d.value(), err, cb]);
        let defer = cx.new_builtin_closure(deferred_destroy_cb, "", 1, state);
        let k_destroy = d.item(cx, StreamItem::KDestroy);
        invoke_key(
            cx,
            d,
            this,
            StreamItem::KeyOnce,
            "this.once",
            &[k_destroy, defer.into()],
        )?;
    } else {
        call_under_destroy(cx, d, this, err, cb)?;
    }

    Ok(this)
}

fn deferred_destroy_cb<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some((state, d)) = closure_state(cx, &args)? else {
        return Ok(Local::undefined());
    };
    let err = slot(cx, state, 1);
    let cb = slot(cx, state, 2);
    let agg = aggregate_two_errors(cx, args.get(0), err)?;
    call_under_destroy(cx, d, this, agg, cb)?;
    Ok(Local::undefined())
}

/// `_destroy(self, err, cb)` (destroy.js).
fn call_under_destroy<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    self_stream: Local<'s>,
    err: Local<'s>,
    cb: Local<'s>,
) -> JsResult<()> {
    let arg_err = if cx.to_boolean(err) {
        err
    } else {
        Local::null()
    };
    match read_under_destroy(cx, d, self_stream) {
        Ok(f)
            if cx.runs_host(f, super::readable::r_under_destroy)
                || cx.runs_host(f, super::writable::w_under_destroy) =>
        {
            // Default `_destroy(err, cb)` simply invokes `cb(err)`; mirror `try { _destroy } catch`
            // semantics where any JS throw inside `onDestroy` (after `called = true`) is caught.
            if let Err(t) = on_destroy_direct(cx, d, self_stream, cb, arg_err) {
                let _ = cx.catch_exception(t)?;
            }
            Ok(())
        }
        Ok(f) => {
            let state = cx.new_record(&[d.value(), self_stream, cb, Local::boolean(false)]);
            let on_destroy: Local<'s> = cx
                .new_builtin_closure(on_destroy_cb, "onDestroy", 1, state)
                .into();
            if let Err(t) = call_method(cx, f, self_stream, "self._destroy", &[arg_err, on_destroy])
            {
                let thrown = cx.catch_exception(t)?;
                on_destroy_steps(cx, d, state, thrown)?;
            }
            Ok(())
        }
        Err(t) => {
            let thrown = cx.catch_exception(t)?;
            on_destroy_direct(cx, d, self_stream, cb, thrown)
        }
    }
}

fn on_destroy_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some((state, d)) = closure_state(cx, &args)? else {
        return Ok(Local::undefined());
    };
    on_destroy_steps(cx, d, state, args.get(0))?;
    Ok(Local::undefined())
}

fn on_destroy_steps<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    state: Local<'s, ep9_vm::JsArray>,
    err: Local<'s>,
) -> JsResult<()> {
    if slot(cx, state, 3).as_bool() == Some(true) {
        return Ok(());
    }
    set_slot(cx, state, 3, Local::boolean(true))?;
    let self_stream = slot(cx, state, 1);
    let cb = slot(cx, state, 2);
    on_destroy_direct(cx, d, self_stream, cb, err)
}

#[inline(never)]
fn on_destroy_direct<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    self_stream: Local<'s>,
    cb: Local<'s>,
    err: Local<'s>,
) -> JsResult<()> {
    let r = read_rstate(cx, d, self_stream)?;
    let w = read_wstate(cx, d, self_stream)?;
    let has_w = cx.to_boolean(w);
    let has_r = cx.to_boolean(r);

    check_error(cx, d, err, w, r)?;

    if has_w {
        or_state_bits(cx, d, w, K_CLOSED)?;
    }
    if has_r {
        or_state_bits(cx, d, r, K_CLOSED)?;
    }

    if cb.is_callable() {
        cx.call(cb, Local::undefined(), &[err])?;
    }

    if cx.to_boolean(err) {
        let f = shared_fn(
            cx,
            d,
            StreamItem::EmitErrorCloseNtFn,
            "emitErrorCloseNT",
            2,
            emit_error_close_nt,
        )?;
        next_tick(cx, d, f, &[self_stream, err])?;
    } else {
        let f = shared_fn(
            cx,
            d,
            StreamItem::EmitCloseNtFn,
            "emitCloseNT",
            1,
            emit_close_nt,
        )?;
        next_tick(cx, d, f, &[self_stream])?;
    }
    Ok(())
}

/// `emitErrorCloseNT(self, err)` (destroy.js).
pub(super) fn emit_error_close_nt<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let (self_stream, err) = (args.get(0), args.get(1));
    emit_error_nt_steps(cx, d, self_stream, err)?;
    emit_close_nt_steps(cx, d, self_stream)?;
    Ok(Local::undefined())
}

/// `emitCloseNT(self)` (destroy.js).
pub(super) fn emit_close_nt<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    emit_close_nt_steps(cx, d, args.get(0))?;
    Ok(Local::undefined())
}

fn emit_close_nt_steps<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    self_stream: Local<'s>,
) -> JsResult<()> {
    let r = read_rstate(cx, d, self_stream)?;
    let w = read_wstate(cx, d, self_stream)?;
    let has_w = cx.to_boolean(w);
    let has_r = cx.to_boolean(r);

    let mut should_emit = false;
    if has_w {
        let bits = or_state_bits(cx, d, w, K_CLOSE_EMITTED)?;
        if (bits & K_EMIT_CLOSE) != 0 {
            should_emit = true;
        }
    }
    if has_r {
        let bits = or_state_bits(cx, d, r, K_CLOSE_EMITTED)?;
        if (bits & K_EMIT_CLOSE) != 0 {
            should_emit = true;
        }
    }
    if should_emit {
        let close = d.item(cx, StreamItem::KeyClose);
        emit(cx, d, self_stream, &[close])?;
    }
    Ok(())
}

/// `emitErrorNT(self, err)` (destroy.js).
pub(super) fn emit_error_nt<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    emit_error_nt_steps(cx, d, args.get(0), args.get(1))?;
    Ok(Local::undefined())
}

fn emit_error_nt_steps<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    self_stream: Local<'s>,
    err: Local<'s>,
) -> JsResult<()> {
    let r = read_rstate(cx, d, self_stream)?;
    let w = read_wstate(cx, d, self_stream)?;
    let has_w = cx.to_boolean(w);
    let has_r = cx.to_boolean(r);

    if (has_w && (state_bits(cx, d, w)? & K_ERROR_EMITTED) != 0)
        || (has_r && (state_bits(cx, d, r)? & K_ERROR_EMITTED) != 0)
    {
        return Ok(());
    }
    if has_w {
        or_state_bits(cx, d, w, K_ERROR_EMITTED)?;
    }
    if has_r {
        or_state_bits(cx, d, r, K_ERROR_EMITTED)?;
    }
    let ev = d.item(cx, StreamItem::KeyError);
    emit(cx, d, self_stream, &[ev, err])?;
    Ok(())
}

/// `undestroy()` (destroy.js).
fn undestroy_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let r = read_rstate(cx, d, this)?;
    let w = read_wstate(cx, d, this)?;
    let yes = Local::boolean(true);
    let no = Local::boolean(false);
    let null = Local::null();

    if cx.to_boolean(r) {
        cx.put(r, "constructed", yes)?;
        write_key(cx, d, r, StreamItem::KeyClosed, no)?;
        cx.put(r, "closeEmitted", no)?;
        write_key(cx, d, r, StreamItem::KeyDestroyed, no)?;
        write_key(cx, d, r, StreamItem::KeyErrored, null)?;
        write_key(cx, d, r, StreamItem::KeyErrorEmitted, no)?;
        cx.put(r, "reading", no)?;
        let r_false = read_key(cx, d, r, StreamItem::KeyReadable)?.as_bool() == Some(false);
        write_key(cx, d, r, StreamItem::KeyEnded, Local::boolean(r_false))?;
        let r_false2 = read_key(cx, d, r, StreamItem::KeyReadable)?.as_bool() == Some(false);
        write_key(
            cx,
            d,
            r,
            StreamItem::KeyEndEmitted,
            Local::boolean(r_false2),
        )?;
    }

    if cx.to_boolean(w) {
        cx.put(w, "constructed", yes)?;
        write_key(cx, d, w, StreamItem::KeyDestroyed, no)?;
        write_key(cx, d, w, StreamItem::KeyClosed, no)?;
        cx.put(w, "closeEmitted", no)?;
        write_key(cx, d, w, StreamItem::KeyErrored, null)?;
        write_key(cx, d, w, StreamItem::KeyErrorEmitted, no)?;
        cx.put(w, "finalCalled", no)?;
        cx.put(w, "prefinished", no)?;
        let w_false1 = read_key(cx, d, w, StreamItem::KeyWritable)?.as_bool() == Some(false);
        write_key(cx, d, w, StreamItem::KeyEnded, Local::boolean(w_false1))?;
        let w_false2 = read_key(cx, d, w, StreamItem::KeyWritable)?.as_bool() == Some(false);
        cx.put(w, "ending", Local::boolean(w_false2))?;
        let w_false3 = read_key(cx, d, w, StreamItem::KeyWritable)?.as_bool() == Some(false);
        write_key(cx, d, w, StreamItem::KeyFinished, Local::boolean(w_false3))?;
    }

    Ok(Local::undefined())
}

/// Checks `state[kState] ? (state[kState] & kDestroyed) !== 0 : state.destroyed` (destroy.js:734).
fn state_is_destroyed<'s>(cx: &mut Cx<'s>, d: StreamData<'s>, state: Local<'s>) -> JsResult<bool> {
    let raw = read_key(cx, d, state, StreamItem::KState)?;
    if cx.to_boolean(raw) {
        let bits = match raw.as_int32() {
            Some(n) => n as u32,
            None => cx.to_int32(raw)? as u32,
        };
        Ok((bits & K_DESTROYED) != 0)
    } else {
        truthy_key(cx, d, state, StreamItem::KeyDestroyed)
    }
}

/// `errorOrDestroy(stream, err, sync)` (destroy.js).
pub(super) fn error_or_destroy<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    err: Local<'s>,
    sync: bool,
) -> JsResult<()> {
    let r = read_rstate(cx, d, stream)?;
    let w = read_wstate(cx, d, stream)?;
    let has_w = cx.to_boolean(w);
    let has_r = cx.to_boolean(r);

    if (has_w && state_is_destroyed(cx, d, w)?) || (has_r && state_is_destroyed(cx, d, r)?) {
        return Ok(());
    }

    if (has_r && (state_bits(cx, d, r)? & K_AUTO_DESTROY) != 0)
        || (has_w && (state_bits(cx, d, w)? & K_AUTO_DESTROY) != 0)
    {
        let f = read_destroy(cx, d, stream)?;
        call_method(cx, f, stream, "stream.destroy", &[err])?;
    } else if cx.to_boolean(err) {
        let _ = read_name(cx, err, "stack")?;
        if has_w && (state_bits(cx, d, w)? & K_ERRORED) == 0 {
            write_key(cx, d, w, StreamItem::KeyErrored, err)?;
        }
        if has_r && (state_bits(cx, d, r)? & K_ERRORED) == 0 {
            write_key(cx, d, r, StreamItem::KeyErrored, err)?;
        }
        if sync {
            let f = shared_fn(
                cx,
                d,
                StreamItem::EmitErrorNtFn,
                "emitErrorNT",
                2,
                emit_error_nt,
            )?;
            next_tick(cx, d, f, &[stream, err])?;
        } else {
            emit_error_nt_steps(cx, d, stream, err)?;
        }
    }
    Ok(())
}

/// `construct(stream, cb)` (destroy.js).
pub(super) fn construct_stream<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    cb: Local<'s>,
) -> JsResult<()> {
    let under_c = read_under_construct(cx, d, stream)?;
    if !under_c.is_callable() {
        return Ok(());
    }
    let r = read_rstate(cx, d, stream)?;
    let w = read_wstate(cx, d, stream)?;
    if cx.to_boolean(r) {
        super::data::clear_state_bits(cx, d, r, K_CONSTRUCTED)?;
    }
    if cx.to_boolean(w) {
        super::data::clear_state_bits(cx, d, w, K_CONSTRUCTED)?;
    }

    let k_construct = d.item(cx, StreamItem::KConstruct);
    invoke_key(
        cx,
        d,
        stream,
        StreamItem::KeyOnce,
        "stream.once",
        &[k_construct, cb],
    )?;

    let cnt = invoke_key(
        cx,
        d,
        stream,
        StreamItem::KeyListenerCount,
        "stream.listenerCount",
        &[k_construct],
    )?;
    if cx.to_number(cnt)? > 1.0 {
        return Ok(());
    }

    let f = shared_fn(
        cx,
        d,
        StreamItem::ConstructNtFn,
        "constructNT",
        1,
        construct_nt,
    )?;
    next_tick(cx, d, f, &[stream])
}

/// `constructNT(stream)` (destroy.js).
pub(super) fn construct_nt<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let stream = args.get(0);
    let state = cx.new_record(&[d.value(), stream, Local::boolean(false)]);
    let on_construct: Local<'s> = cx
        .new_builtin_closure(on_construct_cb, "onConstruct", 1, state)
        .into();
    let wrap_state = cx.new_record(&[d.value(), on_construct]);
    let user_cb: Local<'s> = cx
        .new_builtin_closure(construct_user_cb, "", 1, wrap_state)
        .into();

    let call_res = (|| {
        let f = read_under_construct(cx, d, stream)?;
        call_method(cx, f, stream, "stream._construct", &[user_cb])
    })();
    if let Err(t) = call_res {
        let thrown = cx.catch_exception(t)?;
        next_tick(cx, d, on_construct, &[thrown])?;
    }
    Ok(Local::undefined())
}

fn construct_user_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some((state, d)) = closure_state(cx, &args)? else {
        return Ok(Local::undefined());
    };
    let on_construct = slot(cx, state, 1);
    next_tick(cx, d, on_construct, &[args.get(0)])?;
    Ok(Local::undefined())
}

fn on_construct_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some((state, d)) = closure_state(cx, &args)? else {
        return Ok(Local::undefined());
    };
    let stream = slot(cx, state, 1);
    let err = args.get(0);
    if slot(cx, state, 2).as_bool() == Some(true) {
        let e = if err.is_undefined_or_null() {
            make_code_error(cx, Code::MultipleCallback, None)?
        } else {
            err
        };
        error_or_destroy(cx, d, stream, e, false)?;
        return Ok(Local::undefined());
    }
    set_slot(cx, state, 2, Local::boolean(true))?;

    let r = read_rstate(cx, d, stream)?;
    let w = read_wstate(cx, d, stream)?;
    let has_w = cx.to_boolean(w);
    let has_r = cx.to_boolean(r);
    let s = if has_w { w } else { r };

    if has_r {
        or_state_bits(cx, d, r, K_CONSTRUCTED)?;
    }
    if has_w {
        or_state_bits(cx, d, w, K_CONSTRUCTED)?;
    }

    if truthy_key(cx, d, s, StreamItem::KeyDestroyed)? {
        let k_destroy = d.item(cx, StreamItem::KDestroy);
        emit(cx, d, stream, &[k_destroy, err])?;
    } else if cx.to_boolean(err) {
        error_or_destroy(cx, d, stream, err, true)?;
    } else {
        let k_construct = d.item(cx, StreamItem::KConstruct);
        emit(cx, d, stream, &[k_construct])?;
    }
    Ok(Local::undefined())
}

fn is_request<'s>(cx: &mut Cx<'s>, stream: Local<'s>) -> JsResult<bool> {
    if stream.is_undefined_or_null() {
        return Ok(false);
    }
    if !truthy_name(cx, stream, "setHeader")? {
        return Ok(false);
    }
    Ok(read_name(cx, stream, "abort")?.is_callable())
}

pub(super) fn emit_close_legacy<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let close = d.item(cx, StreamItem::KeyClose);
    emit(cx, d, args.get(0), &[close])?;
    Ok(Local::undefined())
}

pub(super) fn emit_error_close_legacy<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let (stream, err) = (args.get(0), args.get(1));
    let ev = d.item(cx, StreamItem::KeyError);
    emit(cx, d, stream, &[ev, err])?;
    let f = shared_fn(
        cx,
        d,
        StreamItem::EmitCloseLegacyFn,
        "emitCloseLegacy",
        1,
        emit_close_legacy,
    )?;
    next_tick(cx, d, f, &[stream])?;
    Ok(Local::undefined())
}

/// `destroyer(stream, err)` (`Stream.destroy`, destroy.js).
pub(super) fn destroyer_steps<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    mut err: Local<'s>,
) -> JsResult<()> {
    if !cx.to_boolean(stream) || is_destroyed_opt(cx, d, stream)?.unwrap_or(false) {
        return Ok(());
    }
    if !cx.to_boolean(err) && !is_finished_opt(cx, d, stream, Local::undefined())?.unwrap_or(false)
    {
        err = new_abort_error(cx, d, None)?;
    }

    if is_server_request(cx, stream)? {
        cx.put(stream, "socket", Local::null())?;
        let f = read_destroy(cx, d, stream)?;
        call_method(cx, f, stream, "stream.destroy", &[err])?;
    } else if is_request(cx, stream)? {
        invoke_name(cx, stream, "abort", "stream.abort", &[])?;
    } else {
        let req = read_name(cx, stream, "req")?;
        if is_request(cx, req)? {
            invoke_name(cx, req, "abort", "stream.req.abort", &[])?;
        } else if read_destroy(cx, d, stream)?.is_callable() {
            let f = read_destroy(cx, d, stream)?;
            call_method(cx, f, stream, "stream.destroy", &[err])?;
        } else if read_name(cx, stream, "close")?.is_callable() {
            invoke_name(cx, stream, "close", "stream.close", &[])?;
        } else if cx.to_boolean(err) {
            let f = shared_fn(
                cx,
                d,
                StreamItem::EmitErrorCloseLegacyFn,
                "emitErrorCloseLegacy",
                2,
                emit_error_close_legacy,
            )?;
            next_tick(cx, d, f, &[stream, err])?;
        } else {
            let f = shared_fn(
                cx,
                d,
                StreamItem::EmitCloseLegacyFn,
                "emitCloseLegacy",
                1,
                emit_close_legacy,
            )?;
            next_tick(cx, d, f, &[stream])?;
        }
    }

    if !truthy_key(cx, d, stream, StreamItem::KeyDestroyed)? {
        write_key(
            cx,
            d,
            stream,
            StreamItem::KIsDestroyed,
            Local::boolean(true),
        )?;
    }
    Ok(())
}

/// Calls `stream.destroy()` directly in Rust when `stream.destroy` is unmodified
/// `Writable.prototype.destroy` (`Duplex.prototype.destroy`) or `Readable.prototype.destroy`,
/// avoiding a JS->host roundtrip on `autoDestroy`.
#[inline]
pub(super) fn call_destroy_noargs<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
) -> JsResult<()> {
    let f = read_destroy(cx, d, stream)?;
    if cx.runs_host(f, super::writable::w_destroy) {
        super::writable::w_destroy_steps(cx, d, stream, Local::undefined(), Local::undefined())?;
        return Ok(());
    }
    if cx.runs_host(f, host_stream_destroy) {
        stream_destroy_steps(cx, d, stream, Local::undefined(), Local::undefined())?;
        return Ok(());
    }
    call_method(cx, f, stream, "stream.destroy", &[])?;
    Ok(())
}

// ---- exported host functions -------------------------------------------------------------------

stream_old_members! {
    pub(super) host_stream_destroy = stream_destroy_body;
    pub(super) host_undestroy = undestroy_body;
    pub(super) host_destroyer = destroyer_body;
}

fn stream_destroy_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    stream_destroy_steps(cx, d, this, args.get(0), args.get(1))
}

fn destroyer_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    destroyer_steps(cx, d, args.get(0), args.get(1))?;
    Ok(Local::undefined())
}

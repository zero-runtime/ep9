//! Port of Node.js v24.22.1 `lib/internal/streams/utils.js` and
//! `lib/internal/streams/add-abort-signal.js` (MIT: `THIRD-PARTY-LICENSE`).
//!
//! Every predicate follows Node's property reads and short-circuit order step by step.

use ep9_vm::{Args, Cx, JsResult, Local, WellKnownSymbol};

use super::data::{
    SITE_DESTROY, SITE_READABLE_STATE, SITE_WRITABLE_STATE, StreamData, StreamItem, call_method,
    invoke_key, new_abort_error, read_key, read_name, read_site_cold, stream_old_members,
    throw_arg_type, truthy_key, truthy_name,
};
use super::eos;

/// `obj?.[name]` (returns `undefined` if `obj` is `null` or `undefined`).
#[inline]
fn opt_read_name<'s>(cx: &mut Cx<'s>, obj: Local<'s>, name: &'static str) -> JsResult<Local<'s>> {
    if obj.is_undefined_or_null() {
        return Ok(Local::undefined());
    }
    read_name(cx, obj, name)
}

#[inline]
fn opt_read_key<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    obj: Local<'s>,
    item: StreamItem,
) -> JsResult<Local<'s>> {
    if obj.is_undefined_or_null() {
        return Ok(Local::undefined());
    }
    read_key(cx, d, obj, item)
}

#[inline(never)]
fn read_wstate<'s>(cx: &mut Cx<'s>, d: StreamData<'s>, obj: Local<'s>) -> JsResult<Local<'s>> {
    read_site_cold(
        cx,
        d,
        &SITE_WRITABLE_STATE,
        obj,
        StreamItem::KeyWritableState,
    )
}

#[inline(never)]
fn read_rstate<'s>(cx: &mut Cx<'s>, d: StreamData<'s>, obj: Local<'s>) -> JsResult<Local<'s>> {
    read_site_cold(
        cx,
        d,
        &SITE_READABLE_STATE,
        obj,
        StreamItem::KeyReadableState,
    )
}

/// `isReadableNodeStream(obj, strict = false)` (utils.js).
pub(super) fn is_readable_node_stream<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    obj: Local<'s>,
    strict: bool,
) -> JsResult<bool> {
    if !cx.to_boolean(obj) {
        return Ok(false);
    }
    if !read_name(cx, obj, "pipe")?.is_callable() {
        return Ok(false);
    }
    if !read_key(cx, d, obj, StreamItem::KeyOn)?.is_callable() {
        return Ok(false);
    }
    if strict
        && (!read_name(cx, obj, "pause")?.is_callable()
            || !read_name(cx, obj, "resume")?.is_callable())
    {
        return Ok(false);
    }
    // (!obj._writableState || obj._readableState?.readable !== false)
    let ws1 = read_wstate(cx, d, obj)?;
    if cx.to_boolean(ws1) {
        let r = read_rstate(cx, d, obj)?;
        let readable = opt_read_key(cx, d, r, StreamItem::KeyReadable)?;
        if readable.as_bool() == Some(false) {
            return Ok(false);
        }
    }
    // (!obj._writableState || obj._readableState)
    let ws2 = read_wstate(cx, d, obj)?;
    if cx.to_boolean(ws2) {
        let rs2 = read_rstate(cx, d, obj)?;
        if !cx.to_boolean(rs2) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// `isWritableNodeStream(obj)` (utils.js).
pub(super) fn is_writable_node_stream<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    obj: Local<'s>,
) -> JsResult<bool> {
    if !cx.to_boolean(obj) {
        return Ok(false);
    }
    if !read_key(cx, d, obj, StreamItem::KeyWrite)?.is_callable() {
        return Ok(false);
    }
    if !read_key(cx, d, obj, StreamItem::KeyOn)?.is_callable() {
        return Ok(false);
    }
    let rs = read_rstate(cx, d, obj)?;
    if cx.to_boolean(rs) {
        let w = read_wstate(cx, d, obj)?;
        let writable = opt_read_key(cx, d, w, StreamItem::KeyWritable)?;
        if writable.as_bool() == Some(false) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// `isNodeStream(obj)` (utils.js): returns the truthy/falsy value as in JS (used as bool by callers).
pub(super) fn is_node_stream_val<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    obj: Local<'s>,
) -> JsResult<Local<'s>> {
    if !cx.to_boolean(obj) {
        return Ok(obj);
    }
    let r = read_rstate(cx, d, obj)?;
    if cx.to_boolean(r) {
        return Ok(r);
    }
    let w = read_wstate(cx, d, obj)?;
    if cx.to_boolean(w) {
        return Ok(w);
    }
    if read_key(cx, d, obj, StreamItem::KeyWrite)?.is_callable()
        && read_key(cx, d, obj, StreamItem::KeyOn)?.is_callable()
    {
        return Ok(Local::boolean(true));
    }
    let is_pipe = read_name(cx, obj, "pipe")?.is_callable()
        && read_key(cx, d, obj, StreamItem::KeyOn)?.is_callable();
    Ok(Local::boolean(is_pipe))
}

pub(super) fn is_node_stream<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    obj: Local<'s>,
) -> JsResult<bool> {
    let v = is_node_stream_val(cx, d, obj)?;
    Ok(cx.to_boolean(v))
}

/// `isReadableStream(obj)` (utils.js).
pub(super) fn is_readable_stream<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    obj: Local<'s>,
) -> JsResult<bool> {
    if !cx.to_boolean(obj) || is_node_stream(cx, d, obj)? {
        return Ok(false);
    }
    Ok(read_name(cx, obj, "pipeThrough")?.is_callable()
        && read_name(cx, obj, "getReader")?.is_callable()
        && read_name(cx, obj, "cancel")?.is_callable())
}

/// `isWritableStream(obj)` (utils.js).
pub(super) fn is_writable_stream<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    obj: Local<'s>,
) -> JsResult<bool> {
    if !cx.to_boolean(obj) || is_node_stream(cx, d, obj)? {
        return Ok(false);
    }
    Ok(
        read_name(cx, obj, "getWriter")?.is_callable()
            && read_name(cx, obj, "abort")?.is_callable(),
    )
}

/// `isTransformStream(obj)` (utils.js).
pub(super) fn is_transform_stream<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    obj: Local<'s>,
) -> JsResult<bool> {
    if !cx.to_boolean(obj) || is_node_stream(cx, d, obj)? {
        return Ok(false);
    }
    let r = read_key(cx, d, obj, StreamItem::KeyReadable)?;
    if cx.type_of(r) != "object" {
        return Ok(false);
    }
    let w = read_key(cx, d, obj, StreamItem::KeyWritable)?;
    Ok(cx.type_of(w) == "object")
}

/// `isWebStream(obj)` (utils.js).
pub(super) fn is_web_stream<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    obj: Local<'s>,
) -> JsResult<bool> {
    Ok(is_readable_stream(cx, d, obj)?
        || is_writable_stream(cx, d, obj)?
        || is_transform_stream(cx, d, obj)?)
}

/// `isDestroyed(stream)` (utils.js). Returns `None` (`null` in JS) when not a node stream.
pub(super) fn is_destroyed_opt<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
) -> JsResult<Option<bool>> {
    if !is_node_stream(cx, d, stream)? {
        return Ok(None);
    }
    let w_state = read_wstate(cx, d, stream)?;
    let r_state = read_rstate(cx, d, stream)?;
    let state = if cx.to_boolean(w_state) {
        w_state
    } else {
        r_state
    };
    if truthy_key(cx, d, stream, StreamItem::KeyDestroyed)? {
        return Ok(Some(true));
    }
    if truthy_key(cx, d, stream, StreamItem::KIsDestroyed)? {
        return Ok(Some(true));
    }
    let s_dest = opt_read_key(cx, d, state, StreamItem::KeyDestroyed)?;
    Ok(Some(cx.to_boolean(s_dest)))
}

/// `isWritableEnded(stream)` (utils.js).
pub(super) fn is_writable_ended_opt<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
) -> JsResult<Option<bool>> {
    if !is_writable_node_stream(cx, d, stream)? {
        return Ok(None);
    }
    if read_name(cx, stream, "writableEnded")?.as_bool() == Some(true) {
        return Ok(Some(true));
    }
    let w_state = read_wstate(cx, d, stream)?;
    let w_err = opt_read_key(cx, d, w_state, StreamItem::KeyErrored)?;
    if cx.to_boolean(w_err) {
        return Ok(Some(false));
    }
    let ended = opt_read_key(cx, d, w_state, StreamItem::KeyEnded)?;
    if ended.as_bool().is_none() {
        return Ok(None);
    }
    Ok(read_key(cx, d, w_state, StreamItem::KeyEnded)?.as_bool())
}

/// `isWritableFinished(stream, strict)` (utils.js).
pub(super) fn is_writable_finished_opt<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    strict: Local<'s>,
) -> JsResult<Option<bool>> {
    if !is_writable_node_stream(cx, d, stream)? {
        return Ok(None);
    }
    if read_name(cx, stream, "writableFinished")?.as_bool() == Some(true) {
        return Ok(Some(true));
    }
    let w_state = read_wstate(cx, d, stream)?;
    let w_err = opt_read_key(cx, d, w_state, StreamItem::KeyErrored)?;
    if cx.to_boolean(w_err) {
        return Ok(Some(false));
    }
    let finished = opt_read_key(cx, d, w_state, StreamItem::KeyFinished)?;
    if finished.as_bool().is_none() {
        return Ok(None);
    }
    if truthy_key(cx, d, w_state, StreamItem::KeyFinished)? {
        return Ok(Some(true));
    }
    if strict.as_bool() == Some(false)
        && read_key(cx, d, w_state, StreamItem::KeyEnded)?.as_bool() == Some(true)
        && super::data::is_zero(read_key(cx, d, w_state, StreamItem::KeyLength)?)
    {
        return Ok(Some(true));
    }
    Ok(Some(false))
}

/// `isReadableFinished(stream, strict)` (utils.js).
pub(super) fn is_readable_finished_opt<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    strict: Local<'s>,
) -> JsResult<Option<bool>> {
    if !is_readable_node_stream(cx, d, stream, false)? {
        return Ok(None);
    }
    let r_state = read_rstate(cx, d, stream)?;
    let r_err = opt_read_key(cx, d, r_state, StreamItem::KeyErrored)?;
    if cx.to_boolean(r_err) {
        return Ok(Some(false));
    }
    let end_emitted = opt_read_key(cx, d, r_state, StreamItem::KeyEndEmitted)?;
    if end_emitted.as_bool().is_none() {
        return Ok(None);
    }
    if truthy_key(cx, d, r_state, StreamItem::KeyEndEmitted)? {
        return Ok(Some(true));
    }
    if strict.as_bool() == Some(false)
        && read_key(cx, d, r_state, StreamItem::KeyEnded)?.as_bool() == Some(true)
        && super::data::is_zero(read_key(cx, d, r_state, StreamItem::KeyLength)?)
    {
        return Ok(Some(true));
    }
    Ok(Some(false))
}

/// `isReadable(stream)` (utils.js).
pub(super) fn is_readable_val<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
) -> JsResult<Local<'s>> {
    if cx.to_boolean(stream) {
        let sym = read_key(cx, d, stream, StreamItem::KIsReadable)?;
        if !sym.is_undefined_or_null() {
            return read_key(cx, d, stream, StreamItem::KIsReadable);
        }
    }
    let readable = opt_read_key(cx, d, stream, StreamItem::KeyReadable)?;
    if readable.as_bool().is_none() {
        return Ok(Local::null());
    }
    if is_destroyed_opt(cx, d, stream)?.unwrap_or(false) {
        return Ok(Local::boolean(false));
    }
    if !is_readable_node_stream(cx, d, stream, false)? {
        return Ok(Local::boolean(false));
    }
    let r = read_key(cx, d, stream, StreamItem::KeyReadable)?;
    if !cx.to_boolean(r) {
        return Ok(r);
    }
    let fin = is_readable_finished_opt(cx, d, stream, Local::undefined())?.unwrap_or(false);
    Ok(Local::boolean(!fin))
}

/// `isWritable(stream)` (utils.js).
pub(super) fn is_writable_val<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
) -> JsResult<Local<'s>> {
    if cx.to_boolean(stream) {
        let sym = read_key(cx, d, stream, StreamItem::KIsWritable)?;
        if !sym.is_undefined_or_null() {
            return read_key(cx, d, stream, StreamItem::KIsWritable);
        }
    }
    let writable = opt_read_key(cx, d, stream, StreamItem::KeyWritable)?;
    if writable.as_bool().is_none() {
        return Ok(Local::null());
    }
    if is_destroyed_opt(cx, d, stream)?.unwrap_or(false) {
        return Ok(Local::boolean(false));
    }
    if !is_writable_node_stream(cx, d, stream)? {
        return Ok(Local::boolean(false));
    }
    let w = read_key(cx, d, stream, StreamItem::KeyWritable)?;
    if !cx.to_boolean(w) {
        return Ok(w);
    }
    let ended = is_writable_ended_opt(cx, d, stream)?.unwrap_or(false);
    Ok(Local::boolean(!ended))
}

/// `isFinished(stream, opts)` (utils.js).
pub(super) fn is_finished_opt<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    opts: Local<'s>,
) -> JsResult<Option<bool>> {
    if !is_node_stream(cx, d, stream)? {
        return Ok(None);
    }
    if is_destroyed_opt(cx, d, stream)?.unwrap_or(false) {
        return Ok(Some(true));
    }
    if opt_read_key(cx, d, opts, StreamItem::KeyReadable)?.as_bool() != Some(false) {
        let r = is_readable_val(cx, d, stream)?;
        if cx.to_boolean(r) {
            return Ok(Some(false));
        }
    }
    if opt_read_key(cx, d, opts, StreamItem::KeyWritable)?.as_bool() != Some(false) {
        let w = is_writable_val(cx, d, stream)?;
        if cx.to_boolean(w) {
            return Ok(Some(false));
        }
    }
    Ok(Some(true))
}

/// `isWritableErrored(stream)` (utils.js).
pub(super) fn is_writable_errored<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
) -> JsResult<Local<'s>> {
    if !is_node_stream(cx, d, stream)? {
        return Ok(Local::null());
    }
    if truthy_name(cx, stream, "writableErrored")? {
        return read_name(cx, stream, "writableErrored");
    }
    let w_state = read_wstate(cx, d, stream)?;
    let errored = opt_read_key(cx, d, w_state, StreamItem::KeyErrored)?;
    Ok(if errored.is_undefined_or_null() {
        Local::null()
    } else {
        errored
    })
}

/// `isReadableErrored(stream)` (utils.js).
pub(super) fn is_readable_errored<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
) -> JsResult<Local<'s>> {
    if !is_node_stream(cx, d, stream)? {
        return Ok(Local::null());
    }
    if truthy_name(cx, stream, "readableErrored")? {
        return read_name(cx, stream, "readableErrored");
    }
    let r_state = read_rstate(cx, d, stream)?;
    let errored = opt_read_key(cx, d, r_state, StreamItem::KeyErrored)?;
    Ok(if errored.is_undefined_or_null() {
        Local::null()
    } else {
        errored
    })
}

/// `isOutgoingMessage(stream)` (utils.js).
pub(super) fn is_outgoing_message<'s>(cx: &mut Cx<'s>, stream: Local<'s>) -> JsResult<bool> {
    Ok(read_name(cx, stream, "_closed")?.as_bool().is_some()
        && read_name(cx, stream, "_defaultKeepAlive")?
            .as_bool()
            .is_some()
        && read_name(cx, stream, "_removedConnection")?
            .as_bool()
            .is_some()
        && read_name(cx, stream, "_removedContLen")?
            .as_bool()
            .is_some())
}

/// `isServerResponse(stream)` (utils.js).
pub(super) fn is_server_response<'s>(cx: &mut Cx<'s>, stream: Local<'s>) -> JsResult<bool> {
    Ok(read_name(cx, stream, "_sent100")?.as_bool().is_some() && is_outgoing_message(cx, stream)?)
}

/// `isServerRequest(stream)` (utils.js).
pub(super) fn is_server_request<'s>(cx: &mut Cx<'s>, stream: Local<'s>) -> JsResult<bool> {
    if read_name(cx, stream, "_consuming")?.as_bool().is_none() {
        return Ok(false);
    }
    if read_name(cx, stream, "_dumped")?.as_bool().is_none() {
        return Ok(false);
    }
    let req = read_name(cx, stream, "req")?;
    let uoc = opt_read_name(cx, req, "upgradeOrConnect")?;
    Ok(uoc.is_undefined())
}

/// `isClosed(stream)` (utils.js).
pub(super) fn is_closed_val<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
) -> JsResult<Local<'s>> {
    if !is_node_stream(cx, d, stream)? {
        return Ok(Local::null());
    }
    if read_key(cx, d, stream, StreamItem::KeyClosed)?
        .as_bool()
        .is_some()
    {
        return read_key(cx, d, stream, StreamItem::KeyClosed);
    }
    let w_state = read_wstate(cx, d, stream)?;
    let r_state = read_rstate(cx, d, stream)?;
    if opt_read_key(cx, d, w_state, StreamItem::KeyClosed)?
        .as_bool()
        .is_some()
        || opt_read_key(cx, d, r_state, StreamItem::KeyClosed)?
            .as_bool()
            .is_some()
    {
        let wc = opt_read_key(cx, d, w_state, StreamItem::KeyClosed)?;
        if cx.to_boolean(wc) {
            return Ok(wc);
        }
        return opt_read_key(cx, d, r_state, StreamItem::KeyClosed);
    }
    if read_name(cx, stream, "_closed")?.as_bool().is_some() && is_outgoing_message(cx, stream)? {
        return read_name(cx, stream, "_closed");
    }
    Ok(Local::null())
}

/// `willEmitClose(stream)` (utils.js).
pub(super) fn will_emit_close_opt<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
) -> JsResult<Option<bool>> {
    if !is_node_stream(cx, d, stream)? {
        return Ok(None);
    }
    let w_state = read_wstate(cx, d, stream)?;
    let r_state = read_rstate(cx, d, stream)?;
    let state = if cx.to_boolean(w_state) {
        w_state
    } else {
        r_state
    };
    if !cx.to_boolean(state) && is_server_response(cx, stream)? {
        return Ok(Some(true));
    }
    let auto_d = opt_read_key(cx, d, state, StreamItem::KeyAutoDestroy)?;
    let yes = cx.to_boolean(auto_d)
        && truthy_key(cx, d, state, StreamItem::KeyEmitClose)?
        && read_key(cx, d, state, StreamItem::KeyClosed)?.as_bool() == Some(false);
    Ok(Some(yes))
}

/// `isDisturbed(stream)` (utils.js).
pub(super) fn is_disturbed<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
) -> JsResult<bool> {
    if !cx.to_boolean(stream) {
        return Ok(false);
    }
    let sym = read_key(cx, d, stream, StreamItem::KIsDisturbed)?;
    if !sym.is_undefined_or_null() {
        return Ok(cx.to_boolean(sym));
    }
    if truthy_name(cx, stream, "readableDidRead")? {
        return Ok(true);
    }
    truthy_name(cx, stream, "readableAborted")
}

/// `isErrored(stream)` (utils.js).
pub(super) fn is_errored<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
) -> JsResult<bool> {
    if !cx.to_boolean(stream) {
        return Ok(false);
    }
    let v = read_key(cx, d, stream, StreamItem::KIsErrored)?;
    if !v.is_undefined_or_null() {
        return Ok(cx.to_boolean(v));
    }
    let v = read_name(cx, stream, "readableErrored")?;
    if !v.is_undefined_or_null() {
        return Ok(cx.to_boolean(v));
    }
    let v = read_name(cx, stream, "writableErrored")?;
    if !v.is_undefined_or_null() {
        return Ok(cx.to_boolean(v));
    }
    let r = read_rstate(cx, d, stream)?;
    let v = opt_read_key(cx, d, r, StreamItem::KeyErrorEmitted)?;
    if !v.is_undefined_or_null() {
        return Ok(cx.to_boolean(v));
    }
    let w = read_wstate(cx, d, stream)?;
    let v = opt_read_key(cx, d, w, StreamItem::KeyErrorEmitted)?;
    if !v.is_undefined_or_null() {
        return Ok(cx.to_boolean(v));
    }
    let r = read_rstate(cx, d, stream)?;
    let v = opt_read_key(cx, d, r, StreamItem::KeyErrored)?;
    if !v.is_undefined_or_null() {
        return Ok(cx.to_boolean(v));
    }
    let w = read_wstate(cx, d, stream)?;
    let v = opt_read_key(cx, d, w, StreamItem::KeyErrored)?;
    Ok(cx.to_boolean(v))
}

// ---- add-abort-signal.js -----------------------------------------------------------------------

/// Checks `typeof signal !== 'object' || !('aborted' in signal)` (throwing on `null`, as JS `in` does).
fn check_signal_obj<'s>(cx: &mut Cx<'s>, signal: Local<'s>) -> JsResult<bool> {
    if signal.is_null() {
        return Err(cx.throw_type_error("Cannot use 'in' operator to search for 'aborted' in null"));
    }
    let Some(obj) = signal.as_object().filter(|_| !signal.is_callable()) else {
        return Ok(false);
    };
    cx.has_property(obj, "aborted")
}

/// `addAbortSignal(signal, stream)` (lib/internal/streams/add-abort-signal.js).
pub(super) fn add_abort_signal<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    signal: Local<'s>,
    stream: Local<'s>,
) -> JsResult<Local<'s>> {
    if !check_signal_obj(cx, signal)? {
        return Err(throw_arg_type(cx, "signal", &["AbortSignal"], signal));
    }
    if !is_node_stream(cx, d, stream)? && !is_web_stream(cx, d, stream)? {
        return Err(throw_arg_type(
            cx,
            "stream",
            &["ReadableStream", "WritableStream", "Stream"],
            stream,
        ));
    }
    add_abort_signal_no_validate(cx, d, signal, stream)
}

/// `addAbortSignalNoValidate(signal, stream)` (lib/internal/streams/add-abort-signal.js).
pub(super) fn add_abort_signal_no_validate<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    signal: Local<'s>,
    stream: Local<'s>,
) -> JsResult<Local<'s>> {
    if !check_signal_obj(cx, signal)? {
        return Ok(stream);
    }
    let is_node = is_node_stream(cx, d, stream)?;
    let state = cx.new_record(&[d.value(), signal, stream, Local::boolean(is_node)]);
    let on_abort: Local<'s> = cx.new_builtin_closure(on_abort_cb, "", 0, state).into();
    if truthy_name(cx, signal, "aborted")? {
        cx.call(on_abort, Local::undefined(), &[])?;
    } else {
        let add_abort = d.item(cx, StreamItem::AddAbortListener);
        let disposable = call_method(
            cx,
            add_abort,
            Local::undefined(),
            "addAbortListener",
            &[signal, on_abort],
        )?;
        let dispose_sym = cx.well_known_symbol(WellKnownSymbol::DISPOSE);
        let dispose_fn = cx.get_v(disposable, dispose_sym)?;
        eos::eos_call(
            cx,
            d,
            stream,
            d.item(cx, StreamItem::KEmptyObject),
            dispose_fn,
            false,
        )?;
    }
    Ok(stream)
}

fn on_abort_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(state) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let d = StreamData::from_local(cx, cx.dense_element(state, 0).unwrap_or(Local::undefined()))?;
    let signal = cx.dense_element(state, 1).unwrap_or(Local::undefined());
    let stream = cx.dense_element(state, 2).unwrap_or(Local::undefined());
    let is_node = cx.dense_element(state, 3).and_then(|v| v.as_bool()) == Some(true);
    let reason = read_name(cx, signal, "reason")?;
    let err = new_abort_error(cx, d, Some(reason))?;
    if is_node {
        let f = read_site_cold(cx, d, &SITE_DESTROY, stream, StreamItem::KeyDestroy)?;
        call_method(cx, f, stream, "stream.destroy", &[err])?;
    } else {
        invoke_key(
            cx,
            d,
            stream,
            StreamItem::KControllerErrorFunction,
            "stream[kControllerErrorFunction]",
            &[err],
        )?;
    }
    Ok(Local::undefined())
}

// ---- exported static functions & JS-bridge helpers ---------------------------------------------

stream_old_members! {
    pub(super) host_is_destroyed = is_destroyed_body;
    pub(super) host_is_disturbed = is_disturbed_body;
    pub(super) host_is_errored = is_errored_body;
    pub(super) host_is_readable = is_readable_body;
    pub(super) host_is_writable = is_writable_body;
    pub(super) host_add_abort_signal = add_abort_signal_body;
    pub(super) host_is_node_stream = is_node_stream_body;
    pub(super) host_is_readable_finished = is_readable_finished_body;
    pub(super) host_is_readable_node_stream = is_readable_node_stream_body;
    pub(super) host_is_readable_stream = is_readable_stream_body;
    pub(super) host_is_transform_stream = is_transform_stream_body;
    pub(super) host_is_web_stream = is_web_stream_body;
}

fn is_destroyed_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    Ok(match is_destroyed_opt(cx, d, args.get(0))? {
        Some(b) => Local::boolean(b),
        None => Local::null(),
    })
}

fn is_disturbed_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::boolean(is_disturbed(cx, d, args.get(0))?))
}

fn is_errored_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::boolean(is_errored(cx, d, args.get(0))?))
}

fn is_readable_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    is_readable_val(cx, d, args.get(0))
}

fn is_writable_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    is_writable_val(cx, d, args.get(0))
}

fn add_abort_signal_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    add_abort_signal(cx, d, args.get(0), args.get(1))
}

fn is_node_stream_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    is_node_stream_val(cx, d, args.get(0))
}

fn is_readable_finished_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    Ok(
        match is_readable_finished_opt(cx, d, args.get(0), args.get(1))? {
            Some(b) => Local::boolean(b),
            None => Local::null(),
        },
    )
}

fn is_readable_node_stream_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let strict = args.get(1).as_bool().unwrap_or(false)
        || (!args.get(1).is_undefined() && cx.to_boolean(args.get(1)));
    Ok(Local::boolean(is_readable_node_stream(
        cx,
        d,
        args.get(0),
        strict,
    )?))
}

fn is_readable_stream_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::boolean(is_readable_stream(cx, d, args.get(0))?))
}

fn is_transform_stream_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::boolean(is_transform_stream(cx, d, args.get(0))?))
}

fn is_web_stream_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::boolean(is_web_stream(cx, d, args.get(0))?))
}

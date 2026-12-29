//! `node:stream` and `node:stream/consumers`: Rust implementation of legacy `Stream`, `utils`,
//! `addAbortSignal`, `state`, `WritableState`, `ReadableState`, `destroy`, `finished` (`eos`),
//! `Writable`, `fastWrites`, `Readable` (with lazy TypeScript `lib/stream_iter.ts` for
//! `createAsyncIterator`), `Duplex`, `Transform`, `PassThrough`, `consumers.text` (via
//! `crate::flow`), and the lazy `more()` bridge to `lib/stream_more.js` (`pipeline`,
//! `Readable.from`, `node:stream/promises`) — ports of Node.js v24.22.1
//! `lib/internal/streams/*` and `lib/stream/consumers.js` (MIT: `THIRD-PARTY-LICENSE`).
//!
//! ```text
//!  make ─► StreamData record (data.rs) = closure data of all host functions
//!       ─► Stream (legacy) -> WritableState, ReadableState -> Writable, fastWrites, Readable
//!       ─► Duplex -> Transform -> PassThrough -> consumers.text
//!       ─► lazy more() bridge -> lib/stream_more.js (pipeline, Readable.from, stream/promises)
//!       ─► Stream statics in exact Node 24.22.1 key order
//! ```
//!
//! All observable state lives in the properties Node exposes (`_writableState`, `_readableState`,
//! `_events`, `[kState]`, `[kCallback]`, etc.) and every replaceable member (`_write`, `_writev`,
//! `_final`, `_read`, `read`, `_transform`, `_flush`, `_destroy`, `_construct`, `emit`, `on`,
//! `once`, `removeListener`, `pause`, `resume`, `pipe`, `unpipe`, `push`, `destroy`, `uncork`,
//! `process.nextTick`, `Buffer.isEncoding`, `Buffer.from`, `Buffer.allocUnsafe`,
//! `Stream._isArrayBufferView`, `Stream._uint8ArrayToBuffer`, `TextDecoder.prototype.decode`) is
//! read dynamically.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

mod consumers;
mod data;
mod destroy;
mod duplex;
mod eos;
mod readable;
mod state;
mod utils;
mod writable;

use ep9_vm::{
    Args, Cx, HostKey, HostTable, IntrinsicId, JsArray, JsObject, JsResult, Local, PropAttrs,
    WellKnownSymbol,
};

use self::data::{
    STREAM_ITEMS, StreamData, StreamItem, anon_method, array_push, call_method, closure_state,
    emit, invoke_key, invoke_name, is_zero, make_code_error_val, num_key, old_method, read_destroy,
    read_key, read_name, set_slot, slot, stream_old_members, truthy_key, truthy_name,
    uint8_array_to_buffer_steps,
};
use super::{get, more};
use crate::keep;
use crate::node::errors::Code;

/// The id of the consumers module, built alongside `node:stream`.
const CONSUMERS: &str = "node:stream/consumers";

/// Not a module id: what `node:stream` exposes for the streams of the process (`lib/tty.js`,
/// `lib/process.js`).
pub(super) const FAST: &str = "ep9:fast_writes";

const FILE_LEGACY: &str = "node:internal/streams/legacy";
const FILE_STREAM: &str = "node:stream";
const FILE_PROMISES: &str = "node:stream/promises";

// ---- Legacy Stream (lib/internal/streams/legacy.js) --------------------------------------------

#[cold]
fn stream_class(t: &mut HostTable) {
    t.file(FILE_LEGACY);
    t.function_class("Stream", 1, stream_ctor);
    anon_method(t, "pipe", 2, stream_pipe);
    old_method(t, "eventNames", 0, stream_event_names);
}

/// `function Stream(opts) { EE.call(this, opts); }` (legacy.js).
fn stream_ctor<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let opts = args.get(0);
    let ee = d.item(cx, StreamItem::EventEmitter);
    if let Some(nt) = new_target.as_object() {
        let proto = state::ctor_proto(cx, d, nt)?;
        let inst: Local<'s> = cx.new_instance(proto).into();
        cx.call(ee, inst, &[opts])?;
        return Ok(inst);
    }
    cx.call(ee, this, &[opts])?;
    Ok(Local::undefined())
}

mod pipe_st {
    pub(super) const DATA: u64 = 0;
    pub(super) const SOURCE: u64 = 1;
    pub(super) const DEST: u64 = 2;
    pub(super) const DID_ON_END: u64 = 3;
    pub(super) const ONDATA: u64 = 4;
    pub(super) const ONDRAIN: u64 = 5;
    pub(super) const ONEND: u64 = 6;
    pub(super) const ONCLOSE: u64 = 7;
    pub(super) const ONERROR: u64 = 8;
    pub(super) const CLEANUP: u64 = 9;
    pub(super) const SLOTS: usize = 10;
}

#[inline(never)]
fn pipe_on<'s>(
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
fn pipe_off<'s>(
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

/// `prependListener(emitter, event, fn)` (legacy.js).
fn prepend_listener_steps<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    emitter: Local<'s>,
    event: Local<'s>,
    fn_val: Local<'s>,
) -> JsResult<Local<'s>> {
    let prep = read_name(cx, emitter, "prependListener")?;
    if prep.is_callable() {
        return cx.call(prep, emitter, &[event, fn_val]);
    }
    let events = read_key(cx, d, emitter, StreamItem::KeyEvents)?;
    if !cx.to_boolean(events) {
        invoke_key(
            cx,
            d,
            emitter,
            StreamItem::KeyOn,
            "emitter.on",
            &[event, fn_val],
        )?;
        return Ok(Local::undefined());
    }
    let ev_key = cx.to_property_key(event)?;
    let existing = cx.read_prop(events, ev_key)?;
    if !cx.to_boolean(existing) {
        invoke_key(
            cx,
            d,
            emitter,
            StreamItem::KeyOn,
            "emitter.on",
            &[event, fn_val],
        )?;
    } else if cx.is_array_or_throw(existing)? {
        invoke_name(
            cx,
            existing,
            "unshift",
            "emitter._events[event].unshift",
            &[fn_val],
        )?;
    } else {
        let pair = cx.create_array_from_list(&[fn_val, existing])?;
        cx.write_prop(events, ev_key, pair.into())?;
    }
    Ok(Local::undefined())
}

fn pipe_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let source = this;
    let dest = args.get(0);
    let options = args.get(1);

    let st = cx.new_record(&[Local::undefined(); pipe_st::SLOTS]);
    set_slot(cx, st, pipe_st::DATA, d.value())?;
    set_slot(cx, st, pipe_st::SOURCE, source)?;
    set_slot(cx, st, pipe_st::DEST, dest)?;
    set_slot(cx, st, pipe_st::DID_ON_END, Local::boolean(false))?;

    let ondata: Local<'s> = cx.new_builtin_closure(pipe_ondata, "ondata", 1, st).into();
    let ondrain: Local<'s> = cx
        .new_builtin_closure(pipe_ondrain, "ondrain", 0, st)
        .into();
    let onend: Local<'s> = cx.new_builtin_closure(pipe_onend, "onend", 0, st).into();
    let onclose: Local<'s> = cx
        .new_builtin_closure(pipe_onclose, "onclose", 0, st)
        .into();
    let onerror: Local<'s> = cx
        .new_builtin_closure(pipe_onerror, "onerror", 1, st)
        .into();
    let cleanup: Local<'s> = cx
        .new_builtin_closure(pipe_cleanup, "cleanup", 0, st)
        .into();

    set_slot(cx, st, pipe_st::ONDATA, ondata)?;
    set_slot(cx, st, pipe_st::ONDRAIN, ondrain)?;
    set_slot(cx, st, pipe_st::ONEND, onend)?;
    set_slot(cx, st, pipe_st::ONCLOSE, onclose)?;
    set_slot(cx, st, pipe_st::ONERROR, onerror)?;
    set_slot(cx, st, pipe_st::CLEANUP, cleanup)?;

    pipe_on(cx, d, source, "data", ondata)?;
    pipe_on(cx, d, dest, "drain", ondrain)?;

    if !truthy_name(cx, dest, "_isStdio")?
        && (!cx.to_boolean(options) || read_name(cx, options, "end")?.as_bool() != Some(false))
    {
        pipe_on(cx, d, source, "end", onend)?;
        pipe_on(cx, d, source, "close", onclose)?;
    }

    let err_ev = d.item(cx, StreamItem::KeyError);
    prepend_listener_steps(cx, d, source, err_ev, onerror)?;
    prepend_listener_steps(cx, d, dest, err_ev, onerror)?;

    pipe_on(cx, d, source, "end", cleanup)?;
    pipe_on(cx, d, source, "close", cleanup)?;
    pipe_on(cx, d, dest, "close", cleanup)?;

    let pipe_ev = cx.new_string("pipe")?;
    emit(cx, d, dest, &[pipe_ev.into(), source])?;
    Ok(dest)
}

fn pipe_ondata<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some((s, d)) = closure_state(cx, &args)? else {
        return Ok(Local::undefined());
    };
    let source = slot(cx, s, pipe_st::SOURCE);
    let dest = slot(cx, s, pipe_st::DEST);
    if truthy_key(cx, d, dest, StreamItem::KeyWritable)? {
        let wrote = invoke_key(
            cx,
            d,
            dest,
            StreamItem::KeyWrite,
            "dest.write",
            &[args.get(0)],
        )?;
        if wrote.as_bool() == Some(false) && truthy_name(cx, source, "pause")? {
            invoke_name(cx, source, "pause", "source.pause", &[])?;
        }
    }
    Ok(Local::undefined())
}

fn pipe_ondrain<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some((s, d)) = closure_state(cx, &args)? else {
        return Ok(Local::undefined());
    };
    let source = slot(cx, s, pipe_st::SOURCE);
    if truthy_key(cx, d, source, StreamItem::KeyReadable)? && truthy_name(cx, source, "resume")? {
        invoke_name(cx, source, "resume", "source.resume", &[])?;
    }
    Ok(Local::undefined())
}

fn pipe_onend<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(s) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    if slot(cx, s, pipe_st::DID_ON_END).as_bool() == Some(true) {
        return Ok(Local::undefined());
    }
    set_slot(cx, s, pipe_st::DID_ON_END, Local::boolean(true))?;
    let dest = slot(cx, s, pipe_st::DEST);
    invoke_name(cx, dest, "end", "dest.end", &[])?;
    Ok(Local::undefined())
}

fn pipe_onclose<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some((s, d)) = closure_state(cx, &args)? else {
        return Ok(Local::undefined());
    };
    if slot(cx, s, pipe_st::DID_ON_END).as_bool() == Some(true) {
        return Ok(Local::undefined());
    }
    set_slot(cx, s, pipe_st::DID_ON_END, Local::boolean(true))?;
    let dest = slot(cx, s, pipe_st::DEST);
    let f = read_destroy(cx, d, dest)?;
    if f.is_callable() {
        cx.call(f, dest, &[])?;
    }
    Ok(Local::undefined())
}

fn pipe_cleanup_steps<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    s: Local<'s, JsArray>,
) -> JsResult<()> {
    let source = slot(cx, s, pipe_st::SOURCE);
    let dest = slot(cx, s, pipe_st::DEST);
    let ondata = slot(cx, s, pipe_st::ONDATA);
    let ondrain = slot(cx, s, pipe_st::ONDRAIN);
    let onend = slot(cx, s, pipe_st::ONEND);
    let onclose = slot(cx, s, pipe_st::ONCLOSE);
    let onerror = slot(cx, s, pipe_st::ONERROR);
    let cleanup = slot(cx, s, pipe_st::CLEANUP);

    pipe_off(cx, d, source, "data", ondata)?;
    pipe_off(cx, d, dest, "drain", ondrain)?;
    pipe_off(cx, d, source, "end", onend)?;
    pipe_off(cx, d, source, "close", onclose)?;
    pipe_off(cx, d, source, "error", onerror)?;
    pipe_off(cx, d, dest, "error", onerror)?;
    pipe_off(cx, d, source, "end", cleanup)?;
    pipe_off(cx, d, source, "close", cleanup)?;
    pipe_off(cx, d, dest, "close", cleanup)?;
    Ok(())
}

fn pipe_cleanup<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some((s, d)) = closure_state(cx, &args)? else {
        return Ok(Local::undefined());
    };
    pipe_cleanup_steps(cx, d, s)?;
    Ok(Local::undefined())
}

fn pipe_onerror<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some((s, d)) = closure_state(cx, &args)? else {
        return Ok(Local::undefined());
    };
    pipe_cleanup_steps(cx, d, s)?;
    let lc = read_key(cx, d, this, StreamItem::KeyListenerCount)?;
    if !lc.is_undefined_or_null() {
        let err_ev = d.item(cx, StreamItem::KeyError);
        let cnt = call_method(cx, lc, this, "this.listenerCount", &[err_ev])?;
        if is_zero(cnt) {
            emit(cx, d, this, &[err_ev, args.get(0)])?;
        }
    }
    Ok(Local::undefined())
}

fn event_names_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let events = read_key(cx, d, this, StreamItem::KeyEvents)?;
    let Some(events_obj) = events.as_object() else {
        return Err(cx.throw_type_error("Reflect.ownKeys called on non-object"));
    };
    let keys = cx.own_property_keys(events_obj)?;
    let names = cx.new_array();
    let len = cx.array_length(keys).unwrap_or(0);
    for i in 0..len {
        cx.poll_interrupt()?;
        let key_val = cx.get_index(keys, i)?;
        let prop_key = cx.to_property_key(key_val)?;
        let v = cx.read_prop(events, prop_key)?;
        let active = v.is_callable()
            || (cx.is_array_or_throw(v)? && num_key(cx, d, v, StreamItem::KeyLength)? > 0.0);
        if active {
            array_push(cx, d, names.into(), key_val, "names.push")?;
        }
    }
    Ok(names.into())
}

fn uint8_array_to_buffer_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    uint8_array_to_buffer_steps(cx, d, args.get(0))
}

// ---- Lazy lib/stream_more.js bridge (pipeline, Readable.from, stream/promises) -----------------

fn more_code_err<'s, const CODE: u8>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    more_code_err_body(cx, CODE, args.get(0), nt)
}

#[cold]
#[inline(never)]
fn more_code_err_body<'s>(
    cx: &mut Cx<'s>,
    code: u8,
    arg: Local<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if !nt.is_object() {
        return Err(
            cx.throw_type_error("Class constructor NodeError cannot be invoked without 'new'")
        );
    }
    let code = match code {
        0 => Code::MethodNotImplemented,
        1 => Code::StreamDestroyed,
        2 => Code::StreamNullValues,
        _ => Code::StreamPrematureClose,
    };
    make_code_error_val(cx, code, arg)
}

#[cold]
fn stream_more_bridge(t: &mut HostTable) {
    t.file(FILE_STREAM);
    let all = PropAttrs::ALL;
    t.method("ERR_METHOD_NOT_IMPLEMENTED", 0, more_code_err::<0>)
        .named("NodeError")
        .attrs(all)
        .constructs();
    t.method("ERR_STREAM_DESTROYED", 0, more_code_err::<1>)
        .named("NodeError")
        .attrs(all)
        .constructs();
    t.method("ERR_STREAM_NULL_VALUES", 0, more_code_err::<2>)
        .named("NodeError")
        .attrs(all)
        .constructs();
    t.method("ERR_STREAM_PREMATURE_CLOSE", 0, more_code_err::<3>)
        .named("NodeError")
        .attrs(all)
        .constructs();
    t.item("PassThrough", StreamItem::PassThroughClass as u32)
        .attrs(all);
    t.item("Readable", StreamItem::ReadableClass as u32)
        .attrs(all);
    t.item("addAbortListener", StreamItem::AddAbortListener as u32)
        .attrs(all);
    t.method("aggregateTwoErrors", 2, data::host_aggregate_two_errors)
        .attrs(all);
    old_method(t, "destroyer", 2, destroy::host_destroyer);
    t.item("eos", StreamItem::EosFn as u32).attrs(all);
    old_method(t, "isNodeStream", 1, utils::host_is_node_stream);
    old_method(t, "isReadable", 1, utils::host_is_readable);
    old_method(t, "isReadableFinished", 2, utils::host_is_readable_finished);
    old_method(
        t,
        "isReadableNodeStream",
        2,
        utils::host_is_readable_node_stream,
    );
    old_method(t, "isReadableStream", 1, utils::host_is_readable_stream);
    old_method(t, "isTransformStream", 1, utils::host_is_transform_stream);
    old_method(t, "isWebStream", 1, utils::host_is_web_stream);
    t.method("once", 1, data::host_once).attrs(all);
}

/// Lazily loads `lib/stream_more.js` via `more::host_stream_more` on the first call to
/// `pipeline`, `Readable.from`, or `stream/promises` (until `sr-flows`).
#[inline]
fn ensure_more_record<'s>(cx: &mut Cx<'s>, d: StreamData<'s>) -> JsResult<Local<'s>> {
    let cached = d.item(cx, StreamItem::MoreRecord);
    if cached.is_object() {
        return Ok(cached);
    }
    load_more_record(cx, d)
}

#[cold]
#[inline(never)]
fn load_more_record<'s>(cx: &mut Cx<'s>, d: StreamData<'s>) -> JsResult<Local<'s>> {
    let k = d.object(cx, StreamItem::Keep)?;
    let s = cx.new_object();
    cx.define_host_members(s, stream_more_bridge, d.value())?;
    let more_fn = cx.new_builtin_closure(more::host_stream_more, "more", 1, k);
    let rec = cx.call(more_fn, Local::undefined(), &[s.into()])?;
    d.put(cx, StreamItem::MoreRecord, rec)?;
    Ok(rec)
}

/// Called by `Readable.from(iterable, opts)`.
fn call_more_from<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    iterable: Local<'s>,
    opts: Local<'s>,
) -> JsResult<Local<'s>> {
    let rec = ensure_more_record(cx, d)?;
    let f = read_name(cx, rec, "from")?;
    let readable = d.item(cx, StreamItem::ReadableClass);
    call_method(cx, f, rec, "more.from", &[readable, iterable, opts])
}

fn pipeline_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let rec = ensure_more_record(cx, d)?;
    let f = read_name(cx, rec, "pipeline")?;
    cx.call_args(f, rec, args.rest(0))
}

fn promises_finished_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let rec = ensure_more_record(cx, d)?;
    let f = read_name(cx, rec, "finished")?;
    call_method(cx, f, rec, "more.finished", &[args.get(0), args.get(1)])
}

fn promises_pipeline_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let rec = ensure_more_record(cx, d)?;
    let f = read_name(cx, rec, "pipelinePromise")?;
    cx.call_args(f, rec, args.rest(0))
}

#[cold]
fn stream_promises_table(t: &mut HostTable) {
    t.file(FILE_PROMISES);
    old_method(t, "finished", 2, host_promises_finished);
    old_method(t, "pipeline", 0, host_promises_pipeline);
}

stream_old_members! {
    stream_pipe = pipe_body;
    stream_event_names = event_names_body;
    host_uint8_array_to_buffer = uint8_array_to_buffer_body;
    host_pipeline = pipeline_body;
    host_promises_finished = promises_finished_body;
    host_promises_pipeline = promises_pipeline_body;
}

// ---- Stream static members & custom promisify getters ------------------------------------------

#[inline]
fn ensure_promises_obj<'s>(cx: &mut Cx<'s>, d: StreamData<'s>) -> JsResult<Local<'s>> {
    let v = d.item(cx, StreamItem::PromisesObj);
    if v.is_object() {
        return Ok(v);
    }
    make_promises_obj(cx, d)
}

#[cold]
#[inline(never)]
fn make_promises_obj<'s>(cx: &mut Cx<'s>, d: StreamData<'s>) -> JsResult<Local<'s>> {
    let promises = cx.new_object();
    cx.define_host_members(promises, stream_promises_table, d.value())?;
    d.put(cx, StreamItem::PromisesObj, promises.into())?;
    Ok(promises.into())
}

fn get_stream_promises<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    ensure_promises_obj(cx, d)
}

fn get_promisify_finished<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let promises = ensure_promises_obj(cx, d)?;
    read_name(cx, promises, "finished")
}

fn get_promisify_pipeline<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let promises = ensure_promises_obj(cx, d)?;
    read_name(cx, promises, "pipeline")
}

#[cold]
fn custom_promisify_finished(t: &mut HostTable) {
    t.file(FILE_STREAM);
    t.getter(
        HostKey::Item(StreamItem::KCustomPromisify as u32),
        get_promisify_finished,
    )
    .named("get")
    .attrs(PropAttrs {
        writable: false,
        enumerable: true,
        configurable: false,
    });
}

#[cold]
fn custom_promisify_pipeline(t: &mut HostTable) {
    t.file(FILE_STREAM);
    t.getter(
        HostKey::Item(StreamItem::KCustomPromisify as u32),
        get_promisify_pipeline,
    )
    .named("get")
    .attrs(PropAttrs {
        writable: false,
        enumerable: true,
        configurable: false,
    });
}

/// Static properties of `Stream` in exact Node.js v24.22.1 own-key order.
#[cold]
fn stream_statics(t: &mut HostTable) {
    t.file(FILE_STREAM);
    let all = PropAttrs::ALL;
    old_method(t, "isDestroyed", 1, utils::host_is_destroyed);
    old_method(t, "isDisturbed", 1, utils::host_is_disturbed);
    old_method(t, "isErrored", 1, utils::host_is_errored);
    old_method(t, "isReadable", 1, utils::host_is_readable);
    old_method(t, "isWritable", 1, utils::host_is_writable);
    t.item("Readable", StreamItem::ReadableClass as u32)
        .attrs(all);
    t.item("Writable", StreamItem::WritableClass as u32)
        .attrs(all);
    t.item("Duplex", StreamItem::DuplexClass as u32).attrs(all);
    t.item("Transform", StreamItem::TransformClass as u32)
        .attrs(all);
    t.item("PassThrough", StreamItem::PassThroughClass as u32)
        .attrs(all);
    t.item("pipeline", StreamItem::PipelineFn as u32).attrs(all);
    old_method(t, "addAbortSignal", 2, utils::host_add_abort_signal);
    t.item("finished", StreamItem::EosFn as u32).attrs(all);
    t.method("destroy", 2, destroy::host_destroyer)
        .named("destroyer")
        .attrs(all)
        .constructs();
    old_method(t, "setDefaultHighWaterMark", 2, state::host_set_default_hwm);
    old_method(t, "getDefaultHighWaterMark", 1, state::host_get_default_hwm);
    t.getter("promises", get_stream_promises)
        .named("get")
        .attrs(PropAttrs {
            writable: false,
            enumerable: true,
            configurable: true,
        });
    t.item("Stream", StreamItem::StreamClass as u32).attrs(all);
    t.item("_isArrayBufferView", StreamItem::IsArrayBufferView as u32)
        .attrs(all);
    t.item("_isUint8Array", StreamItem::IsUint8Array as u32)
        .attrs(all);
    t.item("_uint8ArrayToBuffer", StreamItem::Uint8ArrayToBuffer as u32)
        .attrs(all);
}

#[cold]
fn stream_helper_fns(t: &mut HostTable) {
    t.file(FILE_STREAM);
    old_method(t, "eos", 3, eos::host_eos);
    old_method(t, "_uint8ArrayToBuffer", 1, host_uint8_array_to_buffer);
    old_method(t, "undestroy", 0, destroy::host_undestroy);
    old_method(t, "pipeline", 0, host_pipeline);
}

// ---- StreamData setup & module entry -----------------------------------------------------------

#[cold]
fn init_stream_data<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<StreamData<'s>> {
    let mut items = [Local::undefined(); STREAM_ITEMS];
    let mut set = |item: StreamItem, val: Local<'s>| {
        if let Some(slot) = items.get_mut(item as usize) {
            *slot = val;
        }
    };

    // Unique symbols
    let unique_syms: [(StreamItem, &str); 14] = [
        (StreamItem::KState, "kState"),
        (StreamItem::KOnConstructed, "kOnConstructed"),
        (StreamItem::KDestroy, "kDestroy"),
        (StreamItem::KConstruct, "kConstruct"),
        (StreamItem::KOnFinishedVal, "kOnFinishedValue"),
        (StreamItem::KErroredVal, "kErroredValue"),
        (StreamItem::KDefaultEncodingVal, "kDefaultEncodingValue"),
        (StreamItem::KWriteCbVal, "kWriteCbValue"),
        (
            StreamItem::KAfterWriteTickInfoVal,
            "kAfterWriteTickInfoValue",
        ),
        (StreamItem::KBufferedVal, "kBufferedValue"),
        (StreamItem::KFastFile, "kFastFile"),
        (StreamItem::KDecoderVal, "kDecoderValue"),
        (StreamItem::KEncodingVal, "kEncodingValue"),
        (StreamItem::KCallback, "kCallback"),
    ];
    for (item, desc) in unique_syms {
        let s = cx.new_string(desc)?;
        let sym = cx.new_symbol(s)?;
        set(item, sym.into());
    }

    // Global Symbol.for symbols
    let global_syms: [(StreamItem, &str); 9] = [
        (StreamItem::KRejection, "nodejs.rejection"),
        (StreamItem::KIsDestroyed, "nodejs.stream.destroyed"),
        (StreamItem::KIsErrored, "nodejs.stream.errored"),
        (StreamItem::KIsReadable, "nodejs.stream.readable"),
        (StreamItem::KIsWritable, "nodejs.stream.writable"),
        (StreamItem::KIsDisturbed, "nodejs.stream.disturbed"),
        (
            StreamItem::KIsClosedPromise,
            "nodejs.webstream.isClosedPromise",
        ),
        (
            StreamItem::KControllerErrorFunction,
            "nodejs.webstream.controllerErrorFunction",
        ),
        (StreamItem::KCustomPromisify, "nodejs.util.promisify.custom"),
    ];
    for (item, desc) in global_syms {
        let s = cx.new_string(desc)?;
        let sym = cx.symbol_for(s)?;
        set(item, sym.into());
    }

    // Interned string keys
    let keys: [(StreamItem, &str); 108] = [
        (StreamItem::KeyWritableState, "_writableState"),
        (StreamItem::KeyReadableState, "_readableState"),
        (StreamItem::KeyHighWaterMark, "highWaterMark"),
        (StreamItem::KeyLength, "length"),
        (StreamItem::KeyCorked, "corked"),
        (StreamItem::KeyOnwrite, "onwrite"),
        (StreamItem::KeyWritelen, "writelen"),
        (StreamItem::KeyBufferedIndex, "bufferedIndex"),
        (StreamItem::KeyPendingcb, "pendingcb"),
        (StreamItem::KeyBuffer, "buffer"),
        (StreamItem::KeyBufferIndex, "bufferIndex"),
        (StreamItem::KeyPipes, "pipes"),
        (StreamItem::KeyAwaitDrainWriters, "awaitDrainWriters"),
        (StreamItem::KeyEvents, "_events"),
        (StreamItem::KeyUnderWrite, "_write"),
        (StreamItem::KeyUnderWritev, "_writev"),
        (StreamItem::KeyUnderFinal, "_final"),
        (StreamItem::KeyUnderDestroy, "_destroy"),
        (StreamItem::KeyUnderConstruct, "_construct"),
        (StreamItem::KeyEmit, "emit"),
        (StreamItem::KeyOn, "on"),
        (StreamItem::KeyOnce, "once"),
        (StreamItem::KeyRemoveListener, "removeListener"),
        (StreamItem::KeyListenerCount, "listenerCount"),
        (StreamItem::KeyNextTick, "nextTick"),
        (StreamItem::KeyPrototype, "prototype"),
        (StreamItem::KeyDestroy, "destroy"),
        (StreamItem::KeyUncork, "uncork"),
        (StreamItem::KeyCount, "count"),
        (StreamItem::KeyCb, "cb"),
        (StreamItem::KeyStream, "stream"),
        (StreamItem::KeyState, "state"),
        (StreamItem::KeyChunk, "chunk"),
        (StreamItem::KeyEncoding, "encoding"),
        (StreamItem::KeyCallback, "callback"),
        (StreamItem::KeyFile, "file"),
        (StreamItem::KeyOwn, "own"),
        (StreamItem::KeyTick, "tick"),
        (StreamItem::KeyWrite, "write"),
        (StreamItem::KeyIsEncoding, "isEncoding"),
        (StreamItem::KeyFrom, "from"),
        (StreamItem::KeyIsArrayBufferView, "_isArrayBufferView"),
        (StreamItem::KeyUint8ArrayToBuffer, "_uint8ArrayToBuffer"),
        (StreamItem::KeyErrored, "errored"),
        (StreamItem::KeyDestroyed, "destroyed"),
        (StreamItem::KeyWritable, "writable"),
        (StreamItem::KeyReadable, "readable"),
        (StreamItem::KeyDefaultEncoding, "defaultEncoding"),
        (StreamItem::KeyDecodeStrings, "decodeStrings"),
        (StreamItem::KeyPush, "push"),
        (StreamItem::KeyWritecb, "writecb"),
        (StreamItem::KeyBuffered, "buffered"),
        (StreamItem::KeyEnded, "ended"),
        (StreamItem::KeyEndEmitted, "endEmitted"),
        (StreamItem::KeyFinished, "finished"),
        (StreamItem::KeyAutoDestroy, "autoDestroy"),
        (StreamItem::KeyEmitClose, "emitClose"),
        (StreamItem::KeyClosed, "closed"),
        (StreamItem::KeyErrorEmitted, "errorEmitted"),
        (StreamItem::KeyReadableHwm, "readableHighWaterMark"),
        (StreamItem::KeyWritableHwm, "writableHighWaterMark"),
        (StreamItem::KeyObjectMode, "objectMode"),
        (StreamItem::KeyReadableObjectMode, "readableObjectMode"),
        (StreamItem::KeyWritableObjectMode, "writableObjectMode"),
        (StreamItem::KeyClose, "close"),
        (StreamItem::KeyError, "error"),
        (StreamItem::KeyPrefinish, "prefinish"),
        (StreamItem::KeyFinish, "finish"),
        (StreamItem::KeyDrain, "drain"),
        (StreamItem::KeyUtf8, "utf8"),
        (StreamItem::KeyUnderRead, "_read"),
        (StreamItem::KeyRead, "read"),
        (StreamItem::KeyResume, "resume"),
        (StreamItem::KeyPause, "pause"),
        (StreamItem::KeyData, "data"),
        (StreamItem::KeyEnd, "end"),
        (StreamItem::KeyUnpipe, "unpipe"),
        (StreamItem::KeyPipe, "pipe"),
        (StreamItem::KeyRemoveAllListeners, "removeAllListeners"),
        (StreamItem::KeyHasUnpiped, "hasUnpiped"),
        (StreamItem::KeyAllocUnsafe, "allocUnsafe"),
        (StreamItem::KeySet, "set"),
        (StreamItem::KeySlice, "slice"),
        (StreamItem::KeyUnshift, "unshift"),
        (StreamItem::KeySplice, "splice"),
        (StreamItem::KeyAllowHalfOpen, "allowHalfOpen"),
        (StreamItem::KeyWritableEnded, "writableEnded"),
        (StreamItem::KeyWritableNeedDrain, "writableNeedDrain"),
        (StreamItem::KeyReadableEnded, "readableEnded"),
        (StreamItem::KeyFlowing, "flowing"),
        (StreamItem::KeyDecoder, "decoder"),
        (StreamItem::KeyNeedDrain, "needDrain"),
        (StreamItem::KeyConstruct, "construct"),
        (StreamItem::KeySignal, "signal"),
        (StreamItem::KeyMaxListeners, "_maxListeners"),
        (StreamItem::KeyCaptureRejections, "captureRejections"),
        (StreamItem::KeyCall, "call"),
        (StreamItem::KeyApply, "apply"),
        (StreamItem::KeyWritev, "writev"),
        (StreamItem::KeyFinal, "final"),
        (StreamItem::KeyTransform, "transform"),
        (StreamItem::KeyFlush, "flush"),
        (StreamItem::KeyUnderTransform, "_transform"),
        (StreamItem::KeyUnderFlush, "_flush"),
        (StreamItem::KeyNewListener, "newListener"),
        (StreamItem::KeyReadableStateCtor, "ReadableState"),
        (StreamItem::KeyWritableStateCtor, "WritableState"),
        (StreamItem::KeyDecode, "decode"),
    ];
    for (item, name) in keys {
        set(item, cx.key(name).into());
    }
    set(StreamItem::KeyBufferStr, cx.key("buffer").into());
    set(StreamItem::KeyEmptyStr, cx.new_string("")?.into());

    // External modules & intrinsics (`node:buffer`, `TextDecoder`, `kEmptyObject`, `PromisesObj`,
    // templates, and nextTick closures are initialized lazily on first use to keep `require('stream')`
    // fast).
    set(StreamItem::Keep, k.into());
    let ee = get(cx, k, "node:events")?;
    set(StreamItem::EventEmitter, ee);
    let ee_proto = cx.get_v(ee, "prototype")?;
    set(StreamItem::EeProto, ee_proto);
    if let Some((shape_mode, k_capture)) = super::events::stream_symbols(cx, ee) {
        set(StreamItem::KShapeMode, shape_mode.into());
        set(StreamItem::KCapture, k_capture.into());
    }
    set(
        StreamItem::AddAbortListener,
        cx.get_v(ee, "addAbortListener")?,
    );

    // If `node:buffer` was already loaded before `require('node:stream')`, capture its export
    // eagerly (matching Node's import-time `const { Buffer } = require('buffer')` at 0 load cost).
    // Otherwise `data::load_buffer` loads it lazily and reads the pristine internal `ep9:buffer`
    // record if user code later mutates `require('node:buffer').Buffer`.
    if let Some(buf_mod) = keep::mods_get(cx, k, "node:buffer")? {
        let buf_ctor = cx.get_v(buf_mod, "Buffer")?;
        let species = cx.well_known_symbol(WellKnownSymbol::SPECIES);
        let fast_buf = cx.get_v(buf_ctor, species)?;
        set(StreamItem::BufferCtor, buf_ctor);
        set(StreamItem::FastBuffer, fast_buf);
        set(StreamItem::BufferLoaded, Local::boolean(true));
    }

    let proc = get(cx, k, "node:process")?;
    set(StreamItem::Process, proc);

    let types = get(cx, k, "node:util/types")?;
    set(
        StreamItem::IsArrayBufferView,
        cx.get_v(types, "isArrayBufferView")?,
    );
    set(StreamItem::IsUint8Array, cx.get_v(types, "isUint8Array")?);

    let fn_proto = cx.intrinsic(IntrinsicId::FunctionPrototype);
    let has_inst_sym = cx.well_known_symbol(WellKnownSymbol::HAS_INSTANCE);
    set(StreamItem::SymHasInstance, has_inst_sym.into());
    set(StreamItem::FnHasInstance, cx.get_v(fn_proto, has_inst_sym)?);

    // Default HWM values
    let default_bytes = if cfg!(windows) { 16 * 1024 } else { 64 * 1024 };
    set(StreamItem::DefaultHwmBytes, Local::int32(default_bytes));
    set(StreamItem::DefaultHwmObject, Local::int32(16));
    set(StreamItem::NullSlot, Local::null());

    // Allocate the entire `StreamData` record in one dense allocation.
    let d = StreamData::create_from(cx, &items);

    // Only `NopFn` is eager (checked on every `write`); all other nextTick callbacks are lazy.
    let nop_fn = cx.new_builtin_closure(data::nop_fn, "", 0, d.array());
    d.put(cx, StreamItem::NopFn, nop_fn.into())?;

    // Constructible helper functions stored in StreamData
    let helpers = cx.new_object();
    cx.define_host_members(helpers, stream_helper_fns, d.value())?;
    for (item, name) in [
        (StreamItem::EosFn, "eos"),
        (StreamItem::Uint8ArrayToBuffer, "_uint8ArrayToBuffer"),
        (StreamItem::UndestroyFn, "undestroy"),
        (StreamItem::PipelineFn, "pipeline"),
    ] {
        let v = cx.get(helpers, name)?;
        d.put(cx, item, v)?;
    }

    Ok(d)
}

/// Makes `node:stream` and `node:stream/consumers`; gives the exports of `name`.
pub(crate) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, name: &str) -> JsResult<Local<'s>> {
    let d = init_stream_data(cx, k)?;

    // Build legacy Stream inheriting from EventEmitter
    let Some(ee_fn) = d.item(cx, StreamItem::EventEmitter).as_function() else {
        return Err(cx.throw_type_error("ep9_rt: EventEmitter is not a function"));
    };
    let stream_fn = cx.new_host_class(stream_class, d.value(), Some(ee_fn))?;
    let stream_proto = cx.get(stream_fn, "prototype")?;
    d.put(cx, StreamItem::StreamClass, stream_fn.into())?;
    d.put(cx, StreamItem::StreamProto, stream_proto)?;

    // Build WritableState, ReadableState, Writable, fastWrites, Readable
    state::make_writable_state(cx, d)?;
    state::make_readable_state(cx, d)?;
    writable::make_writable(cx, d, stream_fn)?;
    let fast_writes = writable::make_fast_writes(cx, d)?;
    readable::make_readable(cx, d, stream_fn)?;

    // Build Duplex -> Transform -> PassThrough
    let Some(readable_fn) = d.item(cx, StreamItem::ReadableClass).as_function() else {
        return Err(cx.throw_type_error("ep9_rt: Readable is not a function"));
    };
    let duplex_fn = duplex::make_duplex(cx, d, readable_fn)?;
    let transform_fn = duplex::make_transform(cx, d, duplex_fn)?;
    let _passthrough_fn = duplex::make_passthrough(cx, d, transform_fn)?;

    // Define Stream static properties in exact Node.js v24.22.1 own-key order
    cx.define_host_members(stream_fn, stream_statics, d.value())?;

    // Attach [Symbol.for('nodejs.util.promisify.custom')] getters to pipeline & finished
    if let Some(eos_obj) = d.item(cx, StreamItem::EosFn).as_object() {
        cx.define_host_members(eos_obj, custom_promisify_finished, d.value())?;
    }
    if let Some(pipe_obj) = d.item(cx, StreamItem::PipelineFn).as_object() {
        cx.define_host_members(pipe_obj, custom_promisify_pipeline, d.value())?;
    }

    let consumers = consumers::make_consumers(cx, d)?;

    keep::mods_set(cx, k, FAST, fast_writes)?;
    keep::mods_set(cx, k, "node:stream", stream_fn.into())?;
    keep::mods_set(cx, k, CONSUMERS, consumers.into())?;
    Ok(if name == CONSUMERS {
        consumers.into()
    } else {
        stream_fn.into()
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::sync::{Arc, Mutex, PoisonError};

    use ep9_vm::{Args, Cx, JsResult, Local};

    use crate::options::{ClockKind, Entry, EntryKind, RuntimeOptions, Stdio};
    use crate::runtime::Runtime;

    fn host_set_fast_paths<'s>(
        cx: &mut Cx<'s>,
        _this: Local<'s>,
        args: Args<'s>,
        _nt: Local<'s>,
    ) -> JsResult<Local<'s>> {
        let on = cx.to_boolean(args.get(0));
        cx.set_human_fast_paths(on);
        Ok(Local::undefined())
    }

    fn run_stream_with_fast_paths(code: &str, fast: bool) -> (String, u8) {
        let buf: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
        let opts = RuntimeOptions {
            entry: Entry::Eval {
                code: code.to_owned(),
                kind: EntryKind::Auto,
            },
            stdio: Stdio::Capture(Arc::clone(&buf)),
            clock: ClockKind::Test,
            ..RuntimeOptions::default()
        };
        let mut rt = Runtime::new(opts).expect("runtime");
        let defined = rt.isolate().with_cx(|cx| {
            let g = cx.global();
            let f = cx.new_builtin_closure(
                host_set_fast_paths,
                "__setFastPaths",
                1,
                Local::undefined(),
            );
            cx.put(g, "__setFastPaths", f)?;
            cx.put(g, "__fastFlag", Local::boolean(fast))?;
            Ok(())
        });
        assert!(defined.is_ok());
        let status = rt.run_main();
        let reset = rt.isolate().with_cx(|cx| {
            cx.set_human_fast_paths(true);
            Ok(())
        });
        assert!(reset.is_ok());
        let out = String::from_utf8_lossy(&buf.lock().unwrap_or_else(PoisonError::into_inner))
            .into_owned();
        (out, status)
    }

    #[test]
    fn stream_matches_with_human_fast_paths_off() {
        let code = r#"
// Pre-load sibling modules whose own init/pool paths use unchecked set_dense_item (node:events,
// node:buffer) and pre-allocate chunk Buffers before disabling human fast paths so this test
// isolates node:stream's own initialization and runtime paths.
const events = require('node:events');
const { Buffer } = require('node:buffer');
require('node:util/types');
require('node:string_decoder');
{
  const warmAc = new AbortController();
  const d = events.addAbortListener(warmAc.signal, () => {});
  d[Symbol.dispose]();
}
const bufA = Buffer.from('a');
const bufB = Buffer.from('b');
const bufC = Buffer.from('c');
const bufHello = Buffer.from('hello');
const bufWorld = Buffer.from('world');
const bufEuro = Buffer.from('€');
globalThis.__setFastPaths(globalThis.__fastFlag);

const Stream = require('node:stream');
const consumers = require('node:stream/consumers');
const promises = require('node:stream/promises');
const {
  Writable, Readable, Duplex, Transform, PassThrough,
  finished, pipeline, setDefaultHighWaterMark, getDefaultHighWaterMark,
} = Stream;
const { WritableState } = Writable;
const { ReadableState } = Readable;

const out = [];
const prevBytes = getDefaultHighWaterMark(false);
setDefaultHighWaterMark(false, 4096);
out.push('hwm:' + getDefaultHighWaterMark(false));
setDefaultHighWaterMark(false, prevBytes);

// Writable write / cork / uncork / writev / construct / end / finished
const seen = [];
const w = new Writable({
  construct(cb) { seen.push('construct'); setImmediate(cb); },
  write(chunk, _e, cb) { seen.push('w:' + chunk.toString()); cb(); },
  writev(chunks, cb) { seen.push('wv:' + chunks.map((c) => c.chunk.toString()).join('+')); cb(); },
});
finished(w, (err) => {
  out.push('fin:' + (err ? err.code : 'ok'));
  out.push('seen:' + seen.join(','));
});
w.cork();
w.write(bufA);
w.write(bufB);
w.uncork();
w.end(bufC, () => out.push('end-cb'));

// destroy + finished(signal)
const ac = new AbortController();
const wd = new Writable({ write(_c, _e, cb) { cb(); } });
finished(wd, { signal: ac.signal }, (err) => out.push('abort:' + (err && err.code)));
ac.abort('stop');
wd.destroy();

// Legacy Stream.pipe + eventNames
const src = new Stream();
const dst = new Stream();
dst.writable = true;
const piped = [];
dst.write = (c) => { piped.push(c); return true; };
dst.end = () => piped.push('END');
src.pipe(dst);
src.emit('data', 'p1');
src.emit('end');
out.push('pipe:' + piped.join(','));
out.push('ev:' + src.eventNames().join(','));

// Direct WritableState / ReadableState
const ws = new WritableState({ highWaterMark: 128 }, {}, false);
const rs = new ReadableState({ objectMode: true }, {}, false);
out.push('states:' + ws.highWaterMark + ',' + rs.highWaterMark);

// Readable fast-path vs slow-path shape parity (ownKeys & descriptors)
const rFastRead = new Readable({ read() {}, objectMode: true, highWaterMark: 4 });
const rFastBare = new Readable();
out.push('rkeys:' + Reflect.ownKeys(rFastRead).map(String).join(',') + ';' + Reflect.ownKeys(rFastBare).map(String).join(','));

// Duplex / Transform / PassThrough fast-path vs slow-path shape parity
const dFast = new Duplex();
const tFast = new Transform();
const ptFast = new PassThrough();
out.push('dkeys:' + Reflect.ownKeys(dFast).map(String).join(',')
  + ';' + Reflect.ownKeys(tFast).map(String).join(',')
  + ';' + Reflect.ownKeys(ptFast).map(String).join(','));
out.push('ddest:' + dFast.destroyed + ',' + tFast.destroyed + ',' + ptFast.destroyed);

// Duplex construct + readable/writable false + allowHalfOpen
const dCon = new Duplex({
  allowHalfOpen: false,
  construct(cb) { seen.push('d-construct'); setImmediate(cb); },
  read() {},
  write(c, _e, cb) { this.push(c); cb(); },
});
const dGot = [];
dCon.on('data', (c) => dGot.push(c.toString()));
dCon.write(bufA);
dCon.end(() => { dCon.push(null); out.push('dcon:' + dGot.join(',') + ':' + dCon.allowHalfOpen); });

// Transform with flush + backpressure + readableHighWaterMark: 0
const tZero = new Transform({ readableHighWaterMark: 0 });
out.push('tzero:' + tZero.readableHighWaterMark + ',' + tZero.writableHighWaterMark);
const tf = new Transform({
  objectMode: true,
  highWaterMark: 1,
  transform(c, _e, cb) { cb(null, c.toUpperCase()); },
  flush(cb) { cb(null, 'END'); },
});
const tfGot = [];
tf.write('x');
tf.write('y');
tf.end();
let ch;
while ((ch = tf.read()) !== null) tfGot.push(ch);
tf.on('end', () => out.push('tf:' + tfGot.join(',')));

// PassThrough write + end + read
const pt = new PassThrough();
const ptGot = [];
pt.on('data', (c) => ptGot.push(c.toString()));
pt.on('end', () => out.push('pt:' + ptGot.join(',')));
pt.write(bufHello);
pt.end(bufWorld);

// Readable push / unshift / read / setEncoding / pipe / unpipe / wrap / asyncIterator / asyncDispose
const r1 = new Readable({
  construct(cb) { seen.push('r-construct'); setImmediate(cb); },
  read() {},
});
r1.push(bufWorld);
r1.unshift(bufHello);
r1.setEncoding('utf8');
out.push('r1:' + r1.read(5) + '+' + r1.read());
r1.push(null);

const r2 = new Readable({ objectMode: true, read() {} });
const w2Out = [];
const w2 = new Writable({ objectMode: true, write(c, _e, cb) { w2Out.push(c); cb(); } });
r2.pipe(w2);
r2.push('x');
r2.push('y');
r2.push(null);
w2.on('finish', () => out.push('rpipe:' + w2Out.join(',')));

const legacySrc = new events.EventEmitter();
const wrapped = new Readable({ objectMode: true }).wrap(legacySrc);
const wrapOut = [];
wrapped.on('data', (c) => wrapOut.push(c));
wrapped.on('end', () => out.push('rwrap:' + wrapOut.join(',')));
legacySrc.emit('data', 'w1');
legacySrc.emit('end');

const rIter = new Readable({ objectMode: true, read() {} });
rIter.push('i1');
rIter.push('i2');
rIter.push(null);
(async () => {
  const got = [];
  for await (const ch of rIter) got.push(ch);
  out.push('riter:' + got.join(','));
  const rDisp = new Readable({ read() {} });
  await rDisp[Symbol.asyncDispose]();
  out.push('rdisp:' + rDisp.destroyed);

  // consumers.text with split multibyte UTF-8 + string chunk
  const ptText = new PassThrough();
  ptText.write(bufEuro.subarray(0, 1));
  ptText.write(bufEuro.subarray(1, 3));
  ptText.end(bufA);
  const txt = await consumers.text(ptText);
  out.push('ctext:' + txt);

  // Readable.from + pipeline + stream/promises.{finished, pipeline}.
  // Provide an explicit abort reason when pipeline's cleanup calls `ac.abort()` with no arg so
  // this test isolates `node:stream` from `clone/domexception.rs`'s `runs_host` check under
  // `set_human_fast_paths(false)`.
  const origAbort = AbortController.prototype.abort;
  AbortController.prototype.abort = function (r) {
    return origAbort.call(this, r === undefined ? new Error('aborted') : r);
  };
  try {
    const fromR = Readable.from(['f1', 'f2']);
    const pipeOut = [];
    await promises.pipeline(
      fromR,
      new Transform({ objectMode: true, transform(c, _e, cb) { cb(null, c + '!'); } }),
      new Writable({ objectMode: true, write(c, _e, cb) { pipeOut.push(c); cb(); } }),
    );
    out.push('ppipe:' + pipeOut.join(','));

    const finPt = new PassThrough();
    const finP = promises.finished(finPt);
    finPt.resume();
    finPt.end(bufB);
    await finP;
    out.push('pfin:ok');

    const cbPipeOut = [];
    await new Promise((res, rej) => {
      pipeline(
        Readable.from(['k1']),
        new Writable({ objectMode: true, write(c, _e, cb) { cbPipeOut.push(c); cb(); } }),
        (err) => (err ? rej(err) : res()),
      );
    });
    out.push('cbpipe:' + cbPipeOut.join(','));
  } finally {
    AbortController.prototype.abort = origAbort;
  }
})();

setTimeout(() => console.log(out.join('|')), 50);
"#;
        let (out_on, status_on) = run_stream_with_fast_paths(code, true);
        let (out_off, status_off) = run_stream_with_fast_paths(code, false);
        assert_eq!(status_on, 0, "fast=true failed: {out_on}");
        assert_eq!(status_off, 0, "fast=false failed: {out_off}");
        assert_eq!(out_off, out_on);
        assert!(out_off.contains("hwm:4096"), "unexpected output: {out_off}");
        assert!(out_off.contains("fin:ok"), "unexpected output: {out_off}");
        assert!(
            out_off.contains("abort:ABORT_ERR"),
            "unexpected output: {out_off}"
        );
        assert!(
            out_off.contains("pipe:p1,END"),
            "unexpected output: {out_off}"
        );
        assert!(
            out_off.contains("r1:hello+world"),
            "unexpected output: {out_off}"
        );
        assert!(
            out_off.contains("rpipe:x,y"),
            "unexpected output: {out_off}"
        );
        assert!(out_off.contains("rwrap:w1"), "unexpected output: {out_off}");
        assert!(
            out_off.contains("riter:i1,i2"),
            "unexpected output: {out_off}"
        );
        assert!(
            out_off.contains("rdisp:true"),
            "unexpected output: {out_off}"
        );
        assert!(
            out_off.contains("tzero:0,0"),
            "unexpected output: {out_off}"
        );
        assert!(
            out_off.contains("tf:X,Y,END"),
            "unexpected output: {out_off}"
        );
        assert!(
            out_off.contains("pt:hello,world"),
            "unexpected output: {out_off}"
        );
        assert!(out_off.contains("ctext:€a"), "unexpected output: {out_off}");
        assert!(
            out_off.contains("ppipe:f1!,f2!"),
            "unexpected output: {out_off}"
        );
        assert!(out_off.contains("pfin:ok"), "unexpected output: {out_off}");
        assert!(
            out_off.contains("cbpipe:k1"),
            "unexpected output: {out_off}"
        );
    }

    #[test]
    fn stream_respects_pre_import_hooks_and_buffer_record() {
        // 1. Verify internal `ep9:buffer` record slot invariants (`CTOR = 3`, `FAST = 6`).
        {
            let cap: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
            let mut rt = Runtime::new(RuntimeOptions {
                entry: Entry::Eval {
                    code: String::new(),
                    kind: EntryKind::Auto,
                },
                stdio: Stdio::Capture(cap),
                clock: ClockKind::Test,
                ..RuntimeOptions::default()
            })
            .expect("runtime");
            let checked = rt.isolate().with_cx(|cx| {
                let k = crate::keep::of_global(cx)?;
                let buf_mod = super::get(cx, k, "node:buffer")?;
                let buf_ctor = cx.get_v(buf_mod, "Buffer")?;
                let species = cx.well_known_symbol(ep9_vm::WellKnownSymbol::SPECIES);
                let fast_buf = cx.get_v(buf_ctor, species)?;
                let rec = crate::keep::mods_get(cx, k, crate::node::buffer::RECORD)?
                    .and_then(|v| v.as_object())
                    .expect("ep9:buffer record");
                let slot_ctor = cx.get_index(rec, super::data::BUFFER_RECORD_CTOR_SLOT)?;
                let slot_fast = cx.get_index(rec, super::data::BUFFER_RECORD_FAST_SLOT)?;
                assert!(slot_ctor.is_same_bits(&buf_ctor));
                assert!(slot_fast.is_same_bits(&fast_buf));
                Ok(())
            });
            assert!(checked.is_ok());
        }

        // 2. Temporary `require('node:buffer').Buffer` replacement AFTER `require('node:stream')`
        //    must not corrupt the first or later writes (matches Node 24.22.1).
        let buf_after = r#"
require('node:events');
globalThis.__setFastPaths(globalThis.__fastFlag);
const stream = require('node:stream');
globalThis.__setFastPaths(true);
const bufMod = require('node:buffer');
const origBuf = bufMod.Buffer;
const fakeBuf = origBuf.from('FAKE');
globalThis.__setFastPaths(globalThis.__fastFlag);
let fakeCalls = 0;
bufMod.Buffer = {
  from(...a) { fakeCalls++; return fakeBuf; },
  isEncoding: origBuf.isEncoding,
  [Symbol.species]: origBuf[Symbol.species],
};
const chunks = [];
const w = new stream.Writable({ write(c, _e, cb) { chunks.push(c.toString()); cb(); } });
w.write('hello');
bufMod.Buffer = origBuf;
w.write('world');
console.log('buf-after:' + fakeCalls + ':' + chunks.join(','));
"#;
        for fast in [true, false] {
            let (out, st) = run_stream_with_fast_paths(buf_after, fast);
            assert_eq!(st, 0, "buf_after fast={fast} failed: {out}");
            assert_eq!(out.trim(), "buf-after:0:hello,world");
        }

        // 3. `require('node:buffer').Buffer` replacement BEFORE `require('node:stream')` is
        //    captured at import time and remains stable across Uint8Array conversion even when
        //    `Buffer[Symbol.species]` is `undefined` (matches Node 24.22.1).
        let buf_before = r#"
require('node:events');
const bufMod = require('node:buffer');
const origBuf = bufMod.Buffer;
const fakeBuf = origBuf.from('FAKE');
let fakeCalls = 0;
bufMod.Buffer = {
  from(...a) { fakeCalls++; return fakeBuf; },
  isEncoding: origBuf.isEncoding,
};
globalThis.__setFastPaths(globalThis.__fastFlag);
const stream = require('node:stream');
const chunks = [];
const w = new stream.Writable({ write(c, _e, cb) { chunks.push(c.toString()); cb(); } });
w.write('hello');
let u8Err = null;
try { w.write(new Uint8Array([65])); } catch (e) { u8Err = e.name; }
bufMod.Buffer = origBuf;
w.write('world');
console.log('buf-before:' + fakeCalls + ':' + u8Err + ':' + chunks.join(','));
"#;
        for fast in [true, false] {
            let (out, st) = run_stream_with_fast_paths(buf_before, fast);
            assert_eq!(st, 0, "buf_before fast={fast} failed: {out}");
            assert_eq!(out.trim(), "buf-before:2:TypeError:FAKE,FAKE");
        }

        // 4. `process.nextTick` wrapper installed BEFORE `require('node:stream')` controls
        //    callback delivery (write completion and close do not bypass the scheduler).
        let nt_pre = r#"
require('node:events');
const { Buffer } = require('node:buffer');
const chunkX = Buffer.from('x');
const origNT = process.nextTick;
const held = [];
process.nextTick = function (fn, ...args) { held.push([fn, args]); };
globalThis.__setFastPaths(globalThis.__fastFlag);
const { Writable } = require('node:stream');
const log = [];
const w = new Writable({ write(_c, _e, cb) { log.push('w'); cb(); } });
w.on('finish', () => log.push('finish'));
w.on('close', () => log.push('close'));
w.end(chunkX, () => log.push('end-cb'));
const beforeFlush = log.join(',') + '|held=' + held.length;
while (held.length) {
  const [fn, args] = held.shift();
  fn(...args);
}
process.nextTick = origNT;
console.log(beforeFlush + '->' + log.join(','));
"#;
        for fast in [true, false] {
            let (out, st) = run_stream_with_fast_paths(nt_pre, fast);
            assert_eq!(st, 0, "nt_pre fast={fast} failed: {out}");
            assert!(
                out.trim().starts_with("w|held=")
                    && out.trim().ends_with("->w,end-cb,finish,close"),
                "nt_pre fast={fast} unexpected: {out}"
            );
        }

        // 5. `EventEmitter.prototype.{emit,on,listenerCount}` wrappers installed BEFORE
        //    `require('node:stream')` observe `finish`/`close` with empty listener slots,
        //    `PassThrough` constructor's `on('prefinish')`, and `Readable.on('data')`'s
        //    `listenerCount('readable')`.
        let ee_pre = r#"
const EE = require('node:events');
const { Buffer } = require('node:buffer');
const chunkA = Buffer.from('a');
const origEmit = EE.prototype.emit;
const origOn = EE.prototype.on;
const origLC = EE.prototype.listenerCount;
const seen = [];
EE.prototype.emit = function (ev, ...a) {
  seen.push('emit:' + String(ev));
  return origEmit.call(this, ev, ...a);
};
EE.prototype.on = function (ev, fn) {
  seen.push('on:' + String(ev));
  return origOn.call(this, ev, fn);
};
EE.prototype.listenerCount = function (ev) {
  seen.push('lc:' + String(ev));
  return origLC.call(this, ev);
};
globalThis.__setFastPaths(globalThis.__fastFlag);
const { Writable, Readable, PassThrough } = require('node:stream');
const w = new Writable({ write(_c, _e, cb) { cb(); } });
w.end(chunkA);
const pt = new PassThrough();
const r = new Readable({ read() {} });
r.on('data', () => {});
setImmediate(() => {
  EE.prototype.emit = origEmit;
  EE.prototype.on = origOn;
  EE.prototype.listenerCount = origLC;
  console.log('ee-pre:' + seen.join(','));
});
"#;
        for fast in [true, false] {
            let (out, st) = run_stream_with_fast_paths(ee_pre, fast);
            assert_eq!(st, 0, "ee_pre fast={fast} failed: {out}");
            let s = out.trim();
            for expected in [
                "emit:prefinish",
                "on:prefinish",
                "on:data",
                "lc:readable",
                "emit:finish",
                "emit:close",
            ] {
                assert!(
                    s.contains(expected),
                    "ee_pre fast={fast} missing {expected}: {s}"
                );
            }
        }

        // 6. Throwing `prefinish` listener on PassThrough, `ReadableState.prototype.readable = false`
        //    in Duplex `finish` listener, masked `Stream.call`, and self-replacing `kCallback`
        //    getter match Node 24.22.1 with fast paths both on and off.
        let teardown = r#"
require('node:events');
const { Buffer } = require('node:buffer');
const chunkHi = Buffer.from('hi');
const chunkX = Buffer.from('x');
const chunkAb = Buffer.from('ab');
globalThis.__setFastPaths(globalThis.__fastFlag);
const Stream = require('node:stream');
const { PassThrough, Duplex, Readable, Transform } = Stream;
const p1 = [];
const pt = new PassThrough();
pt.on('prefinish', () => { p1.push('prefinish'); throw new Error('boom'); });
pt.on('error', (e) => p1.push('err:' + e.message));
pt.on('close', () => p1.push('close'));
pt.end(chunkHi, (e) => p1.push('endcb:' + (e && e.message)));
p1.push('end-returned');

const p2 = [];
const d = new Duplex({ read() {}, write(_c, _e, cb) { cb(); } });
d.on('finish', () => { p2.push('finish'); Readable.ReadableState.prototype.readable = false; });
d.on('close', () => { p2.push('close'); delete Readable.ReadableState.prototype.readable; });
d.end(chunkX);

const origSCall = Stream.call;
let maskedHits = 0;
Transform.call = Function.prototype.call;
Stream.call = function (...a) { maskedHits++; return origSCall.apply(this, a); };
new PassThrough();
delete Transform.call;
Stream.call = origSCall;

const t = new Transform({
  readableHighWaterMark: 1,
  transform(c, _e, cb) { this.push(c); cb(); },
});
const kCb = Object.getOwnPropertySymbols(t).find((s) => String(s).includes('kCallback'));
let cbDone = false;
t.write(chunkAb, () => { cbDone = true; });
const realCb = t[kCb];
let getterRuns = 0;
Object.defineProperty(t, kCb, {
  configurable: true,
  get() {
    getterRuns++;
    Object.defineProperty(this, kCb, { value: realCb, writable: true, enumerable: false, configurable: true });
    return () => {};
  },
});
t.read();

const origTFinal = Transform.prototype._final;
const origTFinalCall = origTFinal.call;
const tfOut = [];
origTFinal.call = function (self, ...a) {
  self.push(chunkX);
  return origTFinalCall.call(this, self, ...a);
};
const tfc = new Transform({
  transform(c, _e, cb) { cb(null, c); },
  flush(cb) { cb(null, chunkAb); },
  final(cb) { setImmediate(cb); },
});
tfc.on('data', (c) => tfOut.push(c.toString()));
tfc.end(chunkHi);
tfc.on('end', () => { delete origTFinal.call; });

setTimeout(() => console.log(
  p1.join(',') + '|' + p2.join(',') + '|masked=' + maskedHits + '|kcb=' + getterRuns + ':' + cbDone + '|tfc=' + tfOut.join(',')
), 40);
"#;
        for fast in [true, false] {
            let (out, st) = run_stream_with_fast_paths(teardown, fast);
            assert_eq!(st, 0, "teardown fast={fast} failed: {out}");
            assert_eq!(
                out.trim(),
                "prefinish,end-returned,err:boom,close,endcb:boom|finish,close|masked=2|kcb=1:true|tfc=hi,x,ab"
            );
        }
    }
}

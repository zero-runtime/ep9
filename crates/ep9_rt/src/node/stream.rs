//! `node:stream`, `node:stream/consumers`, and `node:stream/promises`: Rust implementation of
//! legacy `Stream`, `utils`, `addAbortSignal`, `state`, `WritableState`, `ReadableState`,
//! `destroy`, `finished` (`eos`), `Writable`, `fastWrites`, `Readable` (with lazy TypeScript
//! `lib/stream_iter.ts` for `createAsyncIterator`), `Duplex`, `Transform`, `PassThrough`,
//! `consumers.text` (via `crate::flow`), and `pipeline`, `Readable.from`, and `stream/promises`
//! (`pipeline.rs`, with lazy TypeScript `lib/stream_from.ts` for `fromReadable`) — ports of
//! Node.js v24.22.1 `lib/internal/streams/*`, `lib/stream/consumers.js`, and
//! `lib/stream/promises.js` (MIT: `THIRD-PARTY-LICENSE`).
//!
//! ```text
//!  make ─► StreamData record (data.rs) = closure data of all host functions
//!       ─► Stream (legacy) -> WritableState, ReadableState -> Writable, fastWrites, Readable
//!       ─► Duplex -> Transform -> PassThrough -> consumers.text
//!       ─► pipeline / Readable.from / stream/promises (pipeline.rs + lazy lib/stream_from.ts)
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

mod compose;
mod consumers;
mod data;
mod destroy;
mod duplex;
mod duplexify;
mod eos;
mod operators;
mod pipeline;
mod readable;
mod state;
mod utils;
mod writable;

/// The way for the classes of `node:zlib`, which are below `Transform`.
pub(in crate::node) use duplex::{BELOW_FIELDS, Below, below_fields, is_free_below, new_below};
pub(in crate::node) use writable::are_write_methods;

use ep9_vm::{
    Args, Cx, HostKey, HostTable, IntrinsicId, JsArray, JsObject, JsResult, Local, PropAttrs,
    WellKnownSymbol,
};

use self::data::{
    STREAM_ITEMS, StreamData, StreamItem, anon_method, array_push, call_method, closure_state,
    emit, invoke_key, invoke_name, is_zero, num_key, old_method, read_destroy, read_key, read_name,
    set_slot, slot, stream_old_members, truthy_key, truthy_name, uint8_array_to_buffer_steps,
};
use super::get;
use crate::keep;

/// The id of the consumers module, built alongside `node:stream`.
const CONSUMERS: &str = "node:stream/consumers";

/// Not a module id: what `node:stream` exposes for the streams of the process (`node/tty.rs`,
/// `node/process.rs`).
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

// ---- pipeline, Readable.from, stream/promises (pipeline.rs) ------------------------------------

fn pipeline_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    pipeline::pipeline_call(cx, d, args)
}

fn promises_finished_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    pipeline::promises_finished_call(cx, d, args.get(0), args.get(1))
}

fn promises_pipeline_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    pipeline::promises_pipeline_call(cx, d, args)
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
    old_method(t, "duplexPair", 1, compose::host_duplex_pair);
    t.item("pipeline", StreamItem::PipelineFn as u32).attrs(all);
    old_method(t, "addAbortSignal", 2, utils::host_add_abort_signal);
    t.item("finished", StreamItem::EosFn as u32).attrs(all);
    t.method("destroy", 2, destroy::host_destroyer)
        .named("destroyer")
        .attrs(all)
        .constructs();
    old_method(t, "compose", 0, compose::host_compose);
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
    let keys: [(StreamItem, &str); 119] = [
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
        (StreamItem::KeyThen, "then"),
        (StreamItem::KeyValue, "value"),
        (StreamItem::KeyDone, "done"),
        (StreamItem::KeyNext, "next"),
        (StreamItem::KeyReturn, "return"),
        (StreamItem::KeyThrow, "throw"),
        (StreamItem::KeyOff, "off"),
        (StreamItem::KeyCatch, "catch"),
        (StreamItem::KeyReady, "ready"),
        (StreamItem::KeyAbort, "abort"),
        (StreamItem::KeyGetWriter, "getWriter"),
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
    let proto = d.object(cx, StreamItem::ReadableProto)?;
    operators::define(cx, d, proto)?;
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

    use super::{StreamData, StreamItem, eos, pipeline};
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
        let owned = code.to_owned();
        std::thread::Builder::new()
            .stack_size(16 << 20)
            .spawn(move || {
                let buf: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
                let opts = RuntimeOptions {
                    entry: Entry::Eval {
                        code: owned,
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
                let out =
                    String::from_utf8_lossy(&buf.lock().unwrap_or_else(PoisonError::into_inner))
                        .into_owned();
                (out, status)
            })
            .expect("spawn stream test thread")
            .join()
            .expect("join stream test thread")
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

    // Async iterable + legacy stream (fromReadable) + function returning Promise
    const legacy = new Stream();
    legacy.readable = true;
    const legP = promises.pipeline(
      legacy,
      async function* (src) { for await (const c of src) yield c + '!'; },
      async function (src) { let s = ''; for await (const c of src) s += c; return s; },
    );
    legacy.emit('data', 'L1');
    legacy.emit('end');
    out.push('legpipe:' + (await legP));

    let badCode = '';
    try { await promises.pipeline(123, new PassThrough()); } catch (e) { badCode = e.code; }
    out.push('bad:' + badCode);

    // timers/promises under human_fast_paths(false)
    const tp = require('node:timers/promises');
    const ti = await tp.setImmediate('ti');
    const tt = await tp.setTimeout(1, 'tt');
    const sw = await tp.scheduler.wait(1);
    const sy = await tp.scheduler.yield();
    const acTp = new AbortController();
    const tiSig = await tp.setImmediate('tsig', { signal: acTp.signal });
    const ivs = [];
    for await (const x of tp.setInterval(1, 'iv')) {
      ivs.push(x);
      if (ivs.length === 2) break;
    }
    out.push('tp:' + ti + ',' + tt + ',' + sw + ',' + sy + ',' + tiSig + ',' + ivs.join('+'));
  } finally {
    AbortController.prototype.abort = origAbort;
  }
})();

setTimeout(() => console.log(out.join('|')), 80);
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
        assert!(
            out_off.contains("legpipe:L1!"),
            "unexpected output: {out_off}"
        );
        assert!(
            out_off.contains("bad:ERR_INVALID_ARG_TYPE"),
            "unexpected output: {out_off}"
        );
        assert!(
            out_off.contains("tp:ti,tt,undefined,undefined,tsig,iv+iv"),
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

    #[test]
    fn flows_fast_paths_hit_and_invalidate() {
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
        let res = rt.isolate().with_cx(|cx| {
            let k = crate::keep::of_global(cx)?;
            let stream_mod = super::get(cx, k, "node:stream")?;
            let pipe_fn = cx.get_v(stream_mod, "pipeline")?;
            let d = StreamData::from_local(cx, cx.closure_data(pipe_fn))?;
            let r_ctor = cx.get_v(stream_mod, "Readable")?;
            let w_ctor = cx.get_v(stream_mod, "Writable")?;
            let from_fn = cx.get_v(r_ctor, "from")?;
            let s_a = cx.new_string("a")?.into();
            let arr = cx.create_array_from_list(&[s_a])?;
            let r_inst = cx.call(from_fn, r_ctor, &[arr.into()])?;
            let w_opts = cx.new_object();
            let w_inst: ep9_vm::Local<'_> = cx.construct(w_ctor, &[w_opts.into()], w_ctor)?.into();

            assert!(matches!(
                eos::try_plain_stream_info(cx, d, r_inst)?,
                Some(eos::PlainStream::Readable { .. })
            ));
            assert!(matches!(
                eos::try_plain_stream_info(cx, d, w_inst)?,
                Some(eos::PlainStream::Writable { .. })
            ));
            // Adding a listener adds `_eventsCount`; both plain stream shapes must still match.
            let nop = d.item(cx, StreamItem::NopFn);
            let k_end = d.item(cx, StreamItem::KeyEnd);
            let k_fin = d.item(cx, StreamItem::KeyFinish);
            let on_r = cx.get_v(r_inst, "on")?;
            cx.call(on_r, r_inst, &[k_end, nop])?;
            let on_w = cx.get_v(w_inst, "on")?;
            cx.call(on_w, w_inst, &[k_fin, nop])?;
            assert!(matches!(
                eos::try_plain_stream_info(cx, d, r_inst)?,
                Some(eos::PlainStream::Readable { .. })
            ));
            assert!(matches!(
                eos::try_plain_stream_info(cx, d, w_inst)?,
                Some(eos::PlainStream::Writable { .. })
            ));
            assert!(pipeline::can_elide_abort_controller(cx, d)?);

            // Overwriting AbortController.prototype.abort invalidates elision immediately.
            let ac_rec = super::get(cx, k, crate::node::abort::RECORD)?;
            let ac_ctor = cx.get_v(ac_rec, "AbortController")?;
            let ac_proto = cx.get_v(ac_ctor, "prototype")?;
            let orig_abort = cx.get_v(ac_proto, "abort")?;
            assert!(pipeline::can_elide_abort_controller(cx, d)?);
            cx.put(ac_proto, "abort", nop)?;
            assert!(!pipeline::can_elide_abort_controller(cx, d)?);
            cx.put(ac_proto, "abort", orig_abort)?;
            assert!(pipeline::can_elide_abort_controller(cx, d)?);

            // Overwriting Readable.prototype.on invalidates plain stream detection immediately.
            let r_proto = d.item(cx, StreamItem::ReadableProto);
            let orig_on = cx.get_v(r_proto, "on")?;
            cx.put(r_proto, "on", nop)?;
            assert!(eos::try_plain_stream_info(cx, d, r_inst)?.is_none());
            cx.put(r_proto, "on", orig_on)?;
            assert!(eos::try_plain_stream_info(cx, d, r_inst)?.is_some());

            // Adding an own override (e.g. `r_inst.pipe = undefined`) invalidates immediately.
            cx.put(r_inst, "pipe", ep9_vm::Local::undefined())?;
            assert!(eos::try_plain_stream_info(cx, d, r_inst)?.is_none());

            // Disabling human fast paths disables both fast paths; always restore before
            // propagating errors or asserting so `call::ANY_OFF` cannot leak on failure.
            cx.set_human_fast_paths(false);
            let fast_off_eos = eos::try_plain_stream_info(cx, d, w_inst);
            let fast_off_ac = pipeline::can_elide_abort_controller(cx, d);
            cx.set_human_fast_paths(true);
            assert!(fast_off_eos?.is_none());
            assert!(!fast_off_ac?);
            Ok(())
        });
        assert!(res.is_ok(), "flows_fast_paths_hit_and_invalidate failed");
        drop(rt);

        // Regression tests for Codex R1 findings:
        // 1. Mutating a caller-owned stage array in `newListener` passes a live AbortSignal.
        // 2. Patching `AbortController.prototype.abort` mid-pipeline is still observed.
        // 3. Retaining the completed Writable destination does not pin the upstream Readable.
        let codex_r1 = r#"
const { Readable, Writable, pipeline } = require('node:stream');
(async () => {
  // 1. Mutated stage array
  const src1 = Readable.from(['ok']);
  let gotSig = false;
  const arr = [src1, new Writable({ write(_c, _e, cb) { cb(); } })];
  src1.once('newListener', () => {
    arr[1] = async function (iter, { signal }) {
      gotSig = signal instanceof AbortSignal && typeof signal.throwIfAborted === 'function';
      signal.throwIfAborted();
      let s = '';
      for await (const c of iter) s += c;
      return s;
    };
  });
  const mutVal = await new Promise((res, rej) => {
    pipeline(arr, (err, val) => (err ? rej(err) : res(val)));
  });

  // 2. Mid-pipeline AbortController.prototype.abort patch
  const origAbort = AbortController.prototype.abort;
  let midHits = 0;
  try {
    await new Promise((res, rej) => {
      pipeline(
        Readable.from(['x']),
        new Writable({
          write(_c, _e, cb) {
            AbortController.prototype.abort = function (...a) {
              midHits++;
              return origAbort.apply(this, a);
            };
            cb();
          },
        }),
        (err) => (err ? rej(err) : res()),
      );
    });
  } finally {
    AbortController.prototype.abort = origAbort;
  }

  // 3. Retained writable does not pin completed upstream readable
  const retainedW = new Writable({ objectMode: true, write(_c, _e, cb) { cb(); } });
  let wr;
  await (() => new Promise((res, rej) => {
    const up = Readable.from(['gc-check']);
    wr = new WeakRef(up);
    pipeline(up, retainedW, (err) => (err ? rej(err) : res()));
  }))();
  await new Promise((r) => setTimeout(() => { gc(); setTimeout(() => { gc(); r(); }, 1); }, 1));
  console.log(
    'mut=' + mutVal + ':' + gotSig
    + '|mid=' + midHits
    + '|gc=' + (wr.deref() === undefined)
    + '|w=' + retainedW.writableFinished
  );
})();
"#;
        for fast in [true, false] {
            let (out, st) = run_stream_with_fast_paths(codex_r1, fast);
            assert_eq!(st, 0, "codex_r1 fast={fast} failed: {out}");
            // Conservative stack scanning in unoptimized debug builds can retain WeakRef targets
            // across `gc()` (matching `node/vm/mod.rs`); strictly require `gc=true` in release.
            if cfg!(debug_assertions) {
                assert!(
                    out.trim().starts_with("mut=ok:true|mid=1|gc=")
                        && out.trim().ends_with("|w=true"),
                    "codex_r1 fast={fast} unexpected: {out}"
                );
            } else {
                assert_eq!(out.trim(), "mut=ok:true|mid=1|gc=true|w=true");
            }
        }

        // Regression tests for Codex R2 findings:
        // 1. Readable.from close reads `iterator.throw` once even when `return` exists.
        // 2. eos `newListener` hook replacing `stream.on` applies to subsequent listeners.
        // 3. Destination `newListener` clearing `src.pipe` reclassifies `src` as AsyncIterable.
        // 4. Source `newListener` truncating caller-owned stage array stops the loop cleanly.
        let codex_r2 = r#"
const { Readable, Writable, pipeline, finished } = require('node:stream');
const sp = require('node:stream/promises');
(async () => {
  let throwReads = 0, retReads = 0, retCalls = 0;
  const r1 = Readable.from({
    [Symbol.iterator]() {
      return {
        next() { return { value: undefined, done: true }; },
        get throw() {
          throwReads++;
          if (throwReads > 1) throw new Error('read throw twice');
          return undefined;
        },
        get return() {
          retReads++;
          return () => { retCalls++; return { value: undefined, done: true }; };
        },
      };
    },
  });
  await sp.pipeline(r1, new Writable({ write(_c, _e, cb) { cb(); } }));

  const r2 = new Readable({ read() {} });
  const customOnEvents = [];
  const origOn = Readable.prototype.on;
  r2.once('newListener', (ev) => {
    if (ev === 'end') {
      r2.on = function (name, fn) {
        customOnEvents.push(name);
        return origOn.call(this, name, fn);
      };
    }
  });
  const cleanup = finished(r2, () => {});
  cleanup();

  const src3 = Readable.from(['p1', 'p2']);
  const got3 = [];
  const dst3 = new Writable({ objectMode: true, write(c, _e, cb) { got3.push(c); cb(); } });
  dst3.once('newListener', () => { src3.pipe = undefined; });
  await sp.pipeline(src3, dst3);

  const src4 = Readable.from(['t1']);
  const got4 = [];
  const dst4 = new Writable({ objectMode: true, write(c, _e, cb) { got4.push(c); cb(); } });
  const arr4 = [src4, dst4, undefined];
  src4.once('newListener', () => { arr4.length = 2; });
  await new Promise((res, rej) => {
    pipeline(arr4, (err) => (err ? rej(err) : res()));
  });

  console.log(
    'close=' + throwReads + ':' + retReads + ':' + retCalls
    + '|eos=' + customOnEvents.join(',')
    + '|pipe=' + got3.join(',')
    + '|trunc=' + got4.join(',')
  );
})();
"#;
        for fast in [true, false] {
            let (out, st) = run_stream_with_fast_paths(codex_r2, fast);
            assert_eq!(st, 0, "codex_r2 fast={fast} failed: {out}");
            assert_eq!(
                out.trim(),
                "close=1:2:1|eos=finish,error,close|pipe=p1,p2|trunc=t1"
            );
        }

        // Regression tests for Codex R3 findings:
        // 1. Forwarding Proxy whose `getPrototypeOf` trap throws completes `finished()` cleanly.
        // 2. `finished()` reads `options.error` after `end`/`finish` and `options.signal` after `close`.
        // 3. Destination removing its Node stream shim during error-listener setup reclassifies as Web.
        let codex_r3 = r#"
const { Readable, finished } = require('node:stream');
const sp = require('node:stream/promises');
(async () => {
  const realR = new Readable({ read() {} });
  const pR = new Proxy(realR, {
    get(target, prop) {
      const v = Reflect.get(target, prop, target);
      return typeof v === 'function' ? v.bind(target) : v;
    },
    getPrototypeOf() { throw new Error('proto-trap-boom'); },
  });
  await new Promise((res, rej) => {
    finished(pR, (err) => (err ? rej(err) : res()));
    realR.push(null);
    realR.resume();
  });

  const r3 = new Readable({ read() {} });
  const ac3 = new AbortController();
  const opts3 = { error: true };
  let errAdded = false;
  r3.on('newListener', (ev) => {
    if (ev === 'finish') opts3.error = false;
    if (ev === 'close') opts3.signal = ac3.signal;
    if (ev === 'error') errAdded = true;
  });
  let gotErr;
  const p3 = new Promise((res) => {
    finished(r3, opts3, (err) => { gotErr = err; res(); });
  });
  ac3.abort();
  await p3;

  const webChunks = [];
  const dst4 = {
    write() {},
    on(ev) {
      if (ev === 'error') {
        delete dst4.write;
        delete dst4.on;
      }
      return dst4;
    },
    getWriter() {
      return {
        ready: Promise.resolve(),
        write(c) { webChunks.push(c); return Promise.resolve(); },
        close() { return Promise.resolve(); },
        abort() { return Promise.resolve(); },
      };
    },
    abort() {},
  };
  await sp.pipeline(Readable.from(['w1', 'w2']), dst4, { end: false });

  console.log('proxy=ok|opts=' + errAdded + ':' + (gotErr && gotErr.code) + '|web=' + webChunks.join(','));
})();
"#;
        for fast in [true, false] {
            let (out, st) = run_stream_with_fast_paths(codex_r3, fast);
            assert_eq!(st, 0, "codex_r3 fast={fast} failed: {out}");
            assert_eq!(out.trim(), "proxy=ok|opts=false:ABORT_ERR|web=w1,w2");
        }

        // Regression tests for Codex R4 findings:
        // 1. Patching `AbortSignal.prototype.aborted` during `pipe` triggers teardown.
        // 2. Legacy writable setting `aborted = false` during `close` registration receives `aborted`.
        // 3. Restoring `Readable.prototype` after request-listener registration still removes all listeners.
        let codex_r4 = r#"
const Stream = require('node:stream');
const { Readable, Writable, pipeline, finished } = Stream;
(async () => {
  const origDesc = Object.getOwnPropertyDescriptor(AbortSignal.prototype, 'aborted');
  const src1 = new Readable({ read() {} });
  const dst1 = new Writable({ write(_c, _e, cb) { cb(); } });
  dst1.on('pipe', () => {
    Object.defineProperty(AbortSignal.prototype, 'aborted', {
      configurable: true,
      get() { return true; },
    });
  });
  let err1;
  try {
    await new Promise((res) => {
      pipeline(src1, dst1, (err) => { err1 = err; res(); });
    });
  } finally {
    Object.defineProperty(AbortSignal.prototype, 'aborted', origDesc);
  }

  const leg = new Stream();
  leg.writable = true;
  leg.write = () => {};
  leg.on('newListener', (ev) => {
    if (ev === 'close') leg.aborted = false;
  });
  let err2;
  const p2 = new Promise((res) => {
    finished(leg, (err) => { err2 = err && err.code; res(); });
  });
  leg.emit('aborted');
  await p2;

  Readable.prototype.setHeader = () => {};
  Readable.prototype.abort = () => {};
  const r3 = Readable.from(['x']);
  const cleanup3 = finished(r3, () => {});
  delete Readable.prototype.setHeader;
  delete Readable.prototype.abort;
  cleanup3();

  console.log(
    'aborted=' + (err1 && err1.name) + ':' + src1.destroyed + ':' + dst1.destroyed
    + '|leg=' + err2
    + '|req=' + r3.listenerCount('request') + ':' + r3.listenerCount('complete')
  );
})();
"#;
        for fast in [true, false] {
            let (out, st) = run_stream_with_fast_paths(codex_r4, fast);
            assert_eq!(st, 0, "codex_r4 fast={fast} failed: {out}");
            assert_eq!(
                out.trim(),
                "aborted=AbortError:true:true|leg=ERR_STREAM_PREMATURE_CLOSE|req=0:0"
            );
        }

        // Regression test for post-`pipe` readable transition cleanup with `{ end: false }`,
        // plus Codex R5 findings (late `.signal` getter, `newListener` marking plain Writable
        // readable during `eos`, and reentrant `process.emitWarning` installing own `on` getter).
        let codex_r5 = r#"
const { Readable, Writable, PassThrough, finished } = require('node:stream');
const sp = require('node:stream/promises');
(async () => {
  const dst = new PassThrough({ write(_c, _e, cb) { cb(); } });
  dst.readable = false;
  dst.on('pipe', () => { dst.readable = true; });
  await sp.pipeline(Readable.from(['a']), dst, { end: false });

  const origSigDesc = Object.getOwnPropertyDescriptor(AbortController.prototype, 'signal');
  let sigHits = 0;
  const out1 = [];
  const dst1 = new Writable({ objectMode: true, write(c, _e, cb) { out1.push(c); cb(); } });
  dst1.on('pipe', () => {
    Object.defineProperty(AbortController.prototype, 'signal', {
      configurable: true,
      get() { sigHits++; throw new Error('late-signal-boom'); },
    });
  });
  try {
    await sp.pipeline(Readable.from(['s1', 's2']), dst1);
  } finally {
    Object.defineProperty(AbortController.prototype, 'signal', origSigDesc);
  }

  const dst2 = new Writable({ objectMode: true, write(_c, _e, cb) { cb(); } });
  let armed = false;
  dst2.on('pipe', () => { armed = true; });
  dst2.on('newListener', (ev) => {
    if (armed && ev === 'end') {
      dst2._readableState = { readable: true };
      dst2.readable = true;
    }
  });
  await sp.pipeline(Readable.from(['a']), dst2, { end: false });

  const origEmitWarn = process.emitWarning;
  const r3 = new Readable({ read() {} });
  r3.setMaxListeners(1);
  r3.on('end', () => {});
  const seen3 = [];
  const origOn = Readable.prototype.on;
  process.emitWarning = () => {
    Object.defineProperty(r3, 'on', {
      configurable: true,
      get() {
        return function (ev, fn) {
          seen3.push(ev);
          return origOn.call(this, ev, fn);
        };
      },
    });
  };
  let cleanup3;
  try {
    cleanup3 = finished(r3, () => {});
  } finally {
    process.emitWarning = origEmitWarn;
  }
  cleanup3();

  console.log(
    'postpipe=' + dst.listenerCount('end') + ':' + dst.listenerCount('finish')
    + '|sig=' + out1.join(',') + ':' + sigHits
    + '|late=' + dst2.listenerCount('end') + ':' + dst2.listenerCount('finish')
    + '|warn=' + seen3.join(',')
  );
})();
"#;
        for fast in [true, false] {
            let (out, st) = run_stream_with_fast_paths(codex_r5, fast);
            assert_eq!(st, 0, "codex_r5 fast={fast} failed: {out}");
            assert_eq!(
                out.trim(),
                "postpipe=0:0|sig=s1,s2:0|late=0:0|warn=finish,error,close"
            );
        }

        // Regression tests for Codex R6 (b) findings:
        // 1. Ended source destroyed with error (autoDestroy: false) does not finalize dst.
        // 2. `signal?.aborted || outerSignal?.aborted` short-circuits when internal signal is aborted.
        // 3. Final PassThrough flipping `readable = true` during `close` registration runs cleanup.
        let codex_r6 = r#"
const { Readable, Writable, PassThrough } = require('node:stream');
const sp = require('node:stream/promises');
(async () => {
  const src1 = new Readable({ autoDestroy: false, read() {} });
  src1.push(null);
  src1.resume();
  await new Promise((r) => src1.once('end', r));
  src1.on('error', () => {});
  src1.destroy(new Error('src-err'));
  let finalized = false;
  const dst1 = new Writable({
    write(_c, _e, cb) { cb(); },
    final(cb) { finalized = true; cb(); },
  });
  let err1;
  try { await sp.pipeline(src1, dst1); } catch (e) { err1 = e.message; }

  let outerReads = 0;
  const fakeOuter = {
    get aborted() {
      outerReads++;
      if (outerReads > 1) throw new Error('outer-aborted-2nd');
      return false;
    },
    addEventListener() {},
    removeEventListener() {},
  };
  const dst2 = new Writable({ write(_c, _e, cb) { cb(); } });
  let err2;
  try {
    await sp.pipeline(
      async function* ({ signal }) {
        Object.defineProperty(signal, 'aborted', { value: true });
        yield 'x';
      },
      dst2,
      { signal: fakeOuter },
    );
  } catch (e) { err2 = e.name; }

  const pt4 = new PassThrough({ write(_c, _e, cb) { cb(); } });
  pt4.readable = false;
  pt4.once('newListener', (ev) => { if (ev === 'close') pt4.readable = true; });
  await sp.pipeline(Readable.from(['a']), pt4);

  console.log(
    'errsrc=' + err1 + ':' + finalized
    + '|short=' + err2 + ':' + outerReads + ':' + dst2.destroyed
    + '|dclean=' + pt4.listenerCount('error') + ':' + pt4.listenerCount('close')
  );
})();
"#;
        for fast in [true, false] {
            let (out, st) = run_stream_with_fast_paths(codex_r6, fast);
            assert_eq!(st, 0, "codex_r6 fast={fast} failed: {out}");
            assert_eq!(
                out.trim(),
                "errsrc=src-err:false|short=AbortError:1:true|dclean=0:2"
            );
        }

        // Regression tests for Codex R7 (b) findings:
        // 1. Reentrant teardown in `pipe` preserves materialized signal for final abort check.
        // 2. Ended source with `errorEmitted` (and `errored === null`) still finalizes dst.
        // 3. `finished()` reads `stream.readable` on `finish` before checking monitored-side flag.
        let codex_r7 = r#"
const { Readable, Writable, PassThrough, finished } = require('node:stream');
const sp = require('node:stream/promises');
(async () => {
  const origAbort = AbortController.prototype.abort;
  let outerReads = 0;
  const fakeOuter = {
    get aborted() {
      outerReads++;
      if (outerReads > 1) throw new Error('outer-2nd');
      return false;
    },
    addEventListener() {},
    removeEventListener() {},
  };
  const src1 = new Readable({ read() {} });
  const dst1 = new Writable({ write(_c, _e, cb) { cb(); } });
  dst1.on('pipe', () => {
    AbortController.prototype.abort = function (...a) { return origAbort.apply(this, a); };
    src1.emit('error', new Error('reent-src'));
  });
  let err1;
  try {
    await sp.pipeline(src1, dst1, { signal: fakeOuter });
  } catch (e) {
    err1 = e.message;
  } finally {
    AbortController.prototype.abort = origAbort;
  }

  const src2 = new Readable({ autoDestroy: false, read() {} });
  src2.push(null);
  src2.resume();
  await new Promise((r) => src2.once('end', r));
  const dst2 = new Writable({ write(_c, _e, cb) { cb(); } });
  dst2.on('pipe', () => { src2._readableState.errorEmitted = true; });
  await sp.pipeline(src2, dst2);

  const pt3 = new PassThrough();
  let err3;
  const p3 = new Promise((res) => {
    finished(pt3, (e) => { err3 = e && e.message; res(); });
  });
  Object.defineProperty(pt3, 'readable', {
    configurable: true,
    get() { pt3.destroy(new Error('readable-getter-boom')); return true; },
  });
  pt3.end();
  await p3;

  console.log('reent=' + err1 + ':' + outerReads + '|erremit=' + dst2.writableFinished + '|rget=' + err3);
})();
"#;
        for fast in [true, false] {
            let (out, st) = run_stream_with_fast_paths(codex_r7, fast);
            assert_eq!(st, 0, "codex_r7 fast={fast} failed: {out}");
            assert_eq!(
                out.trim(),
                "reent=reent-src:1|erremit=true|rget=readable-getter-boom"
            );
        }

        // Regression tests for Codex R8 (b) findings:
        // 1. `finished()` + `destroy()` during `prefinish` with `emitClose: false` completes.
        // 2. Late controller materialization after a sync pipe error preserves aborted state
        //    without replaying `ac.abort()` through a newly installed prototype hook.
        let codex_r8 = r#"
const { Readable, Writable, finished, pipeline } = require('node:stream');
(async () => {
  const w1 = new Writable({ emitClose: false, write(_c, _e, cb) { cb(); } });
  let got1 = 'pending';
  w1.on('prefinish', () => {
    finished(w1, (err) => { got1 = err ? 'err:' + err.code : 'ok'; });
    w1.destroy();
  });
  w1.end();
  await new Promise((r) => setTimeout(r, 15));

  const origAbort = AbortController.prototype.abort;
  const r2 = new Readable({ read() {} });
  const w2 = new Writable({ write(_c, _e, cb) { cb(); } });
  let syncAbortHits = 0;
  let syncErr = 'none';
  let cbErr = 'pending';
  w2.on('pipe', () => {
    r2.emit('error', new Error('sync-pipe-boom'));
    AbortController.prototype.abort = () => {
      syncAbortHits++;
      throw new Error('hook-abort');
    };
  });
  const done2 = new Promise((res) => {
    try {
      pipeline(r2, w2, (err) => { cbErr = err ? err.message : 'ok'; res(); });
    } catch (e) {
      syncErr = e.message;
      res();
    } finally {
      AbortController.prototype.abort = origAbort;
    }
  });
  await done2;
  console.log('prefin=' + got1 + '|noreplay=' + syncErr + ':' + syncAbortHits + ':' + cbErr);
})();
"#;
        for fast in [true, false] {
            let (out, st) = run_stream_with_fast_paths(codex_r8, fast);
            assert_eq!(st, 0, "codex_r8 fast={fast} failed: {out}");
            assert_eq!(out.trim(), "prefin=ok|noreplay=none:0:sync-pipe-boom");
        }

        // Regression test for Codex R9 (b) finding:
        // Inherited `Object.prototype.signal` aborts pipeline even on plain destinations.
        let codex_r9 = r#"
const { Writable } = require('node:stream');
const sp = require('node:stream/promises');
(async () => {
  const ac = new AbortController();
  ac.abort(new Error('proto-sig'));
  Object.defineProperty(Object.prototype, 'signal', {
    value: ac.signal,
    configurable: true,
    writable: true,
  });
  let r;
  try {
    await sp.pipeline(['a'], new Writable({ write(_c, _e, cb) { cb(); } }));
    r = 'ok';
  } catch (e) {
    r = e.name + ':' + e.code;
  } finally {
    delete Object.prototype.signal;
  }
  console.log('protosig=' + r);
})();
"#;
        for fast in [true, false] {
            let (out, st) = run_stream_with_fast_paths(codex_r9, fast);
            assert_eq!(st, 0, "codex_r9 fast={fast} failed: {out}");
            assert_eq!(out.trim(), "protosig=AbortError:ABORT_ERR");
        }

        // Regression tests for second-reader audit (b) findings:
        // 1. Mutating non-prototype constructors `Event[Symbol.hasInstance]`,
        //    `AbortSignal[Symbol.for('nodejs.event_target')]`, or
        //    `Object.setPrototypeOf(AbortSignal, Function.prototype)` after a warmed
        //    `pipeline()` must invalidate AbortController elision immediately.
        // 2. Warming `finished(writable)` BEFORE constructing any `Readable`, then
        //    installing an accessor on `Readable.ReadableState.prototype.readable`, must
        //    invalidate `EosFastEpoch` and invoke the getter (never hanging `finished(r)`).
        let audit_ctors = r#"
const { Readable, Writable } = require('node:stream');
const sp = require('node:stream/promises');
(async () => {
  void Buffer.from('');
  const s0 = new AbortController().signal;
  AbortSignal.any([s0]);
  const kDep = Object.getOwnPropertySymbols(s0).find((x) => String(x).includes('Dependant'));
  const e0 = new Event('x');
  const kTarget = Object.getOwnPropertySymbols(e0).find((x) => String(x).includes('kTarget'));
  new AbortController().abort();
  globalThis.__setFastPaths(globalThis.__fastFlag);
  const origAbort = AbortController.prototype.abort;
  if (!globalThis.__fastFlag) {
    AbortController.prototype.abort = function (r) {
      return origAbort.call(this, r === undefined ? new Error('aborted') : r);
    };
  }
  try {
    await sp.pipeline(Readable.from(['warm']), new Writable({ write(_c, _e, cb) { cb(); } }));

    let hiHits = 0;
    const origHI = Object.getOwnPropertyDescriptor(Event, Symbol.hasInstance);
    Object.defineProperty(Event, Symbol.hasInstance, {
      configurable: true,
      value() { hiHits++; return true; },
    });
    try {
      await sp.pipeline(Readable.from(['a']), new Writable({ write(_c, _e, cb) { cb(); } }));
    } finally {
      if (origHI) Object.defineProperty(Event, Symbol.hasInstance, origHI);
      else delete Event[Symbol.hasInstance];
    }

    const kET = Symbol.for('nodejs.event_target');
    let etHits = 0;
    Object.defineProperty(AbortSignal, kET, {
      configurable: true,
      get() { etHits++; return true; },
    });
    try {
      await sp.pipeline(Readable.from(['b']), new Writable({ write(_c, _e, cb) { cb(); } }));
    } finally {
      delete AbortSignal[kET];
    }

    const origProto = Object.getPrototypeOf(AbortSignal);
    let protoErr = 'ok';
    Object.setPrototypeOf(AbortSignal, Function.prototype);
    try {
      await sp.pipeline(Readable.from(['c']), new Writable({ write(_c, _e, cb) { cb(); } }));
    } catch (e) {
      protoErr = e.name;
    } finally {
      Object.setPrototypeOf(AbortSignal, origProto);
    }

    let depHits = 0;
    Object.defineProperty(AbortSignal.prototype, kDep, {
      configurable: true,
      get() { depHits++; return undefined; },
    });
    try {
      await sp.pipeline(Readable.from(['d']), new Writable({ write(_c, _e, cb) { cb(); } }));
    } finally {
      delete AbortSignal.prototype[kDep];
    }

    let evSetHits = 0;
    Object.defineProperty(Event.prototype, kTarget, {
      configurable: true,
      get() { return undefined; },
      set() { evSetHits++; },
    });
    try {
      await sp.pipeline(Readable.from(['e']), new Writable({ write(_c, _e, cb) { cb(); } }));
    } finally {
      delete Event.prototype[kTarget];
    }

    console.log(
      'hi=' + hiHits
      + '|et=' + etHits
      + '|proto=' + protoErr
      + '|dep=' + depHits
      + '|evset=' + evSetHits
    );
  } finally {
    AbortController.prototype.abort = origAbort;
  }
})();
"#;
        for fast in [true, false] {
            let (out, st) = run_stream_with_fast_paths(audit_ctors, fast);
            assert_eq!(st, 0, "audit_ctors fast={fast} failed: {out}");
            assert_eq!(out.trim(), "hi=1|et=1|proto=TypeError|dep=1|evset=2");
        }

        // Fresh isolate: warm `finished(w)` BEFORE any `Readable` is constructed!
        let audit_rstate_proto = r#"
const { Readable, Writable, finished } = require('node:stream');
globalThis.__setFastPaths(globalThis.__fastFlag);
(async () => {
  const w = new Writable({ write(_c, _e, cb) { cb(); } });
  await new Promise((res) => { finished(w, res); w.end(); });

  let hits = 0;
  Object.defineProperty(Readable.ReadableState.prototype, 'readable', {
    configurable: true,
    get() { hits++; return false; },
  });
  let got = 'pending';
  try {
    const r = new Readable({ emitClose: false, read() {} });
    await new Promise((res) => {
      finished(r, (err) => { got = err ? 'err:' + err.code : 'ok'; res(); });
    });
  } finally {
    delete Readable.ReadableState.prototype.readable;
  }
  console.log('rstate=' + got + ':' + hits);
})();
"#;
        for fast in [true, false] {
            let (out, st) = run_stream_with_fast_paths(audit_rstate_proto, fast);
            assert_eq!(st, 0, "audit_rstate_proto fast={fast} failed: {out}");
            assert_eq!(out.trim(), "rstate=ok:2");
        }
    }
}

//! `node:stream` and `node:stream/consumers`: Rust implementation of legacy
//! `Stream`, `utils`, `addAbortSignal`, `state`, `WritableState`, `ReadableState`, `destroy`,
//! `finished` (`eos`), `Writable`, `fastWrites`, and `Readable` (with lazy TypeScript
//! `lib/stream_iter.ts` for `createAsyncIterator`, ports of Node.js v24.22.1
//! `lib/internal/streams/*`, MIT: `THIRD-PARTY-LICENSE`), wired with the remaining JS classes
//! (`Duplex`, `Transform`, `PassThrough`, `pipeline`, `promises`, `text`) in `lib/stream.js`.
//!
//! ```text
//!  make ─► StreamData record (data.rs) = closure data of all host functions
//!       ─► Stream (legacy) -> WritableState, ReadableState -> Writable, fastWrites, Readable
//!       ─► lib/stream.js   -> Duplex, Transform, PassThrough, pipeline, promises, text
//!       ─► Stream statics in exact Node 24.22.1 key order
//! ```
//!
//! All observable state lives in the properties Node exposes (`_writableState`, `_readableState`,
//! `_events`, `[kState]`, etc.) and every replaceable member (`_write`, `_writev`, `_final`,
//! `_read`, `read`, `_destroy`, `_construct`, `emit`, `on`, `once`, `removeListener`, `pause`,
//! `resume`, `pipe`, `unpipe`, `destroy`, `uncork`, `process.nextTick`, `Buffer.isEncoding`,
//! `Buffer.from`, `Buffer.allocUnsafe`, `Stream._isArrayBufferView`, `Stream._uint8ArrayToBuffer`)
//! is read dynamically.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

mod data;
mod destroy;
mod eos;
mod readable;
mod state;
mod utils;
mod writable;

use ep9_vm::{
    Args, Cx, HostFn, HostKey, HostTable, IntrinsicId, JsArray, JsObject, JsResult, Local,
    PropAttrs, WellKnownSymbol,
};

use self::data::{
    SITE_DESTROY, StreamData, StreamItem, array_push, call_method, emit, invoke_key, invoke_name,
    is_zero, num_key, read_key, read_name, read_site_cold, set_slot, stream_old_members,
    truthy_key, truthy_name, uint8_array_to_buffer_steps,
};
use super::{event_target, get, host_load, more, object_of, run_lib};
use crate::keep;

/// The id of the consumers, which `lib/stream.js` makes with the streams.
const CONSUMERS: &str = "node:stream/consumers";

/// Not a module id: what `node:stream` exposes for the streams of the process (`lib/tty.js`,
/// `lib/process.js`).
pub(super) const FAST: &str = "ep9:fast_writes";

const FILE_LEGACY: &str = "node:internal/streams/legacy";
const FILE_STREAM: &str = "node:stream";

/// The functions that both `lib/stream.js` and `lib/readline.js` use.
const HOST: [(&str, u32, HostFn); 2] = [
    ("errors", 0, event_target::host_errors),
    ("load", 1, host_load),
];

// ---- Legacy Stream (lib/internal/streams/legacy.js) --------------------------------------------

#[cold]
fn stream_class(t: &mut HostTable) {
    t.file(FILE_LEGACY);
    t.function_class("Stream", 1, stream_ctor);
    let all = PropAttrs::ALL;
    t.method("pipe", 2, stream_pipe)
        .named("")
        .attrs(all)
        .constructs();
    t.method("eventNames", 0, stream_event_names)
        .attrs(all)
        .constructs();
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

#[inline(always)]
fn pslot<'s>(cx: &Cx<'s>, s: Local<'s, JsArray>, i: u64) -> Local<'s> {
    cx.dense_element(s, i).unwrap_or(Local::undefined())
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
    let Some(s) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let d = StreamData::from_local(cx, pslot(cx, s, pipe_st::DATA))?;
    let source = pslot(cx, s, pipe_st::SOURCE);
    let dest = pslot(cx, s, pipe_st::DEST);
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
    let Some(s) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let d = StreamData::from_local(cx, pslot(cx, s, pipe_st::DATA))?;
    let source = pslot(cx, s, pipe_st::SOURCE);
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
    if pslot(cx, s, pipe_st::DID_ON_END).as_bool() == Some(true) {
        return Ok(Local::undefined());
    }
    set_slot(cx, s, pipe_st::DID_ON_END, Local::boolean(true))?;
    let dest = pslot(cx, s, pipe_st::DEST);
    invoke_name(cx, dest, "end", "dest.end", &[])?;
    Ok(Local::undefined())
}

fn pipe_onclose<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(s) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    if pslot(cx, s, pipe_st::DID_ON_END).as_bool() == Some(true) {
        return Ok(Local::undefined());
    }
    set_slot(cx, s, pipe_st::DID_ON_END, Local::boolean(true))?;
    let d = StreamData::from_local(cx, pslot(cx, s, pipe_st::DATA))?;
    let dest = pslot(cx, s, pipe_st::DEST);
    let f = read_site_cold(cx, d, &SITE_DESTROY, dest, StreamItem::KeyDestroy)?;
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
    let source = pslot(cx, s, pipe_st::SOURCE);
    let dest = pslot(cx, s, pipe_st::DEST);
    let ondata = pslot(cx, s, pipe_st::ONDATA);
    let ondrain = pslot(cx, s, pipe_st::ONDRAIN);
    let onend = pslot(cx, s, pipe_st::ONEND);
    let onclose = pslot(cx, s, pipe_st::ONCLOSE);
    let onerror = pslot(cx, s, pipe_st::ONERROR);
    let cleanup = pslot(cx, s, pipe_st::CLEANUP);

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
    let Some(s) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let d = StreamData::from_local(cx, pslot(cx, s, pipe_st::DATA))?;
    pipe_cleanup_steps(cx, d, s)?;
    Ok(Local::undefined())
}

fn pipe_onerror<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(s) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let d = StreamData::from_local(cx, pslot(cx, s, pipe_st::DATA))?;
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

stream_old_members! {
    stream_pipe = pipe_body;
    stream_event_names = event_names_body;
    host_uint8_array_to_buffer = uint8_array_to_buffer_body;
}

// ---- Stream static members & custom promisify getters ------------------------------------------

fn get_stream_promises<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    Ok(d.item(cx, StreamItem::PromisesObj))
}

fn get_promisify_finished<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let promises = d.item(cx, StreamItem::PromisesObj);
    read_name(cx, promises, "finished")
}

fn get_promisify_pipeline<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let promises = d.item(cx, StreamItem::PromisesObj);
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
    t.method("isDestroyed", 1, utils::host_is_destroyed)
        .attrs(all)
        .constructs();
    t.method("isDisturbed", 1, utils::host_is_disturbed)
        .attrs(all)
        .constructs();
    t.method("isErrored", 1, utils::host_is_errored)
        .attrs(all)
        .constructs();
    t.method("isReadable", 1, utils::host_is_readable)
        .attrs(all)
        .constructs();
    t.method("isWritable", 1, utils::host_is_writable)
        .attrs(all)
        .constructs();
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
    t.method("addAbortSignal", 2, utils::host_add_abort_signal)
        .attrs(all)
        .constructs();
    t.item("finished", StreamItem::EosFn as u32).attrs(all);
    t.method("destroy", 2, destroy::host_destroyer)
        .named("destroyer")
        .attrs(all)
        .constructs();
    t.method("setDefaultHighWaterMark", 2, state::host_set_default_hwm)
        .attrs(all)
        .constructs();
    t.method("getDefaultHighWaterMark", 1, state::host_get_default_hwm)
        .attrs(all)
        .constructs();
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
fn stream_bridge_methods(t: &mut HostTable) {
    t.file(FILE_STREAM);
    let all = PropAttrs::ALL;
    t.method("construct", 2, destroy::host_construct)
        .attrs(all)
        .constructs();
    t.method("destroyer", 2, destroy::host_destroyer)
        .attrs(all)
        .constructs();
    t.item("eos", StreamItem::EosFn as u32).attrs(all);
    t.method("addAbortSignal", 2, utils::host_add_abort_signal)
        .attrs(all)
        .constructs();
    t.method("getHighWaterMark", 4, state::host_get_high_water_mark)
        .attrs(all)
        .constructs();
    t.method("inherit", 2, state::inherit_fn)
        .attrs(all)
        .constructs();
    t.method("aggregateTwoErrors", 2, data::host_aggregate_two_errors)
        .attrs(all);
    t.method("once", 1, data::host_once).attrs(all);
    t.method("isNodeStream", 1, utils::host_is_node_stream)
        .attrs(all)
        .constructs();
    t.method("isReadable", 1, utils::host_is_readable)
        .attrs(all)
        .constructs();
    t.method("isReadableFinished", 2, utils::host_is_readable_finished)
        .attrs(all)
        .constructs();
    t.method(
        "isReadableNodeStream",
        2,
        utils::host_is_readable_node_stream,
    )
    .attrs(all)
    .constructs();
    t.method("isReadableStream", 1, utils::host_is_readable_stream)
        .attrs(all)
        .constructs();
    t.method("isTransformStream", 1, utils::host_is_transform_stream)
        .attrs(all)
        .constructs();
    t.method("isWebStream", 1, utils::host_is_web_stream)
        .attrs(all)
        .constructs();
    t.item("Stream", StreamItem::StreamClass as u32).attrs(all);
    t.item("Writable", StreamItem::WritableClass as u32)
        .attrs(all);
    t.item("Readable", StreamItem::ReadableClass as u32)
        .attrs(all);
    t.item("kOnConstructed", StreamItem::KOnConstructed as u32)
        .attrs(all);
}

#[cold]
fn stream_helper_fns(t: &mut HostTable) {
    t.file(FILE_STREAM);
    t.method("eos", 3, eos::host_eos)
        .attrs(PropAttrs::ALL)
        .constructs();
    t.method("_uint8ArrayToBuffer", 1, host_uint8_array_to_buffer)
        .attrs(PropAttrs::ALL)
        .constructs();
    t.method("undestroy", 0, destroy::host_undestroy)
        .attrs(PropAttrs::ALL)
        .constructs();
}

// ---- StreamData setup & module entry -----------------------------------------------------------

#[cold]
fn init_stream_data<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<StreamData<'s>> {
    let d = StreamData::create(cx);

    // Unique symbols
    let unique_syms: [(StreamItem, &str); 13] = [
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
    ];
    for (item, desc) in unique_syms {
        let s = cx.new_string(desc)?;
        let sym = cx.new_symbol(s)?;
        d.put(cx, item, sym)?;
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
        d.put(cx, item, sym)?;
    }

    // Interned string keys
    let keys: [(StreamItem, &str); 98] = [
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
    ];
    for (item, name) in keys {
        let key = cx.key(name);
        d.put(cx, item, key)?;
    }
    let buf_str = cx.key("buffer");
    d.put(cx, StreamItem::KeyBufferStr, buf_str)?;
    let empty_str = cx.new_string("")?;
    d.put(cx, StreamItem::KeyEmptyStr, empty_str)?;

    // External modules & intrinsics
    d.put(cx, StreamItem::Keep, k)?;
    let ee = get(cx, k, "node:events")?;
    d.put(cx, StreamItem::EventEmitter, ee)?;
    if let Some((shape_mode, k_capture)) = super::events::stream_symbols(cx, ee) {
        d.put(cx, StreamItem::KShapeMode, shape_mode)?;
        d.put(cx, StreamItem::KCapture, k_capture)?;
    }
    let add_abort = cx.get_v(ee, "addAbortListener")?;
    d.put(cx, StreamItem::AddAbortListener, add_abort)?;

    let buf_mod = get(cx, k, "node:buffer")?;
    let buf_ctor = cx.get_v(buf_mod, "Buffer")?;
    d.put(cx, StreamItem::BufferCtor, buf_ctor)?;
    let species = cx.well_known_symbol(WellKnownSymbol::SPECIES);
    let fast_buf = cx.get_v(buf_ctor, species)?;
    d.put(cx, StreamItem::FastBuffer, fast_buf)?;

    let proc = get(cx, k, "node:process")?;
    d.put(cx, StreamItem::Process, proc)?;

    let types = get(cx, k, "node:util/types")?;
    let is_abv = cx.get_v(types, "isArrayBufferView")?;
    let is_u8 = cx.get_v(types, "isUint8Array")?;
    d.put(cx, StreamItem::IsArrayBufferView, is_abv)?;
    d.put(cx, StreamItem::IsUint8Array, is_u8)?;

    let fn_proto = cx.intrinsic(IntrinsicId::FunctionPrototype);
    let has_inst_sym = cx.well_known_symbol(WellKnownSymbol::HAS_INSTANCE);
    let fn_has_inst = cx.get_v(fn_proto, has_inst_sym)?;
    d.put(cx, StreamItem::FnHasInstance, fn_has_inst)?;

    let err_rec = get(cx, k, event_target::ERRORS)?;
    let empty_obj = cx.get_v(err_rec, "kEmptyObject")?;
    d.put(cx, StreamItem::KEmptyObject, empty_obj)?;

    // Default HWM values
    let default_bytes = if cfg!(windows) { 16 * 1024 } else { 64 * 1024 };
    d.put(cx, StreamItem::DefaultHwmBytes, Local::int32(default_bytes))?;
    d.put(cx, StreamItem::DefaultHwmObject, Local::int32(16))?;
    d.put(cx, StreamItem::NullSlot, Local::null())?;

    // Shared nextTick / callback host functions
    let shared_fns: [(StreamItem, &str, u32, HostFn); 21] = [
        (StreamItem::NopFn, "", 0, data::nop_fn),
        (
            StreamItem::AfterWriteFn,
            "afterWrite",
            4,
            writable::host_after_write,
        ),
        (
            StreamItem::AfterWriteTickFn,
            "afterWriteTick",
            1,
            writable::host_after_write_tick,
        ),
        (
            StreamItem::AfterFastTickFn,
            "afterFastTick",
            1,
            writable::host_after_fast_tick,
        ),
        (
            StreamItem::OnwriteErrorFn,
            "onwriteError",
            4,
            writable::host_onwrite_error,
        ),
        (
            StreamItem::ErrorBufferFn,
            "errorBuffer",
            1,
            writable::host_error_buffer,
        ),
        (StreamItem::FinishFn, "finish", 2, writable::host_finish),
        (
            StreamItem::FinishMaybeNtFn,
            "finishMaybeNT",
            2,
            writable::host_finish_maybe_nt,
        ),
        (
            StreamItem::EmitErrorNtFn,
            "emitErrorNT",
            2,
            destroy::emit_error_nt,
        ),
        (
            StreamItem::EmitCloseNtFn,
            "emitCloseNT",
            1,
            destroy::emit_close_nt,
        ),
        (
            StreamItem::EmitErrorCloseNtFn,
            "emitErrorCloseNT",
            2,
            destroy::emit_error_close_nt,
        ),
        (
            StreamItem::ConstructNtFn,
            "constructNT",
            1,
            destroy::construct_nt,
        ),
        (
            StreamItem::EmitCloseLegacyFn,
            "emitCloseLegacy",
            1,
            destroy::emit_close_legacy,
        ),
        (
            StreamItem::EmitErrorCloseLegacyFn,
            "emitErrorCloseLegacy",
            2,
            destroy::emit_error_close_legacy,
        ),
        (
            StreamItem::EmitReadableNtFn,
            "emitReadable_",
            1,
            readable::host_emit_readable_nt,
        ),
        (
            StreamItem::MaybeReadMoreNtFn,
            "maybeReadMore_",
            2,
            readable::host_maybe_read_more_nt,
        ),
        (
            StreamItem::UpdateReadableListeningNtFn,
            "updateReadableListening",
            1,
            readable::host_update_readable_listening_nt,
        ),
        (
            StreamItem::NReadingNtFn,
            "nReadingNextTick",
            1,
            readable::host_n_reading_nt,
        ),
        (
            StreamItem::ResumeNtFn,
            "resume_",
            2,
            readable::host_resume_nt,
        ),
        (
            StreamItem::EndReadableNtFn,
            "endReadableNT",
            2,
            readable::host_end_readable_nt,
        ),
        (
            StreamItem::EndWritableNtFn,
            "endWritableNT",
            1,
            readable::host_end_writable_nt,
        ),
    ];
    for (item, name, len, f) in shared_fns {
        let fun = cx.new_builtin_closure(f, name, len, d.array());
        d.put(cx, item, fun)?;
    }

    // Constructible helper functions stored in StreamData
    let helpers = cx.new_object();
    cx.define_host_members(helpers, stream_helper_fns, d.value())?;
    let eos_fn = cx.get(helpers, "eos")?;
    let u8_to_buf = cx.get(helpers, "_uint8ArrayToBuffer")?;
    let undestroy_fn = cx.get(helpers, "undestroy")?;
    d.put(cx, StreamItem::EosFn, eos_fn)?;
    d.put(cx, StreamItem::Uint8ArrayToBuffer, u8_to_buf)?;
    d.put(cx, StreamItem::UndestroyFn, undestroy_fn)?;

    // Literal templates (plain Object.prototype)
    let obj_proto = cx.intrinsic(IntrinsicId::ObjectPrototype);
    let undef = Local::undefined();
    let null = Local::null();
    let zero = Local::int32(0);

    let k_close = d.key(cx, StreamItem::KeyClose)?;
    let k_error = d.key(cx, StreamItem::KeyError)?;
    let k_prefinish = d.key(cx, StreamItem::KeyPrefinish)?;
    let k_finish = d.key(cx, StreamItem::KeyFinish)?;
    let k_drain = d.key(cx, StreamItem::KeyDrain)?;
    let w_events = cx.new_template(
        obj_proto,
        &[
            (k_close, undef),
            (k_error, undef),
            (k_prefinish, undef),
            (k_finish, undef),
            (k_drain, undef),
        ],
    );
    d.put(cx, StreamItem::WEventsLike, w_events)?;

    let k_data = d.key(cx, StreamItem::KeyData)?;
    let k_end = d.key(cx, StreamItem::KeyEnd)?;
    let k_readable = d.key(cx, StreamItem::KeyReadable)?;
    let r_events = cx.new_template(
        obj_proto,
        &[
            (k_close, undef),
            (k_error, undef),
            (k_data, undef),
            (k_end, undef),
            (k_readable, undef),
        ],
    );
    d.put(cx, StreamItem::REventsLike, r_events)?;

    let k_has_unpiped = d.key(cx, StreamItem::KeyHasUnpiped)?;
    let unpipe_info = cx.new_template(obj_proto, &[(k_has_unpiped, Local::boolean(false))]);
    d.put(cx, StreamItem::UnpipeInfoLike, unpipe_info)?;

    let k_count = d.key(cx, StreamItem::KeyCount)?;
    let k_cb = d.key(cx, StreamItem::KeyCb)?;
    let k_stream = d.key(cx, StreamItem::KeyStream)?;
    let k_state = d.key(cx, StreamItem::KeyState)?;
    let tick_info = cx.new_template(
        obj_proto,
        &[
            (k_count, zero),
            (k_cb, null),
            (k_stream, null),
            (k_state, null),
        ],
    );
    d.put(cx, StreamItem::TickInfoLike, tick_info)?;

    let k_file = d.key(cx, StreamItem::KeyFile)?;
    let fast_tick = cx.new_template(
        obj_proto,
        &[
            (k_count, zero),
            (k_cb, null),
            (k_stream, null),
            (k_state, null),
            (k_file, null),
        ],
    );
    d.put(cx, StreamItem::FastTickLike, fast_tick)?;

    let k_chunk = d.key(cx, StreamItem::KeyChunk)?;
    let k_encoding = d.key(cx, StreamItem::KeyEncoding)?;
    let k_callback = d.key(cx, StreamItem::KeyCallback)?;
    let buf_entry = cx.new_template(
        obj_proto,
        &[(k_chunk, null), (k_encoding, null), (k_callback, null)],
    );
    d.put(cx, StreamItem::BufEntryLike, buf_entry)?;

    let k_own = d.key(cx, StreamItem::KeyOwn)?;
    let k_write = d.key(cx, StreamItem::KeyWrite)?;
    let k_tick = d.key(cx, StreamItem::KeyTick)?;
    let fast_file = cx.new_template(
        obj_proto,
        &[(k_own, null), (k_write, null), (k_tick, undef)],
    );
    d.put(cx, StreamItem::FastFileLike, fast_file)?;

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
    d.put(cx, StreamItem::StreamClass, stream_fn)?;

    // Build WritableState, ReadableState, Writable, fastWrites, Readable
    state::make_writable_state(cx, d)?;
    state::make_readable_state(cx, d)?;
    writable::make_writable(cx, d, stream_fn)?;
    let fast_writes = writable::make_fast_writes(cx, d)?;
    readable::make_readable(cx, d, stream_fn)?;

    // Bridge object `n` for the remaining JS parts in lib/stream.js (sr-stream-3)
    let n = object_of(cx, &HOST, k.into())?;
    let types = get(cx, k, "node:util/types")?;
    cx.create_data_property_or_throw(n, "types", types)?;
    let g = cx.global();
    let decoder = cx.get(g, "TextDecoder")?;
    cx.create_data_property_or_throw(n, "TextDecoder", decoder)?;
    let more_fn = cx.new_builtin_closure(more::host_stream_more, "more", 1, k);
    cx.create_data_property_or_throw(n, "more", more_fn)?;
    cx.define_host_members(n, stream_bridge_methods, d.value())?;

    let f = run_lib(cx, "node:stream", include_str!("lib/stream.js"))?;
    let record = cx.call(f, Local::undefined(), &[n.into()])?;

    let duplex = cx.get_v(record, "Duplex")?;
    let duplex_proto = cx.get_v(duplex, "prototype")?;
    let transform = cx.get_v(record, "Transform")?;
    let passthrough = cx.get_v(record, "PassThrough")?;
    let pipeline = cx.get_v(record, "pipeline")?;
    let promises = cx.get_v(record, "promises")?;
    let text = cx.get_v(record, "text")?;
    let readable_from = cx.get_v(record, "readableFrom")?;

    d.put(cx, StreamItem::ReadableFromImpl, readable_from)?;
    d.put(cx, StreamItem::DuplexClass, duplex)?;
    d.put(cx, StreamItem::DuplexProto, duplex_proto)?;
    d.put(cx, StreamItem::TransformClass, transform)?;
    d.put(cx, StreamItem::PassThroughClass, passthrough)?;
    d.put(cx, StreamItem::PipelineFn, pipeline)?;
    d.put(cx, StreamItem::PromisesObj, promises)?;

    // Define Stream static properties in exact Node.js v24.22.1 own-key order
    cx.define_host_members(stream_fn, stream_statics, d.value())?;

    // Attach [Symbol.for('nodejs.util.promisify.custom')] getters to pipeline & finished
    if let Some(eos_obj) = d.item(cx, StreamItem::EosFn).as_object() {
        cx.define_host_members(eos_obj, custom_promisify_finished, d.value())?;
    }
    if let Some(pipe_obj) = pipeline.as_object() {
        cx.define_host_members(pipe_obj, custom_promisify_pipeline, d.value())?;
    }

    let consumers = cx.new_object();
    cx.create_data_property_or_throw(consumers, "text", text)?;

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
globalThis.__setFastPaths(globalThis.__fastFlag);

const Stream = require('node:stream');
const { Writable, Readable, finished, setDefaultHighWaterMark, getDefaultHighWaterMark } = Stream;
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
    }
}

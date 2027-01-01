//! Port of Node.js v24.22.1 `lib/internal/streams/writable.js` (MIT: `THIRD-PARTY-LICENSE`),
//! including `Writable`, `Writable[Symbol.hasInstance]`, `Writable.prototype.*`, `fastWrites`
//! (for `process.stdout`/`process.stderr`), and `[Symbol.asyncDispose]` via `flow::start`.
//!
//! Hot path (`writable.write(chunk, cb)`):
//! - `_writableState`, `_write`, `process.nextTick`, `Buffer.isEncoding`, `Buffer.from` via `ReadSite`
//! - `WritableState` fields (including warm `[kWriteCbValue]` and `[kAfterWriteTickInfoValue]`) via `WState` (`Fields`)
//! - `tickInfo` (`{ count, cb, stream, state }`) and buffered entries via `new_object_from` templates
//! - `Writable.prototype` bit getters via zero-frame T0 `short_getter`s

use ep9_vm::{
    Args, Cx, HostForm, HostKey, HostTable, IntrinsicId, JsObject, JsResult, Local, PropAttrs,
    PropertyDescriptor, WellKnownSymbol,
};

use super::data::{
    K_AUTO_DESTROY, K_CLOSE_EMITTED, K_CLOSED, K_CONSTRUCTED, K_DESTROYED, K_ERROR_EMITTED,
    K_ERRORED, K_OBJECT_MODE, R_END_EMITTED, SITE_PROTOTYPE, SITE_READABLE_STATE, SITE_UNDER_WRITE,
    SITE_UNDER_WRITEV, SITE_WRITABLE_STATE, StreamData, StreamItem, W_AFTER_WRITE_PENDING,
    W_AFTER_WRITE_TICK_INFO, W_ALL_BUFFERS, W_ALL_NOOP, W_BUFFER_PROCESSING, W_BUFFERED, W_CORKED,
    W_DECODE_STRINGS, W_DEFAULT_UTF8_ENCODING, W_ENDED, W_ENDING, W_EXPECT_WRITE_CB, W_FAST,
    W_FAST_MASK, W_FAST_READY, W_FINAL_CALLED, W_FINISHED, W_HAS_WRITABLE, W_NEED_DRAIN,
    W_ON_FINISHED, W_PREFINISHED, W_SYNC, W_WRITABLE, W_WRITE_CB, W_WRITING, add_i32, add_vals,
    anon_method, array_push, buffer_from, buffer_is_encoding, call_method, closure_state, emit,
    invoke_key, invoke_name, is_abv, is_buffer_instance, is_str_eq, is_zero, make_code_error,
    make_literal, new_abort_error, new_this, next_tick, num_key, old_method, read_destroy,
    read_key, read_name, read_rstate, read_site_cold, read_site_or, read_under_construct,
    read_under_final, read_wstate, set_state_bits, shared_fn, slot, state_bits, stream_old_members,
    sub_vals, throw_arg_type, throw_code_error, truthy_key, truthy_name, u8_to_buffer, write_key,
};
use super::destroy::{
    call_destroy_noargs, construct_stream, error_or_destroy, stream_destroy_steps,
};
use super::duplex;
use super::eos;
use super::state::{
    RState, WF_AFTER_TICK_VAL, WF_BUFFERED_VAL, WF_CORKED, WF_HWM, WF_LENGTH, WF_ONWRITE,
    WF_PENDINGCB, WF_WRITECB_VAL, WF_WRITELEN, WState, attach_closure_accessor,
    attach_short_accessor, create_writable_state, inherit_fn,
};
use super::utils::add_abort_signal;
use crate::flow::{self, Flow, FlowState, Got, Next};
use crate::node::buffer;
use crate::node::errors::Code;

const FILE: &str = "node:internal/streams/writable";

// ---- HostTables & class creation ---------------------------------------------------------------

#[cold]
fn writable_class(t: &mut HostTable) {
    t.file(FILE);
    t.function_class("Writable", 1, writable_ctor);
    let all = PropAttrs::ALL;
    anon_method(t, "pipe", 0, w_pipe);
    anon_method(t, "write", 3, w_write);
    anon_method(t, "cork", 0, w_cork);
    anon_method(t, "uncork", 0, w_uncork);
    old_method(t, "setDefaultEncoding", 1, w_set_default_encoding);
    anon_method(t, "_write", 3, w_under_write);
    t.item("_writev", StreamItem::NullSlot as u32).attrs(all);
    anon_method(t, "end", 3, w_end);

    t.on_class();
    t.item("WritableState", StreamItem::WritableStateClass as u32)
        .attrs(all);
    t.method(WellKnownSymbol::HAS_INSTANCE, 1, writable_has_instance)
        .attrs(PropAttrs::NONE)
        .constructs();
}

/// Zero-frame `short_getter_gc` for `Writable.prototype` bitmask properties.
#[inline(never)]
fn short_w_bit<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    data: Local<'s>,
    mask: u32,
    want: u32,
) -> Option<Local<'s>> {
    let data = data.as_array()?;
    let state = cx.read_site(&SITE_WRITABLE_STATE, this)?;
    if !state.is_object() {
        return (!cx.to_boolean(state)).then_some(Local::boolean(false));
    }
    let k_state = cx.as_key(cx.record_item(data, StreamItem::KState as usize)?)?;
    let bits = cx.field_at(state, k_state, 0)?.as_int32()? as u32;
    Some(Local::boolean((bits & mask) == want))
}

struct WProtoBit<const MASK: u32, const WANT: u32>;

impl<const MASK: u32, const WANT: u32> HostForm for WProtoBit<MASK, WANT> {
    #[inline]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        data: Local<'s>,
        _b: Local<'s>,
    ) -> Option<Local<'s>> {
        short_w_bit(cx, this, data, MASK, WANT)
    }
}

/// Zero-frame `short_getter_gc` for numeric fields of `_writableState` (`highWaterMark`, `corked`, `length`).
#[inline(never)]
fn short_w_field<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    data: Local<'s>,
    slot: usize,
    key_item: usize,
    missing: Local<'s>,
) -> Option<Local<'s>> {
    let data = data.as_array()?;
    let state = cx.read_site(&SITE_WRITABLE_STATE, this)?;
    if !state.is_object() {
        return if missing.is_undefined() {
            state.is_undefined_or_null().then_some(missing)
        } else {
            (!cx.to_boolean(state)).then_some(missing)
        };
    }
    let field_key = cx.as_key(cx.record_item(data, key_item)?)?;
    cx.field_at(state, field_key, slot)
}

struct WProtoField<const SLOT: usize, const KEY_ITEM: usize, const ZERO_IF_MISSING: bool>;

impl<const SLOT: usize, const KEY_ITEM: usize, const ZERO_IF_MISSING: bool> HostForm
    for WProtoField<SLOT, KEY_ITEM, ZERO_IF_MISSING>
{
    #[inline]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        data: Local<'s>,
        _b: Local<'s>,
    ) -> Option<Local<'s>> {
        let missing = if ZERO_IF_MISSING {
            Local::int32(0)
        } else {
            Local::undefined()
        };
        short_w_field(cx, this, data, SLOT, KEY_ITEM, missing)
    }
}

#[cold]
fn writable_proto_closed(t: &mut HostTable) {
    t.file(FILE);
    t.getter("closed", get_w_closed)
        .attrs(PropAttrs::NONE)
        .named("get")
        .short_getter_gc::<WProtoBit<K_CLOSED, K_CLOSED>>();
}

#[cold]
fn writable_proto_pair_getters(t: &mut HostTable) {
    t.file(FILE);
    t.getter("destroyed", get_w_destroyed)
        .named("get")
        .short_getter_gc::<WProtoBit<K_DESTROYED, K_DESTROYED>>();
}

#[cold]
fn writable_proto_rest_getters(t: &mut HostTable) {
    t.file(FILE);
    let none = PropAttrs::NONE;
    t.getter("writableFinished", get_w_finished)
        .attrs(none)
        .named("get")
        .short_getter_gc::<WProtoBit<W_FINISHED, W_FINISHED>>();
    t.getter("writableObjectMode", get_w_object_mode)
        .attrs(none)
        .named("get")
        .short_getter_gc::<WProtoBit<K_OBJECT_MODE, K_OBJECT_MODE>>();
    t.getter("writableBuffer", get_w_buffer)
        .attrs(none)
        .named("get");
    t.getter("writableEnded", get_w_ended)
        .attrs(none)
        .named("get")
        .short_getter_gc::<WProtoBit<W_ENDING, W_ENDING>>();
    t.getter("writableNeedDrain", get_w_need_drain)
        .attrs(none)
        .named("get")
        .short_getter_gc::<WProtoBit<{ K_DESTROYED | W_ENDING | W_NEED_DRAIN }, W_NEED_DRAIN>>();
    t.getter("writableHighWaterMark", get_w_hwm)
        .attrs(none)
        .named("get")
        .short_getter_gc::<WProtoField<WF_HWM, { StreamItem::KeyHighWaterMark as usize }, false>>();
    t.getter("writableCorked", get_w_corked)
        .attrs(none)
        .named("get")
        .short_getter_gc::<WProtoField<WF_CORKED, { StreamItem::KeyCorked as usize }, true>>();
    t.getter("writableLength", get_w_length)
        .attrs(none)
        .named("get")
        .short_getter_gc::<WProtoField<WF_LENGTH, { StreamItem::KeyLength as usize }, false>>();
    t.getter("errored", get_w_errored).attrs(none).named("get");
    // Node defines `writableAborted: { get: function() { ... } }` (constructible!).
    t.getter("writableAborted", get_w_aborted)
        .attrs(none)
        .named("get")
        .constructs();
}

#[cold]
fn writable_proto_tail(t: &mut HostTable) {
    t.file(FILE);
    let all = PropAttrs::ALL;
    t.method("destroy", 2, w_destroy)
        .named("")
        .attrs(all)
        .constructs();
    t.item("_undestroy", StreamItem::UndestroyFn as u32)
        .attrs(all);
    t.method("_destroy", 2, w_under_destroy)
        .named("")
        .attrs(all)
        .constructs();
    t.method(HostKey::Item(StreamItem::KRejection as u32), 1, w_rejection)
        .named("")
        .attrs(all)
        .constructs();
    t.method(WellKnownSymbol::ASYNC_DISPOSE, 0, w_async_dispose)
        .named("")
        .attrs(all);
}

#[cold]
pub(super) fn make_writable<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream_class: Local<'s, ep9_vm::JsFunction>,
) -> JsResult<()> {
    let class = cx.new_host_class(writable_class, d.value(), Some(stream_class))?;
    let proto = cx.get(class, "prototype")?;
    let Some(proto_obj) = proto.as_object() else {
        return Err(cx.throw_type_error("ep9_rt: Writable has no prototype"));
    };
    cx.define_host_members(proto_obj, writable_proto_closed, d.value())?;
    let parts_get = cx.new_object();
    cx.define_host_members(parts_get, writable_proto_pair_getters, d.value())?;
    attach_short_accessor(cx, proto_obj, parts_get, d, "destroyed", set_w_destroyed)?;
    attach_closure_accessor(cx, proto_obj, d, "writable", get_w_writable, set_w_writable)?;
    cx.define_host_members(proto_obj, writable_proto_rest_getters, d.value())?;
    cx.define_host_members(proto_obj, writable_proto_tail, d.value())?;

    let write_fn = cx.get(proto_obj, "write")?;
    d.put(cx, StreamItem::WritableClass, class.into())?;
    d.put(cx, StreamItem::WritableProto, proto)?;
    d.put(cx, StreamItem::WritableWriteFn, write_fn)?;
    Ok(())
}

// ---- Writable constructor & Symbol.hasInstance -------------------------------------------------

/// `Writable(options)` (writable.js:3156-3196).
fn writable_ctor<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let options = args.get(0);
    let writable_class = d.item(cx, StreamItem::WritableClass);

    let (target_this, constructed) = match new_target.as_object() {
        Some(nt) => {
            let is_direct = nt.value().is_same_bits(&writable_class);
            let proto = match cx.read_site(&SITE_PROTOTYPE, nt.into()) {
                Some(p) if p.is_object() => p,
                _ => {
                    let p = read_key(cx, d, nt.into(), StreamItem::KeyPrototype)?;
                    if p.is_object() {
                        p
                    } else {
                        cx.try_function_realm_intrinsic(nt, IntrinsicId::ObjectPrototype)?
                    }
                }
            };
            let inst: Local<'s> = cx.new_instance(proto).into();
            let expected_proto = d.item(cx, StreamItem::WritableProto);
            if !(is_direct && proto.is_same_bits(&expected_proto))
                && !cx.instance_of(inst, writable_class)?
            {
                return Ok(cx
                    .construct(writable_class, &[options], writable_class)?
                    .into());
            }
            (inst, true)
        }
        None => {
            if !cx.instance_of(this, writable_class)? {
                return Ok(cx
                    .construct(writable_class, &[options], writable_class)?
                    .into());
            }
            (this, false)
        }
    };

    // this._events ??= { close, error, prefinish, finish, drain }
    let existing_events = read_key(cx, d, target_this, StreamItem::KeyEvents)?;
    if existing_events.is_undefined_or_null() {
        let u = Local::undefined();
        let events = make_literal(cx, d, StreamItem::WEventsLike, &[u, u, u, u, u])?;
        write_key(cx, d, target_this, StreamItem::KeyEvents, events.into())?;
    }

    let ws = create_writable_state(cx, d, options, target_this, false, None)?;
    write_key(cx, d, target_this, StreamItem::KeyWritableState, ws)?;

    if cx.to_boolean(options) {
        if read_key(cx, d, options, StreamItem::KeyWrite)?.is_callable() {
            let w = read_key(cx, d, options, StreamItem::KeyWrite)?;
            write_key(cx, d, target_this, StreamItem::KeyUnderWrite, w)?;
        }
        if read_name(cx, options, "writev")?.is_callable() {
            let wv = read_name(cx, options, "writev")?;
            write_key(cx, d, target_this, StreamItem::KeyUnderWritev, wv)?;
        }
        if read_key(cx, d, options, StreamItem::KeyDestroy)?.is_callable() {
            let dest = read_key(cx, d, options, StreamItem::KeyDestroy)?;
            write_key(cx, d, target_this, StreamItem::KeyUnderDestroy, dest)?;
        }
        if read_name(cx, options, "final")?.is_callable() {
            let fin = read_name(cx, options, "final")?;
            write_key(cx, d, target_this, StreamItem::KeyUnderFinal, fin)?;
        }
        if read_name(cx, options, "construct")?.is_callable() {
            let con = read_name(cx, options, "construct")?;
            write_key(cx, d, target_this, StreamItem::KeyUnderConstruct, con)?;
        }
        if truthy_name(cx, options, "signal")? {
            let sig = read_name(cx, options, "signal")?;
            add_abort_signal(cx, d, sig, target_this)?;
        }
    }

    // Stream.call(this, options)
    let stream_ctor = d.item(cx, StreamItem::StreamClass);
    cx.call(stream_ctor, target_this, &[options])?;

    let under_construct = read_under_construct(cx, d, target_this)?;
    if !under_construct.is_undefined_or_null() {
        let state = cx.new_record(&[d.value(), target_this]);
        let cb: Local<'s> = cx
            .new_builtin_closure(writable_on_constructed_cb, "", 0, state)
            .into();
        construct_stream(cx, d, target_this, cb)?;
    }

    Ok(if constructed {
        target_this
    } else {
        Local::undefined()
    })
}

fn writable_on_constructed_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some((s, d)) = closure_state(cx, &args)? else {
        return Ok(Local::undefined());
    };
    let stream = slot(cx, s, 1);
    let ws = read_wstate(cx, d, stream)?;
    invoke_key(
        cx,
        d,
        ws,
        StreamItem::KOnConstructed,
        "this._writableState[kOnConstructed]",
        &[stream],
    )?;
    Ok(Local::undefined())
}

/// `Writable[Symbol.hasInstance](instance)` (writable.js:3198-3206).
fn writable_has_instance<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let nt = new_target.as_object();
    let this = match nt {
        None => this,
        Some(target) => new_this(cx, target)?,
    };
    let instance = args.get(0);
    let fn_has = d.item(cx, StreamItem::FnHasInstance);
    let r = cx.call(fn_has, this, &[instance])?;
    let res = if cx.to_boolean(r) {
        Local::boolean(true)
    } else if !this.is_same_bits(&d.item(cx, StreamItem::WritableClass)) {
        Local::boolean(false)
    } else if !cx.to_boolean(instance) {
        instance
    } else {
        let ws = read_wstate(cx, d, instance)?;
        let ws_class = d.item(cx, StreamItem::WritableStateClass);
        Local::boolean(cx.instance_of(ws, ws_class)?)
    };
    Ok(if nt.is_some() && !res.is_object() {
        this
    } else {
        res
    })
}

// ---- Writable.prototype.write / _write / writeOrBuffer / onwrite -------------------------------

/// Hot constructible method `Writable.prototype.write(chunk, encoding, cb)` (writable.js:3275).
fn w_write<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    cx.check_native_stack()?;
    let d = StreamData::of(cx, &args)?;
    let nt = new_target.as_object();
    let this = match nt {
        None => this,
        Some(target) => new_this(cx, target)?,
    };
    let chunk = args.get(0);
    let mut encoding = args.get(1);
    let mut cb = args.get(2);

    let state = read_site_or(
        cx,
        d,
        &SITE_WRITABLE_STATE,
        this,
        StreamItem::KeyWritableState,
    )?;
    let ws = WState::open(cx, d, state);

    // ep9 fast-file path for process.stdout / process.stderr (`node/tty.rs`).
    if !state.is_undefined_or_null() {
        let bits = ws.bits(cx, d)?;
        if (bits & W_FAST_MASK) == W_FAST_READY
            && let Some(done) = try_fast_file_write(cx, d, this, ws, chunk, encoding, cb)?
        {
            return Ok(if nt.is_some() { this } else { done });
        }
    }

    if encoding.is_callable() {
        cb = encoding;
        encoding = Local::null();
    }

    let r = internal_write(cx, d, this, state, chunk, encoding, cb)?;
    let res = Local::boolean(r.as_bool() == Some(true));
    Ok(if nt.is_some() { this } else { res })
}

#[cold]
#[inline(never)]
fn try_fast_file_write<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    ws: WState<'s>,
    chunk: Local<'s>,
    encoding: Local<'s>,
    mut cb: Local<'s>,
) -> JsResult<Option<Local<'s>>> {
    let chunk_ok =
        chunk.is_string() || chunk.is_null() || (chunk.is_object() && !chunk.is_callable());
    if !chunk_ok {
        return Ok(None);
    }
    let enc_ok =
        encoding.is_undefined() || encoding.is_callable() || is_str_eq(cx, encoding, "utf8")?;
    if !enc_ok {
        return Ok(None);
    }
    let file = read_key(cx, d, ws.obj, StreamItem::KFastFile)?;
    let own = read_key(cx, d, file, StreamItem::KeyOwn)?;
    let under_w = read_site_cold(cx, d, &SITE_UNDER_WRITE, this, StreamItem::KeyUnderWrite)?;
    if !under_w.is_same_bits(&own) {
        return Ok(None);
    }
    let write_fn = read_key(cx, d, file, StreamItem::KeyWrite)?;
    let wrote = call_method(cx, write_fn, file, "file.write", &[chunk])?;
    if !cx.to_boolean(wrote) {
        return Ok(None);
    }
    if encoding.is_callable() {
        cb = encoding;
    }
    if cb.is_callable() {
        after_fast_write(cx, d, this, ws.obj, file, cb)?;
    }
    Ok(Some(Local::boolean(true)))
}

/// `_write(stream, chunk, encoding, cb)` (writable.js:3213-3273).
/// Returns `Local::boolean(true | false)` or an Error object (for `end()`).
fn internal_write<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    state: Local<'s>,
    mut chunk: Local<'s>,
    mut encoding: Local<'s>,
    mut cb: Local<'s>,
) -> JsResult<Local<'s>> {
    if !cb.is_callable() {
        cb = d.item(cx, StreamItem::NopFn);
    }
    if chunk.is_null() {
        return Err(throw_code_error(cx, Code::StreamNullValues, None));
    }

    let mut ws = WState::open(cx, d, state);
    let mut bits = ws.bits(cx, d)?;
    let mut js_ran = false;

    if (bits & K_OBJECT_MODE) == 0 {
        if !cx.to_boolean(encoding) {
            if (bits & W_DEFAULT_UTF8_ENCODING) != 0 {
                encoding = d.item(cx, StreamItem::KeyUtf8);
            } else {
                encoding = read_key(cx, d, state, StreamItem::KeyDefaultEncoding)?;
                js_ran = true;
            }
        } else {
            let buf_str = d.item(cx, StreamItem::KeyBufferStr);
            if !encoding.is_same_bits(&buf_str) && !is_str_eq(cx, encoding, "buffer")? {
                if !buffer_is_encoding(cx, d, encoding)? {
                    return Err(buffer::check::unknown_encoding(cx, encoding));
                }
                js_ran = true;
            }
        }

        if chunk.is_string() {
            let buf_str = d.item(cx, StreamItem::KeyBufferStr);
            let utf8_str = d.item(cx, StreamItem::KeyUtf8);
            if encoding.is_same_bits(&buf_str)
                || (!encoding.is_same_bits(&utf8_str) && is_str_eq(cx, encoding, "buffer")?)
            {
                return Err(buffer::check::unknown_encoding(cx, encoding));
            }
            if js_ran {
                ws = WState::open(cx, d, state);
                bits = ws.bits(cx, d)?;
            }
            if (bits & W_DECODE_STRINGS) != 0 {
                chunk = buffer_from(cx, d, chunk, encoding)?;
                encoding = buf_str;
                js_ran = true;
            }
        } else {
            let (is_buf, buf_js) = is_buffer_instance(cx, d, chunk)?;
            if buf_js {
                js_ran = true;
            }
            if is_buf {
                encoding = d.item(cx, StreamItem::KeyBufferStr);
            } else if is_abv(cx, d, chunk)? {
                chunk = u8_to_buffer(cx, d, chunk)?;
                encoding = d.item(cx, StreamItem::KeyBufferStr);
                js_ran = true;
            } else {
                return Err(throw_arg_type(
                    cx,
                    "chunk",
                    &["string", "Buffer", "TypedArray", "DataView"],
                    chunk,
                ));
            }
        }
    }

    if js_ran {
        ws = WState::open(cx, d, state);
        bits = ws.bits(cx, d)?;
    }

    if (bits & (W_ENDING | K_DESTROYED)) != 0 {
        return write_error_path(cx, d, stream, bits, cb);
    }

    if (bits & W_FAST) != 0 {
        migrate_fast_tick(cx, d, state, &mut bits)?;
        ws = WState::open(cx, d, state);
    }

    let pending = ws.get(cx, d, WF_PENDINGCB, StreamItem::KeyPendingcb)?;
    let pending_js = pending.as_int32().is_none() || !ws.is_fast();
    let next_pending = add_i32(cx, pending, 1)?;
    ws.set(cx, d, WF_PENDINGCB, StreamItem::KeyPendingcb, next_pending)?;
    if pending_js {
        ws = WState::open(cx, d, state);
        bits = ws.bits(cx, d)?;
    }

    write_or_buffer(
        cx,
        d,
        stream,
        ws,
        bits,
        WriteReq {
            chunk,
            encoding,
            cb,
        },
    )
}

#[derive(Clone, Copy)]
struct WriteReq<'s> {
    chunk: Local<'s>,
    encoding: Local<'s>,
    cb: Local<'s>,
}

#[cold]
#[inline(never)]
fn write_error_path<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    bits: u32,
    cb: Local<'s>,
) -> JsResult<Local<'s>> {
    let err = if (bits & W_ENDING) != 0 {
        make_code_error(cx, Code::StreamWriteAfterEnd, None)?
    } else {
        make_code_error(cx, Code::StreamDestroyed, Some("write"))?
    };
    next_tick(cx, d, cb, &[err])?;
    error_or_destroy(cx, d, stream, err, true)?;
    Ok(err)
}

#[cold]
#[inline(never)]
fn migrate_fast_tick<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    state: Local<'s>,
    bits: &mut u32,
) -> JsResult<()> {
    let file = read_key(cx, d, state, StreamItem::KFastFile)?;
    let tick = read_key(cx, d, file, StreamItem::KeyTick)?;
    if !tick.is_undefined() {
        write_key(cx, d, state, StreamItem::KAfterWriteTickInfoVal, tick)?;
        write_key(cx, d, file, StreamItem::KeyTick, Local::undefined())?;
        *bits |= W_AFTER_WRITE_PENDING | W_AFTER_WRITE_TICK_INFO;
        set_state_bits(cx, d, state, *bits)?;
    }
    Ok(())
}

/// Computes `chunk.length` without running JS for strings and plain TypedArrays/Buffers.
/// Returns `(length, js_may_have_run)`.
#[inline(always)]
pub(super) fn chunk_len<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    chunk: Local<'s>,
) -> JsResult<(Local<'s>, bool)> {
    if let Some(s) = chunk.as_string() {
        return Ok((Local::number(cx.string_len(s) as f64), false));
    }
    if cx.typed_array_element(chunk).is_some()
        && cx.have_plain_view_members([chunk])
        && let Some(n) = cx.typed_array_length(chunk)?
    {
        return Ok((Local::number(n as f64), false));
    }
    let key = d.key_here(cx, StreamItem::KeyLength)?;
    Ok((cx.read_prop_here(chunk, key)?, true))
}

/// `writeOrBuffer(stream, state, chunk, encoding, callback)` (writable.js:3325-3367).
#[inline(never)]
fn write_or_buffer<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    mut ws: WState<'s>,
    mut bits: u32,
    req: WriteReq<'s>,
) -> JsResult<Local<'s>> {
    let (len, mut js_ran) = if (bits & K_OBJECT_MODE) != 0 {
        (Local::int32(1), false)
    } else {
        chunk_len(cx, d, req.chunk)?
    };
    if js_ran {
        ws = WState::open(cx, d, ws.obj);
    }

    let cur_len = ws.get(cx, d, WF_LENGTH, StreamItem::KeyLength)?;
    if cur_len.as_number().is_none() || len.as_number().is_none() || !ws.is_fast() {
        js_ran = true;
    }
    let new_len = add_vals(cx, cur_len, len)?;
    ws.set(cx, d, WF_LENGTH, StreamItem::KeyLength, new_len)?;

    if js_ran {
        ws = WState::open(cx, d, ws.obj);
        bits = ws.bits(cx, d)?;
    }

    let nop = d.item(cx, StreamItem::NopFn);
    if (bits & (W_WRITING | K_ERRORED | W_CORKED | K_CONSTRUCTED)) != K_CONSTRUCTED {
        buffer_write(cx, d, ws, &mut bits, req, nop)?;
        ws = WState::open(cx, d, ws.obj);
    } else {
        ws.set(cx, d, WF_WRITELEN, StreamItem::KeyWritelen, len)?;
        if !req.cb.is_same_bits(&nop) {
            ws.set(cx, d, WF_WRITECB_VAL, StreamItem::KWriteCbVal, req.cb)?;
            bits |= W_WRITE_CB;
        }
        bits |= W_WRITING | W_SYNC | W_EXPECT_WRITE_CB;
        ws.set_bits(cx, d, bits)?;
        let onwrite = ws.get(cx, d, WF_ONWRITE, StreamItem::KeyOnwrite)?;
        let f = read_site_or(cx, d, &SITE_UNDER_WRITE, stream, StreamItem::KeyUnderWrite)?;
        if cx.runs_host(f, duplex::t_under_write) {
            duplex::t_write_steps(cx, d, stream, req.chunk, req.encoding, onwrite)?;
        } else {
            call_method(
                cx,
                f,
                stream,
                "stream._write",
                &[req.chunk, req.encoding, onwrite],
            )?;
        }

        // Re-open state: user `_write` may have called `onwrite` synchronously or mutated shape.
        ws = WState::open(cx, d, ws.obj);
        bits = ws.bits(cx, d)? & !W_SYNC;
        ws.set_bits(cx, d, bits)?;
    }

    let final_len = ws.get(cx, d, WF_LENGTH, StreamItem::KeyLength)?;
    let hwm = ws.get(cx, d, WF_HWM, StreamItem::KeyHighWaterMark)?;
    let ret_js = final_len.as_number().is_none() || hwm.as_number().is_none() || !ws.is_fast();
    let mut ret = lt_vals(cx, final_len, hwm)?;
    if !ret {
        let check_len = if ret_js {
            read_key(cx, d, ws.obj, StreamItem::KeyLength)?
        } else {
            final_len
        };
        ret = is_zero(check_len);
    }
    if !ret {
        if ret_js {
            bits = state_bits(cx, d, ws.obj)? | W_NEED_DRAIN;
            set_state_bits(cx, d, ws.obj, bits)?;
        } else {
            bits |= W_NEED_DRAIN;
            ws.set_bits(cx, d, bits)?;
        }
    } else if ret_js {
        bits = state_bits(cx, d, ws.obj)?;
    }
    Ok(Local::boolean(
        ret && (bits & (K_DESTROYED | K_ERRORED)) == 0,
    ))
}

#[inline(always)]
pub(super) fn lt_vals<'s>(cx: &mut Cx<'s>, a: Local<'s>, b: Local<'s>) -> JsResult<bool> {
    if let (Some(x), Some(y)) = (a.as_number(), b.as_number()) {
        return Ok(x < y);
    }
    lt_vals_slow(cx, a, b)
}

#[cold]
#[inline(never)]
fn lt_vals_slow<'s>(cx: &mut Cx<'s>, a: Local<'s>, b: Local<'s>) -> JsResult<bool> {
    let x = cx.to_number(a)?;
    let y = cx.to_number(b)?;
    Ok(x < y)
}

#[inline(never)]
fn buffer_write<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    ws: WState<'s>,
    bits: &mut u32,
    req: WriteReq<'s>,
    nop: Local<'s>,
) -> JsResult<()> {
    let list = if (*bits & W_BUFFERED) == 0 {
        *bits |= W_BUFFERED;
        ws.set_bits(cx, d, *bits)?;
        let arr: Local<'s> = cx.new_array().into();
        ws.set(cx, d, WF_BUFFERED_VAL, StreamItem::KBufferedVal, arr)?;
        arr
    } else {
        ws.get(cx, d, WF_BUFFERED_VAL, StreamItem::KBufferedVal)?
    };

    let entry = make_literal(
        cx,
        d,
        StreamItem::BufEntryLike,
        &[req.chunk, req.encoding, req.cb],
    )?;
    array_push(cx, d, list, entry.into(), "state[kBufferedValue].push")?;
    *bits = state_bits(cx, d, ws.obj)?;

    if (*bits & W_ALL_BUFFERS) != 0 {
        let buf_str = d.item(cx, StreamItem::KeyBufferStr);
        if !req.encoding.is_same_bits(&buf_str) && !is_str_eq(cx, req.encoding, "buffer")? {
            *bits &= !W_ALL_BUFFERS;
            set_state_bits(cx, d, ws.obj, *bits)?;
        }
    }
    if (*bits & W_ALL_NOOP) != 0 && !req.cb.is_same_bits(&nop) {
        *bits &= !W_ALL_NOOP;
        set_state_bits(cx, d, ws.obj, *bits)?;
    }
    Ok(())
}

/// `doWrite(stream, state, writev, len, req)` (writable.js:3369-3383).
fn do_write<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    state: Local<'s>,
    writev: bool,
    len: Local<'s>,
    req: WriteReq<'s>,
) -> JsResult<()> {
    let mut ws = WState::open(cx, d, state);
    ws.set(cx, d, WF_WRITELEN, StreamItem::KeyWritelen, len)?;
    let nop = d.item(cx, StreamItem::NopFn);
    let mut bits = ws.bits(cx, d)?;
    if !req.cb.is_same_bits(&nop) {
        ws.set(cx, d, WF_WRITECB_VAL, StreamItem::KWriteCbVal, req.cb)?;
        bits |= W_WRITE_CB;
    }
    bits |= W_WRITING | W_SYNC | W_EXPECT_WRITE_CB;
    ws.set_bits(cx, d, bits)?;
    let onwrite = ws.get(cx, d, WF_ONWRITE, StreamItem::KeyOnwrite)?;

    if (bits & K_DESTROYED) != 0 {
        let err = make_code_error(cx, Code::StreamDestroyed, Some("write"))?;
        call_method(cx, onwrite, state, "state.onwrite", &[err])?;
    } else if writev {
        let f = read_site_cold(
            cx,
            d,
            &SITE_UNDER_WRITEV,
            stream,
            StreamItem::KeyUnderWritev,
        )?;
        call_method(cx, f, stream, "stream._writev", &[req.chunk, onwrite])?;
    } else {
        let f = read_site_cold(cx, d, &SITE_UNDER_WRITE, stream, StreamItem::KeyUnderWrite)?;
        call_method(
            cx,
            f,
            stream,
            "stream._write",
            &[req.chunk, req.encoding, onwrite],
        )?;
    }

    ws = WState::open(cx, d, state);
    bits = ws.bits(cx, d)? & !W_SYNC;
    ws.set_bits(cx, d, bits)
}

/// Creates the per-stream arrow function `(er) => onwrite(stream, er)`.
pub(super) fn make_onwrite_cb<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
) -> Local<'s> {
    let pair = cx.new_record(&[d.value(), stream]);
    cx.new_builtin_closure(onwrite_cb, "", 1, pair).into()
}

pub(super) fn onwrite_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some((pair, d)) = closure_state(cx, &args)? else {
        return Ok(Local::undefined());
    };
    let stream = slot(cx, pair, 1);
    onwrite(cx, d, stream, args.get(0))?;
    Ok(Local::undefined())
}

/// `onwriteError(stream, state, er, cb)` (writable.js:3385-3397).
pub(super) fn host_onwrite_error<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    onwrite_error(cx, d, args.get(0), args.get(1), args.get(2), args.get(3))?;
    Ok(Local::undefined())
}

fn onwrite_error<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    state: Local<'s>,
    er: Local<'s>,
    cb: Local<'s>,
) -> JsResult<()> {
    let ws = WState::open(cx, d, state);
    let pending = ws.get(cx, d, WF_PENDINGCB, StreamItem::KeyPendingcb)?;
    let next_pending = add_i32(cx, pending, -1)?;
    ws.set(cx, d, WF_PENDINGCB, StreamItem::KeyPendingcb, next_pending)?;
    if cb.is_callable() {
        cx.call(cb, Local::undefined(), &[er])?;
    }
    error_buffer(cx, d, state)?;
    error_or_destroy(cx, d, stream, er, false)
}

/// `onwrite(stream, er)` (writable.js:3399-3490).
pub(super) fn onwrite<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    er: Local<'s>,
) -> JsResult<()> {
    let state = read_site_or(
        cx,
        d,
        &SITE_WRITABLE_STATE,
        stream,
        StreamItem::KeyWritableState,
    )?;
    let mut ws = WState::open(cx, d, state);
    let mut bits = ws.bits(cx, d)?;

    if (bits & W_EXPECT_WRITE_CB) == 0 {
        let err = make_code_error(cx, Code::MultipleCallback, None)?;
        return error_or_destroy(cx, d, stream, err, false);
    }

    let sync = (bits & W_SYNC) != 0;
    let nop = d.item(cx, StreamItem::NopFn);
    let cb = if (bits & W_WRITE_CB) != 0 {
        ws.get(cx, d, WF_WRITECB_VAL, StreamItem::KWriteCbVal)?
    } else {
        nop
    };

    // state.writecb = null;
    ws.set(
        cx,
        d,
        WF_WRITECB_VAL,
        StreamItem::KWriteCbVal,
        Local::null(),
    )?;
    bits &= !(W_WRITE_CB | W_WRITING | W_EXPECT_WRITE_CB);
    ws.set_bits(cx, d, bits)?;

    let len = ws.get(cx, d, WF_LENGTH, StreamItem::KeyLength)?;
    let wlen = ws.get(cx, d, WF_WRITELEN, StreamItem::KeyWritelen)?;
    let rem = sub_vals(cx, len, wlen)?;
    ws.set(cx, d, WF_LENGTH, StreamItem::KeyLength, rem)?;
    ws.set(cx, d, WF_WRITELEN, StreamItem::KeyWritelen, Local::int32(0))?;

    if cx.to_boolean(er) {
        onwrite_failed(cx, d, stream, ws, bits, er, cb)
    } else {
        if (bits & W_BUFFERED) != 0 {
            clear_buffer(cx, d, stream, state)?;
            ws = WState::open(cx, d, state);
            bits = ws.bits(cx, d)?;
        }

        if sync {
            let cur_len = ws.get(cx, d, WF_LENGTH, StreamItem::KeyLength)?;
            let need_drain = (bits & W_NEED_DRAIN) != 0 && is_zero(cur_len);
            let is_nop = cb.is_same_bits(&nop);
            // Node 24.22.1 precedence in lib/internal/streams/writable.js:
            // `(state[kState] & kDestroyed !== 0)` evaluates `state[kState] & 1` (`kObjectMode`).
            let need_tick = need_drain || (bits & 1) != 0 || !is_nop;

            if is_nop {
                if (bits & W_AFTER_WRITE_PENDING) == 0 && need_tick {
                    let f = shared_fn(
                        cx,
                        d,
                        StreamItem::AfterWriteFn,
                        "afterWrite",
                        4,
                        host_after_write,
                    )?;
                    next_tick(cx, d, f, &[stream, state, Local::int32(1), cb])?;
                    bits = ws.bits(cx, d)? | W_AFTER_WRITE_PENDING;
                    ws.set_bits(cx, d, bits)?;
                } else {
                    let p = ws.get(cx, d, WF_PENDINGCB, StreamItem::KeyPendingcb)?;
                    let np = add_i32(cx, p, -1)?;
                    ws.set(cx, d, WF_PENDINGCB, StreamItem::KeyPendingcb, np)?;
                    if (bits & W_ENDING) != 0 {
                        finish_maybe(cx, d, stream, state, true)?;
                    }
                }
            } else if (bits & W_AFTER_WRITE_TICK_INFO) != 0 {
                let info = ws.get(cx, d, WF_AFTER_TICK_VAL, StreamItem::KAfterWriteTickInfoVal)?;
                let info_cb = read_tick_field(cx, d, info, 1, StreamItem::KeyCb)?;
                if cx.is_strictly_equal(info_cb, cb) {
                    let cnt = read_tick_field(cx, d, info, 0, StreamItem::KeyCount)?;
                    let next_cnt = add_i32(cx, cnt, 1)?;
                    write_tick_field(cx, d, info, 0, StreamItem::KeyCount, next_cnt)?;
                } else {
                    schedule_after_write_tick(cx, d, stream, ws, cb)?;
                }
            } else if need_tick {
                schedule_after_write_tick(cx, d, stream, ws, cb)?;
            } else {
                let p = ws.get(cx, d, WF_PENDINGCB, StreamItem::KeyPendingcb)?;
                let np = add_i32(cx, p, -1)?;
                ws.set(cx, d, WF_PENDINGCB, StreamItem::KeyPendingcb, np)?;
                if (bits & W_ENDING) != 0 {
                    finish_maybe(cx, d, stream, state, true)?;
                }
            }
        } else {
            after_write(cx, d, stream, state, Local::int32(1), cb)?;
        }
        Ok(())
    }
}

#[cold]
#[inline(never)]
fn onwrite_failed<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    ws: WState<'s>,
    mut bits: u32,
    er: Local<'s>,
    cb: Local<'s>,
) -> JsResult<()> {
    let sync = (bits & W_SYNC) != 0;
    let _ = read_name(cx, er, "stack")?;
    bits = state_bits(cx, d, ws.obj)?;
    if (bits & K_ERRORED) == 0 {
        write_key(cx, d, ws.obj, StreamItem::KErroredVal, er)?;
        bits = state_bits(cx, d, ws.obj)? | K_ERRORED;
        set_state_bits(cx, d, ws.obj, bits)?;
    }
    let r_state = read_site_or(
        cx,
        d,
        &SITE_READABLE_STATE,
        stream,
        StreamItem::KeyReadableState,
    )?;
    if cx.to_boolean(r_state) && !truthy_key(cx, d, r_state, StreamItem::KeyErrored)? {
        write_key(cx, d, r_state, StreamItem::KeyErrored, er)?;
    }
    if sync {
        let f = shared_fn(
            cx,
            d,
            StreamItem::OnwriteErrorFn,
            "onwriteError",
            4,
            host_onwrite_error,
        )?;
        next_tick(cx, d, f, &[stream, ws.obj, er, cb])
    } else {
        onwrite_error(cx, d, stream, ws.obj, er, cb)
    }
}

#[inline(always)]
fn schedule_after_write_tick<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    mut ws: WState<'s>,
    cb: Local<'s>,
) -> JsResult<()> {
    let info = make_literal(
        cx,
        d,
        StreamItem::TickInfoLike,
        &[Local::int32(1), cb, stream, ws.obj],
    )?;
    ws.set(
        cx,
        d,
        WF_AFTER_TICK_VAL,
        StreamItem::KAfterWriteTickInfoVal,
        info.into(),
    )?;
    let f = shared_fn(
        cx,
        d,
        StreamItem::AfterWriteTickFn,
        "afterWriteTick",
        1,
        host_after_write_tick,
    )?;
    next_tick(cx, d, f, &[info.into()])?;
    ws = WState::open(cx, d, ws.obj);
    let next_bits = ws.bits(cx, d)? | W_AFTER_WRITE_PENDING | W_AFTER_WRITE_TICK_INFO;
    ws.set_bits(cx, d, next_bits)
}

#[inline(always)]
fn read_tick_field<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    info: Local<'s>,
    slot: usize,
    key: StreamItem,
) -> JsResult<Local<'s>> {
    if let Some(like) = d.item(cx, StreamItem::TickInfoLike).as_object()
        && let Some(v) = cx.field_of(info, like, slot)
    {
        return Ok(v);
    }
    read_key(cx, d, info, key)
}

#[inline(always)]
fn write_tick_field<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    info: Local<'s>,
    slot: usize,
    key: StreamItem,
    v: Local<'s>,
) -> JsResult<()> {
    if let Some(like) = d.item(cx, StreamItem::TickInfoLike).as_object()
        && cx.set_field_of(info, like, slot, v)
    {
        return Ok(());
    }
    write_key(cx, d, info, key, v)
}

/// `afterWriteTick({ stream, state, count, cb })` (writable.js:3544-3549).
pub(super) fn host_after_write_tick<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let info = args.get(0);
    let (stream, state, count, cb) = if let Some(like) =
        d.item(cx, StreamItem::TickInfoLike).as_object()
        && let Some(f) = cx.fields_like(info, like)
        && let (Some(c), Some(cb), Some(s), Some(st)) = (
            cx.field(&f, 0),
            cx.field(&f, 1),
            cx.field(&f, 2),
            cx.field(&f, 3),
        ) {
        (s, st, c, cb)
    } else {
        (
            read_key(cx, d, info, StreamItem::KeyStream)?,
            read_key(cx, d, info, StreamItem::KeyState)?,
            read_key(cx, d, info, StreamItem::KeyCount)?,
            read_key(cx, d, info, StreamItem::KeyCb)?,
        )
    };
    let ws = WState::open(cx, d, state);
    let mut bits = ws.bits(cx, d)?;
    if (bits & W_FAST) != 0 {
        let file = read_key(cx, d, state, StreamItem::KFastFile)?;
        write_key(cx, d, file, StreamItem::KeyTick, Local::undefined())?;
    }
    bits &= !W_AFTER_WRITE_TICK_INFO;
    ws.set_bits(cx, d, bits)?;
    ws.set(
        cx,
        d,
        WF_AFTER_TICK_VAL,
        StreamItem::KAfterWriteTickInfoVal,
        Local::null(),
    )?;
    after_write(cx, d, stream, state, count, cb)?;
    Ok(Local::undefined())
}

/// `afterWrite(stream, state, count, cb)` (writable.js:3551-3572).
pub(super) fn host_after_write<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    after_write(cx, d, args.get(0), args.get(1), args.get(2), args.get(3))?;
    Ok(Local::undefined())
}

fn after_write<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    state: Local<'s>,
    count: Local<'s>,
    cb: Local<'s>,
) -> JsResult<()> {
    let mut ws = WState::open(cx, d, state);
    let mut bits = ws.bits(cx, d)? & !W_AFTER_WRITE_PENDING;
    ws.set_bits(cx, d, bits)?;

    let len = ws.get(cx, d, WF_LENGTH, StreamItem::KeyLength)?;
    if (bits & (W_ENDING | W_NEED_DRAIN | K_DESTROYED)) == W_NEED_DRAIN && is_zero(len) {
        bits &= !W_NEED_DRAIN;
        ws.set_bits(cx, d, bits)?;
        let drain = d.item(cx, StreamItem::KeyDrain);
        emit(cx, d, stream, &[drain])?;
        ws = WState::open(cx, d, state);
    }

    if let Some(mut n) = count.as_int32() {
        let null = Local::null();
        while n > 0 {
            n -= 1;
            let p = ws.get(cx, d, WF_PENDINGCB, StreamItem::KeyPendingcb)?;
            let np = add_i32(cx, p, -1)?;
            ws.set(cx, d, WF_PENDINGCB, StreamItem::KeyPendingcb, np)?;
            cx.call(cb, Local::undefined(), &[null])?;
            ws = WState::open(cx, d, state);
        }
    } else {
        after_write_count_slow(cx, d, state, count, cb)?;
        ws = WState::open(cx, d, state);
    }

    bits = ws.bits(cx, d)?;
    if (bits & K_DESTROYED) != 0 {
        error_buffer(cx, d, state)?;
        bits = state_bits(cx, d, state)?;
    }
    if (bits & W_ENDING) != 0 {
        finish_maybe(cx, d, stream, state, true)?;
    }
    Ok(())
}

/// Non-int32 fallback matching JS `while (count-- > 0)` (coerces `count` via `ToNumber` after drain).
#[cold]
#[inline(never)]
fn after_write_count_slow<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    state: Local<'s>,
    count: Local<'s>,
    cb: Local<'s>,
) -> JsResult<()> {
    let mut n = cx.to_number(count)?;
    let null = Local::null();
    while n > 0.0 {
        cx.poll_interrupt()?;
        n -= 1.0;
        let p = read_key(cx, d, state, StreamItem::KeyPendingcb)?;
        let np = add_i32(cx, p, -1)?;
        write_key(cx, d, state, StreamItem::KeyPendingcb, np)?;
        cx.call(cb, Local::undefined(), &[null])?;
    }
    Ok(())
}

// ---- fastWrites (process.stdout / process.stderr, writable.js:3492-3542) ------------------------

fn after_fast_write<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    state: Local<'s>,
    file: Local<'s>,
    cb: Local<'s>,
) -> JsResult<()> {
    let ws = WState::open(cx, d, state);
    let p = ws.get(cx, d, WF_PENDINGCB, StreamItem::KeyPendingcb)?;
    let np = add_i32(cx, p, 1)?;
    ws.set(cx, d, WF_PENDINGCB, StreamItem::KeyPendingcb, np)?;

    let mut tick = read_key(cx, d, file, StreamItem::KeyTick)?;
    if tick.is_undefined() && (ws.bits(cx, d)? & W_AFTER_WRITE_TICK_INFO) != 0 {
        tick = ws.get(cx, d, WF_AFTER_TICK_VAL, StreamItem::KAfterWriteTickInfoVal)?;
    }
    let tick_cb = if !tick.is_undefined() {
        Some(read_key(cx, d, tick, StreamItem::KeyCb)?)
    } else {
        None
    };
    if let Some(tcb) = tick_cb
        && cx.is_strictly_equal(tcb, cb)
    {
        let cnt = read_key(cx, d, tick, StreamItem::KeyCount)?;
        let next = add_i32(cx, cnt, 1)?;
        write_key(cx, d, tick, StreamItem::KeyCount, next)?;
    } else {
        let next_tick_obj = make_literal(
            cx,
            d,
            StreamItem::FastTickLike,
            &[Local::int32(1), cb, stream, state, file],
        )?;
        write_key(cx, d, file, StreamItem::KeyTick, next_tick_obj.into())?;
        let f = shared_fn(
            cx,
            d,
            StreamItem::AfterFastTickFn,
            "afterFastTick",
            1,
            host_after_fast_tick,
        )?;
        next_tick(cx, d, f, &[next_tick_obj.into()])?;
    }
    Ok(())
}

pub(super) fn host_after_fast_tick<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let tick = args.get(0);
    let stream = read_key(cx, d, tick, StreamItem::KeyStream)?;
    let state = read_key(cx, d, tick, StreamItem::KeyState)?;
    let file = read_key(cx, d, tick, StreamItem::KeyFile)?;
    let cb = read_key(cx, d, tick, StreamItem::KeyCb)?;
    write_key(cx, d, file, StreamItem::KeyTick, Local::undefined())?;

    if (state_bits(cx, d, state)? & (W_AFTER_WRITE_PENDING | W_NEED_DRAIN)) != 0 {
        let f = shared_fn(
            cx,
            d,
            StreamItem::AfterWriteTickFn,
            "afterWriteTick",
            1,
            host_after_write_tick,
        )?;
        return cx.call(f, Local::undefined(), &[tick]);
    }
    let raw_count = read_key(cx, d, tick, StreamItem::KeyCount)?;
    if let Some(mut count) = raw_count.as_int32() {
        let null = Local::null();
        while count > 0 {
            count -= 1;
            let p = read_key(cx, d, state, StreamItem::KeyPendingcb)?;
            let np = add_i32(cx, p, -1)?;
            write_key(cx, d, state, StreamItem::KeyPendingcb, np)?;
            cx.call(cb, Local::undefined(), &[null])?;
        }
    } else {
        after_write_count_slow(cx, d, state, raw_count, cb)?;
    }
    if (state_bits(cx, d, state)? & (K_DESTROYED | W_ENDING)) != 0 {
        after_write(cx, d, stream, state, Local::int32(0), cb)?;
    }
    Ok(Local::undefined())
}

#[cold]
pub(super) fn make_fast_writes<'s>(cx: &mut Cx<'s>, d: StreamData<'s>) -> JsResult<Local<'s>> {
    let o = cx.new_object();
    cx.define_host_members(o, fast_writes_table, d.value())?;
    let k_fast_mask = Local::int32(W_FAST_MASK as i32);
    let k_fast_ready = Local::int32(W_FAST_READY as i32);
    cx.create_data_property_or_throw(o, "kFastMask", k_fast_mask)?;
    cx.create_data_property_or_throw(o, "kFastReady", k_fast_ready)?;
    d.put(cx, StreamItem::FastWritesObj, o.into())?;
    Ok(o.into())
}

#[cold]
fn fast_writes_table(t: &mut HostTable) {
    t.file(FILE);
    let all = PropAttrs::ALL;
    t.method("inherit", 2, inherit_fn).attrs(all).constructs();
    t.item("kState", StreamItem::KState as u32).attrs(all);
    t.item("kFastFile", StreamItem::KFastFile as u32).attrs(all);
    t.item("write", StreamItem::WritableWriteFn as u32)
        .attrs(all);
    t.method("set", 2, fast_writes_set).attrs(all);
    t.method("rest", 1, fast_writes_rest).attrs(all);
    t.method("changed", 0, fast_writes_changed).attrs(all);
}

fn fast_writes_set<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let (stream, write_fn) = (args.get(0), args.get(1));
    let state = read_wstate(cx, d, stream)?;
    if write_fn.is_undefined() {
        let bits = state_bits(cx, d, state)? & !W_FAST;
        set_state_bits(cx, d, state, bits)?;
        return Ok(Local::undefined());
    }
    let own = read_site_cold(cx, d, &SITE_UNDER_WRITE, stream, StreamItem::KeyUnderWrite)?;
    let file = make_literal(
        cx,
        d,
        StreamItem::FastFileLike,
        &[own, write_fn, Local::undefined()],
    )?;
    if let Some(state_obj) = state.as_object() {
        let key = d.key(cx, StreamItem::KFastFile)?;
        let desc = PropertyDescriptor {
            value: Some(file.into()),
            get: None,
            set: None,
            writable: Some(true),
            enumerable: Some(false),
            configurable: Some(false),
        };
        cx.define_property_or_throw(state_obj, key, desc)?;
    }
    let bits = state_bits(cx, d, state)? | W_FAST;
    set_state_bits(cx, d, state, bits)?;
    Ok(Local::undefined())
}

fn fast_writes_rest<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let stream = args.get(0);
    let state = read_site_or(
        cx,
        d,
        &SITE_WRITABLE_STATE,
        stream,
        StreamItem::KeyWritableState,
    )?;
    let bits = state_bits(cx, d, state)?;
    if (bits & (W_BUFFERED | K_DESTROYED | K_ERRORED)) != W_BUFFERED {
        return Ok(cx.new_array().into());
    }
    let file = read_key(cx, d, state, StreamItem::KFastFile)?;
    let own = if file.is_undefined_or_null() {
        Local::undefined()
    } else {
        read_key(cx, d, file, StreamItem::KeyOwn)?
    };
    let under_w = read_site_cold(cx, d, &SITE_UNDER_WRITE, stream, StreamItem::KeyUnderWrite)?;
    if !cx.is_strictly_equal(under_w, own) {
        return Ok(cx.new_array().into());
    }
    let buffered = read_key(cx, d, state, StreamItem::KBufferedVal)?;
    let idx = read_key(cx, d, state, StreamItem::KeyBufferedIndex)?;
    let rest = invoke_name(cx, buffered, "slice", "buffered.slice", &[idx])?;
    reset_buffer(cx, d, state)?;
    Ok(rest)
}

fn fast_writes_changed<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let orig = d.item(cx, StreamItem::WritableWriteFn);
    let w_proto = d.item(cx, StreamItem::WritableProto);
    let w_write = read_key(cx, d, w_proto, StreamItem::KeyWrite)?;
    if !w_write.is_same_bits(&orig) {
        return Ok(Local::boolean(true));
    }
    let d_proto = d.item(cx, StreamItem::DuplexProto);
    if !d_proto.is_undefined() {
        let d_write = read_key(cx, d, d_proto, StreamItem::KeyWrite)?;
        if !d_write.is_same_bits(&orig) {
            return Ok(Local::boolean(true));
        }
    }
    Ok(Local::boolean(false))
}

// ---- resetBuffer, errorBuffer, clearBuffer -----------------------------------------------------

fn reset_buffer<'s>(cx: &mut Cx<'s>, d: StreamData<'s>, state: Local<'s>) -> JsResult<()> {
    write_key(cx, d, state, StreamItem::KBufferedVal, Local::null())?;
    write_key(cx, d, state, StreamItem::KeyBufferedIndex, Local::int32(0))?;
    let bits = (state_bits(cx, d, state)? | W_ALL_BUFFERS | W_ALL_NOOP) & !W_BUFFERED;
    set_state_bits(cx, d, state, bits)
}

pub(super) fn host_error_buffer<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    error_buffer(cx, d, args.get(0))?;
    Ok(Local::undefined())
}

#[inline]
fn js_lt(a: f64, b: f64) -> bool {
    a < b
}

/// `errorBuffer(state)` (writable.js:3575-3592).
fn error_buffer<'s>(cx: &mut Cx<'s>, d: StreamData<'s>, state: Local<'s>) -> JsResult<()> {
    let bits = state_bits(cx, d, state)?;
    if (bits & W_WRITING) != 0 {
        return Ok(());
    }
    if (bits & W_BUFFERED) != 0 {
        let mut n = num_key(cx, d, state, StreamItem::KeyBufferedIndex)?;
        loop {
            cx.poll_interrupt()?;
            let buffered_prop = read_key(cx, d, state, StreamItem::KeyBuffered)?;
            let buf_len = num_key(cx, d, buffered_prop, StreamItem::KeyLength)?;
            if !js_lt(n, buf_len) {
                break;
            }
            let buf_val = read_key(cx, d, state, StreamItem::KBufferedVal)?;
            let entry = match buf_val.as_object() {
                Some(o) if n >= 0.0 && n.fract() == 0.0 && n <= u64::MAX as f64 => {
                    cx.get_index(o, n as u64)?
                }
                _ => {
                    let k = cx.to_property_key(Local::number(n))?;
                    cx.read_prop(buf_val, k)?
                }
            };
            let chunk = read_key(cx, d, entry, StreamItem::KeyChunk)?;
            let callback = read_key(cx, d, entry, StreamItem::KeyCallback)?;
            let cur_bits = state_bits(cx, d, state)?;
            let len = if (cur_bits & K_OBJECT_MODE) != 0 {
                Local::int32(1)
            } else {
                read_key(cx, d, chunk, StreamItem::KeyLength)?
            };
            let cur_len = read_key(cx, d, state, StreamItem::KeyLength)?;
            let rem = sub_vals(cx, cur_len, len)?;
            write_key(cx, d, state, StreamItem::KeyLength, rem)?;
            let errored = read_key(cx, d, state, StreamItem::KeyErrored)?;
            let err = if errored.is_undefined_or_null() {
                make_code_error(cx, Code::StreamDestroyed, Some("write"))?
            } else {
                errored
            };
            cx.call(callback, Local::undefined(), &[err])?;
            n += 1.0;
        }
    }

    let errored = read_key(cx, d, state, StreamItem::KeyErrored)?;
    let end_err = if errored.is_undefined_or_null() {
        make_code_error(cx, Code::StreamDestroyed, Some("end"))?
    } else {
        errored
    };
    call_finished_callbacks(cx, d, state, end_err)?;
    reset_buffer(cx, d, state)
}

/// `clearBuffer(stream, state)` (writable.js:3595-3651).
pub(super) fn clear_buffer<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    state: Local<'s>,
) -> JsResult<()> {
    let mut bits = state_bits(cx, d, state)?;
    if (bits & (K_DESTROYED | W_BUFFER_PROCESSING | W_CORKED | W_BUFFERED | K_CONSTRUCTED))
        != (W_BUFFERED | K_CONSTRUCTED)
    {
        return Ok(());
    }
    let object_mode = (bits & K_OBJECT_MODE) != 0;
    let buffered = read_key(cx, d, state, StreamItem::KBufferedVal)?;
    let buffered_index = num_key(cx, d, state, StreamItem::KeyBufferedIndex)? as u64;
    let total_len = num_key(cx, d, buffered, StreamItem::KeyLength)? as u64;
    let buffered_length = total_len.saturating_sub(buffered_index);
    if buffered_length == 0 {
        return Ok(());
    }

    let mut i = buffered_index;
    bits |= W_BUFFER_PROCESSING;
    set_state_bits(cx, d, state, bits)?;

    let use_writev = buffered_length > 1 && {
        let wv = read_site_cold(
            cx,
            d,
            &SITE_UNDER_WRITEV,
            stream,
            StreamItem::KeyUnderWritev,
        )?;
        cx.to_boolean(wv)
    };
    if use_writev {
        let p = read_key(cx, d, state, StreamItem::KeyPendingcb)?;
        let np = sub_vals(cx, p, Local::number((buffered_length - 1) as f64))?;
        write_key(cx, d, state, StreamItem::KeyPendingcb, np)?;

        let all_noop = (state_bits(cx, d, state)? & W_ALL_NOOP) != 0;
        let callback = if all_noop {
            d.item(cx, StreamItem::NopFn)
        } else {
            let cb_state = cx.new_record(&[d.value(), buffered, Local::number(i as f64)]);
            cx.new_builtin_closure(writev_cb, "", 1, cb_state).into()
        };

        let chunks = if all_noop && i == 0 {
            buffered
        } else {
            invoke_name(
                cx,
                buffered,
                "slice",
                "buffered.slice",
                &[Local::number(i as f64)],
            )?
        };
        let all_bufs = (state_bits(cx, d, state)? & W_ALL_BUFFERS) != 0;
        cx.put(chunks, "allBuffers", Local::boolean(all_bufs))?;

        let state_len = read_key(cx, d, state, StreamItem::KeyLength)?;
        let empty = d.item(cx, StreamItem::KeyEmptyStr);
        do_write(
            cx,
            d,
            stream,
            state,
            true,
            state_len,
            WriteReq {
                chunk: chunks,
                encoding: empty,
                cb: callback,
            },
        )?;
        reset_buffer(cx, d, state)?;
    } else {
        loop {
            cx.poll_interrupt()?;
            let entry = match buffered.as_object() {
                Some(o) => cx.get_index(o, i)?,
                None => {
                    let k = cx.to_property_key(Local::number(i as f64))?;
                    cx.read_prop(buffered, k)?
                }
            };
            let chunk = read_key(cx, d, entry, StreamItem::KeyChunk)?;
            let encoding = read_key(cx, d, entry, StreamItem::KeyEncoding)?;
            let callback = read_key(cx, d, entry, StreamItem::KeyCallback)?;
            match buffered.as_object() {
                Some(o) => {
                    cx.set_index(o, i, Local::null(), true)?;
                }
                None => {
                    let k = cx.to_property_key(Local::number(i as f64))?;
                    cx.write_prop(buffered, k, Local::null())?;
                }
            }
            i += 1;
            let len = if object_mode {
                Local::int32(1)
            } else {
                chunk_len(cx, d, chunk)?.0
            };
            do_write(
                cx,
                d,
                stream,
                state,
                false,
                len,
                WriteReq {
                    chunk,
                    encoding,
                    cb: callback,
                },
            )?;

            let cur_total = num_key(cx, d, buffered, StreamItem::KeyLength)?;
            if !js_lt(i as f64, cur_total) || (state_bits(cx, d, state)? & W_WRITING) != 0 {
                break;
            }
        }
        let cur_total = num_key(cx, d, buffered, StreamItem::KeyLength)?;
        if (i as f64) == cur_total {
            reset_buffer(cx, d, state)?;
        } else if i > 256 && (i as f64) * 2.0 >= cur_total {
            invoke_name(
                cx,
                buffered,
                "splice",
                "buffered.splice",
                &[Local::int32(0), Local::number(i as f64)],
            )?;
            write_key(cx, d, state, StreamItem::KeyBufferedIndex, Local::int32(0))?;
        } else {
            write_key(
                cx,
                d,
                state,
                StreamItem::KeyBufferedIndex,
                Local::number(i as f64),
            )?;
        }
    }

    let final_bits = state_bits(cx, d, state)? & !W_BUFFER_PROCESSING;
    set_state_bits(cx, d, state, final_bits)
}

fn writev_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some((s, d)) = closure_state(cx, &args)? else {
        return Ok(Local::undefined());
    };
    let buffered = slot(cx, s, 1);
    let start = slot(cx, s, 2).as_number().unwrap_or(0.0) as u64;
    let err = args.get(0);
    let mut n = start;
    loop {
        cx.poll_interrupt()?;
        let len = num_key(cx, d, buffered, StreamItem::KeyLength)?;
        if !js_lt(n as f64, len) {
            break;
        }
        let entry = match buffered.as_object() {
            Some(o) => cx.get_index(o, n)?,
            None => {
                let k = cx.to_property_key(Local::number(n as f64))?;
                cx.read_prop(buffered, k)?
            }
        };
        let cb = read_key(cx, d, entry, StreamItem::KeyCallback)?;
        call_method(cx, cb, entry, "buffered[n].callback", &[err])?;
        n += 1;
    }
    Ok(Local::undefined())
}

// ---- end / prefinish / finishMaybe / finish ----------------------------------------------------

const NEED_FINISH_MASK: u32 = W_ENDING
    | K_DESTROYED
    | K_CONSTRUCTED
    | W_FINISHED
    | W_WRITING
    | K_ERROR_EMITTED
    | K_CLOSE_EMITTED
    | K_ERRORED
    | W_BUFFERED;

fn need_finish<'s>(cx: &mut Cx<'s>, d: StreamData<'s>, state: Local<'s>) -> JsResult<bool> {
    let ws = WState::open(cx, d, state);
    if (ws.bits(cx, d)? & NEED_FINISH_MASK) != (W_ENDING | K_CONSTRUCTED) {
        return Ok(false);
    }
    let len = ws.get(cx, d, WF_LENGTH, StreamItem::KeyLength)?;
    Ok(is_zero(len))
}

fn on_finish_steps<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    state: Local<'s>,
    err: Local<'s>,
) -> JsResult<()> {
    let ws = WState::open(cx, d, state);
    let bits = ws.bits(cx, d)?;
    if (bits & W_PREFINISHED) != 0 {
        let e = if err.is_undefined_or_null() {
            make_code_error(cx, Code::MultipleCallback, None)?
        } else {
            err
        };
        return error_or_destroy(cx, d, stream, e, false);
    }
    let p = ws.get(cx, d, WF_PENDINGCB, StreamItem::KeyPendingcb)?;
    let np = add_i32(cx, p, -1)?;
    ws.set(cx, d, WF_PENDINGCB, StreamItem::KeyPendingcb, np)?;
    if cx.to_boolean(err) {
        call_finished_callbacks(cx, d, state, err)?;
        let sync = (state_bits(cx, d, state)? & W_SYNC) != 0;
        error_or_destroy(cx, d, stream, err, sync)?;
    } else if need_finish(cx, d, state)? {
        let ws = WState::open(cx, d, state);
        let next = ws.bits(cx, d)? | W_PREFINISHED;
        ws.set_bits(cx, d, next)?;
        let pre = d.item(cx, StreamItem::KeyPrefinish);
        emit(cx, d, stream, &[pre])?;
        let ws = WState::open(cx, d, state);
        let p2 = ws.get(cx, d, WF_PENDINGCB, StreamItem::KeyPendingcb)?;
        let np2 = add_i32(cx, p2, 1)?;
        ws.set(cx, d, WF_PENDINGCB, StreamItem::KeyPendingcb, np2)?;
        let f = shared_fn(cx, d, StreamItem::FinishFn, "finish", 2, host_finish)?;
        next_tick(cx, d, f, &[stream, state])?;
    }
    Ok(())
}

fn final_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some((s, d)) = closure_state(cx, &args)? else {
        return Ok(Local::undefined());
    };
    on_finish_steps(cx, d, slot(cx, s, 1), slot(cx, s, 2), args.get(0))?;
    Ok(Local::undefined())
}

fn prefinish<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    state: Local<'s>,
) -> JsResult<()> {
    let bits = state_bits(cx, d, state)?;
    if (bits & (W_PREFINISHED | W_FINAL_CALLED)) != 0 {
        return Ok(());
    }
    let under_final = read_under_final(cx, d, stream)?;
    let ws = WState::open(cx, d, state);
    let bits = ws.bits(cx, d)?;
    if under_final.is_callable() && (bits & K_DESTROYED) == 0 {
        ws.set_bits(cx, d, bits | W_FINAL_CALLED | W_SYNC)?;
        let p = ws.get(cx, d, WF_PENDINGCB, StreamItem::KeyPendingcb)?;
        let np = add_i32(cx, p, 1)?;
        ws.set(cx, d, WF_PENDINGCB, StreamItem::KeyPendingcb, np)?;
        let k_final = d.key_here(cx, StreamItem::KeyUnderFinal)?;
        let k_flush = d.key_here(cx, StreamItem::KeyUnderFlush)?;
        if cx.runs_host(under_final, duplex::t_final)
            && cx
                .kept_prop(stream, k_final)
                .is_some_and(|f| f.is_same_bits(&under_final))
            && cx
                .kept_prop(stream, k_flush)
                .is_some_and(|f| !f.is_callable())
        {
            let res = (|| {
                duplex::call_push(cx, d, stream, Local::null())?;
                on_finish_steps(cx, d, stream, state, Local::undefined())
            })();
            if let Err(t) = res {
                let err = cx.catch_exception(t)?;
                on_finish_steps(cx, d, stream, state, err)?;
            }
        } else {
            let cb_state = cx.new_record(&[d.value(), stream, state]);
            let cb: Local<'s> = cx.new_builtin_closure(final_cb, "", 1, cb_state).into();
            let call_res = (|| {
                let f = read_under_final(cx, d, stream)?;
                call_method(cx, f, stream, "stream._final", &[cb])
            })();
            if let Err(t) = call_res {
                let err = cx.catch_exception(t)?;
                on_finish_steps(cx, d, stream, state, err)?;
            }
        }
        let after = state_bits(cx, d, state)? & !W_SYNC;
        set_state_bits(cx, d, state, after)?;
    } else {
        set_state_bits(cx, d, state, bits | W_FINAL_CALLED | W_PREFINISHED)?;
        let pre = d.item(cx, StreamItem::KeyPrefinish);
        emit(cx, d, stream, &[pre])?;
    }
    Ok(())
}

/// `finishMaybe(stream, state, sync)` (writable.js:3775-3793).
pub(super) fn finish_maybe<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    state: Local<'s>,
    sync: bool,
) -> JsResult<()> {
    if need_finish(cx, d, state)? {
        prefinish(cx, d, stream, state)?;
        let ws = WState::open(cx, d, state);
        let p = ws.get(cx, d, WF_PENDINGCB, StreamItem::KeyPendingcb)?;
        if is_zero(p) {
            if sync {
                let np = add_i32(cx, p, 1)?;
                ws.set(cx, d, WF_PENDINGCB, StreamItem::KeyPendingcb, np)?;
                let f = shared_fn(
                    cx,
                    d,
                    StreamItem::FinishMaybeNtFn,
                    "finishMaybeNT",
                    2,
                    host_finish_maybe_nt,
                )?;
                next_tick(cx, d, f, &[stream, state])?;
            } else if need_finish(cx, d, state)? {
                let ws = WState::open(cx, d, state);
                let np = add_i32(cx, p, 1)?;
                ws.set(cx, d, WF_PENDINGCB, StreamItem::KeyPendingcb, np)?;
                finish(cx, d, stream, state)?;
            }
        }
    }
    Ok(())
}

pub(super) fn host_finish_maybe_nt<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let (stream, state) = (args.get(0), args.get(1));
    if need_finish(cx, d, state)? {
        finish(cx, d, stream, state)?;
    } else {
        let p = read_key(cx, d, state, StreamItem::KeyPendingcb)?;
        let np = add_i32(cx, p, -1)?;
        write_key(cx, d, state, StreamItem::KeyPendingcb, np)?;
    }
    Ok(Local::undefined())
}

pub(super) fn host_finish<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    finish(cx, d, args.get(0), args.get(1))?;
    Ok(Local::undefined())
}

fn finish<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    state: Local<'s>,
) -> JsResult<()> {
    let ws = WState::open(cx, d, state);
    let p = ws.get(cx, d, WF_PENDINGCB, StreamItem::KeyPendingcb)?;
    let np = add_i32(cx, p, -1)?;
    ws.set(cx, d, WF_PENDINGCB, StreamItem::KeyPendingcb, np)?;
    let bits = ws.bits(cx, d)? | W_FINISHED;
    ws.set_bits(cx, d, bits)?;

    call_finished_callbacks(cx, d, state, Local::null())?;

    let fin = d.item(cx, StreamItem::KeyFinish);
    emit(cx, d, stream, &[fin])?;

    if (state_bits(cx, d, state)? & K_AUTO_DESTROY) != 0 {
        let r_state = read_rstate(cx, d, stream)?;
        let auto_destroy = if !cx.to_boolean(r_state) {
            true
        } else if let Some(rb) = RState::exact_bits(cx, d, r_state) {
            if (rb & K_AUTO_DESTROY) == 0 {
                false
            } else if (rb & R_END_EMITTED) != 0 {
                true
            } else {
                let readable_key = d.key_here(cx, StreamItem::KeyReadable)?;
                match cx.stored_prop(r_state, readable_key) {
                    Some(rv) => rv.as_bool() == Some(false),
                    None => {
                        read_key(cx, d, r_state, StreamItem::KeyReadable)?.as_bool() == Some(false)
                    }
                }
            }
        } else {
            truthy_key(cx, d, r_state, StreamItem::KeyAutoDestroy)?
                && (truthy_key(cx, d, r_state, StreamItem::KeyEndEmitted)?
                    || read_key(cx, d, r_state, StreamItem::KeyReadable)?.as_bool() == Some(false))
        };
        if auto_destroy {
            call_destroy_noargs(cx, d, stream)?;
        }
    }
    Ok(())
}

fn call_finished_callbacks<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    state: Local<'s>,
    err: Local<'s>,
) -> JsResult<()> {
    let bits = state_bits(cx, d, state)?;
    if (bits & W_ON_FINISHED) == 0 {
        return Ok(());
    }
    let list = read_key(cx, d, state, StreamItem::KOnFinishedVal)?;
    write_key(cx, d, state, StreamItem::KOnFinishedVal, Local::null())?;
    set_state_bits(cx, d, state, bits & !W_ON_FINISHED)?;
    let mut i = 0u64;
    loop {
        cx.poll_interrupt()?;
        let len = num_key(cx, d, list, StreamItem::KeyLength)?;
        if !js_lt(i as f64, len) {
            break;
        }
        let cb = match list.as_object() {
            Some(o) => cx.get_index(o, i)?,
            None => {
                let k = cx.to_property_key(Local::number(i as f64))?;
                cx.read_prop(list, k)?
            }
        };
        call_method(cx, cb, list, "onfinishCallbacks[i]", &[err])?;
        i += 1;
    }
    Ok(())
}

// ---- other Writable.prototype methods ----------------------------------------------------------

stream_old_members! {
    w_pipe = w_pipe_body;
    w_cork = w_cork_body;
    w_uncork = w_uncork_body;
    w_set_default_encoding = w_set_default_encoding_body;
    w_under_write = w_under_write_body;
    w_end = w_end_body;
    pub(super) w_destroy = w_destroy_body;
    pub(super) w_under_destroy = w_under_destroy_body;
    w_rejection = w_rejection_body;
}

/// True if these are `write`, `cork` and `uncork` of `Writable.prototype`.
pub(in crate::node) fn are_write_methods<'s>(
    cx: &mut Cx<'s>,
    [write, cork, uncork]: [Local<'s>; 3],
) -> bool {
    cx.runs_host(write, w_write) && cx.runs_host(cork, w_cork) && cx.runs_host(uncork, w_uncork)
}

fn w_pipe_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let err = make_code_error(cx, Code::StreamCannotPipe, None)?;
    error_or_destroy(cx, d, this, err, false)?;
    Ok(Local::undefined())
}

fn w_cork_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let state = read_wstate(cx, d, this)?;
    let bits = state_bits(cx, d, state)? | W_CORKED;
    set_state_bits(cx, d, state, bits)?;
    let corked = read_key(cx, d, state, StreamItem::KeyCorked)?;
    let next = add_i32(cx, corked, 1)?;
    write_key(cx, d, state, StreamItem::KeyCorked, next)?;
    Ok(Local::undefined())
}

fn w_uncork_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let state = read_wstate(cx, d, this)?;
    let corked = read_key(cx, d, state, StreamItem::KeyCorked)?;
    if cx.to_boolean(corked) {
        let next = add_i32(cx, corked, -1)?;
        write_key(cx, d, state, StreamItem::KeyCorked, next)?;
        if !cx.to_boolean(next) {
            let bits = state_bits(cx, d, state)? & !W_CORKED;
            set_state_bits(cx, d, state, bits)?;
        }
        if (state_bits(cx, d, state)? & W_WRITING) == 0 {
            clear_buffer(cx, d, this, state)?;
        }
    }
    Ok(Local::undefined())
}

fn w_set_default_encoding_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let mut encoding = args.get(0);
    if encoding.is_string() {
        encoding = invoke_name(cx, encoding, "toLowerCase", "encoding.toLowerCase", &[])?;
    }
    if !buffer_is_encoding(cx, d, encoding)? {
        return Err(buffer::check::unknown_encoding(cx, encoding));
    }
    let state = read_wstate(cx, d, this)?;
    write_key(cx, d, state, StreamItem::KeyDefaultEncoding, encoding)?;
    Ok(this)
}

fn w_under_write_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let (chunk, encoding, cb) = (args.get(0), args.get(1), args.get(2));
    let wv = read_site_cold(cx, d, &SITE_UNDER_WRITEV, this, StreamItem::KeyUnderWritev)?;
    if cx.to_boolean(wv) {
        let item = cx.new_object();
        cx.create_data_property_or_throw(item, "chunk", chunk)?;
        cx.create_data_property_or_throw(item, "encoding", encoding)?;
        let list = cx.create_array_from_list(&[item.into()])?;
        let wv2 = read_site_cold(cx, d, &SITE_UNDER_WRITEV, this, StreamItem::KeyUnderWritev)?;
        call_method(cx, wv2, this, "this._writev", &[list.into(), cb])?;
        Ok(Local::undefined())
    } else {
        Err(throw_code_error(
            cx,
            Code::MethodNotImplemented,
            Some("_write()"),
        ))
    }
}

fn w_end_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let state = read_wstate(cx, d, this)?;
    let mut chunk = args.get(0);
    let mut encoding = args.get(1);
    let mut cb = args.get(2);

    if chunk.is_callable() {
        cb = chunk;
        chunk = Local::null();
        encoding = Local::null();
    } else if encoding.is_callable() {
        cb = encoding;
        encoding = Local::null();
    }

    let mut err: Option<Local<'s>> = None;
    if !chunk.is_undefined_or_null() {
        let ret = internal_write(cx, d, this, state, chunk, encoding, Local::undefined())?;
        let err_ctor = cx.intrinsic(IntrinsicId::Error);
        if cx.instance_of(ret, err_ctor)? {
            err = Some(ret);
        }
    }

    let ws = WState::open(cx, d, state);
    let mut bits = ws.bits(cx, d)?;
    if (bits & W_CORKED) != 0 {
        ws.set(cx, d, WF_CORKED, StreamItem::KeyCorked, Local::int32(1))?;
        invoke_key(cx, d, this, StreamItem::KeyUncork, "this.uncork", &[])?;
        bits = state_bits(cx, d, state)?;
    }

    if err.is_some() {
        // Do nothing.
    } else if (bits & (W_ENDING | K_ERRORED)) == 0 {
        set_state_bits(cx, d, state, bits | W_ENDING)?;
        finish_maybe(cx, d, this, state, true)?;
        let next = state_bits(cx, d, state)? | W_ENDED;
        set_state_bits(cx, d, state, next)?;
    } else if (bits & W_FINISHED) != 0 {
        err = Some(make_code_error(
            cx,
            Code::StreamAlreadyFinished,
            Some("end"),
        )?);
    } else if (bits & K_DESTROYED) != 0 {
        err = Some(make_code_error(cx, Code::StreamDestroyed, Some("end"))?);
    }

    if cb.is_callable() {
        if let Some(e) = err {
            next_tick(cx, d, cb, &[e])?;
        } else {
            let cur_bits = state_bits(cx, d, state)?;
            if (cur_bits & K_ERRORED) != 0 {
                let ev = read_key(cx, d, state, StreamItem::KErroredVal)?;
                next_tick(cx, d, cb, &[ev])?;
            } else if (cur_bits & W_FINISHED) != 0 {
                next_tick(cx, d, cb, &[Local::null()])?;
            } else {
                set_state_bits(cx, d, state, cur_bits | W_ON_FINISHED)?;
                let mut list = read_key(cx, d, state, StreamItem::KOnFinishedVal)?;
                if list.is_undefined_or_null() {
                    list = cx.new_array().into();
                    write_key(cx, d, state, StreamItem::KOnFinishedVal, list)?;
                }
                array_push(cx, d, list, cb, "state[kOnFinishedValue].push")?;
            }
        }
    }

    Ok(this)
}

pub(super) fn w_destroy_steps<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    err: Local<'s>,
    cb: Local<'s>,
) -> JsResult<()> {
    let state = read_wstate(cx, d, this)?;
    let bits = state_bits(cx, d, state)?;
    if (bits & (W_BUFFERED | W_ON_FINISHED)) != 0 && (bits & K_DESTROYED) == 0 {
        let f = shared_fn(
            cx,
            d,
            StreamItem::ErrorBufferFn,
            "errorBuffer",
            1,
            host_error_buffer,
        )?;
        next_tick(cx, d, f, &[state])?;
    }
    stream_destroy_steps(cx, d, this, err, cb)?;
    Ok(())
}

fn w_destroy_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    w_destroy_steps(cx, d, this, args.get(0), args.get(1))?;
    Ok(this)
}

fn w_under_destroy_body<'s>(
    cx: &mut Cx<'s>,
    _d: StreamData<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let (err, cb) = (args.get(0), args.get(1));
    call_method(cx, cb, Local::undefined(), "cb", &[err])?;
    Ok(Local::undefined())
}

fn w_rejection_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let f = read_destroy(cx, d, this)?;
    call_method(cx, f, this, "this.destroy", &[args.get(0)])?;
    Ok(Local::undefined())
}

// ---- Writable.prototype[Symbol.asyncDispose] (F2 flow) -----------------------------------------

struct WritableAsyncDispose;

impl Flow for WritableAsyncDispose {
    fn step<'s>(
        cx: &mut Cx<'s>,
        state: FlowState<'s>,
        at: u32,
        got: Got<'s>,
    ) -> JsResult<Next<'s>> {
        match at {
            0 => {
                let d = StreamData::from_local(cx, state.get(cx, 0))?;
                let this = state.this(cx);
                let mut error = Local::undefined();
                if !truthy_key(cx, d, this, StreamItem::KeyDestroyed)? {
                    let finished = truthy_name(cx, this, "writableFinished")?;
                    error = if finished {
                        Local::null()
                    } else {
                        new_abort_error(cx, d, None)?
                    };
                    let f = read_destroy(cx, d, this)?;
                    call_method(cx, f, this, "this.destroy", &[error])?;
                }
                let p_ctor: Local<'s, JsObject> = cx.intrinsic(IntrinsicId::Promise);
                let cap = cx.new_promise_capability(p_ctor)?;
                let cb_state = cx.new_record(&[cap.resolve, cap.reject]);
                let cb: Local<'s> = cx
                    .new_builtin_closure(async_dispose_eos_cb, "", 1, cb_state)
                    .into();
                // Keep `error` in case of future checks; Node checks `err && err.name !== 'AbortError'`.
                let _ = error;
                eos::eos_call(cx, d, this, cb, Local::undefined(), true)?;
                Ok(flow::wait(cap.promise, 1))
            }
            _ => {
                got.value(cx)?;
                Ok(flow::done(Local::undefined()))
            }
        }
    }
}

fn async_dispose_eos_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(s) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let resolve = cx.dense_element(s, 0).unwrap_or(Local::undefined());
    let reject = cx.dense_element(s, 1).unwrap_or(Local::undefined());
    let err = args.get(0);
    if cx.to_boolean(err) {
        let name = read_name(cx, err, "name")?;
        if !is_str_eq(cx, name, "AbortError")? {
            cx.call(reject, Local::undefined(), &[err])?;
            return Ok(Local::undefined());
        }
    }
    cx.call(resolve, Local::undefined(), &[Local::null()])?;
    Ok(Local::undefined())
}

fn w_async_dispose<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let p = flow::start::<WritableAsyncDispose>(cx, (args.callee(), this), &[d.value()])?;
    Ok(p.into())
}

// ---- Writable.prototype accessors --------------------------------------------------------------

#[inline(never)]
fn w_proto_bit_get<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    mask: u32,
    want: u32,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let state = read_wstate(cx, d, this)?;
    if !cx.to_boolean(state) {
        return Ok(Local::boolean(false));
    }
    Ok(Local::boolean((state_bits(cx, d, state)? & mask) == want))
}

fn get_w_closed<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    w_proto_bit_get(cx, this, args, K_CLOSED, K_CLOSED)
}

fn get_w_destroyed<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    w_proto_bit_get(cx, this, args, K_DESTROYED, K_DESTROYED)
}

fn set_w_destroyed<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let state = read_wstate(cx, d, this)?;
    if !cx.to_boolean(state) {
        return Ok(Local::undefined());
    }
    let bits = state_bits(cx, d, state)?;
    let next = if cx.to_boolean(args.get(0)) {
        bits | K_DESTROYED
    } else {
        bits & !K_DESTROYED
    };
    set_state_bits(cx, d, state, next)?;
    Ok(Local::undefined())
}

fn get_w_writable<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let w = read_wstate(cx, d, this)?;
    if !cx.to_boolean(w) {
        return Ok(Local::boolean(false));
    }
    if read_key(cx, d, w, StreamItem::KeyWritable)?.as_bool() == Some(false) {
        return Ok(Local::boolean(false));
    }
    let bits = state_bits(cx, d, w)?;
    Ok(Local::boolean(
        (bits & (W_ENDING | W_ENDED | K_DESTROYED | K_ERRORED)) == 0,
    ))
}

fn set_w_writable<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let w = read_wstate(cx, d, this)?;
    if cx.to_boolean(w) {
        let v = Local::boolean(cx.to_boolean(args.get(0)));
        write_key(cx, d, w, StreamItem::KeyWritable, v)?;
    }
    Ok(Local::undefined())
}

fn get_w_finished<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    w_proto_bit_get(cx, this, args, W_FINISHED, W_FINISHED)
}

fn get_w_object_mode<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    w_proto_bit_get(cx, this, args, K_OBJECT_MODE, K_OBJECT_MODE)
}

fn get_w_buffer<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let state = read_wstate(cx, d, this)?;
    if !cx.to_boolean(state) {
        return Ok(state);
    }
    invoke_name(cx, state, "getBuffer", "state.getBuffer", &[])
}

fn get_w_ended<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    w_proto_bit_get(cx, this, args, W_ENDING, W_ENDING)
}

fn get_w_need_drain<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    w_proto_bit_get(
        cx,
        this,
        args,
        K_DESTROYED | W_ENDING | W_NEED_DRAIN,
        W_NEED_DRAIN,
    )
}

#[inline(never)]
fn w_proto_field_get<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    key: StreamItem,
    zero_when_falsy: bool,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let state = read_wstate(cx, d, this)?;
    if zero_when_falsy {
        if !cx.to_boolean(state) {
            return Ok(Local::int32(0));
        }
    } else if state.is_undefined_or_null() {
        return Ok(Local::undefined());
    }
    read_key(cx, d, state, key)
}

fn get_w_hwm<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    w_proto_field_get(cx, this, args, StreamItem::KeyHighWaterMark, false)
}

fn get_w_corked<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    w_proto_field_get(cx, this, args, StreamItem::KeyCorked, true)
}

fn get_w_length<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    w_proto_field_get(cx, this, args, StreamItem::KeyLength, false)
}

fn get_w_errored<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let state = read_wstate(cx, d, this)?;
    if !cx.to_boolean(state) {
        return Ok(Local::null());
    }
    read_key(cx, d, state, StreamItem::KeyErrored)
}

fn get_w_aborted<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let nt = new_target.as_object();
    let this = match nt {
        None => this,
        Some(target) => new_this(cx, target)?,
    };
    let state = read_wstate(cx, d, this)?;
    let bits = state_bits(cx, d, state)?;
    let aborted = (bits & (W_HAS_WRITABLE | W_WRITABLE)) != W_HAS_WRITABLE
        && (bits & (K_DESTROYED | K_ERRORED)) != 0
        && (bits & W_FINISHED) == 0;
    Ok(if nt.is_some() {
        this
    } else {
        Local::boolean(aborted)
    })
}

//! Port of Node.js v24.22.1 `lib/internal/streams/readable.js` (MIT: `THIRD-PARTY-LICENSE`),
//! including `Readable`, `Readable.wrap`, `Readable.from`, `Readable.prototype.*`, `pipe`,
//! `unpipe`, `fromList`, `[Symbol.asyncDispose]` via `crate::flow`, and lazy TypeScript
//! `createAsyncIterator` (`lib/stream_iter.ts`) via `crate::node::run_lib_ts`.
//!
//! Hot paths:
//! - `new Readable({ read })`: `REventsLike` + `create_readable_state` (`RStateLike`) templates,
//!   `stored_prop` option reads with exact double-read slow fallback
//! - `read` / `push` / `unshift` / `fromList`: `SITE_READABLE_STATE`, `SITE_UNDER_READ`,
//!   `SITE_READ`, `SITE_RESUME`, `SITE_PAUSE`, `RState` (`Fields`), re-opened after any JS call
//! - `Readable.prototype` bit & field getters: zero-frame T0 `short_getter`s

use ep9_vm::{
    Args, Cx, HostForm, HostKey, HostTable, IntrinsicId, JsArray, JsObject, JsResult, Local,
    OwnKind, PropAttrs, WellKnownSymbol,
};

use super::data::{
    K_AUTO_DESTROY, K_CLOSE_EMITTED, K_CLOSED, K_CONSTRUCTED, K_DESTROYED, K_EMIT_CLOSE,
    K_ERROR_EMITTED, K_ERRORED, K_OBJECT_MODE, R_DATA_EMITTED, R_DATA_LISTENING, R_DECODER,
    R_DEFAULT_UTF8_ENCODING, R_EMITTED_READABLE, R_ENCODING, R_END_EMITTED, R_END_SCHEDULED,
    R_ENDED, R_EOF_READABLE_PENDING, R_FLOWING, R_HAS_FLOWING, R_HAS_PAUSED, R_MULTI_AWAIT_DRAIN,
    R_NEED_READABLE, R_PAUSED, R_READABLE_LISTENING, R_READING, R_READING_MORE, R_RESUME_SCHEDULED,
    R_SYNC, SITE_DESTROY, SITE_PAUSE, SITE_PROTOTYPE, SITE_READ, SITE_READABLE_STATE, SITE_RESUME,
    SITE_UNDER_CONSTRUCT, SITE_UNDER_READ, SITE_WRITABLE_STATE, StreamData, StreamItem, add_vals,
    array_push, buffer_from, call_method, clear_state_bits, emit, invoke_key, invoke_name, is_abv,
    is_buffer_instance, is_str_eq, is_template_free, is_zero, make_arg_type_error, make_code_error,
    make_literal, new_abort_error, new_this, next_tick, num_key, or_state_bits, read_key,
    read_name, read_site_cold, read_site_or, set_slot, set_state_bits, state_bits,
    stream_old_members, sub_vals, throw_code_error, truthy_key, u8_to_buffer, write_key,
};
use super::destroy::{construct_stream, destroyer_steps, error_or_destroy, host_stream_destroy};
use super::eos;
use super::prepend_listener_steps;
use super::state::{
    RF_AWAIT_DRAIN, RF_BUFFER, RF_BUFFER_INDEX, RF_HWM, RF_LENGTH, RF_STATE, RState,
    attach_accessor, create_readable_state, ctor_proto, fast_valid_hwm, get_default_hwm,
    new_string_decoder,
};
use super::utils::add_abort_signal;
use super::writable::chunk_len;
use crate::flow::{self, Flow, FlowState, Got, Next};
use crate::node::errors::{self, Code, validate};
use crate::node::run_lib_ts;

const FILE: &str = "node:internal/streams/readable";
const MAX_HWM: f64 = 0x4000_0000 as f64;
const STREAM_ITER_TS: &str = include_str!("../lib/stream_iter.ts");

// ---- HostTables & class creation ---------------------------------------------------------------

#[cold]
fn readable_class(t: &mut HostTable) {
    t.file(FILE);
    t.function_class("Readable", 1, readable_ctor);
    let all = PropAttrs::ALL;
    t.method("destroy", 2, host_stream_destroy)
        .named("destroy")
        .attrs(all)
        .constructs();
    t.item("_undestroy", StreamItem::UndestroyFn as u32)
        .attrs(all);
    t.method("_destroy", 2, r_under_destroy)
        .named("")
        .attrs(all)
        .constructs();
    t.method("push", 2, r_push)
        .named("")
        .attrs(all)
        .constructs();
    t.method("unshift", 2, r_unshift)
        .named("")
        .attrs(all)
        .constructs();
    t.method("isPaused", 0, r_is_paused)
        .named("")
        .attrs(all)
        .constructs();
    t.method("setEncoding", 1, r_set_encoding)
        .named("")
        .attrs(all)
        .constructs();
    t.method("read", 1, r_read)
        .named("")
        .attrs(all)
        .constructs();
    t.method("_read", 1, r_under_read)
        .named("")
        .attrs(all)
        .constructs();
    t.method("pipe", 2, r_pipe)
        .named("")
        .attrs(all)
        .constructs();
    t.method("unpipe", 1, r_unpipe)
        .named("")
        .attrs(all)
        .constructs();
    t.method("on", 2, r_on).named("").attrs(all).constructs();
    t.same("addListener", "on").attrs(all);
    t.method("removeListener", 2, r_remove_listener)
        .named("")
        .attrs(all)
        .constructs();
    t.same("off", "removeListener").attrs(all);
    t.method("removeAllListeners", 1, r_remove_all_listeners)
        .named("")
        .attrs(all)
        .constructs();
    t.method("resume", 0, r_resume)
        .named("")
        .attrs(all)
        .constructs();
    t.method("pause", 0, r_pause)
        .named("")
        .attrs(all)
        .constructs();
    t.method("wrap", 1, r_proto_wrap)
        .named("")
        .attrs(all)
        .constructs();
    t.method("iterator", 1, r_iterator)
        .named("")
        .attrs(all)
        .constructs();

    t.on_class();
    t.item("ReadableState", StreamItem::ReadableStateClass as u32)
        .attrs(all);
    t.method("from", 2, r_from)
        .named("")
        .attrs(all)
        .constructs();
    t.method("wrap", 2, r_wrap)
        .named("")
        .attrs(all)
        .constructs();
}

/// Zero-frame T0 `short_getter` for `Readable.prototype` bitmask properties.
/// Only answers when `_readableState` has the exact shape AND prototype of `RStateLike`
/// (`cx.field_of`), so no own property can shadow the prototype accessor and `Object.setPrototypeOf`
/// falls back cleanly.
#[inline(never)]
fn short_r_bit<'s>(
    cx: &Cx<'s>,
    this: Local<'s>,
    data: Local<'s>,
    mask: u32,
    want: u32,
    require_state: bool,
) -> Option<Local<'s>> {
    let data = data.as_array()?;
    let rs_key = cx.as_key(cx.record_item(data, StreamItem::KeyReadableState as usize)?)?;
    let state = cx
        .field_at(this, rs_key, 1)
        .or_else(|| cx.field_at(this, rs_key, 2))
        .or_else(|| cx.stored_prop(this, rs_key))?;
    if !state.is_object() {
        return (!require_state && !cx.to_boolean(state)).then_some(Local::boolean(false));
    }
    let like = cx
        .record_item(data, StreamItem::RStateLike as usize)?
        .as_object()?;
    let bits = cx.field_of(state, like, RF_STATE)?.as_int32()? as u32;
    Some(Local::boolean((bits & mask) == want))
}

struct RProtoBit<const MASK: u32, const WANT: u32, const REQUIRE_STATE: bool>;

impl<const MASK: u32, const WANT: u32, const REQUIRE_STATE: bool> HostForm
    for RProtoBit<MASK, WANT, REQUIRE_STATE>
{
    #[inline]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        data: Local<'s>,
        _b: Local<'s>,
    ) -> Option<Local<'s>> {
        short_r_bit(cx, this, data, MASK, WANT, REQUIRE_STATE)
    }
}

/// Zero-frame T0 `short_getter` for own data fields of `_readableState`
/// (`highWaterMark`, `buffer`, `length`).
#[inline(never)]
fn short_r_field<'s>(
    cx: &Cx<'s>,
    this: Local<'s>,
    data: Local<'s>,
    slot: usize,
    key_item: usize,
    opt_chain: bool,
) -> Option<Local<'s>> {
    let data = data.as_array()?;
    let rs_key = cx.as_key(cx.record_item(data, StreamItem::KeyReadableState as usize)?)?;
    let state = cx
        .field_at(this, rs_key, 1)
        .or_else(|| cx.field_at(this, rs_key, 2))
        .or_else(|| cx.stored_prop(this, rs_key))?;
    if !state.is_object() {
        return (opt_chain && state.is_undefined_or_null()).then_some(Local::undefined());
    }
    let field_key = cx.as_key(cx.record_item(data, key_item)?)?;
    cx.field_at(state, field_key, slot)
}

struct RProtoField<const SLOT: usize, const KEY_ITEM: usize, const OPT_CHAIN: bool>;

impl<const SLOT: usize, const KEY_ITEM: usize, const OPT_CHAIN: bool> HostForm
    for RProtoField<SLOT, KEY_ITEM, OPT_CHAIN>
{
    #[inline]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        data: Local<'s>,
        _b: Local<'s>,
    ) -> Option<Local<'s>> {
        short_r_field(cx, this, data, SLOT, KEY_ITEM, OPT_CHAIN)
    }
}

#[cold]
fn readable_proto_pair_getters(t: &mut HostTable) {
    t.file(FILE);
    t.getter("readable", get_r_readable).named("get");
    // Node defines `readableFlowing: { get: function() {}, set: function(state) {} }` (constructible).
    t.getter("readableFlowing", get_r_flowing)
        .named("get")
        .constructs();
    t.getter("destroyed", get_r_destroyed)
        .named("get")
        .short_getter::<RProtoBit<K_DESTROYED, K_DESTROYED, false>>();
}

#[cold]
fn readable_proto_pair_setters(t: &mut HostTable) {
    t.file(FILE);
    t.method("readable", 1, set_r_readable).named("set");
    t.method("readableFlowing", 1, set_r_flowing)
        .named("set")
        .constructs();
    t.method("destroyed", 1, set_r_destroyed).named("set");
}

#[cold]
fn readable_proto_mid_getters(t: &mut HostTable) {
    t.file(FILE);
    let none = PropAttrs::NONE;
    // Node defines these 4 getters with `get: function() {}` (constructible).
    t.getter("readableDidRead", get_r_did_read)
        .attrs(none)
        .named("get")
        .constructs()
        .short_getter::<RProtoBit<R_DATA_EMITTED, R_DATA_EMITTED, true>>();
    t.getter("readableAborted", get_r_aborted)
        .attrs(none)
        .named("get")
        .constructs();
    t.getter("readableHighWaterMark", get_r_hwm)
        .attrs(none)
        .named("get")
        .constructs()
        .short_getter::<RProtoField<RF_HWM, { StreamItem::KeyHighWaterMark as usize }, false>>();
    t.getter("readableBuffer", get_r_buffer)
        .attrs(none)
        .named("get")
        .constructs()
        .short_getter::<RProtoField<RF_BUFFER, { StreamItem::KeyBuffer as usize }, true>>();
}

#[cold]
fn readable_proto_tail_getters(t: &mut HostTable) {
    t.file(FILE);
    let none = PropAttrs::NONE;
    t.getter("readableLength", get_r_length)
        .attrs(none)
        .named("get")
        .short_getter::<RProtoField<RF_LENGTH, { StreamItem::KeyLength as usize }, false>>();
    t.getter("readableObjectMode", get_r_object_mode)
        .attrs(none)
        .named("get")
        .short_getter::<RProtoBit<K_OBJECT_MODE, K_OBJECT_MODE, false>>();
    t.getter("readableEncoding", get_r_encoding)
        .attrs(none)
        .named("get");
    t.getter("errored", get_r_errored).attrs(none).named("get");
    t.getter("closed", get_r_closed)
        .attrs(none)
        .named("get")
        .short_getter::<RProtoBit<K_CLOSED, K_CLOSED, false>>();
}

#[cold]
fn readable_proto_ended_and_syms(t: &mut HostTable) {
    t.file(FILE);
    let none = PropAttrs::NONE;
    let all = PropAttrs::ALL;
    t.getter("readableEnded", get_r_ended)
        .attrs(none)
        .named("get")
        .short_getter::<RProtoBit<R_END_EMITTED, R_END_EMITTED, false>>();
    t.method(HostKey::Item(StreamItem::KRejection as u32), 1, r_rejection)
        .named("")
        .attrs(all)
        .constructs();
    t.method(WellKnownSymbol::ASYNC_DISPOSE, 0, r_async_dispose)
        .named("")
        .attrs(all);
    t.method(WellKnownSymbol::ASYNC_ITERATOR, 0, r_async_iterator)
        .named("")
        .attrs(all)
        .constructs();
}

#[cold]
fn stream_iter_host_table(t: &mut HostTable) {
    t.file(FILE);
    let all = PropAttrs::ALL;
    t.item("nop", StreamItem::NopFn as u32).attrs(all);
    t.item("eos", StreamItem::EosFn as u32).attrs(all);
    t.method(
        "aggregateTwoErrors",
        2,
        super::data::host_aggregate_two_errors,
    )
    .attrs(all);
    t.method("destroyer", 2, super::destroy::host_destroyer)
        .attrs(all)
        .constructs();
}

#[cold]
pub(super) fn make_readable<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream_class: Local<'s, ep9_vm::JsFunction>,
) -> JsResult<()> {
    let class = cx.new_host_class(readable_class, d.value(), Some(stream_class))?;
    let proto = cx.get(class, "prototype")?;
    let Some(proto_obj) = proto.as_object() else {
        return Err(cx.throw_type_error("ep9_rt: Readable has no prototype"));
    };

    let parts_get = cx.new_object();
    let parts_set = cx.new_object();
    cx.define_host_members(parts_get, readable_proto_pair_getters, d.value())?;
    cx.define_host_members(parts_set, readable_proto_pair_setters, d.value())?;

    // Exact Node 24.22.1 own-key order on Readable.prototype
    attach_accessor(cx, proto_obj, parts_get, parts_set, "readable")?;
    cx.define_host_members(proto_obj, readable_proto_mid_getters, d.value())?;
    attach_accessor(cx, proto_obj, parts_get, parts_set, "readableFlowing")?;
    cx.define_host_members(proto_obj, readable_proto_tail_getters, d.value())?;
    attach_accessor(cx, proto_obj, parts_get, parts_set, "destroyed")?;
    cx.define_host_members(proto_obj, readable_proto_ended_and_syms, d.value())?;

    d.put(cx, StreamItem::ReadableClass, class)?;
    d.put(cx, StreamItem::ReadableProto, proto)?;

    if let (Some(k_shape_mode), Some(k_capture)) = (
        cx.as_key(d.item(cx, StreamItem::KShapeMode)),
        cx.as_key(d.item(cx, StreamItem::KCapture)),
    ) {
        let u = Local::undefined();
        let k_events = d.key(cx, StreamItem::KeyEvents)?;
        let k_rs = d.key(cx, StreamItem::KeyReadableState)?;
        let k_under_read = d.key(cx, StreamItem::KeyUnderRead)?;
        let k_max = d.key(cx, StreamItem::KeyMaxListeners)?;
        let inst_read = cx.new_template(
            proto_obj,
            &[
                (k_events, u),
                (k_rs, u),
                (k_under_read, u),
                (k_shape_mode, Local::boolean(true)),
                (k_max, u),
                (k_capture, Local::boolean(false)),
            ],
        );
        let inst_bare = cx.new_template(
            proto_obj,
            &[
                (k_events, u),
                (k_rs, u),
                (k_shape_mode, Local::boolean(true)),
                (k_max, u),
                (k_capture, Local::boolean(false)),
            ],
        );
        d.put(cx, StreamItem::RInstReadLike, inst_read)?;
        d.put(cx, StreamItem::RInstBareLike, inst_bare)?;
    }
    Ok(())
}

// ---- Readable constructor ----------------------------------------------------------------------

/// Verifies that the prototype chains of `Readable.prototype`, `ReadableState.prototype`, and
/// `%Object.prototype%` allow constructing a direct `new Readable(options)` via templates with no
/// prototype setters, read-only shadows, proxies, or inherited option keys. Cached on
/// `cx.prototype_changes()`.
#[inline]
fn is_r_inst_proto_safe<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    readable_proto: Local<'s, JsObject>,
) -> bool {
    let Some(now) = cx.prototype_changes() else {
        return false;
    };
    let seen = d.item(cx, StreamItem::RInstFreeEpoch);
    if Local::number(f64::from(now)).is_same_bits(&seen) {
        return true;
    }
    check_r_inst_proto_safe(cx, d, readable_proto, now)
}

#[cold]
#[inline(never)]
fn check_r_inst_proto_safe<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    readable_proto: Local<'s, JsObject>,
    now: u32,
) -> bool {
    let Some(rstate_like) = d.item(cx, StreamItem::RStateLike).as_object() else {
        return false;
    };
    if !is_template_free(cx, d, StreamItem::RStateFreeEpoch, rstate_like) {
        return false;
    }
    // Keys that must be absent on the entire `Readable.prototype -> ... -> null` chain.
    // `reads_undefined` also proves every prototype on the chain is an ordinary object.
    for item in [
        StreamItem::KeyReadableState,
        StreamItem::KShapeMode,
        StreamItem::KeyUnderConstruct,
    ] {
        let Ok(key) = d.key_here(cx, item) else {
            return false;
        };
        if !cx.reads_undefined(readable_proto, key) {
            return false;
        }
    }
    // Keys that may exist on `Readable.prototype` / `EventEmitter.prototype`: first own property
    // (if any) must be a writable data property with no accessor on the chain.
    for item in [
        StreamItem::KeyEvents,
        StreamItem::KeyUnderRead,
        StreamItem::KeyMaxListeners,
        StreamItem::KCapture,
    ] {
        let Ok(key) = d.key_here(cx, item) else {
            return false;
        };
        if cx.stored_prop(readable_proto.into(), key).is_none() {
            return false;
        }
        let mut cur: Local<'s> = readable_proto.into();
        while let Some(obj) = cur.as_object() {
            let Ok(desc_opt) = cx.get_own_property(obj, key) else {
                return false;
            };
            if let Some(desc) = desc_opt {
                if desc.value.is_none() || desc.writable != Some(true) {
                    return false;
                }
                break;
            }
            let Ok(next) = cx.get_prototype_of(obj) else {
                return false;
            };
            cur = next;
        }
    }
    // All 11 option keys must be absent on `%Object.prototype%` so `own_data_fields` on a plain
    // options object is complete.
    let obj_proto: Local<'s, JsObject> = cx.intrinsic(IntrinsicId::ObjectPrototype);
    for item in [
        StreamItem::KeyObjectMode,
        StreamItem::KeyHighWaterMark,
        StreamItem::KeyEmitClose,
        StreamItem::KeyAutoDestroy,
        StreamItem::KeyDefaultEncoding,
        StreamItem::KeyEncoding,
        StreamItem::KeyRead,
        StreamItem::KeyDestroy,
        StreamItem::KeyConstruct,
        StreamItem::KeySignal,
        StreamItem::KeyCaptureRejections,
    ] {
        let Ok(key) = d.key_here(cx, item) else {
            return false;
        };
        if !cx.reads_undefined(obj_proto, key) {
            return false;
        }
    }
    let _ = d.put(
        cx,
        StreamItem::RInstFreeEpoch,
        Local::number(f64::from(now)),
    );
    true
}

/// Fast single-template path for direct `new Readable(options)` when prototypes, `EventEmitter.init`,
/// and options are plain data. Returns `Ok(None)` to fall back to the exact step-by-step path.
#[inline]
fn try_fast_new_readable<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    options: Local<'s>,
    readable_class: Local<'s>,
) -> JsResult<Option<Local<'s>>> {
    let proto_key = d.key_here(cx, StreamItem::KeyPrototype)?;
    let expected_proto = d.item(cx, StreamItem::ReadableProto);
    let Some(r_proto) = cx.kept_prop(readable_class, proto_key) else {
        return Ok(None);
    };
    if !r_proto.is_same_bits(&expected_proto) {
        return Ok(None);
    }
    let Some(r_proto_obj) = expected_proto.as_object() else {
        return Ok(None);
    };
    let Some(like_bare) = d.item(cx, StreamItem::RInstBareLike).as_object() else {
        return Ok(None);
    };
    if cx.known_instance(like_bare, readable_class) != Some(true)
        || !is_r_inst_proto_safe(cx, d, r_proto_obj)
    {
        return Ok(None);
    }
    let rstate_class = d.item(cx, StreamItem::ReadableStateClass);
    let expected_rs_proto = d.item(cx, StreamItem::ReadableStateProto);
    let Some(rs_proto) = cx.kept_prop(rstate_class, proto_key) else {
        return Ok(None);
    };
    if !rs_proto.is_same_bits(&expected_rs_proto) {
        return Ok(None);
    }
    // Live checks for prototype data fields whose value can change without bumping proto_epoch.
    let k_events = d.key_here(cx, StreamItem::KeyEvents)?;
    if !cx
        .kept_prop(expected_proto, k_events)
        .is_some_and(|v| v.is_undefined())
    {
        return Ok(None);
    }
    let k_max = d.key_here(cx, StreamItem::KeyMaxListeners)?;
    if !cx
        .kept_prop(expected_proto, k_max)
        .is_some_and(|v| !cx.to_boolean(v))
    {
        return Ok(None);
    }

    let mut bits: u32 =
        K_EMIT_CLOSE | K_AUTO_DESTROY | K_CONSTRUCTED | R_SYNC | R_DEFAULT_UTF8_ENCODING;
    let mut read_fn: Option<Local<'s>> = None;
    let mut capture_on = false;
    let hwm = if options.is_undefined_or_null() {
        get_default_hwm(cx, d, false)
    } else if let Some(opt_obj) = options.as_object() {
        let k_read = d.key_here(cx, StreamItem::KeyRead)?;
        let mut fields = [(k_read, Local::undefined()); 8];
        let Some(n) = cx.own_data_fields(opt_obj, &mut fields) else {
            return Ok(None);
        };
        let opt_proto = cx.get_prototype_of(opt_obj)?;
        let obj_proto: Local<'s, JsObject> = cx.intrinsic(IntrinsicId::ObjectPrototype);
        if !(opt_proto.is_null() || opt_proto.is_same_bits(&obj_proto)) {
            return Ok(None);
        }
        let mut hwm_raw = Local::undefined();
        for &(k, v) in fields.iter().take(n) {
            if k.is_same_bits(&k_read) {
                if v.is_callable() {
                    read_fn = Some(v);
                }
                continue;
            }
            if k.is_same_bits(&d.item(cx, StreamItem::KeyObjectMode)) {
                if cx.to_boolean(v) {
                    bits |= K_OBJECT_MODE;
                }
            } else if k.is_same_bits(&d.item(cx, StreamItem::KeyHighWaterMark)) {
                hwm_raw = v;
            } else if k.is_same_bits(&d.item(cx, StreamItem::KeyEmitClose)) {
                if v.as_bool() == Some(false) {
                    bits &= !K_EMIT_CLOSE;
                }
            } else if k.is_same_bits(&d.item(cx, StreamItem::KeyAutoDestroy)) {
                if v.as_bool() == Some(false) {
                    bits &= !K_AUTO_DESTROY;
                }
            } else if k.is_same_bits(&d.item(cx, StreamItem::KeyDefaultEncoding)) {
                if !(v.is_undefined_or_null()
                    || is_str_eq(cx, v, "utf8")?
                    || is_str_eq(cx, v, "utf-8")?)
                {
                    return Ok(None);
                }
            } else if k.is_same_bits(&d.item(cx, StreamItem::KeyEncoding)) {
                if cx.to_boolean(v) {
                    return Ok(None);
                }
            } else if k.is_same_bits(&d.item(cx, StreamItem::KeyDestroy))
                || k.is_same_bits(&d.item(cx, StreamItem::KeyConstruct))
            {
                if v.is_callable() {
                    return Ok(None);
                }
            } else if k.is_same_bits(&d.item(cx, StreamItem::KeySignal)) {
                if cx.to_boolean(v) {
                    return Ok(None);
                }
            } else if k.is_same_bits(&d.item(cx, StreamItem::KeyCaptureRejections)) {
                if v.as_bool() == Some(true) {
                    capture_on = true;
                } else if cx.to_boolean(v) {
                    return Ok(None);
                }
            }
        }
        let Some(hwm) = fast_valid_hwm(cx, d, hwm_raw, (bits & K_OBJECT_MODE) != 0) else {
            return Ok(None);
        };
        hwm
    } else {
        return Ok(None);
    };

    let stream_class = d.item(cx, StreamItem::StreamClass);
    let k_call = d.key_here(cx, StreamItem::KeyCall)?;
    if !cx
        .kept_prop(stream_class, k_call)
        .is_some_and(|c| cx.is_intrinsic(c, IntrinsicId::FunctionPrototypeCall))
    {
        return Ok(None);
    }
    let ee = d.item(cx, StreamItem::EventEmitter);
    let Some(capture) = crate::node::events::fast_stream_init_capture(cx, ee, capture_on) else {
        return Ok(None);
    };
    let Some(r_events_like) = d.item(cx, StreamItem::REventsLike).as_object() else {
        return Ok(None);
    };
    let Some(r_state_like) = d.item(cx, StreamItem::RStateLike).as_object() else {
        return Ok(None);
    };
    let u = Local::undefined();
    let Some(events) = cx.new_object_from(r_events_like, &[u, u, u, u, u]) else {
        return Ok(None);
    };
    let zero = Local::int32(0);
    let buffer = cx.new_array().into();
    let pipes = cx.new_array().into();
    let rs_vals = [
        Local::int32(bits as i32),
        hwm,
        buffer,
        zero,
        zero,
        pipes,
        Local::null(),
    ];
    let Some(rs) = cx.new_object_from(r_state_like, &rs_vals) else {
        return Ok(None);
    };
    let inst = match read_fn {
        Some(rf) => {
            let Some(like_read) = d.item(cx, StreamItem::RInstReadLike).as_object() else {
                return Ok(None);
            };
            cx.new_object_from(
                like_read,
                &[
                    events.into(),
                    rs.into(),
                    rf,
                    Local::boolean(true),
                    u,
                    capture,
                ],
            )
        }
        None => cx.new_object_from(
            like_bare,
            &[events.into(), rs.into(), Local::boolean(true), u, capture],
        ),
    };
    Ok(inst.map(Into::into))
}

/// Reads an option function (`options[opt_key]`) and assigns `target[dst_key]` if callable.
/// Uses `kept_prop` to avoid double reads when no getter exists; falls back to Node's exact
/// double-read order on getters/proxies.
#[inline]
fn copy_opt_fn<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    options: Local<'s>,
    opt_key: StreamItem,
    target: Local<'s>,
    dst_key: StreamItem,
) -> JsResult<()> {
    let key = d.key_here(cx, opt_key)?;
    if let Some(v) = cx.kept_prop(options, key) {
        if v.is_callable() {
            write_key(cx, d, target, dst_key, v)?;
        }
        return Ok(());
    }
    copy_opt_fn_slow(cx, d, options, opt_key, target, dst_key)
}

#[cold]
#[inline(never)]
fn copy_opt_fn_slow<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    options: Local<'s>,
    opt_key: StreamItem,
    target: Local<'s>,
    dst_key: StreamItem,
) -> JsResult<()> {
    if read_key(cx, d, options, opt_key)?.is_callable() {
        let v = read_key(cx, d, options, opt_key)?;
        write_key(cx, d, target, dst_key, v)?;
    }
    Ok(())
}

/// `Readable(options)` (readable.js:122-160).
fn readable_ctor<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let options = args.get(0);
    let readable_class = d.item(cx, StreamItem::ReadableClass);

    let (target_this, constructed) = match new_target.as_object() {
        Some(nt) => {
            if nt.value().is_same_bits(&readable_class)
                && let Some(inst) = try_fast_new_readable(cx, d, options, readable_class)?
            {
                return Ok(inst);
            }
            let proto = ctor_proto(cx, d, nt)?;
            let inst: Local<'s> = cx.new_instance(proto).into();
            if cx.known_instance(inst, readable_class) != Some(true)
                && !cx.instance_of(inst, readable_class)?
            {
                return Ok(cx
                    .construct(readable_class, &[options], readable_class)?
                    .into());
            }
            (inst, true)
        }
        None => {
            if cx.known_instance(this, readable_class) != Some(true)
                && !cx.instance_of(this, readable_class)?
            {
                return Ok(cx
                    .construct(readable_class, &[options], readable_class)?
                    .into());
            }
            (this, false)
        }
    };

    // this._events ??= { close, error, data, end, readable }
    let existing_events = read_key(cx, d, target_this, StreamItem::KeyEvents)?;
    if existing_events.is_undefined_or_null() {
        let u = Local::undefined();
        let events = make_literal(cx, d, StreamItem::REventsLike, &[u, u, u, u, u])?;
        write_key(cx, d, target_this, StreamItem::KeyEvents, events.into())?;
    }

    let rs = create_readable_state(cx, d, options, false, None)?;
    write_key(cx, d, target_this, StreamItem::KeyReadableState, rs)?;

    if cx.to_boolean(options) {
        copy_opt_fn(
            cx,
            d,
            options,
            StreamItem::KeyRead,
            target_this,
            StreamItem::KeyUnderRead,
        )?;
        copy_opt_fn(
            cx,
            d,
            options,
            StreamItem::KeyDestroy,
            target_this,
            StreamItem::KeyUnderDestroy,
        )?;
        copy_opt_fn(
            cx,
            d,
            options,
            StreamItem::KeyConstruct,
            target_this,
            StreamItem::KeyUnderConstruct,
        )?;
        let sig_key = d.key_here(cx, StreamItem::KeySignal)?;
        match cx.kept_prop(options, sig_key) {
            Some(v) => {
                if cx.to_boolean(v) {
                    add_abort_signal(cx, d, v, target_this)?;
                }
            }
            None => {
                if truthy_key(cx, d, options, StreamItem::KeySignal)? {
                    let sig = read_key(cx, d, options, StreamItem::KeySignal)?;
                    add_abort_signal(cx, d, sig, target_this)?;
                }
            }
        }
    }

    // Stream.call(this, options) — respect replaced Stream.call / Function.prototype.call.
    let stream_ctor = d.item(cx, StreamItem::StreamClass);
    call_via_fn_call(
        cx,
        d,
        stream_ctor,
        target_this,
        "Stream.call",
        &[options],
        Some(d.item(cx, StreamItem::EventEmitter)),
    )?;

    let under_construct = read_site_cold(
        cx,
        d,
        &SITE_UNDER_CONSTRUCT,
        target_this,
        StreamItem::KeyUnderConstruct,
    )?;
    if !under_construct.is_undefined_or_null() {
        let state = cx.new_record(&[d.value(), target_this]);
        let cb: Local<'s> = cx
            .new_builtin_closure(readable_on_constructed_cb, "", 0, state)
            .into();
        construct_stream(cx, d, target_this, cb)?;
    }

    Ok(if constructed {
        target_this
    } else {
        Local::undefined()
    })
}

fn readable_on_constructed_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(s) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let d = StreamData::from_local(cx, cx.dense_element(s, 0).unwrap_or(Local::undefined()))?;
    let stream = cx.dense_element(s, 1).unwrap_or(Local::undefined());
    let rs = read_site_cold(
        cx,
        d,
        &SITE_READABLE_STATE,
        stream,
        StreamItem::KeyReadableState,
    )?;
    invoke_key(
        cx,
        d,
        rs,
        StreamItem::KOnConstructed,
        "this._readableState[kOnConstructed]",
        &[stream],
    )?;
    Ok(Local::undefined())
}

// ---- _destroy, [kRejection], [Symbol.asyncDispose] ---------------------------------------------

fn r_under_destroy_body<'s>(
    cx: &mut Cx<'s>,
    _d: StreamData<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let (err, cb) = (args.get(0), args.get(1));
    call_method(cx, cb, Local::undefined(), "cb", &[err])?;
    Ok(Local::undefined())
}

fn r_rejection_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let f = read_site_cold(cx, d, &SITE_DESTROY, this, StreamItem::KeyDestroy)?;
    call_method(cx, f, this, "this.destroy", &[args.get(0)])?;
    Ok(Local::undefined())
}

struct ReadableAsyncDispose;

impl Flow for ReadableAsyncDispose {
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
                    let ended = truthy_key(cx, d, this, StreamItem::KeyReadableEnded)?;
                    error = if ended {
                        Local::null()
                    } else {
                        new_abort_error(cx, d, None)?
                    };
                    let f = read_site_cold(cx, d, &SITE_DESTROY, this, StreamItem::KeyDestroy)?;
                    call_method(cx, f, this, "this.destroy", &[error])?;
                }
                let p_ctor: Local<'s, JsObject> = cx.intrinsic(IntrinsicId::Promise);
                let cap = cx.new_promise_capability(p_ctor)?;
                let cb_state = cx.new_record(&[cap.resolve, cap.reject, error]);
                let cb: Local<'s> = cx
                    .new_builtin_closure(r_async_dispose_eos_cb, "", 1, cb_state)
                    .into();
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

fn r_async_dispose_eos_cb<'s>(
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
    let error = cx.dense_element(s, 2).unwrap_or(Local::undefined());
    let err = args.get(0);
    if cx.to_boolean(err) && !cx.is_strictly_equal(err, error) {
        cx.call(reject, Local::undefined(), &[err])?;
        return Ok(Local::undefined());
    }
    cx.call(resolve, Local::undefined(), &[Local::null()])?;
    Ok(Local::undefined())
}

fn r_async_dispose<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let p = flow::start::<ReadableAsyncDispose>(cx, (args.callee(), this), &[d.value()])?;
    Ok(p.into())
}

// ---- push / unshift / addChunk / canPushMore ---------------------------------------------------

/// `canPushMore(state)` (readable.js:338-344).
#[inline(never)]
fn can_push_more<'s>(cx: &mut Cx<'s>, d: StreamData<'s>, state: Local<'s>) -> JsResult<bool> {
    let rs = RState::open(cx, d, state);
    if (rs.bits(cx, d)? & R_ENDED) != 0 {
        return Ok(false);
    }
    let len_v = rs.get(cx, d, RF_LENGTH, StreamItem::KeyLength)?;
    let hwm_v = rs.get(cx, d, RF_HWM, StreamItem::KeyHighWaterMark)?;
    if let (Some(l), Some(h)) = (len_v.as_int32(), hwm_v.as_int32()) {
        return Ok(l < h || l == 0);
    }
    let len = cx.to_number(len_v)?;
    let hwm = cx.to_number(hwm_v)?;
    Ok(len < hwm || is_zero(len_v))
}

/// Reads `state.defaultEncoding` fast ONLY when `state` has exact `RStateLike` shape+prototype
/// and `R_DEFAULT_UTF8_ENCODING` is set; returns `(encoding, js_may_have_run)`.
#[inline]
fn read_default_encoding<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    state: Local<'s>,
) -> JsResult<(Local<'s>, bool)> {
    if let Some(bits) = RState::exact_bits(cx, d, state)
        && (bits & R_DEFAULT_UTF8_ENCODING) != 0
    {
        return Ok((d.item(cx, StreamItem::KeyUtf8), false));
    }
    Ok((
        read_key(cx, d, state, StreamItem::KeyDefaultEncoding)?,
        true,
    ))
}

/// Reads `state.encoding` fast ONLY when `state` has exact `RStateLike` shape+prototype and
/// `R_ENCODING` is clear; returns `(encoding, js_may_have_run)`.
#[inline]
fn read_state_encoding<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    state: Local<'s>,
) -> JsResult<(Local<'s>, bool)> {
    if let Some(bits) = RState::exact_bits(cx, d, state)
        && (bits & R_ENCODING) == 0
    {
        return Ok((Local::null(), false));
    }
    Ok((read_key(cx, d, state, StreamItem::KeyEncoding)?, true))
}

/// `Readable.prototype.push(chunk, encoding)` (readable.js:186-193).
fn r_push<'s>(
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
    let (chunk, encoding) = (args.get(0), args.get(1));
    let state = read_site_or(
        cx,
        d,
        &SITE_READABLE_STATE,
        this,
        StreamItem::KeyReadableState,
    )?;
    let bits = state_bits(cx, d, state)?;
    let more = if (bits & K_OBJECT_MODE) == 0 {
        add_chunk_push_byte_mode(cx, d, this, state, chunk, encoding)?
    } else {
        add_chunk_push_object_mode(cx, d, this, state, chunk, encoding)?
    };
    Ok(if nt.is_some() {
        this
    } else {
        Local::boolean(more)
    })
}

/// `Readable.prototype.unshift(chunk, encoding)` (readable.js:196-201).
fn r_unshift_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    cx.check_native_stack()?;
    let (chunk, encoding) = (args.get(0), args.get(1));
    let state = read_site_cold(
        cx,
        d,
        &SITE_READABLE_STATE,
        this,
        StreamItem::KeyReadableState,
    )?;
    let bits = state_bits(cx, d, state)?;
    let more = if (bits & K_OBJECT_MODE) == 0 {
        add_chunk_unshift_byte_mode(cx, d, this, state, chunk, encoding)?
    } else {
        add_chunk_unshift_object_mode(cx, d, this, state, chunk)?
    };
    Ok(Local::boolean(more))
}

#[cold]
#[inline(never)]
fn push_invalid_chunk_err<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    chunk: Local<'s>,
) -> JsResult<()> {
    let err = make_arg_type_error(
        cx,
        d,
        "chunk",
        &["string", "Buffer", "TypedArray", "DataView"],
        chunk,
    )?;
    error_or_destroy(cx, d, stream, err, false)
}

/// `readableAddChunkPushByteMode(stream, state, chunk, encoding)` (readable.js:254-310).
#[inline(never)]
fn add_chunk_push_byte_mode<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    state: Local<'s>,
    mut chunk: Local<'s>,
    mut encoding: Local<'s>,
) -> JsResult<bool> {
    if chunk.is_null() {
        clear_state_bits(cx, d, state, R_READING)?;
        on_eof_chunk(cx, d, stream, state)?;
        return Ok(false);
    }

    let mut rs = RState::open(cx, d, state);
    let mut bits = rs.bits(cx, d)?;
    let mut js_ran = false;

    if chunk.is_string() {
        if !cx.to_boolean(encoding) {
            let (enc, ran) = read_default_encoding(cx, d, state)?;
            encoding = enc;
            js_ran |= ran;
        }
        let (state_enc, ran) = read_state_encoding(cx, d, state)?;
        js_ran |= ran;
        if !cx.is_strictly_equal(state_enc, encoding) {
            chunk = buffer_from(cx, d, chunk, encoding)?;
            encoding = d.item(cx, StreamItem::KeyEmptyStr);
            js_ran = true;
        }
    } else {
        let (is_buf, ran) = is_buffer_instance(cx, d, chunk)?;
        js_ran |= ran;
        if is_buf {
            encoding = d.item(cx, StreamItem::KeyEmptyStr);
        } else if is_abv(cx, d, chunk)? {
            chunk = u8_to_buffer(cx, d, chunk)?;
            encoding = d.item(cx, StreamItem::KeyEmptyStr);
            js_ran = true;
        } else if !chunk.is_undefined() {
            push_invalid_chunk_err(cx, d, stream, chunk)?;
            return Ok(false);
        }
    }

    let empty = if !cx.to_boolean(chunk) {
        true
    } else {
        let (len_v, ran) = chunk_len(cx, d, chunk)?;
        js_ran |= ran;
        cx.to_number(len_v)? <= 0.0
    };
    if empty {
        clear_state_bits(cx, d, state, R_READING)?;
        maybe_read_more(cx, d, stream, state)?;
        return can_push_more(cx, d, state);
    }

    if js_ran {
        rs = RState::open(cx, d, state);
        bits = rs.bits(cx, d)?;
    }

    if (bits & R_ENDED) != 0 {
        let err = make_code_error(cx, Code::StreamPushAfterEof, None)?;
        error_or_destroy(cx, d, stream, err, false)?;
        return Ok(false);
    }

    if (bits & (K_DESTROYED | K_ERRORED)) != 0 {
        return Ok(false);
    }

    bits &= !R_READING;
    rs.set_bits(cx, d, bits)?;

    if (bits & R_DECODER) != 0 && !cx.to_boolean(encoding) {
        let dec = read_key(cx, d, state, StreamItem::KDecoderVal)?;
        chunk = invoke_key(cx, d, dec, StreamItem::KeyWrite, "decoder.write", &[chunk])?;
        let (len_v, _) = chunk_len(cx, d, chunk)?;
        if is_zero(len_v) {
            maybe_read_more(cx, d, stream, state)?;
            return can_push_more(cx, d, state);
        }
    }

    add_chunk(cx, d, stream, state, chunk, false)?;
    can_push_more(cx, d, state)
}

/// `readableAddChunkPushObjectMode(stream, state, chunk, encoding)` (readable.js:312-336).
#[inline(never)]
fn add_chunk_push_object_mode<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    state: Local<'s>,
    mut chunk: Local<'s>,
    encoding: Local<'s>,
) -> JsResult<bool> {
    if chunk.is_null() {
        clear_state_bits(cx, d, state, R_READING)?;
        on_eof_chunk(cx, d, stream, state)?;
        return Ok(false);
    }

    let rs = RState::open(cx, d, state);
    let mut bits = rs.bits(cx, d)?;

    if (bits & R_ENDED) != 0 {
        let err = make_code_error(cx, Code::StreamPushAfterEof, None)?;
        error_or_destroy(cx, d, stream, err, false)?;
        return Ok(false);
    }

    if (bits & (K_DESTROYED | K_ERRORED)) != 0 {
        return Ok(false);
    }

    bits &= !R_READING;
    rs.set_bits(cx, d, bits)?;

    if (bits & R_DECODER) != 0 && !cx.to_boolean(encoding) {
        let dec = read_key(cx, d, state, StreamItem::KDecoderVal)?;
        chunk = invoke_key(cx, d, dec, StreamItem::KeyWrite, "decoder.write", &[chunk])?;
    }

    add_chunk(cx, d, stream, state, chunk, false)?;
    can_push_more(cx, d, state)
}

/// `readableAddChunkUnshiftByteMode(stream, state, chunk, encoding)` (readable.js:203-232).
#[inline(never)]
fn add_chunk_unshift_byte_mode<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    state: Local<'s>,
    mut chunk: Local<'s>,
    mut encoding: Local<'s>,
) -> JsResult<bool> {
    if chunk.is_null() {
        clear_state_bits(cx, d, state, R_READING)?;
        on_eof_chunk(cx, d, stream, state)?;
        return Ok(false);
    }

    if chunk.is_string() {
        if !cx.to_boolean(encoding) {
            encoding = read_default_encoding(cx, d, state)?.0;
        }
        let (state_enc, _) = read_state_encoding(cx, d, state)?;
        if !cx.is_strictly_equal(state_enc, encoding) {
            let (state_enc2, _) = read_state_encoding(cx, d, state)?;
            if cx.to_boolean(state_enc2) {
                let buf = buffer_from(cx, d, chunk, encoding)?;
                let target_enc = read_state_encoding(cx, d, state)?.0;
                chunk = invoke_name(cx, buf, "toString", "Buffer.from().toString", &[target_enc])?;
            } else {
                chunk = buffer_from(cx, d, chunk, encoding)?;
            }
        }
    } else if is_abv(cx, d, chunk)? {
        chunk = u8_to_buffer(cx, d, chunk)?;
    } else if !chunk.is_undefined() && !is_buffer_instance(cx, d, chunk)?.0 {
        push_invalid_chunk_err(cx, d, stream, chunk)?;
        return Ok(false);
    }

    let non_empty = if cx.to_boolean(chunk) {
        let (len_v, _) = chunk_len(cx, d, chunk)?;
        cx.to_number(len_v)? > 0.0
    } else {
        false
    };
    if !non_empty {
        return can_push_more(cx, d, state);
    }

    add_chunk_unshift_value(cx, d, stream, state, chunk)
}

/// `readableAddChunkUnshiftObjectMode(stream, state, chunk)` (readable.js:234-242).
#[inline(never)]
fn add_chunk_unshift_object_mode<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    state: Local<'s>,
    chunk: Local<'s>,
) -> JsResult<bool> {
    if chunk.is_null() {
        clear_state_bits(cx, d, state, R_READING)?;
        on_eof_chunk(cx, d, stream, state)?;
        return Ok(false);
    }
    add_chunk_unshift_value(cx, d, stream, state, chunk)
}

/// `readableAddChunkUnshiftValue(stream, state, chunk)` (readable.js:244-252).
fn add_chunk_unshift_value<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    state: Local<'s>,
    chunk: Local<'s>,
) -> JsResult<bool> {
    let bits = state_bits(cx, d, state)?;
    if (bits & R_END_EMITTED) != 0 {
        let err = make_code_error(cx, Code::StreamUnshiftAfterEndEvent, None)?;
        error_or_destroy(cx, d, stream, err, false)?;
    } else if (bits & (K_DESTROYED | K_ERRORED)) != 0 {
        return Ok(false);
    } else {
        add_chunk(cx, d, stream, state, chunk, true)?;
    }
    can_push_more(cx, d, state)
}

/// `addChunk(stream, state, chunk, addToFront)` (readable.js:346-376).
#[inline(never)]
fn add_chunk<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    state: Local<'s>,
    chunk: Local<'s>,
    add_to_front: bool,
) -> JsResult<()> {
    let mut rs = RState::open(cx, d, state);
    let mut bits = rs.bits(cx, d)?;
    let direct_data = (bits & (R_FLOWING | R_SYNC | R_DATA_LISTENING))
        == (R_FLOWING | R_DATA_LISTENING)
        && is_zero(rs.get(cx, d, RF_LENGTH, StreamItem::KeyLength)?);

    if direct_data {
        if !rs.is_fast() {
            rs = RState::open(cx, d, state);
            bits = rs.bits(cx, d)?;
        }
        if (bits & R_MULTI_AWAIT_DRAIN) != 0 {
            let aw = rs.get(cx, d, RF_AWAIT_DRAIN, StreamItem::KeyAwaitDrainWriters)?;
            invoke_name(cx, aw, "clear", "state.awaitDrainWriters.clear", &[])?;
            rs = RState::open(cx, d, state);
            bits = rs.bits(cx, d)?;
        } else {
            rs.set(
                cx,
                d,
                RF_AWAIT_DRAIN,
                StreamItem::KeyAwaitDrainWriters,
                Local::null(),
            )?;
            if !rs.is_fast() {
                rs = RState::open(cx, d, state);
                bits = rs.bits(cx, d)?;
            }
        }
        rs.set_bits(cx, d, bits | R_DATA_EMITTED)?;
        let data_ev = d.item(cx, StreamItem::KeyData);
        emit(cx, d, stream, &[data_ev, chunk])?;
    } else {
        if !rs.is_fast() {
            rs = RState::open(cx, d, state);
            bits = rs.bits(cx, d)?;
        }
        let (delta, ran) = if (bits & K_OBJECT_MODE) != 0 {
            (Local::int32(1), false)
        } else {
            chunk_len(cx, d, chunk)?
        };
        if ran {
            rs = RState::open(cx, d, state);
        }
        let cur_len = rs.get(cx, d, RF_LENGTH, StreamItem::KeyLength)?;
        let new_len = add_vals(cx, cur_len, delta)?;
        rs.set(cx, d, RF_LENGTH, StreamItem::KeyLength, new_len)?;

        let buf = rs.get(cx, d, RF_BUFFER, StreamItem::KeyBuffer)?;
        if add_to_front {
            let idx_v = rs.get(cx, d, RF_BUFFER_INDEX, StreamItem::KeyBufferIndex)?;
            let idx_n = cx.to_number(idx_v)?;
            if idx_n > 0.0 {
                let next_idx = idx_n - 1.0;
                let next_idx_v = num_to_local(next_idx);
                rs.set(
                    cx,
                    d,
                    RF_BUFFER_INDEX,
                    StreamItem::KeyBufferIndex,
                    next_idx_v,
                )?;
                set_buf_elem(cx, buf, next_idx, chunk)?;
            } else {
                invoke_key(
                    cx,
                    d,
                    buf,
                    StreamItem::KeyUnshift,
                    "state.buffer.unshift",
                    &[chunk],
                )?;
            }
        } else {
            array_push(cx, d, buf, chunk, "state.buffer.push")?;
        }

        if (state_bits(cx, d, state)? & R_NEED_READABLE) != 0 {
            emit_readable(cx, d, stream)?;
        }
    }
    maybe_read_more(cx, d, stream, state)
}

#[inline(always)]
fn num_to_local<'s>(n: f64) -> Local<'s> {
    if n >= f64::from(i32::MIN) && n <= f64::from(i32::MAX) && (n as i32) as f64 == n {
        Local::int32(n as i32)
    } else {
        Local::number(n)
    }
}

/// Reads `buf[idx]` using fast `cx.get_index` when `buf` is an object. Outlined to keep `.text`
/// compact across `from_list` / `pipe` / `unpipe`.
#[inline(never)]
fn get_buf_elem<'s>(cx: &mut Cx<'s>, buf: Local<'s>, idx: u64) -> JsResult<Local<'s>> {
    if let Some(obj) = buf.as_object() {
        return cx.get_index(obj, idx);
    }
    let k = cx.to_property_key(Local::number(idx as f64))?;
    cx.read_prop(buf, k)
}

/// Writes `buf[idx] = v` for a `u64` index (outlined for `from_list`).
#[inline(never)]
fn set_buf_idx<'s>(cx: &mut Cx<'s>, buf: Local<'s>, idx: u64, v: Local<'s>) -> JsResult<()> {
    if let Some(obj) = buf.as_object() {
        cx.set_index(obj, idx, v, true)?;
        return Ok(());
    }
    let k = cx.to_property_key(Local::number(idx as f64))?;
    cx.write_prop(buf, k, v)
}

/// Writes `buf[idx] = v` for an arbitrary numeric JS index (outlined).
#[inline(never)]
fn set_buf_elem<'s>(cx: &mut Cx<'s>, buf: Local<'s>, idx: f64, v: Local<'s>) -> JsResult<()> {
    if (0.0..=9_007_199_254_740_991.0).contains(&idx) && idx.trunc() == idx {
        return set_buf_idx(cx, buf, idx as u64, v);
    }
    let k = cx.to_property_key(Local::number(idx))?;
    cx.write_prop(buf, k, v)
}

// ---- isPaused / setEncoding --------------------------------------------------------------------

/// `Readable.prototype.isPaused()` (readable.js:378-381).
fn r_is_paused_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let state = read_site_cold(
        cx,
        d,
        &SITE_READABLE_STATE,
        this,
        StreamItem::KeyReadableState,
    )?;
    let bits = state_bits(cx, d, state)?;
    Ok(Local::boolean(
        (bits & R_PAUSED) != 0 || (bits & (R_HAS_FLOWING | R_FLOWING)) == R_HAS_FLOWING,
    ))
}

/// `Readable.prototype.setEncoding(enc)` (readable.js:384-409).
fn r_set_encoding_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let enc = args.get(0);
    let state = read_site_cold(
        cx,
        d,
        &SITE_READABLE_STATE,
        this,
        StreamItem::KeyReadableState,
    )?;
    let decoder = new_string_decoder(cx, d, enc)?;

    write_key(cx, d, state, StreamItem::KeyDecoder, decoder)?;
    let state_dec = read_key(cx, d, state, StreamItem::KeyDecoder)?;
    let dec_enc = read_key(cx, d, state_dec, StreamItem::KeyEncoding)?;
    write_key(cx, d, state, StreamItem::KeyEncoding, dec_enc)?;

    let buf = read_key(cx, d, state, StreamItem::KeyBuffer)?;
    let buf_idx = read_key(cx, d, state, StreamItem::KeyBufferIndex)?;
    let sliced = invoke_key(
        cx,
        d,
        buf,
        StreamItem::KeySlice,
        "state.buffer.slice",
        &[buf_idx],
    )?;

    let mut content = cx.new_string("")?;
    let mut iter = cx.get_iterator(sliced)?;
    while let Some(data) = cx.iterator_step_value(&mut iter)? {
        let step_res = (|| -> JsResult<_> {
            cx.poll_interrupt()?;
            let piece = invoke_key(
                cx,
                d,
                decoder,
                StreamItem::KeyWrite,
                "decoder.write",
                &[data],
            )?;
            let piece_str = cx.to_string(piece)?;
            cx.string_concat(content, piece_str)
        })();
        match step_res {
            Ok(next) => content = next,
            Err(t) => return cx.iterator_close(&iter, Err(t)),
        }
    }

    if (state_bits(cx, d, state)? & R_ENDED) != 0 {
        let tail = invoke_key(cx, d, decoder, StreamItem::KeyEnd, "decoder.end", &[])?;
        let tail_str = cx.to_string(tail)?;
        content = cx.string_concat(content, tail_str)?;
    }

    let buf_after = read_key(cx, d, state, StreamItem::KeyBuffer)?;
    write_key(cx, d, buf_after, StreamItem::KeyLength, Local::int32(0))?;
    write_key(cx, d, state, StreamItem::KeyBufferIndex, Local::int32(0))?;

    let content_len = cx.string_len(content);
    if content_len != 0 {
        let buf_push = read_key(cx, d, state, StreamItem::KeyBuffer)?;
        array_push(cx, d, buf_push, content.into(), "state.buffer.push")?;
    }
    write_key(
        cx,
        d,
        state,
        StreamItem::KeyLength,
        num_to_local(content_len as f64),
    )?;
    Ok(this)
}

// ---- read / howMuchToRead / computeNewHighWaterMark / fromList ---------------------------------

/// `computeNewHighWaterMark(n)` (readable.js:412-428).
#[cold]
#[inline(never)]
fn compute_new_hwm<'s>(cx: &mut Cx<'s>, n: f64) -> JsResult<Local<'s>> {
    if n > MAX_HWM {
        return Err(errors::out_of_range(
            cx,
            &"size".into(),
            "<= 1GiB",
            Local::number(n),
        ));
    }
    // Exact JS: n--; n |= n >>> 1; ... n |= n >>> 16; n++; (mod-2^32 ToInt32).
    let mut v = cx.to_int32(Local::number(n - 1.0))?;
    v |= ((v as u32) >> 1) as i32;
    v |= ((v as u32) >> 2) as i32;
    v |= ((v as u32) >> 4) as i32;
    v |= ((v as u32) >> 8) as i32;
    v |= ((v as u32) >> 16) as i32;
    Ok(num_to_local(f64::from(v) + 1.0))
}

/// `howMuchToRead(n, state)` (readable.js:432-446).
#[inline(never)]
fn how_much_to_read<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    n: f64,
    state: Local<'s>,
) -> JsResult<f64> {
    let rs = RState::open(cx, d, state);
    let len_v = rs.get(cx, d, RF_LENGTH, StreamItem::KeyLength)?;
    let len = cx.to_number(len_v)?;
    let bits = rs.bits(cx, d)?;

    if n <= 0.0 || (is_zero(len_v) && (bits & R_ENDED) != 0) {
        return Ok(0.0);
    }
    if (bits & K_OBJECT_MODE) != 0 {
        return Ok(1.0);
    }
    if n.is_nan() {
        if (bits & R_FLOWING) != 0 && cx.to_boolean(len_v) {
            let buf = rs.get(cx, d, RF_BUFFER, StreamItem::KeyBuffer)?;
            let idx_v = rs.get(cx, d, RF_BUFFER_INDEX, StreamItem::KeyBufferIndex)?;
            let idx = cx.to_number(idx_v)?;
            let first = if (0.0..=9_007_199_254_740_991.0).contains(&idx) && idx.trunc() == idx {
                get_buf_elem(cx, buf, idx as u64)?
            } else {
                let k = cx.to_property_key(idx_v)?;
                cx.read_prop(buf, k)?
            };
            let (first_len, _) = chunk_len(cx, d, first)?;
            return cx.to_number(first_len);
        }
        return Ok(len);
    }
    if n <= len {
        return Ok(n);
    }
    Ok(if (bits & R_ENDED) != 0 { len } else { 0.0 })
}

/// Parses the `n` argument of `Readable.prototype.read(n)` (`undefined -> NaN`, integer -> `n`,
/// else `Number.parseInt(n, 10)`).
#[inline]
fn parse_read_n<'s>(cx: &mut Cx<'s>, arg: Local<'s>) -> JsResult<f64> {
    if arg.is_undefined() {
        return Ok(f64::NAN);
    }
    if let Some(i) = arg.as_int32() {
        return Ok(f64::from(i));
    }
    if let Some(x) = arg.as_number()
        && x.is_finite()
        && x.trunc() == x
    {
        return Ok(x);
    }
    parse_read_n_slow(cx, arg)
}

#[cold]
#[inline(never)]
fn parse_read_n_slow<'s>(cx: &mut Cx<'s>, arg: Local<'s>) -> JsResult<f64> {
    let num_ctor: Local<'s, JsObject> = cx.intrinsic(IntrinsicId::Number);
    let parse_int = read_name(cx, num_ctor.into(), "parseInt")?;
    let r = call_method(
        cx,
        parse_int,
        num_ctor.into(),
        "Number.parseInt",
        &[arg, Local::int32(10)],
    )?;
    Ok(r.as_number().unwrap_or(f64::NAN))
}

/// `Readable.prototype.read(n)` (readable.js:449-586).
fn r_read<'s>(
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

    let mut n = parse_read_n(cx, args.get(0))?;
    let state = read_site_or(
        cx,
        d,
        &SITE_READABLE_STATE,
        this,
        StreamItem::KeyReadableState,
    )?;
    let n_orig = n;

    let mut rs = RState::open(cx, d, state);
    let hwm = rs.num(cx, d, RF_HWM, StreamItem::KeyHighWaterMark)?;
    if n > hwm {
        let new_hwm = compute_new_hwm(cx, n)?;
        rs.set(cx, d, RF_HWM, StreamItem::KeyHighWaterMark, new_hwm)?;
    }
    if !rs.is_fast() {
        rs = RState::open(cx, d, state);
    }

    let mut bits = rs.bits(cx, d)?;
    if n != 0.0 {
        bits &= !(R_EMITTED_READABLE | R_EOF_READABLE_PENDING);
        rs.set_bits(cx, d, bits)?;
    }

    if n == 0.0 && (bits & R_NEED_READABLE) != 0 {
        let hwm2 = rs.num(cx, d, RF_HWM, StreamItem::KeyHighWaterMark)?;
        let len_v = rs.get(cx, d, RF_LENGTH, StreamItem::KeyLength)?;
        let len_n = cx.to_number(len_v)?;
        let enough = if hwm2 != 0.0 {
            let hwm3 = if rs.is_fast() {
                hwm2
            } else {
                rs = RState::open(cx, d, state);
                rs.num(cx, d, RF_HWM, StreamItem::KeyHighWaterMark)?
            };
            len_n >= hwm3
        } else {
            len_n > 0.0
        };
        if !rs.is_fast() || len_v.as_number().is_none() {
            rs = RState::open(cx, d, state);
            bits = rs.bits(cx, d)?;
        }
        if enough || (bits & R_ENDED) != 0 {
            let cur_len = if rs.is_fast() {
                len_v
            } else {
                rs.get(cx, d, RF_LENGTH, StreamItem::KeyLength)?
            };
            if is_zero(cur_len) && (bits & R_ENDED) != 0 {
                end_readable(cx, d, this)?;
            } else {
                emit_readable(cx, d, this)?;
            }
            return Ok(if nt.is_some() { this } else { Local::null() });
        }
    }

    n = how_much_to_read(cx, d, n, state)?;

    rs = RState::open(cx, d, state);
    bits = rs.bits(cx, d)?;
    if n == 0.0 && (bits & R_ENDED) != 0 {
        if is_zero(rs.get(cx, d, RF_LENGTH, StreamItem::KeyLength)?) {
            end_readable(cx, d, this)?;
        }
        return Ok(if nt.is_some() { this } else { Local::null() });
    }

    let mut do_read = (bits & R_NEED_READABLE) != 0;
    let cur_len_v = rs.get(cx, d, RF_LENGTH, StreamItem::KeyLength)?;
    if is_zero(cur_len_v) {
        do_read = true;
    } else {
        let cur_len = cx.to_number(cur_len_v)?;
        let cur_hwm_v = rs.get(cx, d, RF_HWM, StreamItem::KeyHighWaterMark)?;
        let cur_hwm = cx.to_number(cur_hwm_v)?;
        if !rs.is_fast() || cur_len_v.as_number().is_none() || cur_hwm_v.as_number().is_none() {
            rs = RState::open(cx, d, state);
            bits = rs.bits(cx, d)?;
        }
        if cur_len - n < cur_hwm {
            do_read = true;
        }
    }
    if !rs.is_fast() || cur_len_v.as_number().is_none() {
        rs = RState::open(cx, d, state);
        bits = rs.bits(cx, d)?;
    }

    if (bits & (R_READING | R_ENDED | K_DESTROYED | K_ERRORED | K_CONSTRUCTED)) == K_CONSTRUCTED
        && do_read
    {
        bits |= R_READING | R_SYNC;
        if is_zero(cur_len_v) {
            bits |= R_NEED_READABLE;
        }
        rs.set_bits(cx, d, bits)?;

        let call_res = (|| {
            let f = read_site_or(cx, d, &SITE_UNDER_READ, this, StreamItem::KeyUnderRead)?;
            let hwm_arg =
                RState::open(cx, d, state).get(cx, d, RF_HWM, StreamItem::KeyHighWaterMark)?;
            call_method(cx, f, this, "this._read", &[hwm_arg])
        })();
        if let Err(t) = call_res {
            let err = cx.catch_exception(t)?;
            error_or_destroy(cx, d, this, err, false)?;
        }

        rs = RState::open(cx, d, state);
        bits = rs.bits(cx, d)? & !R_SYNC;
        rs.set_bits(cx, d, bits)?;

        if (bits & R_READING) == 0 {
            n = how_much_to_read(cx, d, n_orig, state)?;
        }
    }

    let ret = if n > 0.0 {
        from_list(cx, d, n, state)?
    } else {
        Local::null()
    };

    rs = RState::open(cx, d, state);
    if ret.is_null() {
        let len = rs.num(cx, d, RF_LENGTH, StreamItem::KeyLength)?;
        let hwm = rs.num(cx, d, RF_HWM, StreamItem::KeyHighWaterMark)?;
        if len <= hwm {
            rs = RState::open(cx, d, state);
            let b = rs.bits(cx, d)?;
            rs.set_bits(cx, d, b | R_NEED_READABLE)?;
        }
        n = 0.0;
    } else {
        let cur_len = rs.get(cx, d, RF_LENGTH, StreamItem::KeyLength)?;
        let next_len = sub_vals(cx, cur_len, num_to_local(n))?;
        rs.set(cx, d, RF_LENGTH, StreamItem::KeyLength, next_len)?;
        let b = rs.bits(cx, d)?;
        if (b & R_MULTI_AWAIT_DRAIN) != 0 {
            let aw = rs.get(cx, d, RF_AWAIT_DRAIN, StreamItem::KeyAwaitDrainWriters)?;
            invoke_name(cx, aw, "clear", "state.awaitDrainWriters.clear", &[])?;
            rs = RState::open(cx, d, state);
        } else {
            rs.set(
                cx,
                d,
                RF_AWAIT_DRAIN,
                StreamItem::KeyAwaitDrainWriters,
                Local::null(),
            )?;
        }
    }

    if is_zero(rs.get(cx, d, RF_LENGTH, StreamItem::KeyLength)?) {
        rs = RState::open(cx, d, state);
        let b = rs.bits(cx, d)?;
        if (b & R_ENDED) == 0 {
            rs.set_bits(cx, d, b | R_NEED_READABLE)?;
        }
        if n_orig != n && (b & R_ENDED) != 0 {
            end_readable(cx, d, this)?;
            rs = RState::open(cx, d, state);
        }
    }

    if !ret.is_null() {
        let b = rs.bits(cx, d)?;
        if (b & (K_ERROR_EMITTED | K_CLOSE_EMITTED)) == 0 {
            rs.set_bits(cx, d, b | R_DATA_EMITTED)?;
            let data_ev = d.item(cx, StreamItem::KeyData);
            emit(cx, d, this, &[data_ev, ret])?;
        }
    }

    Ok(if nt.is_some() && !ret.is_object() {
        this
    } else {
        ret
    })
}

/// Allocates an uninitialized Buffer via `Buffer.allocUnsafe(size)` (respecting user replacement).
#[inline(never)]
fn buffer_alloc_unsafe<'s>(cx: &mut Cx<'s>, d: StreamData<'s>, size: f64) -> JsResult<Local<'s>> {
    let buf_ctor = d.item(cx, StreamItem::BufferCtor);
    invoke_key(
        cx,
        d,
        buf_ctor,
        StreamItem::KeyAllocUnsafe,
        "Buffer.allocUnsafe",
        &[num_to_local(size)],
    )
}

/// `new FastBuffer(data.buffer, data.byteOffset + offsetDelta, length)` (readable.js:1436-1437).
#[inline(never)]
fn slice_fast_buffer<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    data: Local<'s>,
    offset_delta: f64,
    length: f64,
) -> JsResult<Local<'s>> {
    let backing = read_key(cx, d, data, StreamItem::KeyBuffer)?;
    let byte_off_v = read_name(cx, data, "byteOffset")?;
    let byte_off = cx.to_number(byte_off_v)?;
    let fast = d.item(cx, StreamItem::FastBuffer);
    Ok(cx
        .construct(
            fast,
            &[
                backing,
                num_to_local(byte_off + offset_delta),
                num_to_local(length),
            ],
            fast,
        )?
        .into())
}

/// `fromList(n, state)` (readable.js:1349-1454).
#[inline(never)]
fn from_list<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    mut n: f64,
    state: Local<'s>,
) -> JsResult<Local<'s>> {
    let rs = RState::open(cx, d, state);
    let state_len_v = rs.get(cx, d, RF_LENGTH, StreamItem::KeyLength)?;
    if is_zero(state_len_v) {
        return Ok(Local::null());
    }
    let state_length = cx.to_number(state_len_v)?;

    let mut idx = rs.num(cx, d, RF_BUFFER_INDEX, StreamItem::KeyBufferIndex)? as u64;
    let buf = rs.get(cx, d, RF_BUFFER, StreamItem::KeyBuffer)?;
    let len = match cx.array_length(buf) {
        Some(l) => l,
        None => num_key(cx, d, buf, StreamItem::KeyLength)? as u64,
    };
    let bits = rs.bits(cx, d)?;
    let null = Local::null();

    let ret = if (bits & K_OBJECT_MODE) != 0 {
        let v = get_buf_elem(cx, buf, idx)?;
        set_buf_idx(cx, buf, idx, null)?;
        idx += 1;
        v
    } else if n == 0.0 || n.is_nan() || n >= state_length {
        if (bits & R_DECODER) != 0 {
            let mut acc = cx.new_string("")?;
            while idx < len {
                cx.poll_interrupt()?;
                let s = get_buf_elem(cx, buf, idx)?;
                let s = cx.to_string(s)?;
                acc = cx.string_concat(acc, s)?;
                set_buf_idx(cx, buf, idx, null)?;
                idx += 1;
            }
            acc.into()
        } else if len <= idx {
            let fast = d.item(cx, StreamItem::FastBuffer);
            cx.construct(fast, &[], fast)?.into()
        } else if len - idx == 1 {
            let v = get_buf_elem(cx, buf, idx)?;
            set_buf_idx(cx, buf, idx, null)?;
            idx += 1;
            v
        } else {
            let out = buffer_alloc_unsafe(cx, d, state_length)?;
            let mut off = 0.0_f64;
            while idx < len {
                cx.poll_interrupt()?;
                let data = get_buf_elem(cx, buf, idx)?;
                invoke_key(
                    cx,
                    d,
                    out,
                    StreamItem::KeySet,
                    "ret.set",
                    &[data, num_to_local(off)],
                )?;
                let (dlen, _) = chunk_len(cx, d, data)?;
                off += cx.to_number(dlen)?;
                set_buf_idx(cx, buf, idx, null)?;
                idx += 1;
            }
            out
        }
    } else {
        let first = get_buf_elem(cx, buf, idx)?;
        let (first_len_v, ran) = chunk_len(cx, d, first)?;
        let first_len = cx.to_number(first_len_v)?;
        if n < first_len {
            let head = invoke_key(
                cx,
                d,
                first,
                StreamItem::KeySlice,
                "first.slice",
                &[Local::int32(0), num_to_local(n)],
            )?;
            let tail = invoke_key(
                cx,
                d,
                first,
                StreamItem::KeySlice,
                "first.slice",
                &[num_to_local(n)],
            )?;
            set_buf_idx(cx, buf, idx, tail)?;
            head
        } else if n == first_len {
            set_buf_idx(cx, buf, idx, null)?;
            idx += 1;
            first
        } else if ((if ran { state_bits(cx, d, state)? } else { bits }) & R_DECODER) != 0 {
            let mut acc = cx.new_string("")?;
            while idx < len {
                cx.poll_interrupt()?;
                let str_val = get_buf_elem(cx, buf, idx)?;
                let (slen_v, _) = chunk_len(cx, d, str_val)?;
                let slen = cx.to_number(slen_v)?;
                if n >= slen {
                    let s = cx.to_string(str_val)?;
                    acc = cx.string_concat(acc, s)?;
                    set_buf_idx(cx, buf, idx, null)?;
                    idx += 1;
                    if n == slen {
                        break;
                    }
                    n -= slen;
                } else {
                    let head = invoke_key(
                        cx,
                        d,
                        str_val,
                        StreamItem::KeySlice,
                        "str.slice",
                        &[Local::int32(0), num_to_local(n)],
                    )?;
                    let head_s = cx.to_string(head)?;
                    acc = cx.string_concat(acc, head_s)?;
                    let tail = invoke_key(
                        cx,
                        d,
                        str_val,
                        StreamItem::KeySlice,
                        "str.slice",
                        &[num_to_local(n)],
                    )?;
                    set_buf_idx(cx, buf, idx, tail)?;
                    break;
                }
            }
            acc.into()
        } else {
            let out = buffer_alloc_unsafe(cx, d, n)?;
            let ret_len = n;
            while idx < len {
                cx.poll_interrupt()?;
                let data = get_buf_elem(cx, buf, idx)?;
                let (dlen_v, _) = chunk_len(cx, d, data)?;
                let dlen = cx.to_number(dlen_v)?;
                if n >= dlen {
                    invoke_key(
                        cx,
                        d,
                        out,
                        StreamItem::KeySet,
                        "ret.set",
                        &[data, num_to_local(ret_len - n)],
                    )?;
                    set_buf_idx(cx, buf, idx, null)?;
                    idx += 1;
                    if n == dlen {
                        break;
                    }
                    n -= dlen;
                } else {
                    let head = slice_fast_buffer(cx, d, data, 0.0, n)?;
                    invoke_key(
                        cx,
                        d,
                        out,
                        StreamItem::KeySet,
                        "ret.set",
                        &[head, num_to_local(ret_len - n)],
                    )?;
                    let tail = slice_fast_buffer(cx, d, data, n, dlen - n)?;
                    set_buf_idx(cx, buf, idx, tail)?;
                    break;
                }
            }
            out
        }
    };

    let rs_after = RState::open(cx, d, state);
    if idx == len {
        let buf_after = rs_after.get(cx, d, RF_BUFFER, StreamItem::KeyBuffer)?;
        write_key(cx, d, buf_after, StreamItem::KeyLength, Local::int32(0))?;
        rs_after.set(
            cx,
            d,
            RF_BUFFER_INDEX,
            StreamItem::KeyBufferIndex,
            Local::int32(0),
        )?;
    } else if idx > 1024 {
        let buf_after = rs_after.get(cx, d, RF_BUFFER, StreamItem::KeyBuffer)?;
        invoke_key(
            cx,
            d,
            buf_after,
            StreamItem::KeySplice,
            "state.buffer.splice",
            &[Local::int32(0), num_to_local(idx as f64)],
        )?;
        let rs_after = RState::open(cx, d, state);
        rs_after.set(
            cx,
            d,
            RF_BUFFER_INDEX,
            StreamItem::KeyBufferIndex,
            Local::int32(0),
        )?;
    } else {
        rs_after.set(
            cx,
            d,
            RF_BUFFER_INDEX,
            StreamItem::KeyBufferIndex,
            num_to_local(idx as f64),
        )?;
    }

    Ok(ret)
}

// ---- onEofChunk / emitReadable / maybeReadMore / endReadable / flow ----------------------------

/// `onEofChunk(stream, state)` (readable.js:588-627).
#[inline(never)]
fn on_eof_chunk<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    state: Local<'s>,
) -> JsResult<()> {
    let mut rs = RState::open(cx, d, state);
    let mut bits = rs.bits(cx, d)?;
    if (bits & R_ENDED) != 0 {
        return Ok(());
    }
    if (bits & R_DECODER) != 0 {
        let dec = read_key(cx, d, state, StreamItem::KDecoderVal)?;
        if cx.to_boolean(dec) {
            let chunk = invoke_key(cx, d, dec, StreamItem::KeyEnd, "decoder.end", &[])?;
            if !chunk.is_undefined_or_null() {
                let (clen, _) = chunk_len(cx, d, chunk)?;
                if cx.to_boolean(clen) {
                    rs = RState::open(cx, d, state);
                    let buf = rs.get(cx, d, RF_BUFFER, StreamItem::KeyBuffer)?;
                    array_push(cx, d, buf, chunk, "state.buffer.push")?;
                    rs = RState::open(cx, d, state);
                    let cur_bits = rs.bits(cx, d)?;
                    let delta = if (cur_bits & K_OBJECT_MODE) != 0 {
                        Local::int32(1)
                    } else {
                        clen
                    };
                    let cur_len = rs.get(cx, d, RF_LENGTH, StreamItem::KeyLength)?;
                    let next_len = add_vals(cx, cur_len, delta)?;
                    rs.set(cx, d, RF_LENGTH, StreamItem::KeyLength, next_len)?;
                }
            }
            rs = RState::open(cx, d, state);
            bits = rs.bits(cx, d)?;
        }
    }

    bits |= R_ENDED;
    rs.set_bits(cx, d, bits)?;

    if (bits & R_SYNC) != 0 {
        let should_emit = if (bits & (R_FLOWING | R_NEED_READABLE)) != 0 {
            true
        } else {
            let r_ev = d.item(cx, StreamItem::KeyReadable);
            let cnt = invoke_key(
                cx,
                d,
                stream,
                StreamItem::KeyListenerCount,
                "stream.listenerCount",
                &[r_ev],
            )?;
            cx.to_number(cnt)? > 0.0
        };
        if should_emit {
            emit_readable(cx, d, stream)?;
        } else {
            or_state_bits(cx, d, state, R_EOF_READABLE_PENDING)?;
        }
    } else {
        bits = (bits & !R_NEED_READABLE) | R_EMITTED_READABLE;
        rs.set_bits(cx, d, bits)?;
        emit_readable_steps(cx, d, stream)?;
    }
    Ok(())
}

/// `emitReadable(stream)` (readable.js:632-639).
#[inline(never)]
fn emit_readable<'s>(cx: &mut Cx<'s>, d: StreamData<'s>, stream: Local<'s>) -> JsResult<()> {
    let state = read_site_cold(
        cx,
        d,
        &SITE_READABLE_STATE,
        stream,
        StreamItem::KeyReadableState,
    )?;
    let rs = RState::open(cx, d, state);
    let bits = rs.bits(cx, d)? & !R_NEED_READABLE;
    if (bits & R_EMITTED_READABLE) == 0 {
        rs.set_bits(cx, d, bits | R_EMITTED_READABLE)?;
        let f = d.item(cx, StreamItem::EmitReadableNtFn);
        next_tick(cx, d, f, &[stream])?;
    } else {
        rs.set_bits(cx, d, bits)?;
    }
    Ok(())
}

/// `emitReadable_(stream)` (readable.js:641-658).
pub(super) fn host_emit_readable_nt<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    emit_readable_steps(cx, d, args.get(0))?;
    Ok(Local::undefined())
}

#[inline(never)]
fn emit_readable_steps<'s>(cx: &mut Cx<'s>, d: StreamData<'s>, stream: Local<'s>) -> JsResult<()> {
    let state = read_site_cold(
        cx,
        d,
        &SITE_READABLE_STATE,
        stream,
        StreamItem::KeyReadableState,
    )?;
    let mut rs = RState::open(cx, d, state);
    let bits = rs.bits(cx, d)?;
    if (bits & (K_DESTROYED | K_ERRORED)) == 0 {
        let len_v = rs.get(cx, d, RF_LENGTH, StreamItem::KeyLength)?;
        if cx.to_boolean(len_v) || (bits & R_ENDED) != 0 {
            let r_ev = d.item(cx, StreamItem::KeyReadable);
            emit(cx, d, stream, &[r_ev])?;
            clear_state_bits(cx, d, state, R_EMITTED_READABLE)?;
            rs = RState::open(cx, d, state);
        }
    }
    let bits = rs.bits(cx, d)?;
    if (bits & (R_FLOWING | R_ENDED)) == 0 {
        let len = rs.num(cx, d, RF_LENGTH, StreamItem::KeyLength)?;
        let hwm = rs.num(cx, d, RF_HWM, StreamItem::KeyHighWaterMark)?;
        if len <= hwm {
            let b = if rs.is_fast() {
                bits
            } else {
                rs = RState::open(cx, d, state);
                rs.bits(cx, d)?
            };
            rs.set_bits(cx, d, b | R_NEED_READABLE)?;
        }
    }
    flow_stream(cx, d, stream)
}

/// `maybeReadMore(stream, state)` (readable.js:666-671).
#[inline(never)]
pub(super) fn maybe_read_more<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    state: Local<'s>,
) -> JsResult<()> {
    let rs = RState::open(cx, d, state);
    let bits = rs.bits(cx, d)?;
    if (bits & (R_READING_MORE | R_READING | K_CONSTRUCTED)) == K_CONSTRUCTED {
        rs.set_bits(cx, d, bits | R_READING_MORE)?;
        let f = d.item(cx, StreamItem::MaybeReadMoreNtFn);
        next_tick(cx, d, f, &[stream, state])?;
    }
    Ok(())
}

/// `maybeReadMore_(stream, state)` (readable.js:673-702).
pub(super) fn host_maybe_read_more_nt<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let (stream, state) = (args.get(0), args.get(1));
    loop {
        cx.poll_interrupt()?;
        let rs = RState::open(cx, d, state);
        let bits = rs.bits(cx, d)?;
        if (bits & (R_READING | R_ENDED)) != 0 {
            break;
        }
        let len_v = rs.get(cx, d, RF_LENGTH, StreamItem::KeyLength)?;
        let len = cx.to_number(len_v)?;
        let hwm = rs.num(cx, d, RF_HWM, StreamItem::KeyHighWaterMark)?;
        if !(len < hwm || ((bits & R_FLOWING) != 0 && is_zero(len_v))) {
            break;
        }
        let f = read_site_or(cx, d, &SITE_READ, stream, StreamItem::KeyRead)?;
        call_method(cx, f, stream, "stream.read", &[Local::int32(0)])?;
        let new_len_v = read_key(cx, d, state, StreamItem::KeyLength)?;
        if cx.is_strictly_equal(len_v, new_len_v) {
            break;
        }
    }
    clear_state_bits(cx, d, state, R_READING_MORE)?;
    Ok(Local::undefined())
}

/// `endReadable(stream)` (readable.js:1456-1463).
#[inline(never)]
fn end_readable<'s>(cx: &mut Cx<'s>, d: StreamData<'s>, stream: Local<'s>) -> JsResult<()> {
    let state = read_site_cold(
        cx,
        d,
        &SITE_READABLE_STATE,
        stream,
        StreamItem::KeyReadableState,
    )?;
    let rs = RState::open(cx, d, state);
    let bits = rs.bits(cx, d)?;
    if (bits & (R_END_EMITTED | R_END_SCHEDULED)) == 0 {
        rs.set_bits(cx, d, bits | R_ENDED | R_END_SCHEDULED)?;
        let f = d.item(cx, StreamItem::EndReadableNtFn);
        next_tick(cx, d, f, &[state, stream])?;
    }
    Ok(())
}

/// `endReadableNT(state, stream)` (readable.js:1465-1505).
pub(super) fn host_end_readable_nt<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let (state, stream) = (args.get(0), args.get(1));
    let rs = RState::open(cx, d, state);
    let bits = rs.bits(cx, d)? & !R_END_SCHEDULED;
    rs.set_bits(cx, d, bits)?;

    if (bits & (K_ERRORED | K_CLOSE_EMITTED | R_END_EMITTED)) == 0
        && is_zero(rs.get(cx, d, RF_LENGTH, StreamItem::KeyLength)?)
    {
        let next_bits = if rs.is_fast() {
            bits | R_END_EMITTED
        } else {
            state_bits(cx, d, state)? | R_END_EMITTED
        };
        rs.set_bits(cx, d, next_bits)?;
        let end_ev = d.item(cx, StreamItem::KeyEnd);
        emit(cx, d, stream, &[end_ev])?;

        if truthy_key(cx, d, stream, StreamItem::KeyWritable)?
            && read_key(cx, d, stream, StreamItem::KeyAllowHalfOpen)?.as_bool() == Some(false)
        {
            let f = d.item(cx, StreamItem::EndWritableNtFn);
            next_tick(cx, d, f, &[stream])?;
        } else if truthy_key(cx, d, state, StreamItem::KeyAutoDestroy)? {
            let w_state = read_site_cold(
                cx,
                d,
                &SITE_WRITABLE_STATE,
                stream,
                StreamItem::KeyWritableState,
            )?;
            let auto_destroy = if !cx.to_boolean(w_state) {
                true
            } else {
                truthy_key(cx, d, w_state, StreamItem::KeyAutoDestroy)?
                    && (truthy_key(cx, d, w_state, StreamItem::KeyFinished)?
                        || read_key(cx, d, w_state, StreamItem::KeyWritable)?.as_bool()
                            == Some(false))
            };
            if auto_destroy {
                let f = read_site_cold(cx, d, &SITE_DESTROY, stream, StreamItem::KeyDestroy)?;
                call_method(cx, f, stream, "stream.destroy", &[])?;
            }
        }
    }
    Ok(Local::undefined())
}

/// `endWritableNT(stream)` (readable.js:1507-1514).
pub(super) fn host_end_writable_nt<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let stream = args.get(0);
    if truthy_key(cx, d, stream, StreamItem::KeyWritable)?
        && !truthy_key(cx, d, stream, StreamItem::KeyWritableEnded)?
        && !truthy_key(cx, d, stream, StreamItem::KeyDestroyed)?
    {
        invoke_key(cx, d, stream, StreamItem::KeyEnd, "stream.end", &[])?;
    }
    Ok(Local::undefined())
}

/// `flow(stream)` (readable.js:1043-1046).
#[inline(never)]
fn flow_stream<'s>(cx: &mut Cx<'s>, d: StreamData<'s>, stream: Local<'s>) -> JsResult<()> {
    let state = read_site_cold(
        cx,
        d,
        &SITE_READABLE_STATE,
        stream,
        StreamItem::KeyReadableState,
    )?;
    loop {
        cx.poll_interrupt()?;
        if (state_bits(cx, d, state)? & R_FLOWING) == 0 {
            break;
        }
        let f = read_site_or(cx, d, &SITE_READ, stream, StreamItem::KeyRead)?;
        let chunk = call_method(cx, f, stream, "stream.read", &[])?;
        if chunk.is_null() {
            break;
        }
    }
    Ok(())
}

/// `Readable.prototype._read(n)` (readable.js:708-710).
fn r_under_read_body<'s>(
    cx: &mut Cx<'s>,
    _d: StreamData<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    Err(throw_code_error(
        cx,
        Code::MethodNotImplemented,
        Some("_read()"),
    ))
}

// ---- pipe / unpipe -----------------------------------------------------------------------------

mod rpipe_st {
    pub(super) const DATA: u64 = 0;
    pub(super) const SRC: u64 = 1;
    pub(super) const DEST: u64 = 2;
    pub(super) const STATE: u64 = 3;
    pub(super) const ONDRAIN: u64 = 4;
    pub(super) const CLEANED_UP: u64 = 5;
    pub(super) const ONUNPIPE: u64 = 6;
    pub(super) const ONEND: u64 = 7;
    pub(super) const ONDATA: u64 = 8;
    pub(super) const ONERROR: u64 = 9;
    pub(super) const ONCLOSE: u64 = 10;
    pub(super) const ONFINISH: u64 = 11;
    pub(super) const UNPIPE: u64 = 12;
    pub(super) const SLOTS: usize = 13;
}

#[inline(always)]
fn rpslot<'s>(cx: &Cx<'s>, s: Local<'s, JsArray>, i: u64) -> Local<'s> {
    cx.dense_element(s, i).unwrap_or(Local::undefined())
}

fn rpipe_remove_listener<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    target: Local<'s>,
    ev: StreamItem,
    fn_val: Local<'s>,
) -> JsResult<()> {
    let ev = d.item(cx, ev);
    invoke_key(
        cx,
        d,
        target,
        StreamItem::KeyRemoveListener,
        "stream.removeListener",
        &[ev, fn_val],
    )?;
    Ok(())
}

/// `Readable.prototype.pipe(dest, pipeOpts)` (readable.js:712-847).
fn r_pipe_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let src = this;
    let dest = args.get(0);
    let pipe_opts = args.get(1);
    let state = read_site_cold(
        cx,
        d,
        &SITE_READABLE_STATE,
        src,
        StreamItem::KeyReadableState,
    )?;

    let pipes = read_key(cx, d, state, StreamItem::KeyPipes)?;
    let pipes_len = read_key(cx, d, pipes, StreamItem::KeyLength)?;
    if pipes_len.as_int32() == Some(1) || pipes_len.as_number() == Some(1.0) {
        let bits = state_bits(cx, d, state)?;
        if (bits & R_MULTI_AWAIT_DRAIN) == 0 {
            set_state_bits(cx, d, state, bits | R_MULTI_AWAIT_DRAIN)?;
            let cur_aw = read_key(cx, d, state, StreamItem::KeyAwaitDrainWriters)?;
            let init_list = if cx.to_boolean(cur_aw) {
                cx.create_array_from_list(&[cur_aw])?
            } else {
                cx.new_array()
            };
            let set_ctor: Local<'s> = cx.intrinsic(IntrinsicId::Set).into();
            let set_obj: Local<'s> = cx
                .construct(set_ctor, &[init_list.into()], set_ctor)?
                .into();
            write_key(cx, d, state, StreamItem::KeyAwaitDrainWriters, set_obj)?;
        }
    }

    let pipes = read_key(cx, d, state, StreamItem::KeyPipes)?;
    array_push(cx, d, pipes, dest, "state.pipes.push")?;

    let do_end = if !cx.to_boolean(pipe_opts)
        || read_key(cx, d, pipe_opts, StreamItem::KeyEnd)?.as_bool() != Some(false)
    {
        let proc = d.item(cx, StreamItem::Process);
        let stdout = read_name(cx, proc, "stdout")?;
        if cx.is_strictly_equal(dest, stdout) {
            false
        } else {
            let stderr = read_name(cx, proc, "stderr")?;
            !cx.is_strictly_equal(dest, stderr)
        }
    } else {
        false
    };

    let st = cx.new_record(&[Local::undefined(); rpipe_st::SLOTS]);
    set_slot(cx, st, rpipe_st::DATA, d.value())?;
    set_slot(cx, st, rpipe_st::SRC, src)?;
    set_slot(cx, st, rpipe_st::DEST, dest)?;
    set_slot(cx, st, rpipe_st::STATE, state)?;
    set_slot(cx, st, rpipe_st::ONDRAIN, Local::undefined())?;
    set_slot(cx, st, rpipe_st::CLEANED_UP, Local::boolean(false))?;

    let onunpipe: Local<'s> = cx
        .new_builtin_closure(rpipe_onunpipe, "onunpipe", 2, st)
        .into();
    let onend: Local<'s> = cx.new_builtin_closure(rpipe_onend, "onend", 0, st).into();
    let ondata: Local<'s> = cx.new_builtin_closure(rpipe_ondata, "ondata", 1, st).into();
    let onerror: Local<'s> = cx
        .new_builtin_closure(rpipe_onerror, "onerror", 1, st)
        .into();
    let onclose: Local<'s> = cx
        .new_builtin_closure(rpipe_onclose, "onclose", 0, st)
        .into();
    let onfinish: Local<'s> = cx
        .new_builtin_closure(rpipe_onfinish, "onfinish", 0, st)
        .into();
    let unpipe: Local<'s> = cx
        .new_builtin_closure(rpipe_unpipe_cb, "unpipe", 0, st)
        .into();

    set_slot(cx, st, rpipe_st::ONUNPIPE, onunpipe)?;
    set_slot(cx, st, rpipe_st::ONEND, onend)?;
    set_slot(cx, st, rpipe_st::ONDATA, ondata)?;
    set_slot(cx, st, rpipe_st::ONERROR, onerror)?;
    set_slot(cx, st, rpipe_st::ONCLOSE, onclose)?;
    set_slot(cx, st, rpipe_st::ONFINISH, onfinish)?;
    set_slot(cx, st, rpipe_st::UNPIPE, unpipe)?;

    let end_fn = if do_end { onend } else { unpipe };
    if (state_bits(cx, d, state)? & R_END_EMITTED) != 0 {
        next_tick(cx, d, end_fn, &[])?;
    } else {
        let end_ev = d.item(cx, StreamItem::KeyEnd);
        invoke_key(
            cx,
            d,
            src,
            StreamItem::KeyOnce,
            "src.once",
            &[end_ev, end_fn],
        )?;
    }

    let unpipe_ev = d.item(cx, StreamItem::KeyUnpipe);
    invoke_key(
        cx,
        d,
        dest,
        StreamItem::KeyOn,
        "dest.on",
        &[unpipe_ev, onunpipe],
    )?;

    let data_ev = d.item(cx, StreamItem::KeyData);
    invoke_key(cx, d, src, StreamItem::KeyOn, "src.on", &[data_ev, ondata])?;

    let err_ev = d.item(cx, StreamItem::KeyError);
    prepend_listener_steps(cx, d, dest, err_ev, onerror)?;

    let close_ev = d.item(cx, StreamItem::KeyClose);
    invoke_key(
        cx,
        d,
        dest,
        StreamItem::KeyOnce,
        "dest.once",
        &[close_ev, onclose],
    )?;
    let finish_ev = d.item(cx, StreamItem::KeyFinish);
    invoke_key(
        cx,
        d,
        dest,
        StreamItem::KeyOnce,
        "dest.once",
        &[finish_ev, onfinish],
    )?;

    let pipe_ev = d.item(cx, StreamItem::KeyPipe);
    emit(cx, d, dest, &[pipe_ev, src])?;

    if read_key(cx, d, dest, StreamItem::KeyWritableNeedDrain)?.as_bool() == Some(true) {
        rpipe_pause_steps(cx, d, st)?;
    } else if (state_bits(cx, d, state)? & R_FLOWING) == 0 {
        let f = read_site_cold(cx, d, &SITE_RESUME, src, StreamItem::KeyResume)?;
        call_method(cx, f, src, "src.resume", &[])?;
    }

    Ok(dest)
}

#[inline(never)]
fn rpipe_cleanup_steps<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    st: Local<'s, JsArray>,
) -> JsResult<()> {
    let src = rpslot(cx, st, rpipe_st::SRC);
    let dest = rpslot(cx, st, rpipe_st::DEST);
    let state = rpslot(cx, st, rpipe_st::STATE);
    let onunpipe = rpslot(cx, st, rpipe_st::ONUNPIPE);
    let onend = rpslot(cx, st, rpipe_st::ONEND);
    let ondata = rpslot(cx, st, rpipe_st::ONDATA);
    let onerror = rpslot(cx, st, rpipe_st::ONERROR);
    let onclose = rpslot(cx, st, rpipe_st::ONCLOSE);
    let onfinish = rpslot(cx, st, rpipe_st::ONFINISH);
    let unpipe = rpslot(cx, st, rpipe_st::UNPIPE);

    rpipe_remove_listener(cx, d, dest, StreamItem::KeyClose, onclose)?;
    rpipe_remove_listener(cx, d, dest, StreamItem::KeyFinish, onfinish)?;
    // Re-read `ondrain` after removing `close`/`finish`: a `removeListener` handler can
    // synchronously push a chunk whose `dest.write() === false` installs `ondrain` mid-cleanup.
    let ondrain = rpslot(cx, st, rpipe_st::ONDRAIN);
    if cx.to_boolean(ondrain) {
        rpipe_remove_listener(cx, d, dest, StreamItem::KeyDrain, ondrain)?;
    }
    rpipe_remove_listener(cx, d, dest, StreamItem::KeyError, onerror)?;
    rpipe_remove_listener(cx, d, dest, StreamItem::KeyUnpipe, onunpipe)?;
    rpipe_remove_listener(cx, d, src, StreamItem::KeyEnd, onend)?;
    rpipe_remove_listener(cx, d, src, StreamItem::KeyEnd, unpipe)?;
    rpipe_remove_listener(cx, d, src, StreamItem::KeyData, ondata)?;

    set_slot(cx, st, rpipe_st::CLEANED_UP, Local::boolean(true))?;

    let ondrain = rpslot(cx, st, rpipe_st::ONDRAIN);
    if cx.to_boolean(ondrain) && truthy_key(cx, d, state, StreamItem::KeyAwaitDrainWriters)? {
        let ws = read_site_cold(
            cx,
            d,
            &SITE_WRITABLE_STATE,
            dest,
            StreamItem::KeyWritableState,
        )?;
        if !cx.to_boolean(ws) || truthy_key(cx, d, ws, StreamItem::KeyNeedDrain)? {
            call_method(cx, ondrain, Local::undefined(), "ondrain", &[])?;
        }
    }
    Ok(())
}

#[inline(never)]
fn rpipe_pause_steps<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    st: Local<'s, JsArray>,
) -> JsResult<()> {
    let src = rpslot(cx, st, rpipe_st::SRC);
    let dest = rpslot(cx, st, rpipe_st::DEST);
    let state = rpslot(cx, st, rpipe_st::STATE);

    if rpslot(cx, st, rpipe_st::CLEANED_UP).as_bool() != Some(true) {
        let pipes = read_key(cx, d, state, StreamItem::KeyPipes)?;
        let plen = num_key(cx, d, pipes, StreamItem::KeyLength)?;
        if plen == 1.0 {
            let p0 = get_buf_elem(cx, pipes, 0)?;
            if cx.is_strictly_equal(p0, dest) {
                write_key(cx, d, state, StreamItem::KeyAwaitDrainWriters, dest)?;
                clear_state_bits(cx, d, state, R_MULTI_AWAIT_DRAIN)?;
            }
        } else if plen > 1.0 {
            let inc = invoke_name(cx, pipes, "includes", "state.pipes.includes", &[dest])?;
            if cx.to_boolean(inc) {
                let aw = read_key(cx, d, state, StreamItem::KeyAwaitDrainWriters)?;
                invoke_name(cx, aw, "add", "state.awaitDrainWriters.add", &[dest])?;
            }
        }
        let f = read_site_cold(cx, d, &SITE_PAUSE, src, StreamItem::KeyPause)?;
        call_method(cx, f, src, "src.pause", &[])?;
    }

    if !cx.to_boolean(rpslot(cx, st, rpipe_st::ONDRAIN)) {
        let drain_st = cx.new_record(&[d.value(), src, dest]);
        let ondrain: Local<'s> = cx
            .new_builtin_closure(
                pipe_on_drain_result,
                "pipeOnDrainFunctionResult",
                0,
                drain_st,
            )
            .into();
        set_slot(cx, st, rpipe_st::ONDRAIN, ondrain)?;
        let drain_ev = d.item(cx, StreamItem::KeyDrain);
        invoke_key(
            cx,
            d,
            dest,
            StreamItem::KeyOn,
            "dest.on",
            &[drain_ev, ondrain],
        )?;
    }
    Ok(())
}

fn rpipe_onunpipe<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(st) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let d = StreamData::from_local(cx, rpslot(cx, st, rpipe_st::DATA))?;
    let src = rpslot(cx, st, rpipe_st::SRC);
    let readable = args.get(0);
    let unpipe_info = args.get(1);
    if cx.is_strictly_equal(readable, src)
        && cx.to_boolean(unpipe_info)
        && read_key(cx, d, unpipe_info, StreamItem::KeyHasUnpiped)?.as_bool() == Some(false)
    {
        write_key(
            cx,
            d,
            unpipe_info,
            StreamItem::KeyHasUnpiped,
            Local::boolean(true),
        )?;
        rpipe_cleanup_steps(cx, d, st)?;
    }
    Ok(Local::undefined())
}

fn rpipe_onend<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(st) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let d = StreamData::from_local(cx, rpslot(cx, st, rpipe_st::DATA))?;
    let dest = rpslot(cx, st, rpipe_st::DEST);
    invoke_key(cx, d, dest, StreamItem::KeyEnd, "dest.end", &[])?;
    Ok(Local::undefined())
}

fn rpipe_ondata<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(st) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let d = StreamData::from_local(cx, rpslot(cx, st, rpipe_st::DATA))?;
    let dest = rpslot(cx, st, rpipe_st::DEST);
    let chunk = args.get(0);
    let res = (|| -> JsResult<()> {
        let ret = invoke_key(cx, d, dest, StreamItem::KeyWrite, "dest.write", &[chunk])?;
        if ret.as_bool() == Some(false) {
            rpipe_pause_steps(cx, d, st)?;
        }
        Ok(())
    })();
    if let Err(t) = res {
        let err = cx.catch_exception(t)?;
        let f = read_site_cold(cx, d, &SITE_DESTROY, dest, StreamItem::KeyDestroy)?;
        call_method(cx, f, dest, "dest.destroy", &[err])?;
    }
    Ok(Local::undefined())
}

fn rpipe_onerror<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(st) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let d = StreamData::from_local(cx, rpslot(cx, st, rpipe_st::DATA))?;
    let src = rpslot(cx, st, rpipe_st::SRC);
    let dest = rpslot(cx, st, rpipe_st::DEST);
    let onerror = rpslot(cx, st, rpipe_st::ONERROR);
    let er = args.get(0);

    invoke_key(cx, d, src, StreamItem::KeyUnpipe, "src.unpipe", &[dest])?;
    rpipe_remove_listener(cx, d, dest, StreamItem::KeyError, onerror)?;

    let err_ev = d.item(cx, StreamItem::KeyError);
    let cnt = invoke_key(
        cx,
        d,
        dest,
        StreamItem::KeyListenerCount,
        "dest.listenerCount",
        &[err_ev],
    )?;
    if is_zero(cnt) {
        let ws = read_site_cold(
            cx,
            d,
            &SITE_WRITABLE_STATE,
            dest,
            StreamItem::KeyWritableState,
        )?;
        let s = if cx.to_boolean(ws) {
            ws
        } else {
            read_site_cold(
                cx,
                d,
                &SITE_READABLE_STATE,
                dest,
                StreamItem::KeyReadableState,
            )?
        };
        if cx.to_boolean(s) && !truthy_key(cx, d, s, StreamItem::KeyErrorEmitted)? {
            error_or_destroy(cx, d, dest, er, false)?;
        } else {
            emit(cx, d, dest, &[err_ev, er])?;
        }
    }
    Ok(Local::undefined())
}

fn rpipe_onclose<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(st) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let d = StreamData::from_local(cx, rpslot(cx, st, rpipe_st::DATA))?;
    let src = rpslot(cx, st, rpipe_st::SRC);
    let dest = rpslot(cx, st, rpipe_st::DEST);
    let onfinish = rpslot(cx, st, rpipe_st::ONFINISH);
    rpipe_remove_listener(cx, d, dest, StreamItem::KeyFinish, onfinish)?;
    invoke_key(cx, d, src, StreamItem::KeyUnpipe, "src.unpipe", &[dest])?;
    Ok(Local::undefined())
}

fn rpipe_onfinish<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(st) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let d = StreamData::from_local(cx, rpslot(cx, st, rpipe_st::DATA))?;
    let src = rpslot(cx, st, rpipe_st::SRC);
    let dest = rpslot(cx, st, rpipe_st::DEST);
    let onclose = rpslot(cx, st, rpipe_st::ONCLOSE);
    rpipe_remove_listener(cx, d, dest, StreamItem::KeyClose, onclose)?;
    invoke_key(cx, d, src, StreamItem::KeyUnpipe, "src.unpipe", &[dest])?;
    Ok(Local::undefined())
}

fn rpipe_unpipe_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(st) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let d = StreamData::from_local(cx, rpslot(cx, st, rpipe_st::DATA))?;
    let src = rpslot(cx, st, rpipe_st::SRC);
    let dest = rpslot(cx, st, rpipe_st::DEST);
    invoke_key(cx, d, src, StreamItem::KeyUnpipe, "src.unpipe", &[dest])?;
    Ok(Local::undefined())
}

/// `pipeOnDrainFunctionResult()` (readable.js:850-863).
fn pipe_on_drain_result<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(st) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let d = StreamData::from_local(cx, rpslot(cx, st, 0))?;
    let src = rpslot(cx, st, 1);
    let dest = rpslot(cx, st, 2);
    let state = read_site_cold(
        cx,
        d,
        &SITE_READABLE_STATE,
        src,
        StreamItem::KeyReadableState,
    )?;

    let aw = read_key(cx, d, state, StreamItem::KeyAwaitDrainWriters)?;
    if cx.is_strictly_equal(aw, dest) {
        write_key(
            cx,
            d,
            state,
            StreamItem::KeyAwaitDrainWriters,
            Local::null(),
        )?;
    } else if (state_bits(cx, d, state)? & R_MULTI_AWAIT_DRAIN) != 0 {
        invoke_name(cx, aw, "delete", "state.awaitDrainWriters.delete", &[dest])?;
    }

    let aw = read_key(cx, d, state, StreamItem::KeyAwaitDrainWriters)?;
    let no_writers = if !cx.to_boolean(aw) {
        true
    } else {
        is_zero(read_name(cx, aw, "size")?)
    };
    if no_writers && (state_bits(cx, d, state)? & R_DATA_LISTENING) != 0 {
        let f = read_site_cold(cx, d, &SITE_RESUME, src, StreamItem::KeyResume)?;
        call_method(cx, f, src, "src.resume", &[])?;
    }
    Ok(Local::undefined())
}

/// `Readable.prototype.unpipe(dest)` (readable.js:865-895).
fn r_unpipe_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let dest = args.get(0);
    let state = read_site_cold(
        cx,
        d,
        &SITE_READABLE_STATE,
        this,
        StreamItem::KeyReadableState,
    )?;
    let unpipe_info = make_literal(cx, d, StreamItem::UnpipeInfoLike, &[Local::boolean(false)])?;

    let pipes = read_key(cx, d, state, StreamItem::KeyPipes)?;
    if is_zero(read_key(cx, d, pipes, StreamItem::KeyLength)?) {
        return Ok(this);
    }

    let unpipe_ev = d.item(cx, StreamItem::KeyUnpipe);
    if !cx.to_boolean(dest) {
        let dests = pipes;
        let fresh = cx.new_array().into();
        write_key(cx, d, state, StreamItem::KeyPipes, fresh)?;
        let pause_fn = read_site_cold(cx, d, &SITE_PAUSE, this, StreamItem::KeyPause)?;
        call_method(cx, pause_fn, this, "this.pause", &[])?;

        let mut i = 0u64;
        loop {
            cx.poll_interrupt()?;
            let len = num_key(cx, d, dests, StreamItem::KeyLength)? as u64;
            if i >= len {
                break;
            }
            let target = get_buf_elem(cx, dests, i)?;
            let info = make_literal(cx, d, StreamItem::UnpipeInfoLike, &[Local::boolean(false)])?;
            emit(cx, d, target, &[unpipe_ev, this, info.into()])?;
            i += 1;
        }
        return Ok(this);
    }

    let idx = invoke_name(cx, pipes, "indexOf", "state.pipes.indexOf", &[dest])?;
    if idx.as_int32() == Some(-1) || idx.as_number() == Some(-1.0) {
        return Ok(this);
    }

    invoke_key(
        cx,
        d,
        pipes,
        StreamItem::KeySplice,
        "state.pipes.splice",
        &[idx, Local::int32(1)],
    )?;
    let pipes_after = read_key(cx, d, state, StreamItem::KeyPipes)?;
    if is_zero(read_key(cx, d, pipes_after, StreamItem::KeyLength)?) {
        let pause_fn = read_site_cold(cx, d, &SITE_PAUSE, this, StreamItem::KeyPause)?;
        call_method(cx, pause_fn, this, "this.pause", &[])?;
    }

    emit(cx, d, dest, &[unpipe_ev, this, unpipe_info.into()])?;
    Ok(this)
}

// ---- on / removeListener / removeAllListeners / resume / pause ---------------------------------

/// Invokes `f.call(receiver, ...call_args)`, using direct `cx.call` only when `f.call` is the
/// unmodified `%Function.prototype.call%`. When `direct_target` is `Some(t)`, calls `t` directly
/// on the fast path instead of `f` (used by `Stream.call` -> `EventEmitter`).
#[inline(never)]
fn call_via_fn_call<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    f: Local<'s>,
    receiver: Local<'s>,
    label: &str,
    call_args: &[Local<'s>],
    direct_target: Option<Local<'s>>,
) -> JsResult<Local<'s>> {
    let k_call = d.key_here(cx, StreamItem::KeyCall)?;
    if cx
        .kept_prop(f, k_call)
        .is_some_and(|c| cx.is_intrinsic(c, IntrinsicId::FunctionPrototypeCall))
    {
        return match direct_target {
            Some(target) => cx.call(target, receiver, call_args),
            None => call_method(cx, f, receiver, label, call_args),
        };
    }
    match *call_args {
        [a] => invoke_key(cx, d, f, StreamItem::KeyCall, label, &[receiver, a]),
        [a, b] => invoke_key(cx, d, f, StreamItem::KeyCall, label, &[receiver, a, b]),
        _ => invoke_key(cx, d, f, StreamItem::KeyCall, label, &[receiver]),
    }
}

fn read_stream_proto<'s>(cx: &mut Cx<'s>, d: StreamData<'s>) -> JsResult<Local<'s>> {
    let stream_ctor = d.item(cx, StreamItem::StreamClass);
    read_site_cold(
        cx,
        d,
        &SITE_PROTOTYPE,
        stream_ctor,
        StreamItem::KeyPrototype,
    )
}

/// `Readable.prototype.on(ev, fn)` (readable.js:899-930).
fn r_on_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let (ev, fn_val) = (args.get(0), args.get(1));
    let stream_proto = read_stream_proto(cx, d)?;
    let super_on = read_key(cx, d, stream_proto, StreamItem::KeyOn)?;
    let res = call_via_fn_call(
        cx,
        d,
        super_on,
        this,
        "Stream.prototype.on.call",
        &[ev, fn_val],
        None,
    )?;
    let state = read_site_cold(
        cx,
        d,
        &SITE_READABLE_STATE,
        this,
        StreamItem::KeyReadableState,
    )?;

    if is_str_eq(cx, ev, "data")? {
        or_state_bits(cx, d, state, R_DATA_LISTENING)?;
        let r_ev = d.item(cx, StreamItem::KeyReadable);
        let cnt = invoke_key(
            cx,
            d,
            this,
            StreamItem::KeyListenerCount,
            "this.listenerCount",
            &[r_ev],
        )?;
        let mut bits = state_bits(cx, d, state)?;
        if cx.to_number(cnt)? > 0.0 {
            bits |= R_READABLE_LISTENING;
            set_state_bits(cx, d, state, bits)?;
        }
        if (bits & (R_HAS_FLOWING | R_FLOWING)) != R_HAS_FLOWING {
            let f = read_site_cold(cx, d, &SITE_RESUME, this, StreamItem::KeyResume)?;
            call_method(cx, f, this, "this.resume", &[])?;
        }
    } else if is_str_eq(cx, ev, "readable")? {
        let mut bits = state_bits(cx, d, state)?;
        if (bits & (R_END_EMITTED | R_READABLE_LISTENING)) == 0 {
            bits = (bits | R_READABLE_LISTENING | R_NEED_READABLE | R_HAS_FLOWING)
                & !(R_FLOWING | R_EMITTED_READABLE);
            set_state_bits(cx, d, state, bits)?;
            if truthy_key(cx, d, state, StreamItem::KeyLength)? {
                emit_readable(cx, d, this)?;
            } else {
                if (state_bits(cx, d, state)? & R_EOF_READABLE_PENDING) != 0 {
                    clear_state_bits(cx, d, state, R_EOF_READABLE_PENDING)?;
                    emit_readable(cx, d, this)?;
                }
                if (state_bits(cx, d, state)? & R_READING) == 0 {
                    let f = d.item(cx, StreamItem::NReadingNtFn);
                    next_tick(cx, d, f, &[this])?;
                }
            }
        }
    }

    Ok(res)
}

/// `Readable.prototype.removeListener(ev, fn)` (readable.js:933-951).
fn r_remove_listener_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let (ev, fn_val) = (args.get(0), args.get(1));
    let state = read_site_cold(
        cx,
        d,
        &SITE_READABLE_STATE,
        this,
        StreamItem::KeyReadableState,
    )?;
    let stream_proto = read_stream_proto(cx, d)?;
    let super_rm = read_key(cx, d, stream_proto, StreamItem::KeyRemoveListener)?;
    let res = call_via_fn_call(
        cx,
        d,
        super_rm,
        this,
        "Stream.prototype.removeListener.call",
        &[ev, fn_val],
        None,
    )?;

    if is_str_eq(cx, ev, "readable")? {
        let f = d.item(cx, StreamItem::UpdateReadableListeningNtFn);
        next_tick(cx, d, f, &[this])?;
    } else if is_str_eq(cx, ev, "data")? {
        let data_ev = d.item(cx, StreamItem::KeyData);
        let cnt = invoke_key(
            cx,
            d,
            this,
            StreamItem::KeyListenerCount,
            "this.listenerCount",
            &[data_ev],
        )?;
        if is_zero(cnt) {
            clear_state_bits(cx, d, state, R_DATA_LISTENING)?;
        }
    }
    Ok(res)
}

/// `Readable.prototype.removeAllListeners(ev)` (readable.js:954-969).
fn r_remove_all_listeners_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let ev = args.get(0);
    let stream_proto = read_stream_proto(cx, d)?;
    let super_rma = read_key(cx, d, stream_proto, StreamItem::KeyRemoveAllListeners)?;
    let k_apply = d.key_here(cx, StreamItem::KeyApply)?;
    let res = if cx
        .kept_prop(super_rma, k_apply)
        .is_some_and(|a| cx.is_intrinsic(a, IntrinsicId::FunctionPrototypeApply))
    {
        if !super_rma.is_callable() {
            return Err(super::data::not_a_function(
                cx,
                "Stream.prototype.removeAllListeners",
            ));
        }
        cx.call_args(super_rma, this, args.rest(0))?
    } else {
        let arg_arr = cx.new_array();
        for i in 0..args.len() {
            set_slot(cx, arg_arr, i as u64, args.get(i))?;
        }
        invoke_key(
            cx,
            d,
            super_rma,
            StreamItem::KeyApply,
            "Stream.prototype.removeAllListeners.apply",
            &[this, arg_arr.into()],
        )?
    };

    if ev.is_undefined() || is_str_eq(cx, ev, "readable")? {
        let f = d.item(cx, StreamItem::UpdateReadableListeningNtFn);
        next_tick(cx, d, f, &[this])?;
    }
    Ok(res)
}

/// `updateReadableListening(self)` (readable.js:971-990).
pub(super) fn host_update_readable_listening_nt<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let self_stream = args.get(0);
    let state = read_site_cold(
        cx,
        d,
        &SITE_READABLE_STATE,
        self_stream,
        StreamItem::KeyReadableState,
    )?;

    let r_ev = d.item(cx, StreamItem::KeyReadable);
    let cnt = invoke_key(
        cx,
        d,
        self_stream,
        StreamItem::KeyListenerCount,
        "self.listenerCount",
        &[r_ev],
    )?;
    let mut bits = state_bits(cx, d, state)?;
    if cx.to_number(cnt)? > 0.0 {
        bits |= R_READABLE_LISTENING;
    } else {
        bits &= !R_READABLE_LISTENING;
    }
    set_state_bits(cx, d, state, bits)?;

    if (bits & (R_HAS_PAUSED | R_PAUSED | R_RESUME_SCHEDULED))
        == (R_HAS_PAUSED | R_RESUME_SCHEDULED)
    {
        set_state_bits(cx, d, state, bits | R_HAS_FLOWING | R_FLOWING)?;
    } else if (bits & R_DATA_LISTENING) != 0 {
        let f = read_site_cold(cx, d, &SITE_RESUME, self_stream, StreamItem::KeyResume)?;
        call_method(cx, f, self_stream, "self.resume", &[])?;
    } else if (bits & R_READABLE_LISTENING) == 0 {
        set_state_bits(cx, d, state, bits & !(R_HAS_FLOWING | R_FLOWING))?;
    }
    Ok(Local::undefined())
}

/// `nReadingNextTick(self)` (readable.js:992-994).
pub(super) fn host_n_reading_nt<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let self_stream = args.get(0);
    let f = read_site_cold(cx, d, &SITE_READ, self_stream, StreamItem::KeyRead)?;
    call_method(cx, f, self_stream, "self.read", &[Local::int32(0)])?;
    Ok(Local::undefined())
}

/// `Readable.prototype.resume()` (readable.js:998-1013).
fn r_resume_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let state = read_site_cold(
        cx,
        d,
        &SITE_READABLE_STATE,
        this,
        StreamItem::KeyReadableState,
    )?;
    let rs = RState::open(cx, d, state);
    let mut bits = rs.bits(cx, d)?;
    if (bits & R_FLOWING) == 0 {
        bits |= R_HAS_FLOWING;
        if (bits & R_READABLE_LISTENING) == 0 {
            bits |= R_FLOWING;
        } else {
            bits &= !R_FLOWING;
        }
        rs.set_bits(cx, d, bits)?;
        if (bits & R_RESUME_SCHEDULED) == 0 {
            rs.set_bits(cx, d, bits | R_RESUME_SCHEDULED)?;
            let f = d.item(cx, StreamItem::ResumeNtFn);
            next_tick(cx, d, f, &[this, state])?;
        }
    }
    let bits = state_bits(cx, d, state)?;
    set_state_bits(cx, d, state, (bits | R_HAS_PAUSED) & !R_PAUSED)?;
    Ok(this)
}

/// `resume_(stream, state)` (readable.js:1022-1031).
pub(super) fn host_resume_nt<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let (stream, state) = (args.get(0), args.get(1));
    if (state_bits(cx, d, state)? & R_READING) == 0 {
        let f = read_site_cold(cx, d, &SITE_READ, stream, StreamItem::KeyRead)?;
        call_method(cx, f, stream, "stream.read", &[Local::int32(0)])?;
    }
    clear_state_bits(cx, d, state, R_RESUME_SCHEDULED)?;
    let resume_ev = d.item(cx, StreamItem::KeyResume);
    emit(cx, d, stream, &[resume_ev])?;
    flow_stream(cx, d, stream)?;
    if (state_bits(cx, d, state)? & (R_FLOWING | R_READING)) == R_FLOWING {
        let f = read_site_cold(cx, d, &SITE_READ, stream, StreamItem::KeyRead)?;
        call_method(cx, f, stream, "stream.read", &[Local::int32(0)])?;
    }
    Ok(Local::undefined())
}

/// `Readable.prototype.pause()` (readable.js:1033-1041).
fn r_pause_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let state = read_site_cold(
        cx,
        d,
        &SITE_READABLE_STATE,
        this,
        StreamItem::KeyReadableState,
    )?;
    let bits = state_bits(cx, d, state)?;
    if (bits & (R_HAS_FLOWING | R_FLOWING)) != R_HAS_FLOWING {
        set_state_bits(cx, d, state, (bits | R_HAS_FLOWING) & !R_FLOWING)?;
        let pause_ev = d.item(cx, StreamItem::KeyPause);
        emit(cx, d, this, &[pause_ev])?;
    }
    or_state_bits(cx, d, state, R_HAS_PAUSED | R_PAUSED)?;
    Ok(this)
}

// ---- wrap / Readable.wrap / Readable.from / iterator / [Symbol.asyncIterator] ------------------

/// `Readable.prototype.wrap(stream)` (readable.js:1051-1102).
fn r_proto_wrap_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let stream = args.get(0);
    let st = cx.new_record(&[d.value(), this, stream, Local::boolean(false)]);

    let on_data: Local<'s> = cx.new_builtin_closure(wrap_on_data, "", 1, st).into();
    let on_end: Local<'s> = cx.new_builtin_closure(wrap_on_end, "", 0, st).into();
    let on_err: Local<'s> = cx.new_builtin_closure(wrap_on_error, "", 1, st).into();
    let on_close: Local<'s> = cx.new_builtin_closure(wrap_on_close, "", 0, st).into();
    let on_destroy: Local<'s> = cx.new_builtin_closure(wrap_on_close, "", 0, st).into();
    let under_read: Local<'s> = cx.new_builtin_closure(wrap_under_read, "", 0, st).into();

    let data_ev = d.item(cx, StreamItem::KeyData);
    invoke_key(
        cx,
        d,
        stream,
        StreamItem::KeyOn,
        "stream.on",
        &[data_ev, on_data],
    )?;
    let end_ev = d.item(cx, StreamItem::KeyEnd);
    invoke_key(
        cx,
        d,
        stream,
        StreamItem::KeyOn,
        "stream.on",
        &[end_ev, on_end],
    )?;
    let err_ev = d.item(cx, StreamItem::KeyError);
    invoke_key(
        cx,
        d,
        stream,
        StreamItem::KeyOn,
        "stream.on",
        &[err_ev, on_err],
    )?;
    let close_ev = d.item(cx, StreamItem::KeyClose);
    invoke_key(
        cx,
        d,
        stream,
        StreamItem::KeyOn,
        "stream.on",
        &[close_ev, on_close],
    )?;
    let destroy_ev = d.item(cx, StreamItem::KeyDestroy);
    invoke_key(
        cx,
        d,
        stream,
        StreamItem::KeyOn,
        "stream.on",
        &[destroy_ev, on_destroy],
    )?;

    write_key(cx, d, this, StreamItem::KeyUnderRead, under_read)?;

    // Proxy all other enumerable own method properties from `stream`.
    let stream_obj = cx.to_object(stream)?;
    let keys = match cx.own_enumerable(stream_obj, OwnKind::Keys)? {
        Some(list) => list,
        None => own_enumerable_string_keys_slow(cx, stream_obj)?,
    };
    let len = cx.array_length(keys).unwrap_or(0);
    for j in 0..len {
        cx.poll_interrupt()?;
        let key_val = cx.get_index(keys, j)?;
        let pk = cx.to_property_key(key_val)?;
        if cx.read_prop(this, pk)?.is_undefined() {
            match cx.stored_prop(stream, pk) {
                Some(member) => {
                    if member.is_callable() {
                        let bound = invoke_name(cx, member, "bind", "stream[i].bind", &[stream])?;
                        cx.write_prop(this, pk, bound)?;
                    }
                }
                None => {
                    if cx.read_prop(stream, pk)?.is_callable() {
                        let member = cx.read_prop(stream, pk)?;
                        let bound = invoke_name(cx, member, "bind", "stream[i].bind", &[stream])?;
                        cx.write_prop(this, pk, bound)?;
                    }
                }
            }
        }
    }

    Ok(this)
}

#[cold]
#[inline(never)]
fn own_enumerable_string_keys_slow<'s>(
    cx: &mut Cx<'s>,
    obj: Local<'s, JsObject>,
) -> JsResult<Local<'s, JsArray>> {
    let all = cx.own_property_keys(obj)?;
    let out = cx.new_array();
    let len = cx.array_length(all).unwrap_or(0);
    let mut n = 0u64;
    for i in 0..len {
        cx.poll_interrupt()?;
        let k = cx.get_index(all, i)?;
        if !k.is_string() {
            continue;
        }
        let pk = cx.to_property_key(k)?;
        if let Some(desc) = cx.get_own_property(obj, pk)?
            && desc.enumerable == Some(true)
        {
            cx.create_data_property_index_or_throw(out, n, k)?;
            n += 1;
        }
    }
    Ok(out)
}

fn wrap_on_data<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(st) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let d = StreamData::from_local(cx, rpslot(cx, st, 0))?;
    let this = rpslot(cx, st, 1);
    let stream = rpslot(cx, st, 2);
    let pushed = invoke_key(
        cx,
        d,
        this,
        StreamItem::KeyPush,
        "this.push",
        &[args.get(0)],
    )?;
    if !cx.to_boolean(pushed) {
        let pause_fn = read_site_cold(cx, d, &SITE_PAUSE, stream, StreamItem::KeyPause)?;
        if cx.to_boolean(pause_fn) {
            set_slot(cx, st, 3, Local::boolean(true))?;
            let pause_fn = read_site_cold(cx, d, &SITE_PAUSE, stream, StreamItem::KeyPause)?;
            call_method(cx, pause_fn, stream, "stream.pause", &[])?;
        }
    }
    Ok(Local::undefined())
}

fn wrap_on_end<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(st) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let d = StreamData::from_local(cx, rpslot(cx, st, 0))?;
    let this = rpslot(cx, st, 1);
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

fn wrap_on_error<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(st) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let d = StreamData::from_local(cx, rpslot(cx, st, 0))?;
    let this = rpslot(cx, st, 1);
    error_or_destroy(cx, d, this, args.get(0), false)?;
    Ok(Local::undefined())
}

fn wrap_on_close<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(st) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let d = StreamData::from_local(cx, rpslot(cx, st, 0))?;
    let this = rpslot(cx, st, 1);
    let f = read_site_cold(cx, d, &SITE_DESTROY, this, StreamItem::KeyDestroy)?;
    call_method(cx, f, this, "this.destroy", &[])?;
    Ok(Local::undefined())
}

fn wrap_under_read<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(st) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let d = StreamData::from_local(cx, rpslot(cx, st, 0))?;
    let stream = rpslot(cx, st, 2);
    if rpslot(cx, st, 3).as_bool() == Some(true) {
        let resume_fn = read_site_cold(cx, d, &SITE_RESUME, stream, StreamItem::KeyResume)?;
        if cx.to_boolean(resume_fn) {
            set_slot(cx, st, 3, Local::boolean(false))?;
            let resume_fn = read_site_cold(cx, d, &SITE_RESUME, stream, StreamItem::KeyResume)?;
            call_method(cx, resume_fn, stream, "stream.resume", &[])?;
        }
    }
    Ok(Local::undefined())
}

/// `Readable.wrap(src, options)` (readable.js:1517-1526).
fn r_wrap_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let (src, options) = (args.get(0), args.get(1));
    let opts = cx.new_object();

    let rom = read_key(cx, d, src, StreamItem::KeyReadableObjectMode)?;
    let om = if !rom.is_undefined_or_null() {
        rom
    } else {
        let m = read_key(cx, d, src, StreamItem::KeyObjectMode)?;
        if !m.is_undefined_or_null() {
            m
        } else {
            Local::boolean(true)
        }
    };
    cx.create_data_property_or_throw(opts, "objectMode", om)?;

    // Exact `{ ...options }` CopyDataProperties semantics.
    if !options.is_undefined_or_null() {
        let from = cx.to_object(options)?;
        let keys = cx.own_property_keys(from)?;
        let len = cx.array_length(keys).unwrap_or(0);
        for i in 0..len {
            cx.poll_interrupt()?;
            let k = cx.get_index(keys, i)?;
            let pk = cx.to_property_key(k)?;
            if let Some(desc) = cx.get_own_property(from, pk)?
                && desc.enumerable == Some(true)
            {
                let v = cx.read_prop(options, pk)?;
                cx.create_data_property_or_throw(opts, pk, v)?;
            }
        }
    }

    let destroy_st = cx.new_record(&[d.value(), src]);
    let destroy_fn: Local<'s> = cx
        .new_builtin_closure(static_wrap_destroy, "destroy", 2, destroy_st)
        .into();
    cx.create_data_property_or_throw(opts, "destroy", destroy_fn)?;

    let readable = d.item(cx, StreamItem::ReadableClass);
    let inst: Local<'s> = cx.construct(readable, &[opts.into()], readable)?.into();
    invoke_name(cx, inst, "wrap", "new Readable().wrap", &[src])
}

fn static_wrap_destroy<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(st) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let d = StreamData::from_local(cx, rpslot(cx, st, 0))?;
    let src = rpslot(cx, st, 1);
    let (err, cb) = (args.get(0), args.get(1));
    destroyer_steps(cx, d, src, err)?;
    call_method(cx, cb, Local::undefined(), "callback", &[err])?;
    Ok(Local::undefined())
}

/// `Readable.from(iterable, opts)` delegating to lazy `lib/stream_more.js` (until `sr-flows`).
fn r_from_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let f = d.item(cx, StreamItem::ReadableFromImpl);
    call_method(
        cx,
        f,
        Local::undefined(),
        "Readable.from",
        &[args.get(0), args.get(1)],
    )
}

/// `Readable.prototype[Symbol.asyncIterator]()` (readable.js:1104-1106).
fn r_async_iterator_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    stream_to_async_iterator(cx, d, this, Local::undefined())
}

/// `Readable.prototype.iterator(options)` (readable.js:1108-1113).
fn r_iterator_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let options = args.get(0);
    if !options.is_undefined() {
        validate::object(cx, options, "options".into(), 0)?;
    }
    stream_to_async_iterator(cx, d, this, options)
}

/// `streamToAsyncIterator(stream, options)` (readable.js:1115-1124), loading `lib/stream_iter.ts`
/// lazily on first call via `run_lib_ts`.
#[inline(never)]
fn stream_to_async_iterator<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    mut stream: Local<'s>,
    options: Local<'s>,
) -> JsResult<Local<'s>> {
    if !read_site_cold(cx, d, &SITE_READ, stream, StreamItem::KeyRead)?.is_callable() {
        let opts = cx.new_object();
        cx.create_data_property_or_throw(opts, "objectMode", Local::boolean(true))?;
        let readable = d.item(cx, StreamItem::ReadableClass);
        stream = invoke_name(
            cx,
            readable,
            "wrap",
            "Readable.wrap",
            &[stream, opts.into()],
        )?;
    }

    let mut create_fn = d.item(cx, StreamItem::CreateAsyncIteratorFn);
    if !create_fn.is_callable() {
        create_fn = load_stream_iter_ts(cx, d)?;
    }

    let iter = cx.call(create_fn, Local::undefined(), &[stream, options])?;
    write_key(cx, d, iter, StreamItem::KeyStream, stream)?;
    Ok(iter)
}

#[cold]
#[inline(never)]
fn load_stream_iter_ts<'s>(cx: &mut Cx<'s>, d: StreamData<'s>) -> JsResult<Local<'s>> {
    let host = cx.new_object();
    cx.define_host_members(host, stream_iter_host_table, d.value())?;
    let factory = run_lib_ts(cx, FILE, STREAM_ITER_TS)?;
    let create_fn = cx.call(factory, Local::undefined(), &[host.into()])?;
    d.put(cx, StreamItem::CreateAsyncIteratorFn, create_fn)?;
    Ok(create_fn)
}

// ---- Readable.prototype accessors --------------------------------------------------------------

fn get_r_readable<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let r = read_site_cold(
        cx,
        d,
        &SITE_READABLE_STATE,
        this,
        StreamItem::KeyReadableState,
    )?;
    if !cx.to_boolean(r) {
        return Ok(Local::boolean(false));
    }
    let readable_key = d.key_here(cx, StreamItem::KeyReadable)?;
    if let Some(bits) = RState::exact_bits(cx, d, r)
        && let Some(rv) = cx.stored_prop(r, readable_key)
    {
        if rv.as_bool() == Some(false) {
            return Ok(Local::boolean(false));
        }
        return Ok(Local::boolean(
            (bits & (K_DESTROYED | K_ERROR_EMITTED | R_END_EMITTED)) == 0,
        ));
    }
    let ok = read_key(cx, d, r, StreamItem::KeyReadable)?.as_bool() != Some(false)
        && !truthy_key(cx, d, r, StreamItem::KeyDestroyed)?
        && !truthy_key(cx, d, r, StreamItem::KeyErrorEmitted)?
        && !truthy_key(cx, d, r, StreamItem::KeyEndEmitted)?;
    Ok(Local::boolean(ok))
}

fn set_r_readable<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let r = read_site_cold(
        cx,
        d,
        &SITE_READABLE_STATE,
        this,
        StreamItem::KeyReadableState,
    )?;
    if cx.to_boolean(r) {
        let b = Local::boolean(cx.to_boolean(args.get(0)));
        write_key(cx, d, r, StreamItem::KeyReadable, b)?;
    }
    Ok(Local::undefined())
}

#[inline(never)]
fn r_state_req_key<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    prop: StreamItem,
) -> JsResult<Local<'s>> {
    let r = read_site_cold(
        cx,
        d,
        &SITE_READABLE_STATE,
        this,
        StreamItem::KeyReadableState,
    )?;
    read_key(cx, d, r, prop)
}

fn get_r_did_read_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let r = read_site_cold(
        cx,
        d,
        &SITE_READABLE_STATE,
        this,
        StreamItem::KeyReadableState,
    )?;
    read_name(cx, r, "dataEmitted")
}

fn get_r_aborted_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let r = read_site_cold(
        cx,
        d,
        &SITE_READABLE_STATE,
        this,
        StreamItem::KeyReadableState,
    )?;
    let readable_key = d.key_here(cx, StreamItem::KeyReadable)?;
    if let Some(bits) = RState::exact_bits(cx, d, r)
        && let Some(rv) = cx.stored_prop(r, readable_key)
    {
        if rv.as_bool() == Some(false) {
            return Ok(Local::boolean(false));
        }
        return Ok(Local::boolean(
            (bits & (K_DESTROYED | K_ERRORED)) != 0 && (bits & R_END_EMITTED) == 0,
        ));
    }
    let aborted = read_key(cx, d, r, StreamItem::KeyReadable)?.as_bool() != Some(false)
        && (truthy_key(cx, d, r, StreamItem::KeyDestroyed)?
            || truthy_key(cx, d, r, StreamItem::KeyErrored)?)
        && !truthy_key(cx, d, r, StreamItem::KeyEndEmitted)?;
    Ok(Local::boolean(aborted))
}

fn get_r_hwm_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    r_state_req_key(cx, d, this, StreamItem::KeyHighWaterMark)
}

fn get_r_buffer_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let r = read_site_cold(
        cx,
        d,
        &SITE_READABLE_STATE,
        this,
        StreamItem::KeyReadableState,
    )?;
    if r.is_undefined_or_null() {
        return Ok(Local::undefined());
    }
    read_key(cx, d, r, StreamItem::KeyBuffer)
}

fn get_r_flowing_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    r_state_req_key(cx, d, this, StreamItem::KeyFlowing)
}

fn set_r_flowing_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let r = read_site_cold(
        cx,
        d,
        &SITE_READABLE_STATE,
        this,
        StreamItem::KeyReadableState,
    )?;
    if cx.to_boolean(r) {
        write_key(cx, d, r, StreamItem::KeyFlowing, args.get(0))?;
    }
    Ok(Local::undefined())
}

fn get_r_length<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    r_state_req_key(cx, d, this, StreamItem::KeyLength)
}

#[inline(never)]
fn r_state_opt_get<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    prop: StreamItem,
    fallback: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let r = read_site_cold(
        cx,
        d,
        &SITE_READABLE_STATE,
        this,
        StreamItem::KeyReadableState,
    )?;
    if !cx.to_boolean(r) {
        return Ok(fallback);
    }
    read_key(cx, d, r, prop)
}

fn get_r_object_mode<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    r_state_opt_get(
        cx,
        this,
        args,
        StreamItem::KeyObjectMode,
        Local::boolean(false),
    )
}

fn get_r_encoding<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    r_state_opt_get(cx, this, args, StreamItem::KeyEncoding, Local::null())
}

fn get_r_errored<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    r_state_opt_get(cx, this, args, StreamItem::KeyErrored, Local::null())
}

fn get_r_closed<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    r_state_opt_get(cx, this, args, StreamItem::KeyClosed, Local::boolean(false))
}

fn get_r_destroyed<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    r_state_opt_get(
        cx,
        this,
        args,
        StreamItem::KeyDestroyed,
        Local::boolean(false),
    )
}

fn set_r_destroyed<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let r = read_site_cold(
        cx,
        d,
        &SITE_READABLE_STATE,
        this,
        StreamItem::KeyReadableState,
    )?;
    if !cx.to_boolean(r) {
        return Ok(Local::undefined());
    }
    write_key(cx, d, r, StreamItem::KeyDestroyed, args.get(0))?;
    Ok(Local::undefined())
}

fn get_r_ended<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    r_state_opt_get(
        cx,
        this,
        args,
        StreamItem::KeyEndEmitted,
        Local::boolean(false),
    )
}

// ---- constructible method thunks ---------------------------------------------------------------

stream_old_members! {
    r_under_destroy = r_under_destroy_body;
    r_rejection = r_rejection_body;
    r_unshift = r_unshift_body;
    r_is_paused = r_is_paused_body;
    r_set_encoding = r_set_encoding_body;
    r_under_read = r_under_read_body;
    r_pipe = r_pipe_body;
    r_unpipe = r_unpipe_body;
    r_on = r_on_body;
    r_remove_listener = r_remove_listener_body;
    r_remove_all_listeners = r_remove_all_listeners_body;
    r_resume = r_resume_body;
    r_pause = r_pause_body;
    r_proto_wrap = r_proto_wrap_body;
    r_wrap = r_wrap_body;
    r_from = r_from_body;
    r_async_iterator = r_async_iterator_body;
    r_iterator = r_iterator_body;
    get_r_did_read = get_r_did_read_body;
    get_r_aborted = get_r_aborted_body;
    get_r_hwm = get_r_hwm_body;
    get_r_buffer = get_r_buffer_body;
    get_r_flowing = get_r_flowing_body;
    set_r_flowing = set_r_flowing_body;
}

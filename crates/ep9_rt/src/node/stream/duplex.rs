//! Port of Node.js v24.22.1 `lib/internal/streams/{duplex,transform,passthrough}.js`
//! (MIT: `THIRD-PARTY-LICENSE`), including `Duplex`, `Transform`, and `PassThrough`.
//!
//! Hot paths:
//! - Direct `new Duplex(options)` / `new Transform(options)` / `new PassThrough(options)`:
//!   shared single-template path (`DEventsLike`, `RStateLike`, `WStateLike`, `DInstLike` /
//!   `TInstLike` / `PTInstLike`) guarded by `prototype_changes()`, `known_instance`, and live
//!   `kept_prop` hook checks, with exact step-by-step fallback for subclasses, getters, and hooks.
//! - `Transform.prototype._write`: direct Rust inline fast path when `this._transform` is
//!   unmodified `PassThrough.prototype._transform`, with direct `readable::push_steps` and
//!   `writable::onwrite` when `this.push` and `callback` are unmodified.
//! - `Duplex.prototype.destroyed`: zero-frame T0 `short_getter` over exact `RStateLike` +
//!   `WStateLike` shapes.

use ep9_vm::{
    Args, Cx, HostForm, HostTable, IntrinsicId, JsFunction, JsKey, JsObject, JsResult, Local,
    PropAttrs,
};

use super::data::{
    K_AUTO_DESTROY, K_CONSTRUCTED, K_DESTROYED, K_EMIT_CLOSE, K_OBJECT_MODE,
    R_DEFAULT_UTF8_ENCODING, R_ENDED, R_SYNC, SITE_READABLE_STATE, SITE_WRITABLE_STATE, StreamData,
    StreamItem, W_ALL_BUFFERS, W_ALL_NOOP, W_DECODE_STRINGS, W_DEFAULT_UTF8_ENCODING, W_ENDED,
    W_SYNC, anon_method, call_method, closure_state, copy_data_properties, ensure_literal_template,
    is_str_eq, is_template_free, is_zero, make_literal, new_this, next_tick, old_method,
    read_destroy, read_key, read_rstate, read_site_or, read_under_construct, read_under_final,
    read_wstate, slot, stream_old_members, template_of, throw_code_error, truthy_key, write_key,
};
use super::destroy::construct_stream;
use super::readable::{self, call_via_fn_call, copy_opt_fn};
use super::state::{
    RF_HWM, RF_LENGTH, RF_STATE, RState, WState, attach_short_accessor, create_readable_state,
    create_writable_state, ctor_proto, ensure_rstate_like, ensure_wstate_like, fast_valid_hwm,
    get_default_hwm, get_high_water_mark,
};
use super::utils::add_abort_signal;
use super::writable;
use crate::node::errors::Code;

const FILE_DUPLEX: &str = "node:internal/streams/duplex";
const FILE_TRANSFORM: &str = "node:internal/streams/transform";
const FILE_PASSTHROUGH: &str = "node:internal/streams/passthrough";

// ---- Duplex / Transform / PassThrough tables & creation ----------------------------------------

#[cold]
fn duplex_class(t: &mut HostTable) {
    t.file(FILE_DUPLEX);
    t.function_class("Duplex", 1, duplex_ctor);
    t.on_class();
    anon_method(t, "from", 1, super::compose::host_duplex_from);
}

/// Zero-frame T0 `short_getter` for `Duplex.prototype.destroyed`.
/// Only answers when both states have exact model shapes+prototypes (`field_of`), so no own
/// shadowing property or prototype swap can be bypassed.
#[inline(never)]
fn short_duplex_destroyed<'s>(cx: &Cx<'s>, this: Local<'s>, data: Local<'s>) -> Option<Local<'s>> {
    let data = data.as_array()?;
    let rs_key = cx.as_key(cx.record_item(data, StreamItem::KeyReadableState as usize)?)?;
    let ws_key = cx.as_key(cx.record_item(data, StreamItem::KeyWritableState as usize)?)?;
    let r = cx
        .field_at(this, rs_key, 1)
        .or_else(|| cx.stored_prop(this, rs_key))?;
    let w = cx
        .field_at(this, ws_key, 2)
        .or_else(|| cx.stored_prop(this, ws_key))?;
    if r.is_undefined() || w.is_undefined() {
        return Some(Local::boolean(false));
    }
    let r_like = cx
        .record_item(data, StreamItem::RStateLike as usize)?
        .as_object()?;
    let r_bits = cx.field_of(r, r_like, RF_STATE)?.as_int32()? as u32;
    if (r_bits & K_DESTROYED) == 0 {
        return Some(Local::boolean(false));
    }
    let w_like = cx
        .record_item(data, StreamItem::WStateLike as usize)?
        .as_object()?;
    let w_bits = cx.field_of(w, w_like, 0)?.as_int32()? as u32;
    Some(Local::boolean((w_bits & K_DESTROYED) != 0))
}

struct DuplexDestroyed;

impl HostForm for DuplexDestroyed {
    #[inline]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        data: Local<'s>,
        _b: Local<'s>,
    ) -> Option<Local<'s>> {
        short_duplex_destroyed(cx, this, data)
    }
}

#[cold]
fn duplex_destroyed_get(t: &mut HostTable) {
    t.file(FILE_DUPLEX);
    t.getter("destroyed", get_duplex_destroyed)
        .named("get")
        .short_getter::<DuplexDestroyed>();
}

#[cold]
fn transform_class(t: &mut HostTable) {
    t.file(FILE_TRANSFORM);
    t.function_class("Transform", 1, transform_ctor);
    t.method("_final", 1, t_final)
        .named("final")
        .attrs(PropAttrs::ALL)
        .constructs();
    anon_method(t, "_transform", 3, t_under_transform);
    anon_method(t, "_write", 3, t_under_write);
    anon_method(t, "_read", 0, t_under_read);
}

#[cold]
fn transform_prefinish_table(t: &mut HostTable) {
    t.file(FILE_TRANSFORM);
    old_method(t, "prefinish", 0, t_prefinish);
}

#[cold]
fn passthrough_class(t: &mut HostTable) {
    t.file(FILE_PASSTHROUGH);
    t.function_class("PassThrough", 1, passthrough_ctor);
    anon_method(t, "_transform", 3, pt_under_transform);
}

/// Builds `Duplex`, copying Writable methods and accessors in exact Node 24.22.1 own-key order.
#[cold]
pub(super) fn make_duplex<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    readable_class: Local<'s, JsFunction>,
) -> JsResult<Local<'s, JsFunction>> {
    let class = cx.new_host_class(duplex_class, d.value(), Some(readable_class))?;
    let proto = cx.get(class, "prototype")?;
    let Some(proto_obj) = proto.as_object() else {
        return Err(cx.throw_type_error("ep9_rt: Duplex has no prototype"));
    };
    let w_proto = d.object(cx, StreamItem::WritableProto)?;

    // Copy enumerable own Writable methods/properties not already on Readable.prototype, then
    // `destroy` (exact Node 24.22.1 Duplex.prototype own-key order).
    for name in [
        "write",
        "cork",
        "uncork",
        "setDefaultEncoding",
        "_write",
        "_writev",
        "end",
        "destroy",
    ] {
        let k = cx.key(name);
        let v = cx.get(w_proto, k)?;
        cx.create_data_property_or_throw(proto_obj, k, v)?;
    }

    // Copy the 9 Writable accessor descriptors in exact Node 24.22.1 order.
    for name in [
        "writable",
        "writableHighWaterMark",
        "writableObjectMode",
        "writableBuffer",
        "writableLength",
        "writableFinished",
        "writableCorked",
        "writableEnded",
        "writableNeedDrain",
    ] {
        let k = cx.key(name);
        if let Some(mut desc) = cx.get_own_property(w_proto, k)? {
            desc.enumerable = Some(false);
            desc.configurable = Some(false);
            cx.define_property_or_throw(proto_obj, k, desc)?;
        }
    }

    let parts_get = cx.new_object();
    cx.define_host_members(parts_get, duplex_destroyed_get, d.value())?;
    attach_short_accessor(
        cx,
        proto_obj,
        parts_get,
        d,
        "destroyed",
        set_duplex_destroyed,
    )?;

    d.put(cx, StreamItem::DuplexClass, class.into())?;
    d.put(cx, StreamItem::DuplexProto, proto)?;
    Ok(class)
}

/// Builds `Transform` and its shared `prefinish` listener.
#[cold]
pub(super) fn make_transform<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    duplex_class: Local<'s, JsFunction>,
) -> JsResult<Local<'s, JsFunction>> {
    let class = cx.new_host_class(transform_class, d.value(), Some(duplex_class))?;
    let proto = cx.get(class, "prototype")?;
    let Some(proto_obj) = proto.as_object() else {
        return Err(cx.throw_type_error("ep9_rt: Transform has no prototype"));
    };
    let final_fn = cx.get(proto_obj, "_final")?;
    let holder = cx.new_object();
    cx.define_host_members(holder, transform_prefinish_table, d.value())?;
    let prefinish_fn = cx.get(holder, "prefinish")?;

    d.put(cx, StreamItem::TransformClass, class.into())?;
    d.put(cx, StreamItem::TransformProto, proto)?;
    d.put(cx, StreamItem::TransformFinalFn, final_fn)?;
    d.put(cx, StreamItem::TransformPrefinishFn, prefinish_fn)?;
    Ok(class)
}

/// Builds `PassThrough`.
#[cold]
pub(super) fn make_passthrough<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    transform_class: Local<'s, JsFunction>,
) -> JsResult<Local<'s, JsFunction>> {
    let class = cx.new_host_class(passthrough_class, d.value(), Some(transform_class))?;
    let proto = cx.get(class, "prototype")?;
    d.put(cx, StreamItem::PassThroughClass, class.into())?;
    d.put(cx, StreamItem::PassThroughProto, proto)?;
    Ok(class)
}

/// Lazily builds the instance template for `Duplex`, `Transform`, or `PassThrough`.
#[cold]
#[inline(never)]
fn ensure_d_inst_like<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    kind: DuplexKind,
    proto_obj: Local<'s, JsObject>,
    like_item: StreamItem,
) -> JsResult<Option<Local<'s, JsObject>>> {
    if let Some(like) = d.item(cx, like_item).as_object() {
        return Ok(Some(like));
    }
    if !d.item(cx, StreamItem::KShapeMode).is_symbol() {
        return Ok(None);
    }
    let u = Local::undefined();
    let yes = Local::boolean(true);
    let no = Local::boolean(false);
    let like = if kind == DuplexKind::Duplex {
        template_of(
            cx,
            d,
            proto_obj,
            &[
                (StreamItem::KeyEvents, u),
                (StreamItem::KeyReadableState, u),
                (StreamItem::KeyWritableState, u),
                (StreamItem::KeyAllowHalfOpen, yes),
                (StreamItem::KShapeMode, yes),
                (StreamItem::KeyMaxListeners, u),
                (StreamItem::KCapture, no),
            ],
        )?
    } else {
        template_of(
            cx,
            d,
            proto_obj,
            &[
                (StreamItem::KeyEvents, u),
                (StreamItem::KeyReadableState, u),
                (StreamItem::KeyWritableState, u),
                (StreamItem::KeyAllowHalfOpen, yes),
                (StreamItem::KShapeMode, yes),
                (StreamItem::KeyMaxListeners, u),
                (StreamItem::KCapture, no),
                (StreamItem::KCallback, Local::null()),
            ],
        )?
    };
    d.put(cx, like_item, like.into())?;
    Ok(Some(like))
}

// ---- Single-template fast path for direct new Duplex / Transform / PassThrough -----------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum DuplexKind {
    Duplex,
    Transform,
    PassThrough,
}

#[inline]
fn is_d_inst_proto_safe<'s>(cx: &mut Cx<'s>, d: StreamData<'s>) -> bool {
    let Some(now) = cx.prototype_changes() else {
        return false;
    };
    let seen = d.item(cx, StreamItem::DInstFreeEpoch);
    if Local::number(f64::from(now)).is_same_bits(&seen) {
        return true;
    }
    check_d_inst_proto_safe(cx, d)
}

#[cold]
#[inline(never)]
fn check_d_inst_proto_safe<'s>(cx: &mut Cx<'s>, d: StreamData<'s>) -> bool {
    let Some(pt_proto) = d.item(cx, StreamItem::PassThroughProto).as_object() else {
        return false;
    };
    // Ensure `PTInstLike` exists first so `PassThrough.prototype` is marked as a prototype object
    // before we inspect it and cache `DInstFreeEpoch` (otherwise mutating `PassThrough.prototype`
    // after a first `new Duplex()` would not bump `prototype_changes()`).
    let Ok(Some(_)) = ensure_d_inst_like(
        cx,
        d,
        DuplexKind::PassThrough,
        pt_proto,
        StreamItem::PTInstLike,
    ) else {
        return false;
    };
    let Some(t_proto) = d.item(cx, StreamItem::TransformProto).as_object() else {
        return false;
    };
    let Some(d_proto) = d.item(cx, StreamItem::DuplexProto).as_object() else {
        return false;
    };
    let r_proto = d.item(cx, StreamItem::ReadableProto);
    let Some(r_proto_obj) = r_proto.as_object() else {
        return false;
    };
    let s_proto = d.item(cx, StreamItem::StreamProto);
    let Some(s_proto_obj) = s_proto.as_object() else {
        return false;
    };
    let ee_proto = d.item(cx, StreamItem::EeProto);
    if !cx
        .get_prototype_of(pt_proto)
        .is_ok_and(|p| p.is_same_bits(&t_proto))
        || !cx
            .get_prototype_of(t_proto)
            .is_ok_and(|p| p.is_same_bits(&d_proto))
        || !cx
            .get_prototype_of(d_proto)
            .is_ok_and(|p| p.is_same_bits(&r_proto))
        || !cx
            .get_prototype_of(r_proto_obj)
            .is_ok_and(|p| p.is_same_bits(&s_proto))
        || !cx
            .get_prototype_of(s_proto_obj)
            .is_ok_and(|p| p.is_same_bits(&ee_proto))
    {
        return false;
    }
    // Also verify the constructor chain PassThrough -> Transform -> Duplex -> Readable -> Stream -> EE -> Function.prototype.
    let fn_proto = cx.intrinsic(IntrinsicId::FunctionPrototype);
    let ctor_chain: [(StreamItem, Local<'s>); 6] = [
        (
            StreamItem::PassThroughClass,
            d.item(cx, StreamItem::TransformClass),
        ),
        (
            StreamItem::TransformClass,
            d.item(cx, StreamItem::DuplexClass),
        ),
        (
            StreamItem::DuplexClass,
            d.item(cx, StreamItem::ReadableClass),
        ),
        (
            StreamItem::ReadableClass,
            d.item(cx, StreamItem::StreamClass),
        ),
        (
            StreamItem::StreamClass,
            d.item(cx, StreamItem::EventEmitter),
        ),
        (StreamItem::EventEmitter, fn_proto.into()),
    ];
    for (sub_item, super_val) in ctor_chain {
        let Some(sub_obj) = d.item(cx, sub_item).as_object() else {
            return false;
        };
        if !cx
            .get_prototype_of(sub_obj)
            .is_ok_and(|p| p.is_same_bits(&super_val))
        {
            return false;
        }
    }
    // Verify no prototype constructor in the chain shadows `@@hasInstance` or `call` (so
    // `Function.prototype` is the sole holder for Transform, Duplex, Readable, Stream, and
    // EventEmitter — preventing an own intrinsic on a subclass from masking a wrapper below it).
    let (Ok(k_has), Ok(k_call), Ok(k_on)) = (
        d.key_here(cx, StreamItem::SymHasInstance),
        d.key_here(cx, StreamItem::KeyCall),
        d.key_here(cx, StreamItem::KeyOn),
    ) else {
        return false;
    };
    for ctor_item in [
        StreamItem::TransformClass,
        StreamItem::DuplexClass,
        StreamItem::ReadableClass,
        StreamItem::StreamClass,
        StreamItem::EventEmitter,
    ] {
        let Some(ctor_obj) = d.item(cx, ctor_item).as_object() else {
            return false;
        };
        if cx
            .get_own_property(ctor_obj, k_has)
            .ok()
            .flatten()
            .is_some()
            || cx
                .get_own_property(ctor_obj, k_call)
                .ok()
                .flatten()
                .is_some()
        {
            return false;
        }
    }
    for proto_obj in [pt_proto, t_proto, d_proto] {
        if cx
            .get_own_property(proto_obj, k_on)
            .ok()
            .flatten()
            .is_some()
        {
            return false;
        }
    }
    if cx
        .get_own_property(s_proto_obj, k_on)
        .ok()
        .flatten()
        .is_some()
    {
        return false;
    }
    for item in [StreamItem::KeyEvents, StreamItem::KeyMaxListeners] {
        let Ok(key) = d.key_here(cx, item) else {
            return false;
        };
        for proto_obj in [pt_proto, t_proto, d_proto, r_proto_obj, s_proto_obj] {
            if cx.get_own_property(proto_obj, key).ok().flatten().is_some() {
                return false;
            }
        }
    }
    let Ok(Some(rstate_like)) = ensure_rstate_like(cx, d) else {
        return false;
    };
    let Ok(Some(wstate_like)) = ensure_wstate_like(cx, d) else {
        return false;
    };
    if !is_template_free(cx, d, StreamItem::RStateFreeEpoch, rstate_like)
        || !is_template_free(cx, d, StreamItem::WStateFreeEpoch, wstate_like)
    {
        return false;
    }
    // Checking PassThrough.prototype covers Transform -> Duplex -> Readable -> Stream -> EE -> Object.
    for item in [
        StreamItem::KeyReadableState,
        StreamItem::KeyWritableState,
        StreamItem::KeyAllowHalfOpen,
        StreamItem::KShapeMode,
        StreamItem::KeyUnderConstruct,
        StreamItem::KCallback,
        StreamItem::KeyObjectMode,
    ] {
        let Ok(key) = d.key_here(cx, item) else {
            return false;
        };
        if !cx.reads_undefined(pt_proto, key) {
            return false;
        }
    }
    // Keys that may exist as writable data properties on EventEmitter.prototype.
    for item in [
        StreamItem::KeyEvents,
        StreamItem::KeyMaxListeners,
        StreamItem::KCapture,
    ] {
        let Ok(key) = d.key_here(cx, item) else {
            return false;
        };
        if cx.stored_prop(pt_proto.into(), key).is_none() {
            return false;
        }
        let mut cur: Local<'s> = pt_proto.into();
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
    // Option keys + `newListener` must be absent on `%Object.prototype%`.
    let obj_proto: Local<'s, JsObject> = cx.intrinsic(IntrinsicId::ObjectPrototype);
    for item in [
        StreamItem::KeyNewListener,
        StreamItem::KeyObjectMode,
        StreamItem::KeyReadableObjectMode,
        StreamItem::KeyWritableObjectMode,
        StreamItem::KeyHighWaterMark,
        StreamItem::KeyReadableHwm,
        StreamItem::KeyWritableHwm,
        StreamItem::KeyDecodeStrings,
        StreamItem::KeyEmitClose,
        StreamItem::KeyAutoDestroy,
        StreamItem::KeyDefaultEncoding,
        StreamItem::KeyEncoding,
        StreamItem::KeyAllowHalfOpen,
        StreamItem::KeyReadable,
        StreamItem::KeyWritable,
        StreamItem::KeyRead,
        StreamItem::KeyWrite,
        StreamItem::KeyWritev,
        StreamItem::KeyDestroy,
        StreamItem::KeyFinal,
        StreamItem::KeyConstruct,
        StreamItem::KeySignal,
        StreamItem::KeyCaptureRejections,
        StreamItem::KeyTransform,
        StreamItem::KeyFlush,
    ] {
        let Ok(key) = d.key_here(cx, item) else {
            return false;
        };
        if !cx.reads_undefined(obj_proto, key) {
            return false;
        }
    }
    let Some(now) = cx.prototype_changes() else {
        return false;
    };
    let _ = d.put(
        cx,
        StreamItem::DInstFreeEpoch,
        Local::number(f64::from(now)),
    );
    true
}

#[inline]
fn is_plain_fn_call<'s>(cx: &mut Cx<'s>, d: StreamData<'s>, f: Local<'s>) -> JsResult<bool> {
    let k_call = d.key_here(cx, StreamItem::KeyCall)?;
    Ok(cx
        .kept_prop(f, k_call)
        .is_some_and(|c| cx.is_intrinsic(c, IntrinsicId::FunctionPrototypeCall)))
}

#[inline]
fn is_plain_has_instance<'s>(cx: &mut Cx<'s>, d: StreamData<'s>, c: Local<'s>) -> JsResult<bool> {
    let k_has = d.key_here(cx, StreamItem::SymHasInstance)?;
    let orig = d.item(cx, StreamItem::FnHasInstance);
    Ok(cx
        .kept_prop(c, k_has)
        .is_some_and(|h| h.is_same_bits(&orig)))
}

struct FastDuplexOpts<'s> {
    r_bits: u32,
    w_bits: u32,
    r_hwm: Local<'s>,
    w_hwm: Local<'s>,
    allow_half_open: bool,
    capture_on: bool,
}

#[inline(never)]
fn parse_fast_duplex_opts<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    opt_obj: Local<'s, JsObject>,
    kind: DuplexKind,
    mut opts: FastDuplexOpts<'s>,
) -> JsResult<Option<FastDuplexOpts<'s>>> {
    let k_om = d.key_here(cx, StreamItem::KeyObjectMode)?;
    let mut fields = [(k_om, Local::undefined()); 8];
    let Some(n) = cx.own_data_fields(opt_obj, &mut fields) else {
        return Ok(None);
    };
    let opt_proto = cx.get_prototype_of(opt_obj)?;
    let obj_proto: Local<'s, JsObject> = cx.intrinsic(IntrinsicId::ObjectPrototype);
    if !(opt_proto.is_null() || opt_proto.is_same_bits(&obj_proto)) {
        return Ok(None);
    }
    let mut hwm_raw = Local::undefined();
    let mut rhwm_raw = Local::undefined();
    let mut whwm_raw = Local::undefined();
    for &(k, v) in fields.iter().take(n) {
        if k.is_same_bits(&k_om) {
            if cx.to_boolean(v) {
                opts.r_bits |= K_OBJECT_MODE;
                opts.w_bits |= K_OBJECT_MODE;
            }
        } else if k.is_same_bits(&d.item(cx, StreamItem::KeyReadableObjectMode)) {
            if cx.to_boolean(v) {
                opts.r_bits |= K_OBJECT_MODE;
            }
        } else if k.is_same_bits(&d.item(cx, StreamItem::KeyWritableObjectMode)) {
            if cx.to_boolean(v) {
                opts.w_bits |= K_OBJECT_MODE;
            }
        } else if k.is_same_bits(&d.item(cx, StreamItem::KeyHighWaterMark)) {
            hwm_raw = v;
        } else if k.is_same_bits(&d.item(cx, StreamItem::KeyReadableHwm)) {
            rhwm_raw = v;
        } else if k.is_same_bits(&d.item(cx, StreamItem::KeyWritableHwm)) {
            whwm_raw = v;
        } else if k.is_same_bits(&d.item(cx, StreamItem::KeyDecodeStrings)) {
            if v.as_bool() == Some(false) {
                opts.w_bits &= !W_DECODE_STRINGS;
            }
        } else if k.is_same_bits(&d.item(cx, StreamItem::KeyEmitClose)) {
            if v.as_bool() == Some(false) {
                opts.r_bits &= !K_EMIT_CLOSE;
                opts.w_bits &= !K_EMIT_CLOSE;
            }
        } else if k.is_same_bits(&d.item(cx, StreamItem::KeyAutoDestroy)) {
            if v.as_bool() == Some(false) {
                opts.r_bits &= !K_AUTO_DESTROY;
                opts.w_bits &= !K_AUTO_DESTROY;
            }
        } else if k.is_same_bits(&d.item(cx, StreamItem::KeyDefaultEncoding)) {
            if !(v.is_undefined_or_null()
                || is_str_eq(cx, v, "utf8")?
                || is_str_eq(cx, v, "utf-8")?)
            {
                return Ok(None);
            }
        } else if k.is_same_bits(&d.item(cx, StreamItem::KeyEncoding))
            || k.is_same_bits(&d.item(cx, StreamItem::KeySignal))
        {
            if cx.to_boolean(v) {
                return Ok(None);
            }
        } else if k.is_same_bits(&d.item(cx, StreamItem::KeyAllowHalfOpen)) {
            opts.allow_half_open = v.as_bool() != Some(false);
        } else if k.is_same_bits(&d.item(cx, StreamItem::KeyReadable))
            || k.is_same_bits(&d.item(cx, StreamItem::KeyWritable))
        {
            if v.as_bool() == Some(false) {
                return Ok(None);
            }
        } else if k.is_same_bits(&d.item(cx, StreamItem::KeyRead))
            || k.is_same_bits(&d.item(cx, StreamItem::KeyWrite))
            || k.is_same_bits(&d.item(cx, StreamItem::KeyWritev))
            || k.is_same_bits(&d.item(cx, StreamItem::KeyDestroy))
            || k.is_same_bits(&d.item(cx, StreamItem::KeyFinal))
            || k.is_same_bits(&d.item(cx, StreamItem::KeyConstruct))
            || (kind != DuplexKind::Duplex
                && (k.is_same_bits(&d.item(cx, StreamItem::KeyTransform))
                    || k.is_same_bits(&d.item(cx, StreamItem::KeyFlush))))
        {
            if v.is_callable() {
                return Ok(None);
            }
        } else if k.is_same_bits(&d.item(cx, StreamItem::KeyCaptureRejections)) {
            if v.as_bool() == Some(true) {
                opts.capture_on = true;
            } else if cx.to_boolean(v) {
                return Ok(None);
            }
        }
    }
    let r_sel = if !hwm_raw.is_undefined_or_null() {
        hwm_raw
    } else {
        rhwm_raw
    };
    let w_sel = if !hwm_raw.is_undefined_or_null() {
        hwm_raw
    } else {
        whwm_raw
    };
    if kind != DuplexKind::Duplex {
        let Some(t_hwm) = fast_valid_hwm(cx, d, r_sel, false) else {
            return Ok(None);
        };
        if is_zero(t_hwm) {
            return Ok(None);
        }
    }
    let Some(rh) = fast_valid_hwm(cx, d, r_sel, (opts.r_bits & K_OBJECT_MODE) != 0) else {
        return Ok(None);
    };
    let Some(wh) = fast_valid_hwm(cx, d, w_sel, (opts.w_bits & K_OBJECT_MODE) != 0) else {
        return Ok(None);
    };
    opts.r_hwm = rh;
    opts.w_hwm = wh;
    Ok(Some(opts))
}

/// A class of another module of node below `Transform` (those of `node:zlib`).
pub(in crate::node) struct Below<'s> {
    pub(in crate::node) class: Local<'s>,
    /// `class.prototype`, as the module made it.
    pub(in crate::node) proto: Local<'s>,
    /// The template of its objects: the fields of [`below_fields`] from the place `first` on, and its own ones.
    pub(in crate::node) like: Local<'s, JsObject>,
    pub(in crate::node) first: usize,
}

/// What the constructor of `Transform` puts on an object of a class below it, in this order; `_eventsCount` follows.
const BELOW: [StreamItem; 8] = [
    StreamItem::KeyEvents,
    StreamItem::KeyReadableState,
    StreamItem::KeyWritableState,
    StreamItem::KeyAllowHalfOpen,
    StreamItem::KShapeMode,
    StreamItem::KeyMaxListeners,
    StreamItem::KCapture,
    StreamItem::KCallback,
];
pub(in crate::node) const BELOW_FIELDS: usize = BELOW.len() + 1;

/// The keys of [`BELOW`], for a [`Below::like`]. `None`: this module has no key of its own for the shape so far.
pub(in crate::node) fn below_fields<'s>(
    cx: &mut Cx<'s>,
    transform: Local<'s, JsFunction>,
) -> JsResult<Option<[Local<'s, JsKey>; BELOW_FIELDS]>> {
    let d = StreamData::from_local(cx, cx.closure_data(transform))?;
    if !d.item(cx, StreamItem::KShapeMode).is_symbol() {
        return Ok(None);
    }
    let mut keys = [cx.key("_eventsCount"); BELOW_FIELDS];
    for (key, item) in keys.iter_mut().zip(BELOW) {
        *key = d.key_here(cx, item)?;
    }
    Ok(Some(keys))
}

/// Whether nothing between the class of `like` and `Transform` changes what the constructors do: no own property that
/// the steps of `Transform` read, and no property at all with the name of another field of `like`. The answer holds as
/// long as `cx.prototype_changes()` does.
#[cold]
pub(in crate::node) fn is_free_below<'s>(
    cx: &mut Cx<'s>,
    transform: Local<'s, JsFunction>,
    like: Local<'s, JsObject>,
) -> JsResult<bool> {
    let d = StreamData::from_local(cx, cx.closure_data(transform))?;
    let above = d.item(cx, StreamItem::TransformProto);
    let mut proto = cx.get_prototype_of(like)?;
    let mut steps = [cx.key("_eventsCount"); BELOW_FIELDS + 3];
    let items = [
        StreamItem::KeyOn,
        StreamItem::KeyUnderConstruct,
        StreamItem::KeyObjectMode,
    ];
    for (step, item) in steps.iter_mut().zip(items.into_iter().chain(BELOW)) {
        *step = d.key_here(cx, item)?;
    }
    for i in 0.. {
        let Some(key) = cx.field_key(like, i) else {
            break;
        };
        let is_step = steps.iter().any(|step| step.is_same_bits(&key));
        let is_free = proto
            .as_object()
            .is_some_and(|o| cx.reads_undefined(o, key));
        if !is_step && !is_free {
            return Ok(false);
        }
    }
    for _ in 0..8 {
        if proto.is_same_bits(&above) {
            return Ok(true);
        }
        let Some(o) = proto.as_object() else {
            break;
        };
        for key in steps {
            if cx.get_own_property(o, key)?.is_some() {
                return Ok(false);
            }
        }
        proto = cx.get_prototype_of(o)?;
    }
    Ok(false)
}

/// `new class(options)` for a class below `Transform`, in one step: `values` are the fields of its template, with room
/// for the ones of [`below_fields`]. `None`: something is not as node made it, and nothing happened.
pub(in crate::node) fn new_below<'s>(
    cx: &mut Cx<'s>,
    transform: Local<'s, JsFunction>,
    options: Local<'s>,
    below: &Below<'s>,
    values: &mut [Local<'s>],
) -> JsResult<Option<Local<'s>>> {
    let d = StreamData::from_local(cx, cx.closure_data(transform))?;
    let below = Some((below, values));
    fast_new_duplex::<true>(cx, d, options, DuplexKind::Transform, below)
}

fn try_fast_new_duplex_kind<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    options: Local<'s>,
    kind: DuplexKind,
) -> JsResult<Option<Local<'s>>> {
    fast_new_duplex::<false>(cx, d, options, kind, None)
}

/// Shared fast single-template constructor for direct `new Duplex` / `new Transform` /
/// `new PassThrough`, and with `BELOW` for a class [`Below`]. Returns `Ok(None)` to fall back to the exact step-by-step path.
#[inline(never)]
fn fast_new_duplex<'s, const BELOW: bool>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    options: Local<'s>,
    kind: DuplexKind,
    below: Option<(&Below<'s>, &mut [Local<'s>])>,
) -> JsResult<Option<Local<'s>>> {
    // (so the form for the 3 classes of this file has no step for the other ones)
    let below = below.filter(|_| BELOW);
    if !is_d_inst_proto_safe(cx, d) {
        return Ok(None);
    }
    let (class_item, proto_item, like_item) = match kind {
        DuplexKind::Duplex => (
            StreamItem::DuplexClass,
            StreamItem::DuplexProto,
            StreamItem::DInstLike,
        ),
        DuplexKind::Transform => (
            StreamItem::TransformClass,
            StreamItem::TransformProto,
            StreamItem::TInstLike,
        ),
        DuplexKind::PassThrough => (
            StreamItem::PassThroughClass,
            StreamItem::PassThroughProto,
            StreamItem::PTInstLike,
        ),
    };
    let (class, expected_proto) = match &below {
        Some((below, _)) => (below.class, below.proto),
        None => (d.item(cx, class_item), d.item(cx, proto_item)),
    };
    let Some(expected_proto_obj) = expected_proto.as_object() else {
        return Ok(None);
    };
    let proto_key = d.key_here(cx, StreamItem::KeyPrototype)?;
    if !cx
        .own_prop(class, proto_key)
        .is_some_and(|p| p.is_same_bits(&expected_proto))
    {
        return Ok(None);
    }
    let of_kind = match &below {
        Some((below, _)) => Some(below.like),
        None => d.item(cx, like_item).as_object(),
    };
    let inst_like = match of_kind {
        Some(l) => l,
        None => match ensure_d_inst_like(cx, d, kind, expected_proto_obj, like_item)? {
            Some(l) => l,
            None => return Ok(None),
        },
    };

    // Guard `instanceof` & `.prototype` & `.call` via `own_prop` on known prototype holders
    // (unshadowedness is verified per `prototype_changes()` epoch in `check_d_inst_proto_safe`;
    // only non-prototype `PassThrough` and `ee_on` use `kept_prop`, avoiding `Ready::read` thrashing).
    let duplex_class = d.item(cx, StreamItem::DuplexClass);
    if (kind != DuplexKind::Duplex
        && !cx
            .own_prop(duplex_class, proto_key)
            .is_some_and(|p| p.is_same_bits(&d.item(cx, StreamItem::DuplexProto))))
        || ((kind == DuplexKind::PassThrough || below.is_some())
            && (!cx
                .own_prop(d.item(cx, StreamItem::TransformClass), proto_key)
                .is_some_and(|p| p.is_same_bits(&d.item(cx, StreamItem::TransformProto)))
                || !is_plain_has_instance(cx, d, class)?))
    {
        return Ok(None);
    }

    // Verify `Readable.ReadableState` / `Writable.WritableState` and their prototypes are intact.
    let readable_class = d.item(cx, StreamItem::ReadableClass);
    let writable_class = d.item(cx, StreamItem::WritableClass);
    let rstate_class = d.item(cx, StreamItem::ReadableStateClass);
    let wstate_class = d.item(cx, StreamItem::WritableStateClass);
    let k_rs_ctor = d.key_here(cx, StreamItem::KeyReadableStateCtor)?;
    let k_ws_ctor = d.key_here(cx, StreamItem::KeyWritableStateCtor)?;
    let fn_proto: Local<'s> = cx.intrinsic(IntrinsicId::FunctionPrototype).into();
    let k_call = d.key_here(cx, StreamItem::KeyCall)?;
    let k_has = d.key_here(cx, StreamItem::SymHasInstance)?;
    if !cx
        .own_prop(readable_class, k_rs_ctor)
        .is_some_and(|c| c.is_same_bits(&rstate_class))
        || !cx
            .own_prop(writable_class, k_ws_ctor)
            .is_some_and(|c| c.is_same_bits(&wstate_class))
        || !cx
            .own_prop(rstate_class, proto_key)
            .is_some_and(|p| p.is_same_bits(&d.item(cx, StreamItem::ReadableStateProto)))
        || !cx
            .own_prop(wstate_class, proto_key)
            .is_some_and(|p| p.is_same_bits(&d.item(cx, StreamItem::WritableStateProto)))
        || !cx
            .own_prop(fn_proto, k_call)
            .is_some_and(|c| cx.is_intrinsic(c, IntrinsicId::FunctionPrototypeCall))
        || !cx
            .own_prop(fn_proto, k_has)
            .is_some_and(|h| h.is_same_bits(&d.item(cx, StreamItem::FnHasInstance)))
    {
        return Ok(None);
    }

    // Live value checks on mutable `EventEmitter.prototype` data fields (proven unshadowed above).
    let ee_proto = d.item(cx, StreamItem::EeProto);
    let k_events = d.key_here(cx, StreamItem::KeyEvents)?;
    let k_max = d.key_here(cx, StreamItem::KeyMaxListeners)?;
    if !cx
        .own_prop(ee_proto, k_events)
        .is_some_and(|v| v.is_undefined())
        || !cx
            .own_prop(ee_proto, k_max)
            .is_some_and(|v| !cx.to_boolean(v))
    {
        return Ok(None);
    }

    // For Transform/PassThrough, verify `Readable.prototype.on` is our native `r_on` and
    // `Stream.prototype` is intact, then capture the live `EventEmitter.prototype.on` so we still
    // invoke it (preserving pre- and post-import `EventEmitter.prototype.on` wrappers).
    let call_ee_on = if kind != DuplexKind::Duplex {
        let k_on = d.key_here(cx, StreamItem::KeyOn)?;
        let r_proto = d.item(cx, StreamItem::ReadableProto);
        let stream_class = d.item(cx, StreamItem::StreamClass);
        if !cx
            .own_prop(stream_class, proto_key)
            .is_some_and(|p| p.is_same_bits(&d.item(cx, StreamItem::StreamProto)))
            || !cx
                .own_prop(r_proto, k_on)
                .is_some_and(|f| cx.runs_host(f, readable::r_on))
        {
            return Ok(None);
        }
        let Some(ee_on) = cx.own_prop(ee_proto, k_on).filter(|f| f.is_callable()) else {
            return Ok(None);
        };
        if !is_plain_fn_call(cx, d, ee_on)? {
            return Ok(None);
        }
        // (another `on` would see an object with fields that are not there yet)
        if below.is_some() && !crate::node::events::is_first_on(cx, ee_on) {
            return Ok(None);
        }
        Some(ee_on)
    } else {
        None
    };

    let def = get_default_hwm(cx, d, false);
    let mut parsed = FastDuplexOpts {
        r_bits: K_EMIT_CLOSE
            | K_AUTO_DESTROY
            | K_CONSTRUCTED
            | R_DEFAULT_UTF8_ENCODING
            | if kind == DuplexKind::Duplex {
                R_SYNC
            } else {
                0
            },
        w_bits: W_SYNC
            | K_CONSTRUCTED
            | K_EMIT_CLOSE
            | K_AUTO_DESTROY
            | W_DEFAULT_UTF8_ENCODING
            | W_ALL_BUFFERS
            | W_ALL_NOOP
            | W_DECODE_STRINGS,
        r_hwm: def,
        w_hwm: def,
        allow_half_open: true,
        capture_on: false,
    };
    if !options.is_undefined_or_null() {
        let Some(opt_obj) = options.as_object() else {
            return Ok(None);
        };
        let Some(next) = parse_fast_duplex_opts(cx, d, opt_obj, kind, parsed)? else {
            return Ok(None);
        };
        parsed = next;
    }

    let ee = d.item(cx, StreamItem::EventEmitter);
    let Some(capture) = crate::node::events::fast_stream_init_capture(cx, ee, parsed.capture_on)
    else {
        return Ok(None);
    };
    let d_events_like = match d.item(cx, StreamItem::DEventsLike).as_object() {
        Some(l) => l,
        None => ensure_literal_template(cx, d, StreamItem::DEventsLike)?,
    };
    let Some(r_state_like) = ensure_rstate_like(cx, d)? else {
        return Ok(None);
    };
    let Some(w_state_like) = ensure_wstate_like(cx, d)? else {
        return Ok(None);
    };

    let u = Local::undefined();
    let Some(events) = cx.new_object_from(d_events_like, &[u, u, u, u, u, u, u, u]) else {
        return Ok(None);
    };
    let zero = Local::int32(0);
    let buffer = cx.new_array().into();
    let pipes = cx.new_array().into();
    let Some(rs) = cx.new_object_from(
        r_state_like,
        &[
            Local::int32(parsed.r_bits as i32),
            parsed.r_hwm,
            buffer,
            zero,
            zero,
            pipes,
            Local::null(),
        ],
    ) else {
        return Ok(None);
    };

    let fields = [
        events.into(),
        rs.into(),
        u,
        Local::boolean(parsed.allow_half_open),
        Local::boolean(true),
        u,
        capture,
        Local::null(),
        zero,
    ];
    let mut first = 0;
    let inst = match (below, kind) {
        (Some((below, values)), _) => {
            first = below.first;
            for (to, from) in values.iter_mut().skip(first).zip(fields) {
                *to = from;
            }
            cx.new_object_from(inst_like, values)
        }
        (None, DuplexKind::Duplex) => {
            cx.new_object_from(inst_like, fields.first_chunk::<7>().map_or(&[], |f| f))
        }
        (None, _) => cx.new_object_from(inst_like, fields.first_chunk::<8>().map_or(&[], |f| f)),
    };
    let Some(inst) = inst else {
        return Ok(None);
    };

    let onwrite = writable::make_onwrite_cb(cx, d, inst.into());
    let Some(ws) = cx.new_object_from(
        w_state_like,
        &[
            Local::int32(parsed.w_bits as i32),
            parsed.w_hwm,
            zero,
            zero,
            onwrite,
            zero,
            Local::null(),
            zero,
            zero,
        ],
    ) else {
        return Ok(None);
    };
    if !cx.set_field_of(inst, inst_like, first + 2, ws) {
        return Ok(None);
    }
    if let Some(ee_on) = call_ee_on {
        let prefinish_ev = d.item(cx, StreamItem::KeyPrefinish);
        let prefinish_fn = d.item(cx, StreamItem::TransformPrefinishFn);
        cx.call(ee_on, inst, &[prefinish_ev, prefinish_fn])?;
        let k_rs = d.key_here(cx, StreamItem::KeyReadableState)?;
        if cx.own_prop(inst.into(), k_rs).is_none() {
            read_rstate(cx, d, inst.into())?;
        }
    }
    Ok(Some(inst.into()))
}

// ---- Duplex constructor & destroyed accessor (lib/internal/streams/duplex.js) ------------------

/// `Duplex(options)` (duplex.js:55-127).
fn duplex_ctor<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let options = args.get(0);
    let duplex_class = d.item(cx, StreamItem::DuplexClass);

    let (target_this, constructed) = match new_target.as_object() {
        Some(nt) => {
            if nt.value().is_same_bits(&duplex_class)
                && let Some(inst) = try_fast_new_duplex_kind(cx, d, options, DuplexKind::Duplex)?
            {
                return Ok(inst);
            }
            let proto = ctor_proto(cx, d, nt)?;
            let inst: Local<'s> = cx.new_instance(proto).into();
            if cx.known_instance(inst, duplex_class) != Some(true)
                && !cx.instance_of(inst, duplex_class)?
            {
                return Ok(cx.construct(duplex_class, &[options], duplex_class)?.into());
            }
            (inst, true)
        }
        None => {
            if cx.known_instance(this, duplex_class) != Some(true)
                && !cx.instance_of(this, duplex_class)?
            {
                return Ok(cx.construct(duplex_class, &[options], duplex_class)?.into());
            }
            (this, false)
        }
    };

    duplex_init_steps(cx, d, target_this, options)?;
    Ok(if constructed {
        target_this
    } else {
        Local::undefined()
    })
}

/// Exact step-by-step `Duplex` body on `target_this`.
#[inline(never)]
fn duplex_init_steps<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    target_this: Local<'s>,
    options: Local<'s>,
) -> JsResult<()> {
    // this._events ??= { close, error, prefinish, finish, drain, data, end, readable }
    let existing_events = read_key(cx, d, target_this, StreamItem::KeyEvents)?;
    if existing_events.is_undefined_or_null() {
        let u = Local::undefined();
        let events = make_literal(cx, d, StreamItem::DEventsLike, &[u, u, u, u, u, u, u, u])?;
        write_key(cx, d, target_this, StreamItem::KeyEvents, events.into())?;
    }

    // this._readableState = new Readable.ReadableState(options, this, true)
    let readable_class = d.item(cx, StreamItem::ReadableClass);
    let orig_rs = d.item(cx, StreamItem::ReadableStateClass);
    let k_rs_ctor = d.key_here(cx, StreamItem::KeyReadableStateCtor)?;
    let rs = if cx
        .kept_prop(readable_class, k_rs_ctor)
        .is_some_and(|c| c.is_same_bits(&orig_rs))
    {
        create_readable_state(cx, d, options, true, None)?
    } else {
        let rs_ctor = read_key(cx, d, readable_class, StreamItem::KeyReadableStateCtor)?;
        cx.construct(
            rs_ctor,
            &[options, target_this, Local::boolean(true)],
            rs_ctor,
        )?
        .into()
    };
    write_key(cx, d, target_this, StreamItem::KeyReadableState, rs)?;

    // this._writableState = new Writable.WritableState(options, this, true)
    let writable_class = d.item(cx, StreamItem::WritableClass);
    let orig_ws = d.item(cx, StreamItem::WritableStateClass);
    let k_ws_ctor = d.key_here(cx, StreamItem::KeyWritableStateCtor)?;
    let ws = if cx
        .kept_prop(writable_class, k_ws_ctor)
        .is_some_and(|c| c.is_same_bits(&orig_ws))
    {
        create_writable_state(cx, d, options, target_this, true, None)?
    } else {
        let ws_ctor = read_key(cx, d, writable_class, StreamItem::KeyWritableStateCtor)?;
        cx.construct(
            ws_ctor,
            &[options, target_this, Local::boolean(true)],
            ws_ctor,
        )?
        .into()
    };
    write_key(cx, d, target_this, StreamItem::KeyWritableState, ws)?;

    if cx.to_boolean(options) {
        let aho = read_key(cx, d, options, StreamItem::KeyAllowHalfOpen)?;
        write_key(
            cx,
            d,
            target_this,
            StreamItem::KeyAllowHalfOpen,
            Local::boolean(aho.as_bool() != Some(false)),
        )?;

        if read_key(cx, d, options, StreamItem::KeyReadable)?.as_bool() == Some(false) {
            let r = read_rstate(cx, d, target_this)?;
            write_key(cx, d, r, StreamItem::KeyReadable, Local::boolean(false))?;
            let r = read_rstate(cx, d, target_this)?;
            write_key(cx, d, r, StreamItem::KeyEnded, Local::boolean(true))?;
            let r = read_rstate(cx, d, target_this)?;
            write_key(cx, d, r, StreamItem::KeyEndEmitted, Local::boolean(true))?;
        }

        if read_key(cx, d, options, StreamItem::KeyWritable)?.as_bool() == Some(false) {
            let w = read_wstate(cx, d, target_this)?;
            write_key(cx, d, w, StreamItem::KeyWritable, Local::boolean(false))?;
            let w = read_wstate(cx, d, target_this)?;
            cx.put(w, "ending", Local::boolean(true))?;
            let w = read_wstate(cx, d, target_this)?;
            write_key(cx, d, w, StreamItem::KeyEnded, Local::boolean(true))?;
            let w = read_wstate(cx, d, target_this)?;
            write_key(cx, d, w, StreamItem::KeyFinished, Local::boolean(true))?;
        }

        for (opt_k, dst_k) in [
            (StreamItem::KeyRead, StreamItem::KeyUnderRead),
            (StreamItem::KeyWrite, StreamItem::KeyUnderWrite),
            (StreamItem::KeyWritev, StreamItem::KeyUnderWritev),
            (StreamItem::KeyDestroy, StreamItem::KeyUnderDestroy),
            (StreamItem::KeyFinal, StreamItem::KeyUnderFinal),
            (StreamItem::KeyConstruct, StreamItem::KeyUnderConstruct),
        ] {
            copy_opt_fn(cx, d, options, opt_k, target_this, dst_k)?;
        }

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
    } else {
        write_key(
            cx,
            d,
            target_this,
            StreamItem::KeyAllowHalfOpen,
            Local::boolean(true),
        )?;
    }

    // Stream.call(this, options)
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

    let under_construct = read_under_construct(cx, d, target_this)?;
    if !under_construct.is_undefined_or_null() {
        let state = cx.new_record(&[d.value(), target_this]);
        let cb: Local<'s> = cx
            .new_builtin_closure(duplex_on_constructed_cb, "", 0, state)
            .into();
        construct_stream(cx, d, target_this, cb)?;
    }
    Ok(())
}

fn duplex_on_constructed_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some((s, d)) = closure_state(cx, &args)? else {
        return Ok(Local::undefined());
    };
    let stream = slot(cx, s, 1);
    let rs = read_rstate(cx, d, stream)?;
    super::data::invoke_key(
        cx,
        d,
        rs,
        StreamItem::KOnConstructed,
        "this._readableState[kOnConstructed]",
        &[stream],
    )?;
    let ws = read_wstate(cx, d, stream)?;
    super::data::invoke_key(
        cx,
        d,
        ws,
        StreamItem::KOnConstructed,
        "this._writableState[kOnConstructed]",
        &[stream],
    )?;
    Ok(Local::undefined())
}

fn get_duplex_destroyed<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let r = read_rstate(cx, d, this)?;
    if r.is_undefined() {
        return Ok(Local::boolean(false));
    }
    let w = read_wstate(cx, d, this)?;
    if w.is_undefined() {
        return Ok(Local::boolean(false));
    }
    let r2 = read_rstate(cx, d, this)?;
    let r_dest = read_key(cx, d, r2, StreamItem::KeyDestroyed)?;
    if !cx.to_boolean(r_dest) {
        return Ok(r_dest);
    }
    let w2 = read_wstate(cx, d, this)?;
    read_key(cx, d, w2, StreamItem::KeyDestroyed)
}

fn set_duplex_destroyed<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let value = args.get(0);
    if truthy_key(cx, d, this, StreamItem::KeyReadableState)?
        && truthy_key(cx, d, this, StreamItem::KeyWritableState)?
    {
        let r = read_rstate(cx, d, this)?;
        write_key(cx, d, r, StreamItem::KeyDestroyed, value)?;
        let w = read_wstate(cx, d, this)?;
        write_key(cx, d, w, StreamItem::KeyDestroyed, value)?;
    }
    Ok(Local::undefined())
}

// ---- Transform (lib/internal/streams/transform.js) ---------------------------------------------

/// `Transform(options)` (transform.js:76-123).
fn transform_ctor<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let options = args.get(0);
    let transform_class = d.item(cx, StreamItem::TransformClass);

    let (target_this, constructed) = match new_target.as_object() {
        Some(nt) => {
            if nt.value().is_same_bits(&transform_class)
                && let Some(inst) = try_fast_new_duplex_kind(cx, d, options, DuplexKind::Transform)?
            {
                return Ok(inst);
            }
            let proto = ctor_proto(cx, d, nt)?;
            let inst: Local<'s> = cx.new_instance(proto).into();
            if cx.known_instance(inst, transform_class) != Some(true)
                && !cx.instance_of(inst, transform_class)?
            {
                return Ok(cx
                    .construct(transform_class, &[options], transform_class)?
                    .into());
            }
            (inst, true)
        }
        None => {
            if cx.known_instance(this, transform_class) != Some(true)
                && !cx.instance_of(this, transform_class)?
            {
                return Ok(cx
                    .construct(transform_class, &[options], transform_class)?
                    .into());
            }
            (this, false)
        }
    };

    transform_init_steps(cx, d, target_this, options)?;
    Ok(if constructed {
        target_this
    } else {
        Local::undefined()
    })
}

/// Exact step-by-step `Transform` body on `target_this`.
#[inline(never)]
fn transform_init_steps<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    target_this: Local<'s>,
    mut options: Local<'s>,
) -> JsResult<()> {
    let rhwm = if cx.to_boolean(options) {
        get_high_water_mark(
            cx,
            d,
            target_this,
            options,
            StreamItem::KeyReadableHwm,
            "readableHighWaterMark",
            true,
        )?
    } else {
        Local::null()
    };
    if is_zero(rhwm) {
        let adjusted = cx.new_object();
        copy_data_properties(cx, adjusted, options)?;
        let k_hwm = d.key_here(cx, StreamItem::KeyHighWaterMark)?;
        let k_rhwm = d.key_here(cx, StreamItem::KeyReadableHwm)?;
        let k_whwm = d.key_here(cx, StreamItem::KeyWritableHwm)?;
        cx.create_data_property_or_throw(adjusted, k_hwm, Local::null())?;
        cx.create_data_property_or_throw(adjusted, k_rhwm, rhwm)?;
        let raw_whwm = read_key(cx, d, options, StreamItem::KeyWritableHwm)?;
        let whwm = if cx.to_boolean(raw_whwm) {
            raw_whwm
        } else {
            Local::int32(0)
        };
        cx.create_data_property_or_throw(adjusted, k_whwm, whwm)?;
        options = adjusted.into();
    }

    let duplex_ctor = d.item(cx, StreamItem::DuplexClass);
    call_via_fn_call(
        cx,
        d,
        duplex_ctor,
        target_this,
        "Duplex.call",
        &[options],
        None,
    )?;

    let rs = read_rstate(cx, d, target_this)?;
    cx.put(rs, "sync", Local::boolean(false))?;
    write_key(cx, d, target_this, StreamItem::KCallback, Local::null())?;

    if cx.to_boolean(options) {
        copy_opt_fn(
            cx,
            d,
            options,
            StreamItem::KeyTransform,
            target_this,
            StreamItem::KeyUnderTransform,
        )?;
        copy_opt_fn(
            cx,
            d,
            options,
            StreamItem::KeyFlush,
            target_this,
            StreamItem::KeyUnderFlush,
        )?;
    }

    let prefinish_ev = d.item(cx, StreamItem::KeyPrefinish);
    let prefinish_fn = d.item(cx, StreamItem::TransformPrefinishFn);
    super::data::invoke_key(
        cx,
        d,
        target_this,
        StreamItem::KeyOn,
        "this.on",
        &[prefinish_ev, prefinish_fn],
    )?;
    Ok(())
}

/// Calls `this.push(val)` directly in Rust when `this.push` is unmodified `r_push`.
#[inline]
pub(super) fn call_push<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    val: Local<'s>,
) -> JsResult<()> {
    let k_push = d.key_here(cx, StreamItem::KeyPush)?;
    let f = match cx.kept_prop(this, k_push) {
        Some(f) => f,
        None => cx.read_prop(this, k_push)?,
    };
    if cx.runs_host(f, readable::r_push) {
        readable::push_steps(cx, d, this, val, Local::undefined())?;
        return Ok(());
    }
    call_method(cx, f, this, "this.push", &[val])?;
    Ok(())
}

/// Calls `callback(err)` or `callback()`, bypassing the JS boundary when `callback` is unmodified
/// `writable::onwrite_cb`.
#[inline]
fn invoke_transform_cb<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    callback: Local<'s>,
    err: Option<Local<'s>>,
) -> JsResult<()> {
    if cx.runs_host(callback, writable::onwrite_cb)
        && let Some(pair) = cx.closure_data(callback).as_array()
    {
        let stream = slot(cx, pair, 1);
        return writable::onwrite(cx, d, stream, err.unwrap_or(Local::undefined()));
    }
    match err {
        Some(e) => call_method(cx, callback, Local::undefined(), "callback", &[e])?,
        None => call_method(cx, callback, Local::undefined(), "callback", &[])?,
    };
    Ok(())
}

/// `final(cb)` (`Transform.prototype._final`, transform.js:125-150).
#[inline(never)]
pub(super) fn t_final_steps<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    cb: Local<'s>,
) -> JsResult<()> {
    cx.check_native_stack()?;
    let k_flush = d.key_here(cx, StreamItem::KeyUnderFlush)?;
    let has_flush = match cx.kept_prop(this, k_flush) {
        Some(f) => f.is_callable(),
        None => read_key(cx, d, this, StreamItem::KeyUnderFlush)?.is_callable(),
    };
    if has_flush && !truthy_key(cx, d, this, StreamItem::KeyDestroyed)? {
        let flush_fn = match cx.kept_prop(this, k_flush) {
            Some(f) => f,
            None => read_key(cx, d, this, StreamItem::KeyUnderFlush)?,
        };
        let state = cx.new_record(&[d.value(), this, cb]);
        let flush_cb: Local<'s> = cx.new_builtin_closure(t_flush_cb, "", 2, state).into();
        call_method(cx, flush_fn, this, "this._flush", &[flush_cb])?;
    } else {
        call_push(cx, d, this, Local::null())?;
        if cx.to_boolean(cb) {
            call_method(cx, cb, Local::undefined(), "cb", &[])?;
        }
    }
    Ok(())
}

fn t_flush_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some((s, d)) = closure_state(cx, &args)? else {
        return Ok(Local::undefined());
    };
    let this = slot(cx, s, 1);
    let cb = slot(cx, s, 2);
    let (er, data) = (args.get(0), args.get(1));
    if cx.to_boolean(er) {
        if cx.to_boolean(cb) {
            call_method(cx, cb, Local::undefined(), "cb", &[er])?;
        } else {
            let f = read_destroy(cx, d, this)?;
            call_method(cx, f, this, "this.destroy", &[er])?;
        }
        return Ok(Local::undefined());
    }
    if !data.is_undefined_or_null() {
        call_push(cx, d, this, data)?;
    }
    call_push(cx, d, this, Local::null())?;
    if cx.to_boolean(cb) {
        call_method(cx, cb, Local::undefined(), "cb", &[])?;
    }
    Ok(Local::undefined())
}

fn t_final_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    t_final_steps(cx, d, this, args.get(0))?;
    Ok(Local::undefined())
}

/// `prefinish()` listener (transform.js:152-156).
fn t_prefinish_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let cur_final = read_under_final(cx, d, this)?;
    let orig_final = d.item(cx, StreamItem::TransformFinalFn);
    if !cur_final.is_same_bits(&orig_final) {
        call_via_fn_call(
            cx,
            d,
            orig_final,
            this,
            "Transform.prototype._final.call",
            &[],
            None,
        )?;
    }
    Ok(Local::undefined())
}

/// `Transform.prototype._transform(chunk, encoding, callback)` (transform.js:160-162).
fn t_under_transform_body<'s>(
    cx: &mut Cx<'s>,
    _d: StreamData<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    Err(throw_code_error(
        cx,
        Code::MethodNotImplemented,
        Some("_transform()"),
    ))
}

struct AfterCtx<'s> {
    this: Local<'s>,
    r_state: Local<'s>,
    w_state: Local<'s>,
    length: Local<'s>,
    callback: Local<'s>,
}

/// Continuation of `Transform.prototype._write` after `_transform` invokes `(err, val)`.
#[inline]
fn transform_after_steps<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    ctx: AfterCtx<'s>,
    err: Local<'s>,
    val: Local<'s>,
) -> JsResult<()> {
    if cx.to_boolean(err) {
        return invoke_transform_cb(cx, d, ctx.callback, Some(err));
    }
    if !val.is_undefined_or_null() {
        call_push(cx, d, ctx.this, val)?;
    }

    let r_ended = match RState::exact_bits(cx, d, ctx.r_state) {
        Some(bits) => (bits & R_ENDED) != 0,
        None => truthy_key(cx, d, ctx.r_state, StreamItem::KeyEnded)?,
    };
    if r_ended {
        return next_tick(cx, d, ctx.callback, &[]);
    }

    let w_ended = match WState::exact_bits(cx, d, ctx.w_state) {
        Some(bits) => (bits & W_ENDED) != 0,
        None => truthy_key(cx, d, ctx.w_state, StreamItem::KeyEnded)?,
    };
    if w_ended {
        return invoke_transform_cb(cx, d, ctx.callback, None);
    }

    let rs = RState::open(cx, d, ctx.r_state);
    let cur_len = rs.get(cx, d, RF_LENGTH, StreamItem::KeyLength)?;
    if cx.is_strictly_equal(ctx.length, cur_len) {
        return invoke_transform_cb(cx, d, ctx.callback, None);
    }

    let cur_len2 = if rs.is_fast() {
        cur_len
    } else {
        read_key(cx, d, ctx.r_state, StreamItem::KeyLength)?
    };
    let hwm = rs.get(cx, d, RF_HWM, StreamItem::KeyHighWaterMark)?;
    if writable::lt_vals(cx, cur_len2, hwm)? {
        return invoke_transform_cb(cx, d, ctx.callback, None);
    }

    write_key(cx, d, ctx.this, StreamItem::KCallback, ctx.callback)
}

/// Core of `Transform.prototype._write(chunk, encoding, callback)` (transform.js:164-194).
pub(super) fn t_write_steps<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    chunk: Local<'s>,
    encoding: Local<'s>,
    callback: Local<'s>,
) -> JsResult<()> {
    cx.check_native_stack()?;
    let r_state = read_site_or(
        cx,
        d,
        &SITE_READABLE_STATE,
        this,
        StreamItem::KeyReadableState,
    )?;
    let w_state = read_site_or(
        cx,
        d,
        &SITE_WRITABLE_STATE,
        this,
        StreamItem::KeyWritableState,
    )?;
    let rs = RState::open(cx, d, r_state);
    let length = rs.get(cx, d, RF_LENGTH, StreamItem::KeyLength)?;

    let k_tf = d.key_here(cx, StreamItem::KeyUnderTransform)?;
    let tf = match cx.kept_prop(this, k_tf) {
        Some(f) => f,
        None => cx.read_prop(this, k_tf)?,
    };
    if cx.runs_host(tf, pt_under_transform) {
        return transform_after_steps(
            cx,
            d,
            AfterCtx {
                this,
                r_state,
                w_state,
                length,
                callback,
            },
            Local::null(),
            chunk,
        );
    }

    let state = cx.new_record(&[d.value(), this, r_state, w_state, length, callback]);
    let cb: Local<'s> = cx.new_builtin_closure(t_write_cb, "", 2, state).into();
    call_method(cx, tf, this, "this._transform", &[chunk, encoding, cb])?;
    Ok(())
}

fn t_write_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some((s, d)) = closure_state(cx, &args)? else {
        return Ok(Local::undefined());
    };
    transform_after_steps(
        cx,
        d,
        AfterCtx {
            this: slot(cx, s, 1),
            r_state: slot(cx, s, 2),
            w_state: slot(cx, s, 3),
            length: slot(cx, s, 4),
            callback: slot(cx, s, 5),
        },
        args.get(0),
        args.get(1),
    )?;
    Ok(Local::undefined())
}

/// Hot constructible method `Transform.prototype._write(chunk, encoding, callback)`.
pub(super) fn t_under_write<'s>(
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
    t_write_steps(cx, d, this, args.get(0), args.get(1), args.get(2))?;
    Ok(if nt.is_some() {
        this
    } else {
        Local::undefined()
    })
}

/// Core of `Transform.prototype._read()` (transform.js:196-202).
pub(super) fn t_read_steps<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
) -> JsResult<()> {
    cx.check_native_stack()?;
    let k_cb = d.key_here(cx, StreamItem::KCallback)?;
    let (cb, is_data) = match cx
        .field_at(this, k_cb, 7)
        .or_else(|| cx.stored_prop(this, k_cb))
    {
        Some(v) => (v, true),
        None => (cx.read_prop(this, k_cb)?, false),
    };
    if cx.to_boolean(cb) {
        let cb2 = if is_data {
            cb
        } else {
            cx.read_prop(this, k_cb)?
        };
        write_key(cx, d, this, StreamItem::KCallback, Local::null())?;
        invoke_transform_cb(cx, d, cb2, None)?;
    }
    Ok(())
}

/// `Transform.prototype._read()` (transform.js:196-202).
pub(super) fn t_under_read<'s>(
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
    t_read_steps(cx, d, this)?;
    Ok(if nt.is_some() {
        this
    } else {
        Local::undefined()
    })
}

// ---- PassThrough (lib/internal/streams/passthrough.js) -----------------------------------------

/// `PassThrough(options)` (passthrough.js:39-44).
fn passthrough_ctor<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let options = args.get(0);
    let pt_class = d.item(cx, StreamItem::PassThroughClass);

    let (target_this, constructed) = match new_target.as_object() {
        Some(nt) => {
            if nt.value().is_same_bits(&pt_class)
                && let Some(inst) =
                    try_fast_new_duplex_kind(cx, d, options, DuplexKind::PassThrough)?
            {
                return Ok(inst);
            }
            let proto = ctor_proto(cx, d, nt)?;
            let inst: Local<'s> = cx.new_instance(proto).into();
            if cx.known_instance(inst, pt_class) != Some(true) && !cx.instance_of(inst, pt_class)? {
                return Ok(cx.construct(pt_class, &[options], pt_class)?.into());
            }
            (inst, true)
        }
        None => {
            if cx.known_instance(this, pt_class) != Some(true) && !cx.instance_of(this, pt_class)? {
                return Ok(cx.construct(pt_class, &[options], pt_class)?.into());
            }
            (this, false)
        }
    };

    let transform_ctor = d.item(cx, StreamItem::TransformClass);
    call_via_fn_call(
        cx,
        d,
        transform_ctor,
        target_this,
        "Transform.call",
        &[options],
        None,
    )?;
    Ok(if constructed {
        target_this
    } else {
        Local::undefined()
    })
}

/// `PassThrough.prototype._transform(chunk, encoding, cb)` (passthrough.js:46-48).
fn pt_under_transform_body<'s>(
    cx: &mut Cx<'s>,
    _d: StreamData<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    cx.check_native_stack()?;
    let (chunk, cb) = (args.get(0), args.get(2));
    call_method(cx, cb, Local::undefined(), "cb", &[Local::null(), chunk])?;
    Ok(Local::undefined())
}

stream_old_members! {
    pub(super) t_final = t_final_body;
    t_prefinish = t_prefinish_body;
    t_under_transform = t_under_transform_body;
    pt_under_transform = pt_under_transform_body;
}

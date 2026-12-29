//! Port of Node.js v24.22.1 `lib/internal/streams/state.js`, `WritableState` of
//! `lib/internal/streams/writable.js` and `ReadableState` of `lib/internal/streams/readable.js`
//! (MIT: `THIRD-PARTY-LICENSE`).
//!
//! Visible fields and their order match Node 24.22.1 exactly:
//! ```text
//!  WritableState  [kState], highWaterMark, length, corked, onwrite, writelen,
//!                 [kBufferedValue], bufferedIndex, pendingcb
//!                 (+ [kWriteCbValue], [kAfterWriteTickInfoValue] once warm)
//!  ReadableState  [kState], highWaterMark, buffer, bufferIndex, length, pipes, awaitDrainWriters
//! ```

use ep9_vm::{
    Args, Cx, Fields, HostFn, HostForm, HostKey, HostTable, IntrinsicId, JsObject, JsResult, Local,
    PropAttrs, PropertyDescriptor,
};

use super::data::{
    K_AUTO_DESTROY, K_CLOSE_EMITTED, K_CLOSED, K_CONSTRUCTED, K_DESTROYED, K_EMIT_CLOSE,
    K_ERROR_EMITTED, K_ERRORED, K_OBJECT_MODE, R_DATA_EMITTED, R_DECODER, R_DEFAULT_UTF8_ENCODING,
    R_EMITTED_READABLE, R_ENCODING, R_END_EMITTED, R_ENDED, R_FLOWING, R_HAS_FLOWING, R_HAS_PAUSED,
    R_MULTI_AWAIT_DRAIN, R_NEED_READABLE, R_PAUSED, R_READABLE_LISTENING, R_READING,
    R_READING_MORE, R_RESUME_SCHEDULED, R_SYNC, StreamData, StreamItem, W_AFTER_WRITE_TICK_INFO,
    W_ALL_BUFFERS, W_ALL_NOOP, W_BUFFER_PROCESSING, W_BUFFERED, W_DECODE_STRINGS,
    W_DEFAULT_UTF8_ENCODING, W_ENDED, W_ENDING, W_FINAL_CALLED, W_FINISHED, W_HAS_WRITABLE,
    W_NEED_DRAIN, W_PREFINISHED, W_SYNC, W_WRITABLE, W_WRITE_CB, W_WRITING, buffer_is_encoding,
    invoke_name, is_str_eq, is_template_free, read_key, read_name, set_state_bits, state_bits,
    stream_old_members, sub_vals, throw_arg_value, truthy_key, write_key,
};
use super::readable;
use super::writable;
use crate::node::errors::validate;
use crate::node::{buffer, get};

const FILE_WRITABLE: &str = "node:internal/streams/writable";
const FILE_READABLE: &str = "node:internal/streams/readable";

// ---- WStateFields: fast access to WritableState's own fields -----------------------------------

pub(super) const WF_STATE: usize = 0;
pub(super) const WF_HWM: usize = 1;
pub(super) const WF_LENGTH: usize = 2;
pub(super) const WF_CORKED: usize = 3;
pub(super) const WF_ONWRITE: usize = 4;
pub(super) const WF_WRITELEN: usize = 5;
pub(super) const WF_BUFFERED_VAL: usize = 6;
pub(super) const WF_PENDINGCB: usize = 8;
pub(super) const WF_WRITECB_VAL: usize = 9;
pub(super) const WF_AFTER_TICK_VAL: usize = 10;

/// Fast field handle over a `WritableState` object. Falls back to `read_prop`/`write_prop` if the
/// object does not match the model shape or if user JS alters its shape mid-operation.
#[derive(Clone, Copy)]
pub(super) struct WState<'s> {
    pub(super) obj: Local<'s>,
    fields: Option<Fields<'s>>,
}

impl<'s> WState<'s> {
    #[inline]
    pub(super) fn open(cx: &Cx<'s>, d: StreamData<'s>, obj: Local<'s>) -> WState<'s> {
        // `fields_like` matches `WStateLike` (9 in-object fields) AND any transitioned shape that
        // begins with `WStateLike` (including after `[kWriteCbValue]` and `[kAfterWriteTickInfoValue]`
        // are added out-of-line).
        let fields = d
            .item(cx, StreamItem::WStateLike)
            .as_object()
            .and_then(|l| cx.fields_like(obj, l));
        WState { obj, fields }
    }

    #[inline(always)]
    pub(super) fn is_fast(self) -> bool {
        self.fields.is_some()
    }

    /// Returns `Some(bits)` ONLY when `obj` has the exact shape AND prototype of `WStateLike`
    /// (no own shadowing properties, unmodified `WritableState.prototype`).
    #[inline]
    pub(super) fn exact_bits(cx: &Cx<'s>, d: StreamData<'s>, obj: Local<'s>) -> Option<u32> {
        let l = d.item(cx, StreamItem::WStateLike).as_object()?;
        cx.field_of(obj, l, WF_STATE)?.as_int32().map(|n| n as u32)
    }

    #[inline(always)]
    pub(super) fn get(
        self,
        cx: &mut Cx<'s>,
        d: StreamData<'s>,
        slot: usize,
        key: StreamItem,
    ) -> JsResult<Local<'s>> {
        if let Some(f) = &self.fields {
            if slot < WF_WRITECB_VAL {
                if let Some(v) = cx.field(f, slot) {
                    return Ok(v);
                }
            } else if let Ok(k) = d.key_here(cx, key)
                && let Some(v) = cx.own_prop(self.obj, k)
            {
                return Ok(v);
            }
        }
        read_key(cx, d, self.obj, key)
    }

    #[inline(always)]
    pub(super) fn set(
        self,
        cx: &mut Cx<'s>,
        d: StreamData<'s>,
        slot: usize,
        key: StreamItem,
        v: Local<'s>,
    ) -> JsResult<()> {
        if slot < WF_WRITECB_VAL
            && let Some(f) = &self.fields
            && cx.set_field(f, slot, v)
        {
            return Ok(());
        }
        write_key(cx, d, self.obj, key, v)
    }

    #[inline(always)]
    pub(super) fn bits(self, cx: &mut Cx<'s>, d: StreamData<'s>) -> JsResult<u32> {
        if let Some(f) = &self.fields
            && let Some(v) = cx.field(f, WF_STATE)
            && let Some(n) = v.as_int32()
        {
            return Ok(n as u32);
        }
        state_bits(cx, d, self.obj)
    }

    #[inline(always)]
    pub(super) fn set_bits(self, cx: &mut Cx<'s>, d: StreamData<'s>, bits: u32) -> JsResult<()> {
        let v = Local::int32(bits as i32);
        if let Some(f) = &self.fields
            && cx.set_field(f, WF_STATE, v)
        {
            return Ok(());
        }
        write_key(cx, d, self.obj, StreamItem::KState, v)
    }
}

// ---- RState: fast access to ReadableState's own fields -----------------------------------------

pub(super) const RF_STATE: usize = 0;
pub(super) const RF_HWM: usize = 1;
pub(super) const RF_BUFFER: usize = 2;
pub(super) const RF_BUFFER_INDEX: usize = 3;
pub(super) const RF_LENGTH: usize = 4;
pub(super) const RF_AWAIT_DRAIN: usize = 6;

/// Fast field handle over a `ReadableState` object. Falls back to `read_prop`/`write_prop` if the
/// object does not match `RStateLike` or if user JS alters its shape mid-operation.
#[derive(Clone, Copy)]
pub(super) struct RState<'s> {
    pub(super) obj: Local<'s>,
    fields: Option<Fields<'s>>,
}

impl<'s> RState<'s> {
    #[inline]
    pub(super) fn open(cx: &Cx<'s>, d: StreamData<'s>, obj: Local<'s>) -> RState<'s> {
        let like = d.item(cx, StreamItem::RStateLike).as_object();
        let fields = like.and_then(|l| cx.fields_like(obj, l));
        RState { obj, fields }
    }

    #[inline(always)]
    pub(super) fn is_fast(self) -> bool {
        self.fields.is_some()
    }

    /// Returns `Some(bits)` ONLY when `obj` has the exact shape AND prototype of `RStateLike`
    /// (zero extra own properties, unmodified `ReadableState.prototype`). Safe for bypassing
    /// non-configurable prototype accessors (`destroyed`, `encoding`, `defaultEncoding`, etc.).
    #[inline]
    pub(super) fn exact_bits(cx: &Cx<'s>, d: StreamData<'s>, obj: Local<'s>) -> Option<u32> {
        let like = d.item(cx, StreamItem::RStateLike).as_object()?;
        let v = cx.field_of(obj, like, RF_STATE)?;
        v.as_int32().map(|n| n as u32)
    }

    #[inline(never)]
    pub(super) fn get(
        self,
        cx: &mut Cx<'s>,
        d: StreamData<'s>,
        slot: usize,
        key: StreamItem,
    ) -> JsResult<Local<'s>> {
        if let Some(f) = &self.fields
            && let Some(v) = cx.field(f, slot)
        {
            return Ok(v);
        }
        read_key(cx, d, self.obj, key)
    }

    #[inline(never)]
    pub(super) fn num(
        self,
        cx: &mut Cx<'s>,
        d: StreamData<'s>,
        slot: usize,
        key: StreamItem,
    ) -> JsResult<f64> {
        let v = self.get(cx, d, slot, key)?;
        cx.to_number(v)
    }

    #[inline(never)]
    pub(super) fn set(
        self,
        cx: &mut Cx<'s>,
        d: StreamData<'s>,
        slot: usize,
        key: StreamItem,
        v: Local<'s>,
    ) -> JsResult<()> {
        if let Some(f) = &self.fields
            && cx.set_field(f, slot, v)
        {
            return Ok(());
        }
        write_key(cx, d, self.obj, key, v)
    }

    #[inline(never)]
    pub(super) fn bits(self, cx: &mut Cx<'s>, d: StreamData<'s>) -> JsResult<u32> {
        if let Some(f) = &self.fields
            && let Some(v) = cx.field(f, RF_STATE)
            && let Some(n) = v.as_int32()
        {
            return Ok(n as u32);
        }
        state_bits(cx, d, self.obj)
    }

    #[inline(never)]
    pub(super) fn set_bits(self, cx: &mut Cx<'s>, d: StreamData<'s>, bits: u32) -> JsResult<()> {
        let v = Local::int32(bits as i32);
        if let Some(f) = &self.fields
            && cx.set_field(f, RF_STATE, v)
        {
            return Ok(());
        }
        write_key(cx, d, self.obj, StreamItem::KState, v)
    }
}

// ---- lib/internal/streams/state.js -------------------------------------------------------------

/// `getDefaultHighWaterMark(objectMode)` (state.js).
pub(super) fn get_default_hwm<'s>(cx: &Cx<'s>, d: StreamData<'s>, object_mode: bool) -> Local<'s> {
    if object_mode {
        d.item(cx, StreamItem::DefaultHwmObject)
    } else {
        d.item(cx, StreamItem::DefaultHwmBytes)
    }
}

/// `setDefaultHighWaterMark(objectMode, value)` (state.js).
pub(super) fn set_default_hwm<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    object_mode: Local<'s>,
    value: Local<'s>,
) -> JsResult<()> {
    validate::integer(cx, value, "value".into(), (0.0, 9_007_199_254_740_991.0))?;
    if cx.to_boolean(object_mode) {
        d.put(cx, StreamItem::DefaultHwmObject, value)?;
    } else {
        d.put(cx, StreamItem::DefaultHwmBytes, value)?;
    }
    Ok(())
}

/// `highWaterMarkFrom(options, isDuplex, duplexKey)` (state.js).
fn high_water_mark_from<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    options: Local<'s>,
    is_duplex: bool,
    duplex_key: StreamItem,
) -> JsResult<Local<'s>> {
    let hwm = read_key(cx, d, options, StreamItem::KeyHighWaterMark)?;
    if !hwm.is_undefined_or_null() {
        return read_key(cx, d, options, StreamItem::KeyHighWaterMark);
    }
    if is_duplex {
        return read_key(cx, d, options, duplex_key);
    }
    Ok(Local::null())
}

/// `getHighWaterMark(state, options, duplexKey, isDuplex)` (state.js).
pub(super) fn get_high_water_mark<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    state: Local<'s>,
    options: Local<'s>,
    duplex_key: StreamItem,
    duplex_name: &str,
    is_duplex: bool,
) -> JsResult<Local<'s>> {
    let hwm = high_water_mark_from(cx, d, options, is_duplex, duplex_key)?;
    if !hwm.is_undefined_or_null() {
        let Some(n) = hwm.as_number() else {
            let name = if is_duplex {
                format!("options.{duplex_name}")
            } else {
                "options.highWaterMark".to_owned()
            };
            return Err(throw_arg_value(cx, &name, hwm));
        };
        if !n.is_finite() || n.trunc() != n || n < 0.0 {
            let name = if is_duplex {
                format!("options.{duplex_name}")
            } else {
                "options.highWaterMark".to_owned()
            };
            return Err(throw_arg_value(cx, &name, hwm));
        }
        return Ok(Local::number(n.floor()));
    }
    let obj_mode = read_key(cx, d, state, StreamItem::KeyObjectMode)?;
    Ok(get_default_hwm(cx, d, cx.to_boolean(obj_mode)))
}

/// `inherit(C, P)`: `C.prototype = Object.create(P.prototype, { constructor }); Object.setPrototypeOf(C, P)`.
pub(super) fn inherit_fn<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (child, parent) = (args.get(0), args.get(1));
    let parent_proto = read_name(cx, parent, "prototype")?;
    let proto = cx.new_object_with_proto(parent_proto);
    let desc = PropertyDescriptor::data(child, true, false, true);
    cx.define_property_or_throw(proto, "constructor", desc)?;
    cx.put(child, "prototype", proto)?;
    if let Some(c) = child.as_object() {
        cx.set_prototype_of(c, parent)?;
    }
    Ok(Local::undefined())
}

// ---- shared bitmap accessors & short_getter ----------------------------------------------------

/// Zero-frame T0 `short_getter` for a single bit of `this[kState]` (always field 0 on plain
/// `WritableState` and `ReadableState` instances). Allocates nothing and runs no JS.
#[inline(never)]
fn short_state_bit<'s>(
    cx: &Cx<'s>,
    this: Local<'s>,
    data: Local<'s>,
    bit: u32,
) -> Option<Local<'s>> {
    let data = data.as_array()?;
    let k_state = cx.as_key(cx.record_item(data, StreamItem::KState as usize)?)?;
    let bits = cx.field_at(this, k_state, 0)?.as_int32()? as u32;
    Some(Local::boolean((bits & bit) != 0))
}

struct StateBit<const BIT: u32>;

impl<const BIT: u32> HostForm for StateBit<BIT> {
    #[inline]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        data: Local<'s>,
        _b: Local<'s>,
    ) -> Option<Local<'s>> {
        short_state_bit(cx, this, data, BIT)
    }
}

#[inline(never)]
fn get_bit_body<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    bit: u32,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let bits = state_bits(cx, d, this)?;
    Ok(Local::boolean((bits & bit) != 0))
}

#[inline(never)]
fn set_bit_body<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    bit: u32,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let bits = state_bits(cx, d, this)?;
    let next = if cx.to_boolean(args.get(0)) {
        bits | bit
    } else {
        bits & !bit
    };
    set_state_bits(cx, d, this, next)?;
    Ok(Local::undefined())
}

fn get_bit<'s, const BIT: u32>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    get_bit_body(cx, this, args, BIT)
}

fn set_bit<'s, const BIT: u32>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    set_bit_body(cx, this, args, BIT)
}

/// Attaches a non-enumerable, non-configurable accessor (`{ get, set }`) onto `proto` using
/// getter from `parts_get` and setter from `parts_set`, interning `name` once.
#[cold]
#[inline(never)]
pub(super) fn attach_accessor<'s>(
    cx: &mut Cx<'s>,
    proto: Local<'s, JsObject>,
    parts_get: Local<'s, JsObject>,
    parts_set: Local<'s, JsObject>,
    name: &'static str,
) -> JsResult<()> {
    let key = cx.key(name);
    let get = cx.get_own_property(parts_get, key)?.and_then(|d| d.get);
    let set = Some(cx.get(parts_set, key)?);
    let desc = PropertyDescriptor {
        value: None,
        get,
        set,
        writable: None,
        enumerable: Some(false),
        configurable: Some(false),
    };
    cx.define_property_or_throw(proto, key, desc)
}

/// Attaches a `short_getter` (from `parts_get`) paired with a direct `"set"` closure onto `proto`.
#[cold]
#[inline(never)]
pub(super) fn attach_short_accessor<'s>(
    cx: &mut Cx<'s>,
    proto: Local<'s, JsObject>,
    parts_get: Local<'s, JsObject>,
    d: StreamData<'s>,
    name: &'static str,
    set_fn: HostFn,
) -> JsResult<()> {
    let key = cx.key(name);
    let get = cx.get_own_property(parts_get, key)?.and_then(|d| d.get);
    let set: Local<'s> = cx.new_builtin_closure(set_fn, "set", 1, d.array()).into();
    let desc = PropertyDescriptor {
        value: None,
        get,
        set: Some(set),
        writable: None,
        enumerable: Some(false),
        configurable: Some(false),
    };
    cx.define_property_or_throw(proto, key, desc)
}

/// Attaches a plain `{ get, set }` accessor built from direct `"get"`/`"set"` closures onto `proto`.
#[cold]
#[inline(never)]
pub(super) fn attach_closure_accessor<'s>(
    cx: &mut Cx<'s>,
    proto: Local<'s, JsObject>,
    d: StreamData<'s>,
    name: &'static str,
    get_fn: HostFn,
    set_fn: HostFn,
) -> JsResult<()> {
    let key = cx.key(name);
    let get: Local<'s> = cx.new_builtin_closure(get_fn, "get", 0, d.array()).into();
    let set: Local<'s> = cx.new_builtin_closure(set_fn, "set", 1, d.array()).into();
    let desc = PropertyDescriptor {
        value: None,
        get: Some(get),
        set: Some(set),
        writable: None,
        enumerable: Some(false),
        configurable: Some(false),
    };
    cx.define_property_or_throw(proto, key, desc)
}

// ---- shared complex state accessors (errored, defaultEncoding, value slots, tri-bits) ----------

#[inline(never)]
fn get_slot_or_null<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    val_key: StreamItem,
    bit: u32,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    if (state_bits(cx, d, this)? & bit) != 0 {
        read_key(cx, d, this, val_key)
    } else {
        Ok(Local::null())
    }
}

/// Shared setter for `errored`, `decoder`, `encoding`: writes `val_key` only when `v` is truthy.
#[inline(never)]
fn set_truthy_slot<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    val_key: StreamItem,
    bit: u32,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let v = args.get(0);
    if cx.to_boolean(v) {
        write_key(cx, d, this, val_key, v)?;
        let bits = state_bits(cx, d, this)? | bit;
        set_state_bits(cx, d, this, bits)?;
    } else {
        let bits = state_bits(cx, d, this)? & !bit;
        set_state_bits(cx, d, this, bits)?;
    }
    Ok(Local::undefined())
}

/// Shared setter for `writecb`, `afterWriteTickInfo`, `buffered`: always writes `val_key`.
#[inline(never)]
fn set_always_slot<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    val_key: StreamItem,
    bit: u32,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let v = args.get(0);
    write_key(cx, d, this, val_key, v)?;
    let bits = state_bits(cx, d, this)?;
    let next = if cx.to_boolean(v) {
        bits | bit
    } else {
        bits & !bit
    };
    set_state_bits(cx, d, this, next)?;
    Ok(Local::undefined())
}

/// Shared tri-state setter for `writable` (`W_HAS_WRITABLE`/`W_WRITABLE`) and `flowing`.
#[inline(never)]
fn set_tri_bit<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    has_bit: u32,
    val_bit: u32,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let v = args.get(0);
    let bits = state_bits(cx, d, this)?;
    let next = if v.is_undefined_or_null() {
        bits & !(has_bit | val_bit)
    } else if cx.to_boolean(v) {
        bits | has_bit | val_bit
    } else {
        (bits | has_bit) & !val_bit
    };
    set_state_bits(cx, d, this, next)?;
    Ok(Local::undefined())
}

fn get_errored<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    get_slot_or_null(cx, this, args, StreamItem::KErroredVal, K_ERRORED)
}

fn set_errored<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    set_truthy_slot(cx, this, args, StreamItem::KErroredVal, K_ERRORED)
}

#[inline(never)]
fn get_default_encoding_body<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    utf8_bit: u32,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    if (state_bits(cx, d, this)? & utf8_bit) != 0 {
        Ok(d.item(cx, StreamItem::KeyUtf8))
    } else {
        read_key(cx, d, this, StreamItem::KDefaultEncodingVal)
    }
}

#[inline(never)]
fn set_default_encoding_body<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    utf8_bit: u32,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let v = args.get(0);
    if is_str_eq(cx, v, "utf8")? || is_str_eq(cx, v, "utf-8")? {
        let bits = state_bits(cx, d, this)? | utf8_bit;
        set_state_bits(cx, d, this, bits)?;
    } else {
        let bits = state_bits(cx, d, this)? & !utf8_bit;
        set_state_bits(cx, d, this, bits)?;
        write_key(cx, d, this, StreamItem::KDefaultEncodingVal, v)?;
    }
    Ok(Local::undefined())
}

fn get_w_default_enc<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    get_default_encoding_body(cx, this, args, W_DEFAULT_UTF8_ENCODING)
}

fn set_w_default_enc<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    set_default_encoding_body(cx, this, args, W_DEFAULT_UTF8_ENCODING)
}

fn get_r_default_enc<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    get_default_encoding_body(cx, this, args, R_DEFAULT_UTF8_ENCODING)
}

fn set_r_default_enc<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    set_default_encoding_body(cx, this, args, R_DEFAULT_UTF8_ENCODING)
}

// ---- WritableState -----------------------------------------------------------------------------

#[cold]
fn wstate_class(t: &mut HostTable) {
    t.file(FILE_WRITABLE);
    t.function_class("WritableState", 3, writable_state_ctor);
}

#[cold]
fn wstate_getters(t: &mut HostTable) {
    t.file(FILE_WRITABLE);
    t.getter("objectMode", get_bit::<K_OBJECT_MODE>)
        .named("get")
        .short_getter::<StateBit<K_OBJECT_MODE>>();
    t.getter("finalCalled", get_bit::<W_FINAL_CALLED>)
        .named("get")
        .short_getter::<StateBit<W_FINAL_CALLED>>();
    t.getter("needDrain", get_bit::<W_NEED_DRAIN>)
        .named("get")
        .short_getter::<StateBit<W_NEED_DRAIN>>();
    t.getter("ending", get_bit::<W_ENDING>)
        .named("get")
        .short_getter::<StateBit<W_ENDING>>();
    t.getter("ended", get_bit::<W_ENDED>)
        .named("get")
        .short_getter::<StateBit<W_ENDED>>();
    t.getter("finished", get_bit::<W_FINISHED>)
        .named("get")
        .short_getter::<StateBit<W_FINISHED>>();
    t.getter("destroyed", get_bit::<K_DESTROYED>)
        .named("get")
        .short_getter::<StateBit<K_DESTROYED>>();
    t.getter("decodeStrings", get_bit::<W_DECODE_STRINGS>)
        .named("get")
        .short_getter::<StateBit<W_DECODE_STRINGS>>();
    t.getter("writing", get_bit::<W_WRITING>)
        .named("get")
        .short_getter::<StateBit<W_WRITING>>();
    t.getter("sync", get_bit::<W_SYNC>)
        .named("get")
        .short_getter::<StateBit<W_SYNC>>();
    t.getter("bufferProcessing", get_bit::<W_BUFFER_PROCESSING>)
        .named("get")
        .short_getter::<StateBit<W_BUFFER_PROCESSING>>();
    t.getter("constructed", get_bit::<K_CONSTRUCTED>)
        .named("get")
        .short_getter::<StateBit<K_CONSTRUCTED>>();
    t.getter("prefinished", get_bit::<W_PREFINISHED>)
        .named("get")
        .short_getter::<StateBit<W_PREFINISHED>>();
    t.getter("errorEmitted", get_bit::<K_ERROR_EMITTED>)
        .named("get")
        .short_getter::<StateBit<K_ERROR_EMITTED>>();
    t.getter("emitClose", get_bit::<K_EMIT_CLOSE>)
        .named("get")
        .short_getter::<StateBit<K_EMIT_CLOSE>>();
    t.getter("autoDestroy", get_bit::<K_AUTO_DESTROY>)
        .named("get")
        .short_getter::<StateBit<K_AUTO_DESTROY>>();
    t.getter("closed", get_bit::<K_CLOSED>)
        .named("get")
        .short_getter::<StateBit<K_CLOSED>>();
    t.getter("closeEmitted", get_bit::<K_CLOSE_EMITTED>)
        .named("get")
        .short_getter::<StateBit<K_CLOSE_EMITTED>>();
    t.getter("allBuffers", get_bit::<W_ALL_BUFFERS>)
        .named("get")
        .short_getter::<StateBit<W_ALL_BUFFERS>>();
    t.getter("allNoop", get_bit::<W_ALL_NOOP>)
        .named("get")
        .short_getter::<StateBit<W_ALL_NOOP>>();
}

#[cold]
fn wstate_tail(t: &mut HostTable) {
    t.file(FILE_WRITABLE);
    t.method("getBuffer", 0, wstate_get_buffer)
        .attrs(PropAttrs::ALL)
        .constructs();
    t.getter("bufferedRequestCount", wstate_buffered_count)
        .attrs(PropAttrs::NONE)
        .named("get");
    t.method(
        HostKey::Item(StreamItem::KOnConstructed as u32),
        1,
        wstate_on_constructed,
    )
    .attrs(PropAttrs::ALL)
    .named("onConstructed")
    .constructs();
}

/// Builds `WritableState` and stores its class and prototype in `d`.
/// The model template (`WStateLike`) is built lazily on first state creation.
#[cold]
pub(super) fn make_writable_state<'s>(cx: &mut Cx<'s>, d: StreamData<'s>) -> JsResult<()> {
    let class = cx.new_host_class(wstate_class, d.value(), None)?;
    let proto = cx.get(class, "prototype")?;
    let Some(proto_obj) = proto.as_object() else {
        return Err(cx.throw_type_error("ep9_rt: WritableState has no prototype"));
    };
    let parts_get = cx.new_object();
    cx.define_host_members(parts_get, wstate_getters, d.value())?;
    let short_pairs: [(&str, HostFn); 20] = [
        ("objectMode", set_bit::<K_OBJECT_MODE>),
        ("finalCalled", set_bit::<W_FINAL_CALLED>),
        ("needDrain", set_bit::<W_NEED_DRAIN>),
        ("ending", set_bit::<W_ENDING>),
        ("ended", set_bit::<W_ENDED>),
        ("finished", set_bit::<W_FINISHED>),
        ("destroyed", set_bit::<K_DESTROYED>),
        ("decodeStrings", set_bit::<W_DECODE_STRINGS>),
        ("writing", set_bit::<W_WRITING>),
        ("sync", set_bit::<W_SYNC>),
        ("bufferProcessing", set_bit::<W_BUFFER_PROCESSING>),
        ("constructed", set_bit::<K_CONSTRUCTED>),
        ("prefinished", set_bit::<W_PREFINISHED>),
        ("errorEmitted", set_bit::<K_ERROR_EMITTED>),
        ("emitClose", set_bit::<K_EMIT_CLOSE>),
        ("autoDestroy", set_bit::<K_AUTO_DESTROY>),
        ("closed", set_bit::<K_CLOSED>),
        ("closeEmitted", set_bit::<K_CLOSE_EMITTED>),
        ("allBuffers", set_bit::<W_ALL_BUFFERS>),
        ("allNoop", set_bit::<W_ALL_NOOP>),
    ];
    for (name, set_fn) in short_pairs {
        attach_short_accessor(cx, proto_obj, parts_get, d, name, set_fn)?;
    }
    let rest_pairs: [(&str, HostFn, HostFn); 6] = [
        ("errored", get_errored, set_errored),
        ("writable", get_w_writable, set_w_writable),
        ("defaultEncoding", get_w_default_enc, set_w_default_enc),
        ("writecb", get_w_writecb, set_w_writecb),
        ("afterWriteTickInfo", get_w_after_tick, set_w_after_tick),
        ("buffered", get_w_buffered, set_w_buffered),
    ];
    for (name, get_fn, set_fn) in rest_pairs {
        attach_closure_accessor(cx, proto_obj, d, name, get_fn, set_fn)?;
    }
    cx.define_host_members(proto_obj, wstate_tail, d.value())?;
    d.put(cx, StreamItem::WritableStateClass, class.into())?;
    d.put(cx, StreamItem::WritableStateProto, proto)?;
    Ok(())
}

/// Lazily builds `WStateLike` on first `WritableState` / `Duplex` creation.
#[inline]
pub(super) fn ensure_wstate_like<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
) -> JsResult<Option<Local<'s, JsObject>>> {
    if let Some(like) = d.item(cx, StreamItem::WStateLike).as_object() {
        return Ok(Some(like));
    }
    init_wstate_likes(cx, d)
}

#[cold]
#[inline(never)]
fn init_wstate_likes<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
) -> JsResult<Option<Local<'s, JsObject>>> {
    let Some(proto_obj) = d.item(cx, StreamItem::WritableStateProto).as_object() else {
        return Ok(None);
    };
    let zero = Local::int32(0);
    let null = Local::null();
    let undef = Local::undefined();
    let fields9 = [
        (d.key(cx, StreamItem::KState)?, zero),
        (d.key(cx, StreamItem::KeyHighWaterMark)?, zero),
        (d.key(cx, StreamItem::KeyLength)?, zero),
        (d.key(cx, StreamItem::KeyCorked)?, zero),
        (d.key(cx, StreamItem::KeyOnwrite)?, undef),
        (d.key(cx, StreamItem::KeyWritelen)?, zero),
        (d.key(cx, StreamItem::KBufferedVal)?, null),
        (d.key(cx, StreamItem::KeyBufferedIndex)?, zero),
        (d.key(cx, StreamItem::KeyPendingcb)?, zero),
    ];
    let like = cx.new_template(proto_obj, &fields9);
    d.put(cx, StreamItem::WStateLike, like.into())?;
    Ok(Some(like))
}

fn get_w_writable<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let bits = state_bits(cx, d, this)?;
    if (bits & W_HAS_WRITABLE) != 0 {
        Ok(Local::boolean((bits & W_WRITABLE) != 0))
    } else {
        Ok(Local::undefined())
    }
}

fn set_w_writable<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    set_tri_bit(cx, this, args, W_HAS_WRITABLE, W_WRITABLE)
}

fn get_w_writecb<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    if (state_bits(cx, d, this)? & W_WRITE_CB) != 0 {
        read_key(cx, d, this, StreamItem::KWriteCbVal)
    } else {
        Ok(d.item(cx, StreamItem::NopFn))
    }
}

fn set_w_writecb<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    set_always_slot(cx, this, args, StreamItem::KWriteCbVal, W_WRITE_CB)
}

fn get_w_after_tick<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    get_slot_or_null(
        cx,
        this,
        args,
        StreamItem::KAfterWriteTickInfoVal,
        W_AFTER_WRITE_TICK_INFO,
    )
}

fn set_w_after_tick<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    set_always_slot(
        cx,
        this,
        args,
        StreamItem::KAfterWriteTickInfoVal,
        W_AFTER_WRITE_TICK_INFO,
    )
}

fn get_w_buffered<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    if (state_bits(cx, d, this)? & W_BUFFERED) != 0 {
        read_key(cx, d, this, StreamItem::KBufferedVal)
    } else {
        Ok(cx.new_array().into())
    }
}

fn set_w_buffered<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    set_always_slot(cx, this, args, StreamItem::KBufferedVal, W_BUFFERED)
}

fn wstate_buffered_count<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    if (state_bits(cx, d, this)? & W_BUFFERED) == 0 {
        return Ok(Local::int32(0));
    }
    let buf = read_key(cx, d, this, StreamItem::KBufferedVal)?;
    let len = read_key(cx, d, buf, StreamItem::KeyLength)?;
    let idx = read_key(cx, d, this, StreamItem::KeyBufferedIndex)?;
    sub_vals(cx, len, idx)
}

stream_old_members! {
    wstate_get_buffer = wstate_get_buffer_body;
    wstate_on_constructed = wstate_on_constructed_body;
}

fn wstate_get_buffer_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    if (state_bits(cx, d, this)? & W_BUFFERED) == 0 {
        return Ok(cx.new_array().into());
    }
    let buffered = read_key(cx, d, this, StreamItem::KeyBuffered)?;
    let idx = read_key(cx, d, this, StreamItem::KeyBufferedIndex)?;
    invoke_name(cx, buffered, "slice", "this.buffered.slice", &[idx])
}

fn wstate_on_constructed_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let stream = args.get(0);
    if (state_bits(cx, d, this)? & W_WRITING) == 0 {
        writable::clear_buffer(cx, d, stream, this)?;
    }
    if (state_bits(cx, d, this)? & W_ENDING) != 0 {
        writable::finish_maybe(cx, d, stream, this, false)?;
    }
    Ok(Local::undefined())
}

/// Reads `target.prototype` once, falling back to `target`'s realm `%Object.prototype%`.
#[inline(never)]
pub(super) fn ctor_proto<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    target: Local<'s, JsObject>,
) -> JsResult<Local<'s>> {
    let proto_key = d.key_here(cx, StreamItem::KeyPrototype)?;
    match cx.kept_prop(target.into(), proto_key) {
        Some(p) if p.is_object() => Ok(p),
        _ => {
            let p = read_key(cx, d, target.into(), StreamItem::KeyPrototype)?;
            if p.is_object() {
                Ok(p)
            } else {
                cx.try_function_realm_intrinsic(target, IntrinsicId::ObjectPrototype)
            }
        }
    }
}

/// Pure no-JS option probe for `WritableState`/`ReadableState`: returns `Some(hwm)` when `raw`
/// is nullish or a valid non-negative finite integer, else `None` (caller falls back to step order).
#[inline]
pub(super) fn fast_valid_hwm<'s>(
    cx: &Cx<'s>,
    d: StreamData<'s>,
    raw: Local<'s>,
    object_mode: bool,
) -> Option<Local<'s>> {
    if raw.is_undefined_or_null() {
        return Some(get_default_hwm(cx, d, object_mode));
    }
    let n = raw.as_number()?;
    if !n.is_finite() || n.trunc() != n || n < 0.0 {
        return None;
    }
    Some(Local::number(n.floor()))
}

/// Pure no-JS option read via `Cx::kept_prop` (returns `None` on getter, proxy, or primitive).
#[inline]
fn stored_opt<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    options: Local<'s>,
    item: StreamItem,
) -> JsResult<Option<Local<'s>>> {
    let key = d.key_here(cx, item)?;
    Ok(cx.kept_prop(options, key))
}

/// Evaluates `WritableState` options with ZERO JS execution. Returns `Ok(None)` if any consulted
/// option could invoke JS, has an invalid `highWaterMark`, or uses a non-default `defaultEncoding`.
fn try_fast_wstate_opts<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    options: Local<'s>,
    is_duplex: bool,
) -> JsResult<Option<(u32, Local<'s>)>> {
    let mut bits: u32 = W_SYNC
        | K_CONSTRUCTED
        | K_EMIT_CLOSE
        | K_AUTO_DESTROY
        | W_DEFAULT_UTF8_ENCODING
        | W_ALL_BUFFERS
        | W_ALL_NOOP;
    if options.is_undefined_or_null() {
        return Ok(Some((
            bits | W_DECODE_STRINGS,
            get_default_hwm(cx, d, false),
        )));
    }
    if !options.is_object() {
        return Ok(None);
    }

    let Some(om) = stored_opt(cx, d, options, StreamItem::KeyObjectMode)? else {
        return Ok(None);
    };
    if cx.to_boolean(om) {
        bits |= K_OBJECT_MODE;
    }
    if is_duplex {
        let Some(wom) = stored_opt(cx, d, options, StreamItem::KeyWritableObjectMode)? else {
            return Ok(None);
        };
        if cx.to_boolean(wom) {
            bits |= K_OBJECT_MODE;
        }
    }

    let Some(hwm_a) = stored_opt(cx, d, options, StreamItem::KeyHighWaterMark)? else {
        return Ok(None);
    };
    let hwm_raw = if !hwm_a.is_undefined_or_null() {
        hwm_a
    } else if is_duplex {
        let Some(hwm_b) = stored_opt(cx, d, options, StreamItem::KeyWritableHwm)? else {
            return Ok(None);
        };
        hwm_b
    } else {
        Local::null()
    };
    let Some(hwm) = fast_valid_hwm(cx, d, hwm_raw, (bits & K_OBJECT_MODE) != 0) else {
        return Ok(None);
    };

    let Some(ds) = stored_opt(cx, d, options, StreamItem::KeyDecodeStrings)? else {
        return Ok(None);
    };
    if ds.as_bool() != Some(false) {
        bits |= W_DECODE_STRINGS;
    }
    let Some(ec) = stored_opt(cx, d, options, StreamItem::KeyEmitClose)? else {
        return Ok(None);
    };
    if ec.as_bool() == Some(false) {
        bits &= !K_EMIT_CLOSE;
    }
    let Some(ad) = stored_opt(cx, d, options, StreamItem::KeyAutoDestroy)? else {
        return Ok(None);
    };
    if ad.as_bool() == Some(false) {
        bits &= !K_AUTO_DESTROY;
    }
    let Some(de) = stored_opt(cx, d, options, StreamItem::KeyDefaultEncoding)? else {
        return Ok(None);
    };
    if !(de.is_undefined_or_null() || is_str_eq(cx, de, "utf8")? || is_str_eq(cx, de, "utf-8")?) {
        return Ok(None);
    }

    Ok(Some((bits, hwm)))
}

/// `new WritableState(options, stream, isDuplex)` fast path (used directly by `Writable` and
/// `WritableState` constructor).
pub(super) fn create_writable_state<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    options: Local<'s>,
    stream: Local<'s>,
    is_duplex: bool,
    new_target: Option<Local<'s, JsObject>>,
) -> JsResult<Local<'s>> {
    let ws_class = d.item(cx, StreamItem::WritableStateClass);
    let target = match new_target {
        Some(nt) => nt,
        None => d.object(cx, StreamItem::WritableStateClass)?,
    };
    let is_plain_ctor = target.value().is_same_bits(&ws_class);
    let proto = ctor_proto(cx, d, target)?;
    let expected_proto = d.item(cx, StreamItem::WritableStateProto);

    // Only skip step-by-step creation when prototype is unmodified and free of setters AND every
    // consulted option read cannot run JS (so no getter, mutation, or throw can observe order).
    if is_plain_ctor
        && proto.is_same_bits(&expected_proto)
        && let Some(like) = ensure_wstate_like(cx, d)?
        && is_template_free(cx, d, StreamItem::WStateFreeEpoch, like)
        && let Some((bits, hwm)) = try_fast_wstate_opts(cx, d, options, is_duplex)?
    {
        let onwrite = writable::make_onwrite_cb(cx, d, stream);
        let zero = Local::int32(0);
        let values = [
            Local::int32(bits as i32),
            hwm,
            zero,
            zero,
            onwrite,
            zero,
            Local::null(),
            zero,
            zero,
        ];
        if let Some(o) = cx.new_object_from(like, &values) {
            return Ok(o.into());
        }
    }

    let this: Local<'s> = cx.new_instance(proto).into();
    init_wstate_steps(cx, d, this, options, stream, is_duplex)?;
    Ok(this)
}

/// `WritableState(options, stream, isDuplex)` constructor / call entry.
fn writable_state_ctor<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let (options, stream, is_duplex) = (args.get(0), args.get(1), cx.to_boolean(args.get(2)));
    if let Some(nt) = new_target.as_object() {
        return create_writable_state(cx, d, options, stream, is_duplex, Some(nt));
    }
    init_wstate_steps(cx, d, this, options, stream, is_duplex)?;
    Ok(Local::undefined())
}

/// Exact step-by-step `WritableState` initialization on an existing object `this` (used for
/// non-`new` calls, subclasses, replaced prototypes, and prototypes with setters).
#[inline(never)]
fn init_wstate_steps<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    options: Local<'s>,
    stream: Local<'s>,
    is_duplex: bool,
) -> JsResult<()> {
    let mut bits: u32 = W_SYNC | K_CONSTRUCTED | K_EMIT_CLOSE | K_AUTO_DESTROY;
    write_key(cx, d, this, StreamItem::KState, Local::int32(bits as i32))?;
    let has_opts = cx.to_boolean(options);
    if !options.is_undefined_or_null() && truthy_key(cx, d, options, StreamItem::KeyObjectMode)? {
        bits = state_bits(cx, d, this)? | K_OBJECT_MODE;
        set_state_bits(cx, d, this, bits)?;
    }
    if is_duplex
        && !options.is_undefined_or_null()
        && truthy_key(cx, d, options, StreamItem::KeyWritableObjectMode)?
    {
        bits = state_bits(cx, d, this)? | K_OBJECT_MODE;
        set_state_bits(cx, d, this, bits)?;
    }
    let hwm = if has_opts {
        get_high_water_mark(
            cx,
            d,
            this,
            options,
            StreamItem::KeyWritableHwm,
            "writableHighWaterMark",
            is_duplex,
        )?
    } else {
        get_default_hwm(cx, d, false)
    };
    write_key(cx, d, this, StreamItem::KeyHighWaterMark, hwm)?;
    if !has_opts || read_key(cx, d, options, StreamItem::KeyDecodeStrings)?.as_bool() != Some(false)
    {
        let cur = state_bits(cx, d, this)? | W_DECODE_STRINGS;
        set_state_bits(cx, d, this, cur)?;
    }
    if has_opts && read_key(cx, d, options, StreamItem::KeyEmitClose)?.as_bool() == Some(false) {
        let cur = state_bits(cx, d, this)? & !K_EMIT_CLOSE;
        set_state_bits(cx, d, this, cur)?;
    }
    if has_opts && read_key(cx, d, options, StreamItem::KeyAutoDestroy)?.as_bool() == Some(false) {
        let cur = state_bits(cx, d, this)? & !K_AUTO_DESTROY;
        set_state_bits(cx, d, this, cur)?;
    }
    let default_enc = if has_opts {
        read_key(cx, d, options, StreamItem::KeyDefaultEncoding)?
    } else {
        Local::null()
    };
    if default_enc.is_undefined_or_null()
        || is_str_eq(cx, default_enc, "utf8")?
        || is_str_eq(cx, default_enc, "utf-8")?
    {
        let cur = state_bits(cx, d, this)? | W_DEFAULT_UTF8_ENCODING;
        set_state_bits(cx, d, this, cur)?;
    } else if buffer_is_encoding(cx, d, default_enc)? {
        let cur = state_bits(cx, d, this)? & !W_DEFAULT_UTF8_ENCODING;
        set_state_bits(cx, d, this, cur)?;
        write_key(cx, d, this, StreamItem::KDefaultEncodingVal, default_enc)?;
    } else {
        return Err(buffer::check::unknown_encoding(cx, default_enc));
    }
    let zero = Local::int32(0);
    write_key(cx, d, this, StreamItem::KeyLength, zero)?;
    write_key(cx, d, this, StreamItem::KeyCorked, zero)?;
    let onwrite = writable::make_onwrite_cb(cx, d, stream);
    write_key(cx, d, this, StreamItem::KeyOnwrite, onwrite)?;
    write_key(cx, d, this, StreamItem::KeyWritelen, zero)?;
    write_key(cx, d, this, StreamItem::KBufferedVal, Local::null())?;
    write_key(cx, d, this, StreamItem::KeyBufferedIndex, zero)?;
    let cur = state_bits(cx, d, this)?;
    set_state_bits(
        cx,
        d,
        this,
        (cur | W_ALL_BUFFERS | W_ALL_NOOP) & !W_BUFFERED,
    )?;
    write_key(cx, d, this, StreamItem::KeyPendingcb, zero)?;
    Ok(())
}

// ---- ReadableState -----------------------------------------------------------------------------

#[cold]
fn rstate_class(t: &mut HostTable) {
    t.file(FILE_READABLE);
    t.function_class("ReadableState", 3, readable_state_ctor);
}

#[cold]
fn rstate_getters(t: &mut HostTable) {
    t.file(FILE_READABLE);
    t.getter("objectMode", get_bit::<K_OBJECT_MODE>)
        .named("get")
        .short_getter::<StateBit<K_OBJECT_MODE>>();
    t.getter("ended", get_bit::<R_ENDED>)
        .named("get")
        .short_getter::<StateBit<R_ENDED>>();
    t.getter("endEmitted", get_bit::<R_END_EMITTED>)
        .named("get")
        .short_getter::<StateBit<R_END_EMITTED>>();
    t.getter("reading", get_bit::<R_READING>)
        .named("get")
        .short_getter::<StateBit<R_READING>>();
    t.getter("constructed", get_bit::<K_CONSTRUCTED>)
        .named("get")
        .short_getter::<StateBit<K_CONSTRUCTED>>();
    t.getter("sync", get_bit::<R_SYNC>)
        .named("get")
        .short_getter::<StateBit<R_SYNC>>();
    t.getter("needReadable", get_bit::<R_NEED_READABLE>)
        .named("get")
        .short_getter::<StateBit<R_NEED_READABLE>>();
    t.getter("emittedReadable", get_bit::<R_EMITTED_READABLE>)
        .named("get")
        .short_getter::<StateBit<R_EMITTED_READABLE>>();
    t.getter("readableListening", get_bit::<R_READABLE_LISTENING>)
        .named("get")
        .short_getter::<StateBit<R_READABLE_LISTENING>>();
    t.getter("resumeScheduled", get_bit::<R_RESUME_SCHEDULED>)
        .named("get")
        .short_getter::<StateBit<R_RESUME_SCHEDULED>>();
    t.getter("errorEmitted", get_bit::<K_ERROR_EMITTED>)
        .named("get")
        .short_getter::<StateBit<K_ERROR_EMITTED>>();
    t.getter("emitClose", get_bit::<K_EMIT_CLOSE>)
        .named("get")
        .short_getter::<StateBit<K_EMIT_CLOSE>>();
    t.getter("autoDestroy", get_bit::<K_AUTO_DESTROY>)
        .named("get")
        .short_getter::<StateBit<K_AUTO_DESTROY>>();
    t.getter("destroyed", get_bit::<K_DESTROYED>)
        .named("get")
        .short_getter::<StateBit<K_DESTROYED>>();
    t.getter("closed", get_bit::<K_CLOSED>)
        .named("get")
        .short_getter::<StateBit<K_CLOSED>>();
    t.getter("closeEmitted", get_bit::<K_CLOSE_EMITTED>)
        .named("get")
        .short_getter::<StateBit<K_CLOSE_EMITTED>>();
    t.getter("multiAwaitDrain", get_bit::<R_MULTI_AWAIT_DRAIN>)
        .named("get")
        .short_getter::<StateBit<R_MULTI_AWAIT_DRAIN>>();
    t.getter("readingMore", get_bit::<R_READING_MORE>)
        .named("get")
        .short_getter::<StateBit<R_READING_MORE>>();
    t.getter("dataEmitted", get_bit::<R_DATA_EMITTED>)
        .named("get")
        .short_getter::<StateBit<R_DATA_EMITTED>>();
    t.getter("paused", get_bit::<R_PAUSED>)
        .named("get")
        .short_getter::<StateBit<R_PAUSED>>();
}

#[cold]
fn rstate_pipes_count(t: &mut HostTable) {
    t.file(FILE_READABLE);
    t.getter("pipesCount", get_r_pipes_count)
        .attrs(PropAttrs::NONE)
        .named("get");
}

#[cold]
fn rstate_tail(t: &mut HostTable) {
    t.file(FILE_READABLE);
    t.method(
        HostKey::Item(StreamItem::KOnConstructed as u32),
        1,
        rstate_on_constructed,
    )
    .attrs(PropAttrs::ALL)
    .named("onConstructed")
    .constructs();
}

/// Builds `ReadableState` and stores its class and prototype in `d`.
/// Its model template (`RStateLike`) is built lazily on first state creation.
#[cold]
pub(super) fn make_readable_state<'s>(cx: &mut Cx<'s>, d: StreamData<'s>) -> JsResult<()> {
    let class = cx.new_host_class(rstate_class, d.value(), None)?;
    let proto = cx.get(class, "prototype")?;
    let Some(proto_obj) = proto.as_object() else {
        return Err(cx.throw_type_error("ep9_rt: ReadableState has no prototype"));
    };
    let parts_get = cx.new_object();
    cx.define_host_members(parts_get, rstate_getters, d.value())?;
    let short_pairs: [(&str, HostFn); 19] = [
        ("objectMode", set_bit::<K_OBJECT_MODE>),
        ("ended", set_bit::<R_ENDED>),
        ("endEmitted", set_bit::<R_END_EMITTED>),
        ("reading", set_bit::<R_READING>),
        ("constructed", set_bit::<K_CONSTRUCTED>),
        ("sync", set_bit::<R_SYNC>),
        ("needReadable", set_bit::<R_NEED_READABLE>),
        ("emittedReadable", set_bit::<R_EMITTED_READABLE>),
        ("readableListening", set_bit::<R_READABLE_LISTENING>),
        ("resumeScheduled", set_bit::<R_RESUME_SCHEDULED>),
        ("errorEmitted", set_bit::<K_ERROR_EMITTED>),
        ("emitClose", set_bit::<K_EMIT_CLOSE>),
        ("autoDestroy", set_bit::<K_AUTO_DESTROY>),
        ("destroyed", set_bit::<K_DESTROYED>),
        ("closed", set_bit::<K_CLOSED>),
        ("closeEmitted", set_bit::<K_CLOSE_EMITTED>),
        ("multiAwaitDrain", set_bit::<R_MULTI_AWAIT_DRAIN>),
        ("readingMore", set_bit::<R_READING_MORE>),
        ("dataEmitted", set_bit::<R_DATA_EMITTED>),
    ];
    for (name, set_fn) in short_pairs {
        attach_short_accessor(cx, proto_obj, parts_get, d, name, set_fn)?;
    }
    let rest_pairs: [(&str, HostFn, HostFn); 5] = [
        ("errored", get_errored, set_errored),
        ("defaultEncoding", get_r_default_enc, set_r_default_enc),
        ("decoder", get_r_decoder, set_r_decoder),
        ("encoding", get_r_encoding, set_r_encoding),
        ("flowing", get_r_flowing, set_r_flowing),
    ];
    for (name, get_fn, set_fn) in rest_pairs {
        attach_closure_accessor(cx, proto_obj, d, name, get_fn, set_fn)?;
    }
    cx.define_host_members(proto_obj, rstate_pipes_count, d.value())?;
    attach_short_accessor(cx, proto_obj, parts_get, d, "paused", set_r_paused)?;
    cx.define_host_members(proto_obj, rstate_tail, d.value())?;
    d.put(cx, StreamItem::ReadableStateClass, class.into())?;
    d.put(cx, StreamItem::ReadableStateProto, proto)?;
    Ok(())
}

/// Lazily builds `RStateLike` on first `ReadableState` / `Readable` / `Duplex` creation.
#[inline]
pub(super) fn ensure_rstate_like<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
) -> JsResult<Option<Local<'s, JsObject>>> {
    if let Some(like) = d.item(cx, StreamItem::RStateLike).as_object() {
        return Ok(Some(like));
    }
    init_rstate_like(cx, d)
}

#[cold]
#[inline(never)]
fn init_rstate_like<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
) -> JsResult<Option<Local<'s, JsObject>>> {
    let Some(proto_obj) = d.item(cx, StreamItem::ReadableStateProto).as_object() else {
        return Ok(None);
    };
    let zero = Local::int32(0);
    let null = Local::null();
    let undef = Local::undefined();
    let fields7 = [
        (d.key(cx, StreamItem::KState)?, zero),
        (d.key(cx, StreamItem::KeyHighWaterMark)?, zero),
        (d.key(cx, StreamItem::KeyBuffer)?, undef),
        (d.key(cx, StreamItem::KeyBufferIndex)?, zero),
        (d.key(cx, StreamItem::KeyLength)?, zero),
        (d.key(cx, StreamItem::KeyPipes)?, undef),
        (d.key(cx, StreamItem::KeyAwaitDrainWriters)?, null),
    ];
    let like = cx.new_template(proto_obj, &fields7);
    d.put(cx, StreamItem::RStateLike, like.into())?;
    Ok(Some(like))
}

fn get_r_decoder<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    get_slot_or_null(cx, this, args, StreamItem::KDecoderVal, R_DECODER)
}

fn set_r_decoder<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    set_truthy_slot(cx, this, args, StreamItem::KDecoderVal, R_DECODER)
}

fn get_r_encoding<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    get_slot_or_null(cx, this, args, StreamItem::KEncodingVal, R_ENCODING)
}

fn set_r_encoding<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    set_truthy_slot(cx, this, args, StreamItem::KEncodingVal, R_ENCODING)
}

fn get_r_flowing<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let bits = state_bits(cx, d, this)?;
    if (bits & R_HAS_FLOWING) != 0 {
        Ok(Local::boolean((bits & R_FLOWING) != 0))
    } else {
        Ok(Local::null())
    }
}

fn set_r_flowing<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    set_tri_bit(cx, this, args, R_HAS_FLOWING, R_FLOWING)
}

fn get_r_pipes_count<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let pipes = read_key(cx, d, this, StreamItem::KeyPipes)?;
    read_key(cx, d, pipes, StreamItem::KeyLength)
}

fn set_r_paused<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let bits = state_bits(cx, d, this)? | R_HAS_PAUSED;
    let next = if cx.to_boolean(args.get(0)) {
        bits | R_PAUSED
    } else {
        bits & !R_PAUSED
    };
    set_state_bits(cx, d, this, next)?;
    Ok(Local::undefined())
}

/// Evaluates `ReadableState` options with ZERO JS execution. Returns `Ok(None)` if any consulted
/// option could invoke JS, has an invalid `highWaterMark`, a non-default `defaultEncoding`, or a
/// truthy `encoding`.
fn try_fast_rstate_opts<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    options: Local<'s>,
    is_duplex: bool,
) -> JsResult<Option<(u32, Local<'s>)>> {
    let mut bits: u32 =
        K_EMIT_CLOSE | K_AUTO_DESTROY | K_CONSTRUCTED | R_SYNC | R_DEFAULT_UTF8_ENCODING;
    if options.is_undefined_or_null() {
        return Ok(Some((bits, get_default_hwm(cx, d, false))));
    }
    if !options.is_object() {
        return Ok(None);
    }

    let Some(om) = stored_opt(cx, d, options, StreamItem::KeyObjectMode)? else {
        return Ok(None);
    };
    if cx.to_boolean(om) {
        bits |= K_OBJECT_MODE;
    }
    if is_duplex {
        let Some(rom) = stored_opt(cx, d, options, StreamItem::KeyReadableObjectMode)? else {
            return Ok(None);
        };
        if cx.to_boolean(rom) {
            bits |= K_OBJECT_MODE;
        }
    }

    let Some(hwm_a) = stored_opt(cx, d, options, StreamItem::KeyHighWaterMark)? else {
        return Ok(None);
    };
    let hwm_raw = if !hwm_a.is_undefined_or_null() {
        hwm_a
    } else if is_duplex {
        let Some(hwm_b) = stored_opt(cx, d, options, StreamItem::KeyReadableHwm)? else {
            return Ok(None);
        };
        hwm_b
    } else {
        Local::null()
    };
    let Some(hwm) = fast_valid_hwm(cx, d, hwm_raw, (bits & K_OBJECT_MODE) != 0) else {
        return Ok(None);
    };

    let Some(ec) = stored_opt(cx, d, options, StreamItem::KeyEmitClose)? else {
        return Ok(None);
    };
    if ec.as_bool() == Some(false) {
        bits &= !K_EMIT_CLOSE;
    }
    let Some(ad) = stored_opt(cx, d, options, StreamItem::KeyAutoDestroy)? else {
        return Ok(None);
    };
    if ad.as_bool() == Some(false) {
        bits &= !K_AUTO_DESTROY;
    }
    let Some(de) = stored_opt(cx, d, options, StreamItem::KeyDefaultEncoding)? else {
        return Ok(None);
    };
    if !(de.is_undefined_or_null() || is_str_eq(cx, de, "utf8")? || is_str_eq(cx, de, "utf-8")?) {
        return Ok(None);
    }
    let Some(enc) = stored_opt(cx, d, options, StreamItem::KeyEncoding)? else {
        return Ok(None);
    };
    if cx.to_boolean(enc) {
        return Ok(None);
    }

    Ok(Some((bits, hwm)))
}

stream_old_members! {
    rstate_on_constructed = rstate_on_constructed_body;
}

fn rstate_on_constructed_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let stream = args.get(0);
    if (state_bits(cx, d, this)? & R_NEED_READABLE) != 0 {
        readable::maybe_read_more(cx, d, stream, this)?;
    }
    Ok(Local::undefined())
}

/// `new ReadableState(options, stream, isDuplex)` fast path (used directly by `Readable` and
/// `ReadableState` constructor).
pub(super) fn create_readable_state<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    options: Local<'s>,
    is_duplex: bool,
    new_target: Option<Local<'s, JsObject>>,
) -> JsResult<Local<'s>> {
    let rs_class = d.item(cx, StreamItem::ReadableStateClass);
    let target = match new_target {
        Some(nt) => nt,
        None => d.object(cx, StreamItem::ReadableStateClass)?,
    };
    let proto = ctor_proto(cx, d, target)?;
    let expected = d.item(cx, StreamItem::ReadableStateProto);
    if target.value().is_same_bits(&rs_class)
        && proto.is_same_bits(&expected)
        && let Some(like) = ensure_rstate_like(cx, d)?
        && is_template_free(cx, d, StreamItem::RStateFreeEpoch, like)
        && let Some((bits, hwm)) = try_fast_rstate_opts(cx, d, options, is_duplex)?
    {
        let zero = Local::int32(0);
        let buffer = cx.new_array().into();
        let pipes = cx.new_array().into();
        let values = [
            Local::int32(bits as i32),
            hwm,
            buffer,
            zero,
            zero,
            pipes,
            Local::null(),
        ];
        if let Some(o) = cx.new_object_from(like, &values) {
            return Ok(o.into());
        }
    }

    let has_opts = cx.to_boolean(options);
    let obj: Local<'s> = cx.new_instance(proto).into();
    init_rstate_steps(cx, d, obj, options, has_opts, is_duplex)?;
    Ok(obj)
}

/// `ReadableState(options, stream, isDuplex)` constructor / call entry.
fn readable_state_ctor<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let (options, is_duplex) = (args.get(0), cx.to_boolean(args.get(2)));

    if let Some(nt) = new_target.as_object() {
        return create_readable_state(cx, d, options, is_duplex, Some(nt));
    }

    let has_opts = cx.to_boolean(options);
    init_rstate_steps(cx, d, this, options, has_opts, is_duplex)?;
    Ok(Local::undefined())
}

/// Exact step-by-step `ReadableState` initialization on `this`.
#[inline(never)]
fn init_rstate_steps<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    options: Local<'s>,
    has_opts: bool,
    is_duplex: bool,
) -> JsResult<()> {
    let mut bits: u32 = K_EMIT_CLOSE | K_AUTO_DESTROY | K_CONSTRUCTED | R_SYNC;
    write_key(cx, d, this, StreamItem::KState, Local::int32(bits as i32))?;
    if !options.is_undefined_or_null() && truthy_key(cx, d, options, StreamItem::KeyObjectMode)? {
        bits = state_bits(cx, d, this)? | K_OBJECT_MODE;
        set_state_bits(cx, d, this, bits)?;
    }
    if is_duplex
        && !options.is_undefined_or_null()
        && truthy_key(cx, d, options, StreamItem::KeyReadableObjectMode)?
    {
        bits = state_bits(cx, d, this)? | K_OBJECT_MODE;
        set_state_bits(cx, d, this, bits)?;
    }
    let hwm = if has_opts {
        get_high_water_mark(
            cx,
            d,
            this,
            options,
            StreamItem::KeyReadableHwm,
            "readableHighWaterMark",
            is_duplex,
        )?
    } else {
        get_default_hwm(cx, d, false)
    };
    let zero = Local::int32(0);
    write_key(cx, d, this, StreamItem::KeyHighWaterMark, hwm)?;
    let buffer = cx.new_array().into();
    write_key(cx, d, this, StreamItem::KeyBuffer, buffer)?;
    write_key(cx, d, this, StreamItem::KeyBufferIndex, zero)?;
    write_key(cx, d, this, StreamItem::KeyLength, zero)?;
    let pipes = cx.new_array().into();
    write_key(cx, d, this, StreamItem::KeyPipes, pipes)?;
    if has_opts && read_key(cx, d, options, StreamItem::KeyEmitClose)?.as_bool() == Some(false) {
        let cur = state_bits(cx, d, this)? & !K_EMIT_CLOSE;
        set_state_bits(cx, d, this, cur)?;
    }
    if has_opts && read_key(cx, d, options, StreamItem::KeyAutoDestroy)?.as_bool() == Some(false) {
        let cur = state_bits(cx, d, this)? & !K_AUTO_DESTROY;
        set_state_bits(cx, d, this, cur)?;
    }
    let default_enc = if !options.is_undefined_or_null() {
        read_key(cx, d, options, StreamItem::KeyDefaultEncoding)?
    } else {
        Local::undefined()
    };
    if default_enc.is_undefined_or_null()
        || is_str_eq(cx, default_enc, "utf8")?
        || is_str_eq(cx, default_enc, "utf-8")?
    {
        let cur = state_bits(cx, d, this)? | R_DEFAULT_UTF8_ENCODING;
        set_state_bits(cx, d, this, cur)?;
    } else if buffer_is_encoding(cx, d, default_enc)? {
        write_key(cx, d, this, StreamItem::KeyDefaultEncoding, default_enc)?;
    } else {
        return Err(buffer::check::unknown_encoding(cx, default_enc));
    }
    write_key(cx, d, this, StreamItem::KeyAwaitDrainWriters, Local::null())?;
    if !options.is_undefined_or_null() && truthy_key(cx, d, options, StreamItem::KeyEncoding)? {
        set_readable_decoder(cx, d, this, options)?;
    }
    Ok(())
}

/// Constructs `new (require('node:string_decoder').StringDecoder)(enc)` lazily on demand.
#[cold]
#[inline(never)]
pub(super) fn new_string_decoder<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    enc: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = d.object(cx, StreamItem::Keep)?;
    let sd_mod = get(cx, k, "node:string_decoder")?;
    let sd_ctor = read_name(cx, sd_mod, "StringDecoder")?;
    Ok(cx.construct(sd_ctor, &[enc], sd_ctor)?.into())
}

#[cold]
#[inline(never)]
fn set_readable_decoder<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    state: Local<'s>,
    options: Local<'s>,
) -> JsResult<()> {
    let dec_enc = read_key(cx, d, options, StreamItem::KeyEncoding)?;
    let decoder = new_string_decoder(cx, d, dec_enc)?;
    cx.put(state, "decoder", decoder)?;
    let prop_enc = read_key(cx, d, options, StreamItem::KeyEncoding)?;
    write_key(cx, d, state, StreamItem::KeyEncoding, prop_enc)?;
    Ok(())
}

// ---- exported static functions -----------------------------------------------------------------

stream_old_members! {
    pub(super) host_get_default_hwm = get_default_hwm_body;
    pub(super) host_set_default_hwm = set_default_hwm_body;
}

fn get_default_hwm_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    Ok(get_default_hwm(cx, d, cx.to_boolean(args.get(0))))
}

fn set_default_hwm_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    set_default_hwm(cx, d, args.get(0), args.get(1))?;
    Ok(Local::undefined())
}

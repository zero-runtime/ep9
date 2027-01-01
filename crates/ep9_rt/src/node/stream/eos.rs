//! Port of Node.js v24.22.1 `lib/internal/streams/end-of-stream.js` (MIT: `THIRD-PARTY-LICENSE`;
//! originally ported from `mafintosh/end-of-stream`).

use ep9_vm::{Args, Cx, IntrinsicId, JsArray, JsObject, JsResult, Local, WellKnownSymbol};

use super::data::{
    K_AUTO_DESTROY, K_CLOSED, K_DESTROYED, K_EMIT_CLOSE, K_ERROR_EMITTED, K_ERRORED, R_END_EMITTED,
    R_ENDED, StreamData, StreamItem, W_ENDED, W_ENDING, W_FINISHED, W_HAS_WRITABLE, W_WRITABLE,
    call_method, closure_state, empty_object, inst_template_of, invoke_key, invoke_name, is_zero,
    make_code_error, new_abort_error, next_tick, once_wrap, read_key, read_name, read_rstate,
    read_wstate, rest_to_array, set_slot, slot, stream_old_members, throw_arg_type, truthy_key,
    truthy_name,
};
use super::readable::{r_on, r_remove_listener};
use super::state::{RF_LENGTH, RState, WState, ensure_rstate_like, ensure_wstate_like};
use super::utils::{
    is_closed_val, is_node_stream, is_readable_errored, is_readable_finished_opt,
    is_readable_node_stream, is_readable_stream, is_readable_val, is_writable_errored,
    is_writable_finished_opt, is_writable_node_stream, is_writable_stream, is_writable_val,
    will_emit_close_opt,
};
use crate::node::async_hooks::scope;
use crate::node::errors::{Code, validate};
use crate::node::events::{direct_add_listener_if_quiet, direct_remove_listener_if_quiet};

/// `isAbortableRequest(stream)` (end-of-stream.js).
fn is_abortable_request<'s>(cx: &mut Cx<'s>, stream: Local<'s>) -> JsResult<bool> {
    if !truthy_name(cx, stream, "setHeader")? {
        return Ok(false);
    }
    Ok(read_name(cx, stream, "abort")?.is_callable())
}

/// `validateAbortSignal(v, name)`: undefined or non-callable object with `'aborted' in v`.
pub(super) fn validate_abort_signal<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &str) -> JsResult<()> {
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
    // Slot 0 holds `StreamData` (read via `closure_state`).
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
    pub(super) const DISPOSABLE: u64 = 16;
    pub(super) const FAST_CLEANUP: u64 = 17;
    pub(super) const SLOTS: usize = 18;
}

/// Plain unmodified `Readable` or `Writable` snapshot (zero JS calls).
#[derive(Clone, Copy)]
pub(super) enum PlainStream<'s> {
    Readable { state: Local<'s>, bits: u32 },
    Writable { bits: u32 },
}

impl<'s> PlainStream<'s> {
    #[inline(always)]
    pub(super) fn is_readable_proto(self) -> bool {
        matches!(self, PlainStream::Readable { .. })
    }

    #[inline(always)]
    pub(super) fn bits(self) -> u32 {
        match self {
            PlainStream::Readable { bits, .. } | PlainStream::Writable { bits, .. } => bits,
        }
    }
}

/// Attaches a listener for one of `'end' | 'finish' | 'error' | 'close'` using direct
/// `EventEmitter` insertion when `plain` proves `target` is an unmodified `Readable` or `Writable`,
/// its live `on` lookup resolves to the unmodified host data property (excluding own/inherited
/// accessors or overrides installed by reentrant hooks like `process.emitWarning`), and there is
/// no `'newListener'` hook; falls back to JS `target.on(ev, fn_val)` otherwise.
#[inline(never)]
pub(super) fn fast_on_ev_key<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    target: Local<'s>,
    ev: StreamItem,
    fn_val: Local<'s>,
    plain: &mut Option<PlainStream<'s>>,
) -> JsResult<()> {
    if let Some(ps) = *plain {
        let k_on = d.key_here(cx, StreamItem::KeyOn)?;
        if let Some(target_on) = cx.kept_prop(target, k_on) {
            let ee_on_opt = if ps.is_readable_proto() {
                if cx.runs_host(target_on, r_on) {
                    let s_proto = d.item(cx, StreamItem::StreamProto);
                    cx.kept_prop(s_proto, k_on).filter(|&ee_on| {
                        d.key_here(cx, StreamItem::KeyCall).ok().is_some_and(|kc| {
                            cx.kept_prop(ee_on, kc).is_some_and(|c| {
                                cx.is_intrinsic(c, IntrinsicId::FunctionPrototypeCall)
                            })
                        })
                    })
                } else {
                    None
                }
            } else {
                Some(target_on)
            };
            if let Some(ee_on) = ee_on_opt
                && direct_add_listener_if_quiet(cx, ee_on, target, d.item(cx, ev), fn_val)?
            {
                return Ok(());
            }
        }
    }
    *plain = None;
    on_ev_key(cx, d, target, ev, fn_val)
}

#[inline(always)]
fn slot_bool(cx: &Cx<'_>, s: Local<'_, JsArray>, i: u64) -> bool {
    slot(cx, s, i).as_bool() == Some(true)
}

#[inline(never)]
fn on_ev_key<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    target: Local<'s>,
    ev: StreamItem,
    fn_val: Local<'s>,
) -> JsResult<()> {
    let ev = d.item(cx, ev);
    invoke_key(cx, d, target, StreamItem::KeyOn, "stream.on", &[ev, fn_val])?;
    Ok(())
}

#[inline(never)]
fn off_ev_key<'s>(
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

/// Checks that `Readable.prototype`, `Writable.prototype`, `Stream.prototype`,
/// `EventEmitter.prototype`, and `Object.prototype` carry no overrides that could alter `eos` or
/// `pipeline` state inspection on a plain `Readable` or `Writable`.
/// Structural/prototype/accessor/absent-property checks are cached per `prototype_changes()` epoch;
/// writable data properties (`on`, `removeListener`, `pipe`, `pause`, `resume`, `write`) are
/// ALWAYS checked live via `kept_prop` so overwriting an existing prototype method is detected
/// immediately.
#[inline(never)]
fn eos_protos_clean<'s>(cx: &mut Cx<'s>, d: StreamData<'s>) -> JsResult<bool> {
    let Some(now) = cx.prototype_changes() else {
        return Ok(false);
    };
    let Some(r_proto) = d.item(cx, StreamItem::ReadableProto).as_object() else {
        return Ok(false);
    };
    let Some(w_proto) = d.item(cx, StreamItem::WritableProto).as_object() else {
        return Ok(false);
    };
    let Some(ee_proto) = d.item(cx, StreamItem::EeProto).as_object() else {
        return Ok(false);
    };
    // Live checks on writable data properties (not invalidated by `prototype_changes()`).
    let (Some(k_on), Some(k_rm), Some(k_pipe)) = (
        cx.as_key(d.item(cx, StreamItem::KeyOn)),
        cx.as_key(d.item(cx, StreamItem::KeyRemoveListener)),
        cx.as_key(d.item(cx, StreamItem::KeyPipe)),
    ) else {
        return Ok(false);
    };
    if !cx
        .kept_prop(r_proto.into(), k_on)
        .is_some_and(|v| cx.runs_host(v, r_on))
        || !cx
            .kept_prop(r_proto.into(), k_rm)
            .is_some_and(|v| cx.runs_host(v, r_remove_listener))
        || cx.kept_prop(w_proto.into(), k_pipe).is_none()
    {
        return Ok(false);
    }
    const LIVE_CHECKS: &[(u8, StreamItem)] = &[
        (0, StreamItem::KeyPipe),
        (0, StreamItem::KeyPause),
        (0, StreamItem::KeyResume),
        (1, StreamItem::KeyWrite),
        (2, StreamItem::KeyOn),
        (2, StreamItem::KeyRemoveListener),
    ];
    let protos = [r_proto, w_proto, ee_proto];
    for &(which, item) in LIVE_CHECKS {
        let Some(&proto) = protos.get(usize::from(which)) else {
            return Ok(false);
        };
        let Some(k) = cx.as_key(d.item(cx, item)) else {
            return Ok(false);
        };
        if !cx
            .kept_prop(proto.into(), k)
            .is_some_and(|v| v.is_callable())
        {
            return Ok(false);
        }
    }
    let seen = d.item(cx, StreamItem::EosFastEpoch);
    if Local::number(f64::from(now)).is_same_bits(&seen) {
        return Ok(true);
    }
    check_eos_protos_clean(cx, d, r_proto, w_proto, ee_proto)
}

#[cold]
#[inline(never)]
fn all_reads_undefined<'s>(cx: &mut Cx<'s>, obj: Local<'s, JsObject>, names: &[&str]) -> bool {
    for &name in names {
        let key = cx.key(name);
        if !cx.reads_undefined(obj, key) {
            return false;
        }
    }
    true
}

#[cold]
#[inline(never)]
fn all_own_getters_ours<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    obj: Local<'s, JsObject>,
    names: &[&str],
) -> JsResult<bool> {
    for &name in names {
        let Some(getter) = cx.get_own_property(obj, name)?.and_then(|desc| desc.get) else {
            return Ok(false);
        };
        if !cx.closure_data(getter).is_same_bits(&d.value()) {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cold]
#[inline(never)]
fn check_eos_protos_clean<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    r_proto: Local<'s, JsObject>,
    w_proto: Local<'s, JsObject>,
    ee_proto: Local<'s, JsObject>,
) -> JsResult<bool> {
    // Materialize `RStateLike`, `WStateLike`, and `PlainInstShapes` BEFORE inspecting prototypes
    // and caching `EosFastEpoch` so every checked prototype (`Readable.prototype`,
    // `Writable.prototype`, `ReadableState.prototype`, `WritableState.prototype`) has
    // `FLAG_IS_PROTOTYPE` set and participates in `prototype_changes()` invalidation.
    if ensure_rstate_like(cx, d)?.is_none()
        || ensure_wstate_like(cx, d)?.is_none()
        || ensure_plain_inst_shapes(cx, d)?.is_none()
    {
        return Ok(false);
    }
    let Some(now) = cx.prototype_changes() else {
        return Ok(false);
    };
    let Some(s_proto) = d.item(cx, StreamItem::StreamProto).as_object() else {
        return Ok(false);
    };
    let Some(rs_proto) = d.item(cx, StreamItem::ReadableStateProto).as_object() else {
        return Ok(false);
    };
    let Some(ws_proto) = d.item(cx, StreamItem::WritableStateProto).as_object() else {
        return Ok(false);
    };
    let obj_proto = cx.intrinsic(IntrinsicId::ObjectPrototype);
    for (child, parent) in [
        (r_proto, s_proto),
        (w_proto, s_proto),
        (s_proto, ee_proto),
        (ee_proto, obj_proto),
        (rs_proto, obj_proto),
        (ws_proto, obj_proto),
    ] {
        if cx
            .get_prototype_of(child)?
            .as_object()
            .is_none_or(|p| !p.is_same_bits(&parent))
        {
            return Ok(false);
        }
    }
    for key_item in [StreamItem::KeyOn, StreamItem::KeyRemoveListener] {
        let key = d.key_here(cx, key_item)?;
        if cx.get_own_property(w_proto, key)?.is_some()
            || cx.get_own_property(s_proto, key)?.is_some()
        {
            return Ok(false);
        }
    }
    for (proto, item) in [
        (r_proto, StreamItem::KeyWritableState),
        (w_proto, StreamItem::KeyReadableState),
        (r_proto, StreamItem::KeyWrite),
        (r_proto, StreamItem::KeyWritable),
        (w_proto, StreamItem::KeyReadable),
        (rs_proto, StreamItem::KeyReadable),
    ] {
        let key = d.key_here(cx, item)?;
        if !cx.reads_undefined(proto, key) {
            return Ok(false);
        }
    }
    const BOTH_UNDEF: &[&str] = &[
        "req",
        "aborted",
        "setHeader",
        "writableErrored",
        "readableErrored",
        "_closed",
    ];
    const R_UNDEF: &[&str] = &["writableEnded", "writableFinished"];
    const OBJ_OPT_UNDEF: &[&str] = &["signal", "error"];
    if !all_reads_undefined(cx, r_proto, BOTH_UNDEF)
        || !all_reads_undefined(cx, w_proto, BOTH_UNDEF)
        || !all_reads_undefined(cx, r_proto, R_UNDEF)
        || !all_reads_undefined(cx, obj_proto, OBJ_OPT_UNDEF)
    {
        return Ok(false);
    }
    for sym_item in [
        StreamItem::KIsDestroyed,
        StreamItem::KIsReadable,
        StreamItem::KIsWritable,
    ] {
        let key = d.key_here(cx, sym_item)?;
        if !cx.reads_undefined(r_proto, key) || !cx.reads_undefined(w_proto, key) {
            return Ok(false);
        }
    }
    const R_GETTERS: &[&str] = &["closed", "destroyed", "readable"];
    const W_GETTERS: &[&str] = &[
        "closed",
        "destroyed",
        "writable",
        "writableEnded",
        "writableFinished",
    ];
    const RS_GETTERS: &[&str] = &[
        "closed",
        "destroyed",
        "errored",
        "errorEmitted",
        "emitClose",
        "autoDestroy",
        "ended",
        "endEmitted",
    ];
    const WS_GETTERS: &[&str] = &[
        "closed",
        "destroyed",
        "errored",
        "errorEmitted",
        "emitClose",
        "autoDestroy",
        "ending",
        "ended",
        "finished",
        "writable",
    ];
    if !all_own_getters_ours(cx, d, r_proto, R_GETTERS)?
        || !all_own_getters_ours(cx, d, w_proto, W_GETTERS)?
        || !all_own_getters_ours(cx, d, rs_proto, RS_GETTERS)?
        || !all_own_getters_ours(cx, d, ws_proto, WS_GETTERS)?
    {
        return Ok(false);
    }
    d.put(cx, StreamItem::EosFastEpoch, Local::number(f64::from(now)))?;
    Ok(true)
}

/// Lazily builds the 10 exact-shape templates (before and after `_eventsCount` is added) for
/// standard `Readable.from`, `new Readable({ read })`, `new Readable()`, `new Writable({ write })`,
/// and `new Writable()` instances. All templates start from `cx.new_instance(proto)` (`capacity = 8`)
/// so `count <= capacity` holds for every shape and `cx.field_of(stream, tmpl, 1)` matches in O(1)
/// without invoking proxy traps or rejecting symbol keys (`kShapeMode`, `kCapture`).
#[cold]
#[inline(never)]
fn ensure_plain_inst_shapes<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
) -> JsResult<Option<Local<'s, JsArray>>> {
    if let Some(arr) = d.item(cx, StreamItem::PlainInstShapes).as_array() {
        return Ok(Some(arr));
    }
    if !d.item(cx, StreamItem::KShapeMode).is_symbol() {
        return Ok(None);
    }
    let Some(r_proto) = d.item(cx, StreamItem::ReadableProto).as_object() else {
        return Ok(None);
    };
    let Some(w_proto) = d.item(cx, StreamItem::WritableProto).as_object() else {
        return Ok(None);
    };
    let u = Local::undefined();
    let yes = Local::boolean(true);
    let no = Local::boolean(false);
    let k_ec = cx.key("_eventsCount");
    let zero = Local::int32(0);

    let r_from_spec = [
        (StreamItem::KeyEvents, u),
        (StreamItem::KeyReadableState, u),
        (StreamItem::KShapeMode, yes),
        (StreamItem::KeyMaxListeners, u),
        (StreamItem::KCapture, no),
        (StreamItem::KeyUnderRead, u),
        (StreamItem::KeyUnderDestroy, u),
    ];
    let r_read_spec = [
        (StreamItem::KeyEvents, u),
        (StreamItem::KeyReadableState, u),
        (StreamItem::KeyUnderRead, u),
        (StreamItem::KShapeMode, yes),
        (StreamItem::KeyMaxListeners, u),
        (StreamItem::KCapture, no),
    ];
    let r_bare_spec = [
        (StreamItem::KeyEvents, u),
        (StreamItem::KeyReadableState, u),
        (StreamItem::KShapeMode, yes),
        (StreamItem::KeyMaxListeners, u),
        (StreamItem::KCapture, no),
    ];
    let w_write_spec = [
        (StreamItem::KeyEvents, u),
        (StreamItem::KeyWritableState, u),
        (StreamItem::KeyUnderWrite, u),
        (StreamItem::KShapeMode, yes),
        (StreamItem::KeyMaxListeners, u),
        (StreamItem::KCapture, no),
    ];
    let w_bare_spec = [
        (StreamItem::KeyEvents, u),
        (StreamItem::KeyWritableState, u),
        (StreamItem::KShapeMode, yes),
        (StreamItem::KeyMaxListeners, u),
        (StreamItem::KCapture, no),
    ];

    let r_from = inst_template_of(cx, d, r_proto, &r_from_spec)?;
    let r_from_ec = inst_template_of(cx, d, r_proto, &r_from_spec)?;
    cx.create_data_property_or_throw(r_from_ec, k_ec, zero)?;

    let r_read = inst_template_of(cx, d, r_proto, &r_read_spec)?;
    let r_read_ec = inst_template_of(cx, d, r_proto, &r_read_spec)?;
    cx.create_data_property_or_throw(r_read_ec, k_ec, zero)?;

    let r_bare = inst_template_of(cx, d, r_proto, &r_bare_spec)?;
    let r_bare_ec = inst_template_of(cx, d, r_proto, &r_bare_spec)?;
    cx.create_data_property_or_throw(r_bare_ec, k_ec, zero)?;

    let w_write = inst_template_of(cx, d, w_proto, &w_write_spec)?;
    let w_write_ec = inst_template_of(cx, d, w_proto, &w_write_spec)?;
    cx.create_data_property_or_throw(w_write_ec, k_ec, zero)?;

    let w_bare = inst_template_of(cx, d, w_proto, &w_bare_spec)?;
    let w_bare_ec = inst_template_of(cx, d, w_proto, &w_bare_spec)?;
    cx.create_data_property_or_throw(w_bare_ec, k_ec, zero)?;

    let arr = cx.new_record(&[
        r_from_ec.into(),
        r_from.into(),
        r_read_ec.into(),
        r_read.into(),
        r_bare_ec.into(),
        r_bare.into(),
        w_write_ec.into(),
        w_write.into(),
        w_bare_ec.into(),
        w_bare.into(),
    ]);
    d.put(cx, StreamItem::PlainInstShapes, arr.into())?;
    Ok(Some(arr))
}

/// Identifies a plain unmodified `Readable` or `Writable` instance via exact template shape
/// matching (`cx.field_of`) and exact `RState`/`WState` shape (zero JS calls, zero proxy traps,
/// zero heap allocations).
#[inline(never)]
pub(super) fn try_plain_stream_info<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
) -> JsResult<Option<PlainStream<'s>>> {
    if !stream.is_object() || !eos_protos_clean(cx, d)? {
        return Ok(None);
    }
    let Some(shapes) = ensure_plain_inst_shapes(cx, d)? else {
        return Ok(None);
    };
    // Slot 1 holds `_readableState` for indices 0..6 and `_writableState` for indices 6..10.
    for idx in 0..6u64 {
        if let Some(like) = slot(cx, shapes, idx).as_object()
            && let Some(state_val) = cx.field_of(stream, like, 1)
        {
            let Some(bits) = RState::exact_bits(cx, d, state_val) else {
                return Ok(None);
            };
            return Ok(Some(PlainStream::Readable {
                state: state_val,
                bits,
            }));
        }
    }
    for idx in 6..10u64 {
        if let Some(like) = slot(cx, shapes, idx).as_object()
            && let Some(state_val) = cx.field_of(stream, like, 1)
        {
            let Some(bits) = WState::exact_bits(cx, d, state_val) else {
                return Ok(None);
            };
            return Ok(Some(PlainStream::Writable { bits }));
        }
    }
    Ok(None)
}

/// Fast-path summary of a plain unmodified `Readable` or `Writable` for `eos`.
struct FastEosInfo<'s> {
    plain: PlainStream<'s>,
    readable: bool,
    writable: bool,
    will_close: bool,
    w_finished: bool,
    r_finished: bool,
    has_w_state: bool,
}

/// Attempts a zero-JS-call inspection of a plain `Readable` or `Writable` that is still live
/// (not closed, not errored, not already finished). Returns `None` if anything is non-standard
/// or already finished so the exact step-by-step path runs instead.
#[inline(never)]
fn try_fast_eos_live<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    opt_r: Local<'s>,
    opt_w: Local<'s>,
    precomputed: Option<PlainStream<'s>>,
) -> JsResult<Option<FastEosInfo<'s>>> {
    let plain = match precomputed {
        Some(p) => p,
        None => match try_plain_stream_info(cx, d, stream)? {
            Some(p) => p,
            None => return Ok(None),
        },
    };
    match plain {
        PlainStream::Readable {
            state: state_val,
            bits,
        } => {
            if (bits & (K_CLOSED | K_DESTROYED | K_ERROR_EMITTED | K_ERRORED | R_END_EMITTED)) != 0
            {
                return Ok(None);
            }
            let r_like = match d.item(cx, StreamItem::RStateLike).as_object() {
                Some(l) => l,
                None => return Ok(None),
            };
            let r_len_zero = cx
                .field_of(state_val, r_like, RF_LENGTH)
                .is_some_and(is_zero);
            let r_finished = (bits & R_ENDED) != 0 && r_len_zero;
            let readable_val = if !opt_r.is_undefined_or_null() {
                opt_r
            } else {
                Local::boolean(true)
            };
            let writable_val = if !opt_w.is_undefined_or_null() {
                opt_w
            } else {
                Local::boolean(false)
            };
            let readable = cx.to_boolean(readable_val);
            let writable = cx.to_boolean(writable_val);
            let will_close = (bits & K_AUTO_DESTROY) != 0
                && (bits & K_EMIT_CLOSE) != 0
                && readable_val.as_bool() == Some(true)
                && writable_val.as_bool() == Some(false);
            let k_readable = d.key_here(cx, StreamItem::KeyReadable)?;
            if state_val
                .as_object()
                .is_none_or(|o| !cx.reads_undefined(o, k_readable))
            {
                return Ok(None);
            }
            if !readable || (!writable && r_finished) {
                return Ok(None);
            }
            Ok(Some(FastEosInfo {
                plain,
                readable,
                writable,
                will_close,
                w_finished: false,
                r_finished,
                has_w_state: false,
            }))
        }
        PlainStream::Writable { bits } => {
            if (bits
                & (K_CLOSED
                    | K_DESTROYED
                    | K_ERROR_EMITTED
                    | K_ERRORED
                    | W_ENDING
                    | W_ENDED
                    | W_FINISHED))
                != 0
                || (bits & (W_HAS_WRITABLE | W_WRITABLE)) == W_HAS_WRITABLE
            {
                return Ok(None);
            }
            let readable_val = if !opt_r.is_undefined_or_null() {
                opt_r
            } else {
                Local::boolean(false)
            };
            let writable_val = if !opt_w.is_undefined_or_null() {
                opt_w
            } else {
                Local::boolean(true)
            };
            let readable = cx.to_boolean(readable_val);
            let writable = cx.to_boolean(writable_val);
            let will_close = (bits & K_AUTO_DESTROY) != 0
                && (bits & K_EMIT_CLOSE) != 0
                && readable_val.as_bool() == Some(false)
                && writable_val.as_bool() == Some(true);
            if !writable {
                return Ok(None);
            }
            Ok(Some(FastEosInfo {
                plain,
                readable,
                writable,
                will_close,
                w_finished: false,
                r_finished: false,
                has_w_state: true,
            }))
        }
    }
}

/// Internal `eos(stream, { readable, writable }, callback)` for `pipeline.rs`, avoiding options
/// object allocation and redundant validation when `signal` is absent and `error` is default `true`.
/// When `need_cleanup` is `false` and `cleanup_on_mutate` is `true` (last stage in `pipe_streams`),
/// cleanup closure allocation is skipped while `stream` remains an unmodified plain `Writable`,
/// and materialized automatically if a listener hook mutates `stream` during registration.
#[allow(clippy::too_many_arguments)]
pub(super) fn eos_internal<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    readable: Option<bool>,
    writable: Option<bool>,
    callback: Local<'s>,
    need_cleanup: bool,
    cleanup_on_mutate: bool,
    plain: &mut Option<PlainStream<'s>>,
) -> JsResult<Local<'s>> {
    let opt_r = readable.map_or(Local::undefined(), Local::boolean);
    let opt_w = writable.map_or(Local::undefined(), Local::boolean);
    if let Some(fast) = try_fast_eos_live(cx, d, stream, opt_r, opt_w, *plain)? {
        let mut live_plain = Some(fast.plain);
        let cleanup = attach_eos_listeners(
            cx,
            d,
            stream,
            callback,
            fast.readable,
            fast.writable,
            fast.will_close,
            fast.w_finished,
            fast.r_finished,
            fast.has_w_state,
            false,
            None,
            need_cleanup,
            cleanup_on_mutate,
            &mut live_plain,
        )?;
        *plain = live_plain;
        return Ok(cleanup);
    }
    *plain = None;
    eos_internal_slow(cx, d, stream, readable, writable, callback)
}

#[cold]
#[inline(never)]
fn eos_internal_slow<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    readable: Option<bool>,
    writable: Option<bool>,
    callback: Local<'s>,
) -> JsResult<Local<'s>> {
    let opts = cx.new_object();
    if let Some(r) = readable {
        let k = d.key_here(cx, StreamItem::KeyReadable)?;
        cx.create_data_property_or_throw(opts, k, Local::boolean(r))?;
    }
    if let Some(w) = writable {
        let k = d.key_here(cx, StreamItem::KeyWritable)?;
        cx.create_data_property_or_throw(opts, k, Local::boolean(w))?;
    }
    eos_call(cx, d, stream, opts.into(), callback, false)
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn attach_eos_listeners<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    callback: Local<'s>,
    readable: bool,
    writable: bool,
    will_close: bool,
    writable_finished: bool,
    readable_finished: bool,
    has_w_state: bool,
    abortable_req: bool,
    options: Option<Local<'s>>,
    need_cleanup: bool,
    cleanup_on_mutate: bool,
    plain: &mut Option<PlainStream<'s>>,
) -> JsResult<Local<'s>> {
    // (the callback sees the async context of this call, and not the one of the event)
    let callback = scope::bind(cx, "STREAM_END_OF_STREAM", callback)?;
    let nop = d.item(cx, StreamItem::NopFn);
    let u = Local::undefined();
    let legacy_writable = !abortable_req && writable && !has_w_state;
    let state = cx.new_record(&[
        d.value(),
        stream,
        callback,
        Local::boolean(readable),
        Local::boolean(writable),
        Local::boolean(will_close),
        Local::boolean(writable_finished),
        Local::boolean(readable_finished),
        u,
        u,
        u,
        u,
        u,
        u,
        u,
        u,
        u,
        Local::boolean(!abortable_req && !legacy_writable),
    ]);
    debug_assert_eq!(st::SLOTS, 18);

    let on_legacy: Local<'s> = if legacy_writable {
        cx.new_builtin_closure(eos_on_legacy_finish, "", 0, state)
            .into()
    } else {
        nop
    };
    let on_finish: Local<'s> = cx.new_builtin_closure(eos_on_finish, "", 0, state).into();
    let on_end: Local<'s> = cx.new_builtin_closure(eos_on_end, "", 0, state).into();
    let on_error: Local<'s> = cx.new_builtin_closure(eos_on_error, "", 1, state).into();
    let on_close: Local<'s> = cx.new_builtin_closure(eos_on_close, "", 0, state).into();
    let on_request: Local<'s> = if abortable_req {
        cx.new_builtin_closure(eos_on_request, "", 0, state).into()
    } else {
        nop
    };
    let mut cleanup: Local<'s> = if need_cleanup {
        cx.new_builtin_closure(eos_cleanup, "", 0, state).into()
    } else {
        nop
    };

    let mut slots_saved = false;
    if need_cleanup || options.is_some() {
        set_slot(cx, state, st::ON_LEGACY_FINISH, on_legacy)?;
        set_slot(cx, state, st::ON_FINISH, on_finish)?;
        set_slot(cx, state, st::ON_END, on_end)?;
        set_slot(cx, state, st::ON_ERROR, on_error)?;
        set_slot(cx, state, st::ON_CLOSE, on_close)?;
        set_slot(cx, state, st::ON_REQUEST, on_request)?;
        set_slot(cx, state, st::CLEANUP, cleanup)?;
        slots_saved = true;
    }

    if abortable_req {
        on_ev(cx, d, stream, "complete", on_finish)?;
        if !will_close {
            on_ev(cx, d, stream, "abort", on_close)?;
        }
        if truthy_name(cx, stream, "req")? {
            let req = read_name(cx, stream, "req")?;
            on_ev_key(cx, d, req, StreamItem::KeyFinish, on_finish)?;
        } else {
            on_ev(cx, d, stream, "request", on_request)?;
        }
    } else if legacy_writable {
        on_ev_key(cx, d, stream, StreamItem::KeyEnd, on_legacy)?;
        on_ev_key(cx, d, stream, StreamItem::KeyClose, on_legacy)?;
    }

    // Read `stream.aborted` after legacy/request listeners so a `newListener` hook setting
    // `stream.aborted = false` during registration is observed (matches `end-of-stream.js`).
    if !will_close && options.is_some() && read_name(cx, stream, "aborted")?.as_bool().is_some() {
        set_slot(cx, state, st::FAST_CLEANUP, Local::boolean(false))?;
        on_ev(cx, d, stream, "aborted", on_close)?;
    }

    fast_on_ev_key(cx, d, stream, StreamItem::KeyEnd, on_end, plain)?;
    fast_on_ev_key(cx, d, stream, StreamItem::KeyFinish, on_finish, plain)?;
    // Read `options.error` after `end`/`finish` registration to match Node `end-of-stream.js`.
    let listen_error = match options {
        None => true,
        Some(opts) => read_key(cx, d, opts, StreamItem::KeyError)?.as_bool() != Some(false),
    };
    if listen_error {
        fast_on_ev_key(cx, d, stream, StreamItem::KeyError, on_error, plain)?;
    }
    fast_on_ev_key(cx, d, stream, StreamItem::KeyClose, on_close, plain)?;

    // Read `options.signal` after `close` registration to match Node `end-of-stream.js`.
    if let Some(opts) = options {
        let opt_sig = read_name(cx, opts, "signal")?;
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
            set_slot(cx, state, st::DISPOSABLE, disposable)?;
        }
    }

    // If the caller skipped cleanup on a plain Writable but a listener/warning hook mutated
    // `stream` during registration, materialize the cleanup closure now.
    if !need_cleanup && cleanup_on_mutate {
        let still_plain_w = plain.is_some()
            && matches!(
                try_plain_stream_info(cx, d, stream)?,
                Some(PlainStream::Writable { .. })
            );
        if !still_plain_w {
            *plain = None;
            cleanup = cx.new_builtin_closure(eos_cleanup, "", 0, state).into();
            if !slots_saved {
                set_slot(cx, state, st::ON_LEGACY_FINISH, on_legacy)?;
                set_slot(cx, state, st::ON_FINISH, on_finish)?;
                set_slot(cx, state, st::ON_END, on_end)?;
                set_slot(cx, state, st::ON_ERROR, on_error)?;
                set_slot(cx, state, st::ON_CLOSE, on_close)?;
                set_slot(cx, state, st::ON_REQUEST, on_request)?;
            }
            set_slot(cx, state, st::CLEANUP, cleanup)?;
        }
    }

    Ok(cleanup)
}

/// `eos(stream, options, callback)` (`Stream.finished`, end-of-stream.js).
#[inline(never)]
pub(super) fn eos_call<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    mut options: Local<'s>,
    mut callback: Local<'s>,
    two_args: bool,
) -> JsResult<Local<'s>> {
    let opts_empty = two_args || options.is_undefined_or_null();
    if two_args {
        callback = options;
        options = empty_object(cx, d)?;
    } else if options.is_undefined_or_null() {
        options = empty_object(cx, d)?;
    } else {
        validate::object(cx, options, "options".into(), 0)?;
    }
    validate::function(cx, callback, "callback".into())?;
    if opts_empty
        && let Some(fast) =
            try_fast_eos_live(cx, d, stream, Local::undefined(), Local::undefined(), None)?
    {
        let mut live_plain = Some(fast.plain);
        return attach_eos_listeners(
            cx,
            d,
            stream,
            callback,
            fast.readable,
            fast.writable,
            fast.will_close,
            fast.w_finished,
            fast.r_finished,
            fast.has_w_state,
            false,
            None,
            true,
            false,
            &mut live_plain,
        );
    }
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

    let w_state = read_wstate(cx, d, stream)?;
    let r_state = read_rstate(cx, d, stream)?;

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
        let callback = scope::bind(cx, "STREAM_END_OF_STREAM", callback)?;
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
        let callback = scope::bind(cx, "STREAM_END_OF_STREAM", callback)?;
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

    let abortable_req = is_abortable_request(cx, stream)?;
    let mut no_plain = None;
    attach_eos_listeners(
        cx,
        d,
        stream,
        callback,
        readable,
        writable,
        will_close,
        writable_finished,
        readable_finished,
        cx.to_boolean(w_state),
        abortable_req,
        Some(options),
        true,
        false,
        &mut no_plain,
    )
}

fn eos_immediate_cleanup<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some((s, d)) = closure_state(cx, &args)? else {
        return Ok(Local::undefined());
    };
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
    let Some((s, d)) = closure_state(cx, &args)? else {
        return Ok(Local::undefined());
    };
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
    let Some((s, d)) = closure_state(cx, &args)? else {
        return Ok(Local::undefined());
    };
    eos_on_finish_steps(cx, d, s)?;
    Ok(Local::undefined())
}

/// Invokes the `eos` callback at most once, disposing any `AbortSignal` listener first.
#[inline]
fn eos_fire_cb<'s>(cx: &mut Cx<'s>, s: Local<'s, JsArray>, err: Option<Local<'s>>) -> JsResult<()> {
    let cb = slot(cx, s, st::CB);
    if !cb.is_callable() {
        return Ok(());
    }
    set_slot(cx, s, st::CB, Local::undefined())?;
    let disp = slot(cx, s, st::DISPOSABLE);
    if !disp.is_undefined() {
        set_slot(cx, s, st::DISPOSABLE, Local::undefined())?;
        let dispose_sym = cx.well_known_symbol(WellKnownSymbol::DISPOSE);
        let dispose_fn = cx.get_v(disp, dispose_sym)?;
        call_method(cx, dispose_fn, disp, "disposable[Symbol.dispose]", &[])?;
    }
    let stream = slot(cx, s, st::STREAM);
    match err {
        None => {
            cx.call(cb, stream, &[])?;
        }
        Some(e) => {
            cx.call(cb, stream, &[e])?;
        }
    }
    Ok(())
}

fn eos_on_finish_steps<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    s: Local<'s, JsArray>,
) -> JsResult<()> {
    set_slot(cx, s, st::W_FINISHED, Local::boolean(true))?;
    let stream = slot(cx, s, st::STREAM);
    let plain = try_plain_stream_info(cx, d, stream)?;
    let destroyed = match plain {
        Some(ps) => (ps.bits() & K_DESTROYED) != 0,
        None => truthy_key(cx, d, stream, StreamItem::KeyDestroyed)?,
    };
    if destroyed {
        set_slot(cx, s, st::WILL_CLOSE, Local::boolean(false))?;
    }
    let will_close = slot_bool(cx, s, st::WILL_CLOSE);
    let readable = slot_bool(cx, s, st::READABLE);
    if will_close {
        let is_stream_r = match plain {
            Some(PlainStream::Writable { .. }) => false,
            _ => truthy_key(cx, d, stream, StreamItem::KeyReadable)?,
        };
        if !is_stream_r || readable {
            return Ok(());
        }
    }
    if !readable || slot_bool(cx, s, st::R_FINISHED) {
        eos_fire_cb(cx, s, None)?;
    }
    Ok(())
}

fn eos_on_end<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some((s, d)) = closure_state(cx, &args)? else {
        return Ok(Local::undefined());
    };
    set_slot(cx, s, st::R_FINISHED, Local::boolean(true))?;
    let stream = slot(cx, s, st::STREAM);
    let plain = try_plain_stream_info(cx, d, stream)?;
    let destroyed = match plain {
        Some(ps) => (ps.bits() & K_DESTROYED) != 0,
        None => truthy_key(cx, d, stream, StreamItem::KeyDestroyed)?,
    };
    if destroyed {
        set_slot(cx, s, st::WILL_CLOSE, Local::boolean(false))?;
    }
    let will_close = slot_bool(cx, s, st::WILL_CLOSE);
    let writable = slot_bool(cx, s, st::WRITABLE);
    if will_close {
        let is_stream_w = match plain {
            Some(PlainStream::Readable { .. }) => false,
            _ => truthy_key(cx, d, stream, StreamItem::KeyWritable)?,
        };
        if !is_stream_w || writable {
            return Ok(Local::undefined());
        }
    }
    if !writable || slot_bool(cx, s, st::W_FINISHED) {
        eos_fire_cb(cx, s, None)?;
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
    eos_fire_cb(cx, s, Some(args.get(0)))?;
    Ok(Local::undefined())
}

fn eos_on_close<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some((s, d)) = closure_state(cx, &args)? else {
        return Ok(Local::undefined());
    };
    let stream = slot(cx, s, st::STREAM);
    let readable = slot_bool(cx, s, st::READABLE);
    let r_finished = slot_bool(cx, s, st::R_FINISHED);
    let writable = slot_bool(cx, s, st::WRITABLE);
    let w_finished = slot_bool(cx, s, st::W_FINISHED);
    if let Some(ps) = try_plain_stream_info(cx, d, stream)?
        && (ps.bits() & K_ERRORED) == 0
        && ((matches!(ps, PlainStream::Readable { .. }) && (!readable || r_finished) && !writable)
            || (matches!(ps, PlainStream::Writable { .. })
                && (!writable || w_finished)
                && !readable))
    {
        eos_fire_cb(cx, s, None)?;
        return Ok(Local::undefined());
    }
    let err = get_eos_on_close_error(cx, d, stream, readable, r_finished, writable, w_finished)?;
    if err.is_null() {
        eos_fire_cb(cx, s, None)?;
    } else {
        eos_fire_cb(cx, s, Some(err))?;
    }
    Ok(Local::undefined())
}

fn eos_on_request<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some((s, d)) = closure_state(cx, &args)? else {
        return Ok(Local::undefined());
    };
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
    let Some((s, d)) = closure_state(cx, &args)? else {
        return Ok(Local::undefined());
    };
    eos_cleanup_steps(cx, d, s)?;
    Ok(Local::undefined())
}

fn eos_cleanup_steps<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    s: Local<'s, JsArray>,
) -> JsResult<()> {
    set_slot(cx, s, st::CB, Local::undefined())?;
    let stream = slot(cx, s, st::STREAM);
    let on_close = slot(cx, s, st::ON_CLOSE);
    let on_finish = slot(cx, s, st::ON_FINISH);
    let on_request = slot(cx, s, st::ON_REQUEST);
    let on_legacy = slot(cx, s, st::ON_LEGACY_FINISH);
    let on_end = slot(cx, s, st::ON_END);
    let on_error = slot(cx, s, st::ON_ERROR);

    // Fast path on plain unmodified `Readable`/`Writable` when registration installed ONLY the
    // standard 4 listeners (no legacy/http/aborted listeners) and no `'removeListener'` hook.
    if slot_bool(cx, s, st::FAST_CLEANUP)
        && let Some(ps) = try_plain_stream_info(cx, d, stream)?
        && let Some(ee_proto) = d.item(cx, StreamItem::EeProto).as_object()
    {
        let k_rm = d.key_here(cx, StreamItem::KeyRemoveListener)?;
        if let Some(ee_rm) = cx.kept_prop(ee_proto.into(), k_rm) {
            let call_ok = if ps.is_readable_proto() {
                let k_call = d.key_here(cx, StreamItem::KeyCall)?;
                cx.kept_prop(ee_rm, k_call)
                    .is_some_and(|c| cx.is_intrinsic(c, IntrinsicId::FunctionPrototypeCall))
            } else {
                true
            };
            if call_ok {
                let ev_fin = d.item(cx, StreamItem::KeyFinish);
                let ev_end = d.item(cx, StreamItem::KeyEnd);
                let ev_err = d.item(cx, StreamItem::KeyError);
                let ev_cls = d.item(cx, StreamItem::KeyClose);
                if direct_remove_listener_if_quiet(cx, ee_rm, stream, ev_fin, on_finish)?
                    && direct_remove_listener_if_quiet(cx, ee_rm, stream, ev_end, on_end)?
                    && direct_remove_listener_if_quiet(cx, ee_rm, stream, ev_err, on_error)?
                    && direct_remove_listener_if_quiet(cx, ee_rm, stream, ev_cls, on_close)?
                {
                    return Ok(());
                }
            }
        }
    }

    off_ev(cx, d, stream, "aborted", on_close)?;
    off_ev(cx, d, stream, "complete", on_finish)?;
    off_ev(cx, d, stream, "abort", on_close)?;
    off_ev(cx, d, stream, "request", on_request)?;
    let req = read_name(cx, stream, "req")?;
    if cx.to_boolean(req) {
        off_ev_key(cx, d, req, StreamItem::KeyFinish, on_finish)?;
    }
    off_ev_key(cx, d, stream, StreamItem::KeyEnd, on_legacy)?;
    off_ev_key(cx, d, stream, StreamItem::KeyClose, on_legacy)?;
    off_ev_key(cx, d, stream, StreamItem::KeyFinish, on_finish)?;
    off_ev_key(cx, d, stream, StreamItem::KeyEnd, on_end)?;
    off_ev_key(cx, d, stream, StreamItem::KeyError, on_error)?;
    off_ev_key(cx, d, stream, StreamItem::KeyClose, on_close)?;
    Ok(())
}

fn eos_abort<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some((s, d)) = closure_state(cx, &args)? else {
        return Ok(Local::undefined());
    };
    let cb = slot(cx, s, st::CB);
    let disp = slot(cx, s, st::DISPOSABLE);
    eos_cleanup_steps(cx, d, s)?;
    if !cb.is_callable() {
        return Ok(Local::undefined());
    }
    let stream = slot(cx, s, st::STREAM);
    let signal = slot(cx, s, st::SIGNAL);
    let reason = read_name(cx, signal, "reason")?;
    let err = new_abort_error(cx, d, Some(reason))?;
    if !disp.is_undefined() {
        set_slot(cx, s, st::DISPOSABLE, Local::undefined())?;
        let dispose_sym = cx.well_known_symbol(WellKnownSymbol::DISPOSE);
        let dispose_fn = cx.get_v(disp, dispose_sym)?;
        call_method(cx, dispose_fn, disp, "disposable[Symbol.dispose]", &[])?;
    }
    cx.call(cb, stream, &[err])?;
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
    let callback = scope::bind(cx, "STREAM_END_OF_STREAM", callback)?;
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
    let Some((s, d)) = closure_state(cx, &args)? else {
        return Ok(Local::undefined());
    };
    set_slot(cx, s, 3, Local::boolean(true))?;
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
    let Some((s, d)) = closure_state(cx, &args)? else {
        return Ok(Local::undefined());
    };
    if slot_bool(cx, s, 3) {
        return Ok(Local::undefined());
    }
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

//! `node:timers/promises` (a port of Node.js v24.22.1 `lib/timers/promises.js`, MIT:
//! `THIRD-PARTY-LICENSE`, "Node.js").
//!
//! ```text
//!  timers.promises        ─► lazy 4-accessor shell (`make_promises`) so `import "node:timers"`
//!                            pays no setup cost until a member is read or `node:timers/promises`
//!                            is loaded
//!  setTimeout / setImmediate / scheduler.{wait, yield}
//!                         ─► Rust F1 answer promises scheduled directly in `node/timers.rs`
//!                            (zero `Timeout` / `Immediate` object allocation)
//!  setInterval            ─► lazy strict-TS `lib/timers_interval.ts` (`async function*`, R2)
//!                            loaded via `run_lib_ts` when the module settles
//! ```
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{
    Args, Cx, HostFn, HostTable, IntrinsicId, JsArray, JsKey, JsObject, JsResult, Local, PropAttrs,
    PropertyDescriptor, Throw,
};

use super::errors::{self, Code, Word, validate};
use super::{abort, event_target, get, k_of, run_lib_ts, timers};
use crate::keep;

/// The `K.mods` key of the lazy `timers.promises` record. Not a module id.
pub(super) const TIMERS_PROMISES: &str = "ep9:timers/promises";

const FILE: &str = "node:timers/promises";
const TIMERS_INTERVAL_TS: &str = include_str!("lib/timers_interval.ts");

/// Slots of the lazy `timers.promises` record (`K`, the exported object, the settled exports).
const REC_KEEP: u64 = 0;
const REC_OBJECT: u64 = 1;
const REC_MADE: u64 = 2;

/// Slots of the internal `TimersPromisesData` closure record shared by `setTimeout`,
/// `setImmediate`, `Scheduler`, and the `timers_interval.ts` host helpers.
#[derive(Clone, Copy)]
#[repr(u8)]
enum Tp {
    Keep,
    KScheduler,
    KEmptyObject,
    KResistStopPropagation,
    KeySignal,
    KeyRef,
    KeyAborted,
    KeyReason,
    KeyAbort,
    KeyAddEventListener,
    KeyRemoveEventListener,
    KeyOnce,
    AbortErrorCtor,
    Len,
}

const TP_LEN: usize = Tp::Len as usize;

/// The 4 exports of `node:timers/promises` in exact Node.js v24.22.1 own-key order.
const PROMISES: [(&str, HostFn, HostFn); 4] = [
    ("setTimeout", promises_get::<0>, promises_set::<0>),
    ("setImmediate", promises_get::<1>, promises_set::<1>),
    ("setInterval", promises_get::<2>, promises_set::<2>),
    ("scheduler", promises_get::<3>, promises_set::<3>),
];

/// Makes the lazy `timers.promises` record: the object has 4 accessor pairs until first use.
pub(super) fn make_promises<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let object = cx.new_object();
    let record = cx.new_record(&[k.into(), object.into(), Local::undefined()]);
    for (name, get_fn, set_fn) in PROMISES {
        let get_c = cx.new_builtin_closure(get_fn, "get", 0, record);
        let set_c = cx.new_builtin_closure(set_fn, "set", 1, record);
        cx.define_property_or_throw(
            object,
            name,
            PropertyDescriptor {
                value: None,
                get: Some(get_c.into()),
                set: Some(set_c.into()),
                writable: None,
                enumerable: Some(true),
                configurable: Some(true),
            },
        )?;
    }
    Ok(record.into())
}

/// The getter of `timers.promises`: returns the object, still with its accessors if untouched.
pub(super) fn timers_get_promises<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = k_of(cx, &args)?;
    let record = get(cx, k, TIMERS_PROMISES)?;
    Ok(promises_object(cx, record)?.into())
}

/// The exports of `node:timers/promises`: the same object, settled into 4 data properties.
pub(super) fn timers_promises<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let record = get(cx, k, TIMERS_PROMISES)?;
    settle_promises(cx, record)?;
    Ok(promises_object(cx, record)?.into())
}

fn broken(cx: &mut Cx<'_>) -> Throw {
    cx.throw_type_error("ep9_rt: a record of the keep table is broken")
}

#[inline]
fn slot_get<'s>(cx: &mut Cx<'s>, arr: Local<'s, JsArray>, i: u64) -> JsResult<Local<'s>> {
    match cx.dense_element(arr, i) {
        Some(v) => Ok(v),
        None => cx.get_index(arr, i),
    }
}

#[inline]
fn slot_set<'s>(cx: &mut Cx<'s>, arr: Local<'s, JsArray>, i: u64, v: Local<'s>) -> JsResult<()> {
    if cx.set_dense_item(arr, i, v) {
        return Ok(());
    }
    cx.create_data_property_index_or_throw(arr, i, v)
}

#[inline]
fn tp_data<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<Local<'s, JsArray>> {
    match cx.closure_data(args.callee()).as_array() {
        Some(a) => Ok(a),
        None => Err(broken(cx)),
    }
}

#[inline]
fn tp_item<'s>(cx: &mut Cx<'s>, data: Local<'s, JsArray>, item: Tp) -> JsResult<Local<'s>> {
    slot_get(cx, data, item as u64)
}

#[inline]
fn tp_key<'s>(cx: &mut Cx<'s>, data: Local<'s, JsArray>, item: Tp) -> JsResult<Local<'s, JsKey>> {
    let v = tp_item(cx, data, item)?;
    match cx.as_key(v) {
        Some(k) => Ok(k),
        None => Err(broken(cx)),
    }
}

#[inline]
fn tp_keep<'s>(cx: &mut Cx<'s>, data: Local<'s, JsArray>) -> JsResult<Local<'s, JsObject>> {
    match tp_item(cx, data, Tp::Keep)?.as_object() {
        Some(k) => Ok(k),
        None => Err(broken(cx)),
    }
}

fn promises_object<'s>(cx: &mut Cx<'s>, record: Local<'s>) -> JsResult<Local<'s, JsObject>> {
    if let Some(r) = record.as_object()
        && let Some(o) = cx.get_index(r, REC_OBJECT)?.as_object()
    {
        return Ok(o);
    }
    Err(broken(cx))
}

fn is_ours<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    name: &str,
    record: Local<'s, JsObject>,
) -> JsResult<bool> {
    let getter = cx.get_own_property(o, name)?.and_then(|d| d.get);
    Ok(getter.is_some_and(|f| cx.closure_data(f).is_same_bits(&record)))
}

fn is_accessor<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>, name: &str) -> JsResult<bool> {
    Ok(cx
        .get_own_property(o, name)?
        .is_some_and(|d| d.is_accessor()))
}

fn promises_get<'s, const I: usize>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let made = settle_promises(cx, record)?;
    match PROMISES.get(I) {
        Some((name, _, _)) => cx.get(made, *name),
        None => Ok(Local::undefined()),
    }
}

fn promises_set<'s, const I: usize>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    settle_promises(cx, record)?;
    let object = promises_object(cx, record)?;
    if let Some((name, _, _)) = PROMISES.get(I)
        && let Some(o) = this.as_object()
        && !is_accessor(cx, object, name)?
    {
        cx.set(o, *name, args.get(0), false)?;
    }
    Ok(Local::undefined())
}

// ---- HostTables & lazy module settlement -------------------------------------------------------

#[cold]
fn scheduler_class(t: &mut HostTable) {
    t.file(FILE);
    t.class("Scheduler", 0, new_scheduler_class);
    t.method("yield", 0, scheduler_yield);
    t.method("wait", 2, scheduler_wait);
}

#[cold]
fn timers_promises_table(t: &mut HostTable) {
    t.file(FILE);
    let all = PropAttrs::ALL;
    t.method("setTimeout", 2, host_set_timeout)
        .attrs(all)
        .constructs();
    t.method("setImmediate", 1, host_set_immediate)
        .attrs(all)
        .constructs();
}

#[cold]
fn interval_host_table(t: &mut HostTable) {
    t.file(FILE);
    let all = PropAttrs::ALL;
    t.item("kEmptyObject", Tp::KEmptyObject as u32).attrs(all);
    t.method("validateNumber", 2, host_validate_number)
        .attrs(all);
    t.method("validateObject", 2, host_validate_object)
        .attrs(all);
    t.method("validateAbortSignal", 2, host_validate_abort_signal)
        .attrs(all);
    t.method("validateBoolean", 2, host_validate_boolean)
        .attrs(all);
    t.method("abortError", 1, host_abort_error).attrs(all);
    t.method("addAbort", 2, host_add_abort_once).attrs(all);
}

#[cold]
fn init_tp_data<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s, JsArray>> {
    let mut items = [Local::undefined(); TP_LEN];
    let mut set = |at: Tp, v: Local<'s>| {
        if let Some(s) = items.get_mut(at as usize) {
            *s = v;
        }
    };
    set(Tp::Keep, k.into());
    let sym_name = cx.new_string("kScheduler")?;
    set(Tp::KScheduler, cx.new_symbol(sym_name)?.into());
    let empty = cx.new_object_with_proto(Local::null());
    cx.prevent_extensions(empty)?;
    set(Tp::KEmptyObject, empty.into());

    for (at, name) in [
        (Tp::KeySignal, "signal"),
        (Tp::KeyRef, "ref"),
        (Tp::KeyAborted, "aborted"),
        (Tp::KeyReason, "reason"),
        (Tp::KeyAbort, "abort"),
        (Tp::KeyAddEventListener, "addEventListener"),
        (Tp::KeyRemoveEventListener, "removeEventListener"),
        (Tp::KeyOnce, "once"),
    ] {
        set(at, cx.key(name).into());
    }
    Ok(cx.new_record(&items))
}

#[cold]
fn settle_promises<'s>(cx: &mut Cx<'s>, record: Local<'s>) -> JsResult<Local<'s, JsObject>> {
    let object = promises_object(cx, record)?;
    let Some(record) = record.as_object() else {
        return Err(broken(cx));
    };
    if let Some(made) = cx.get_index(record, REC_MADE)?.as_object() {
        return Ok(made);
    }
    let Some(k) = cx.get_index(record, REC_KEEP)?.as_object() else {
        return Err(broken(cx));
    };
    let data = init_tp_data(cx, k)?;

    // Build `{ setTimeout, setImmediate }` from HostTable.
    let made = cx.new_object();
    cx.define_host_members(made, timers_promises_table, data)?;

    let timers_rec = keep::timers(cx, k)?;
    let start_int = cx.new_builtin_closure(timers::set_interval, "setInterval", 2, timers_rec);
    let clear_int = cx.new_builtin_closure(timers::clear_timeout, "clearInterval", 1, timers_rec);
    let unref_fn = cx.new_builtin_closure(abort::host_unref, "unref", 1, k);
    let timers = [start_int.into(), clear_int.into(), unref_fn.into()];
    let set_interval_fn = interval_generator(cx, data, timers)?;
    cx.create_data_property_or_throw(made, "setInterval", set_interval_fn)?;

    // Build `Scheduler` class and `scheduler` singleton instance (`[kScheduler]: true`).
    let sched_class = cx.new_host_class(scheduler_class, data, None)?;
    let sched_proto = cx.get(sched_class, "prototype")?;
    let scheduler = cx.new_object_with_proto(sched_proto);
    let k_sched = tp_key(cx, data, Tp::KScheduler)?;
    cx.create_data_property_or_throw(scheduler, k_sched, Local::boolean(true))?;
    cx.create_data_property_or_throw(made, "scheduler", scheduler)?;

    cx.set_index(record, REC_MADE, made, true)?;
    for (name, _, _) in PROMISES {
        let v = cx.get(made, name)?;
        if is_ours(cx, object, name, record)? {
            cx.define_own_property(object, name, PropertyDescriptor::data(v, true, true, true))?;
        }
    }
    Ok(made)
}

/// The lazy strict-TS `async function* setInterval` (`lib/timers_interval.ts`) on the functions `start`, `clear` and
/// `unref`.
fn interval_generator<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
    [start, clear, unref]: [Local<'s>; 3],
) -> JsResult<Local<'s>> {
    let host = cx.new_object();
    cx.define_host_members(host, interval_host_table, data)?;
    let safe_promise = cx.intrinsic(IntrinsicId::Promise);
    cx.create_data_property_or_throw(host, "startInterval", start)?;
    cx.create_data_property_or_throw(host, "clearInterval", clear)?;
    cx.create_data_property_or_throw(host, "unref", unref)?;
    cx.create_data_property_or_throw(host, "SafePromise", safe_promise)?;
    let factory = run_lib_ts(cx, FILE, TIMERS_INTERVAL_TS)?;
    cx.call(factory, Local::undefined(), &[host.into()])
}

/// The same for the timers of a mock (`node:test`): `timers` are its `start`, `clear` and `unref`.
pub(super) fn mocked_interval<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    timers: [Local<'s>; 3],
) -> JsResult<Local<'s>> {
    let data = init_tp_data(cx, k)?;
    interval_generator(cx, data, timers)
}

// ---- Validation, AbortError & AbortSignal helpers ----------------------------------------------

#[inline]
fn validate_abort_signal<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &str) -> JsResult<()> {
    if v.is_undefined() {
        return Ok(());
    }
    let ok = match v.as_object() {
        Some(o) if !v.is_callable() => cx.has_property(o, "aborted")?,
        _ => false,
    };
    if ok {
        Ok(())
    } else {
        let expected: [Word<'_>; 1] = ["AbortSignal".into()];
        Err(errors::invalid_arg_type(cx, &name.into(), &expected, v))
    }
}

#[cold]
#[inline(never)]
fn make_abort_error<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
    cause: Local<'s>,
) -> JsResult<Local<'s>> {
    let mut ctor = tp_item(cx, data, Tp::AbortErrorCtor)?;
    if !ctor.is_callable() {
        let k = tp_keep(cx, data)?;
        let err_rec = get(cx, k, event_target::ERRORS)?;
        ctor = cx.get_v(err_rec, "AbortError")?;
        slot_set(cx, data, Tp::AbortErrorCtor as u64, ctor)?;
    }
    let opts = cx.new_object();
    cx.create_data_property_or_throw(opts, "cause", cause)?;
    Ok(cx
        .construct(ctor, &[Local::undefined(), opts.into()], ctor)?
        .into())
}

#[inline]
fn resist_stop_key<'s>(cx: &mut Cx<'s>, data: Local<'s, JsArray>) -> JsResult<Local<'s, JsKey>> {
    let cached = tp_item(cx, data, Tp::KResistStopPropagation)?;
    if let Some(key) = cx.as_key(cached) {
        return Ok(key);
    }
    load_resist_stop_key(cx, data)
}

#[cold]
#[inline(never)]
fn load_resist_stop_key<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
) -> JsResult<Local<'s, JsKey>> {
    let k = tp_keep(cx, data)?;
    let et = get(cx, k, event_target::EVENT_TARGET)?;
    let sym = cx.get_v(et, "kResistStopPropagation")?;
    slot_set(cx, data, Tp::KResistStopPropagation as u64, sym)?;
    match cx.as_key(sym) {
        Some(key) => Ok(key),
        None => Err(broken(cx)),
    }
}

/// Calls `signal.addEventListener('abort', listener, { __proto__: null, (once: true,) [kResistStopPropagation]: true })`.
#[cold]
#[inline(never)]
fn add_abort_listener<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
    signal: Local<'s>,
    listener: Local<'s>,
    once: bool,
) -> JsResult<()> {
    let k_resist = resist_stop_key(cx, data)?;
    let opts = cx.new_object_with_proto(Local::null());
    if once {
        let k_once = tp_key(cx, data, Tp::KeyOnce)?;
        cx.create_data_property_or_throw(opts, k_once, Local::boolean(true))?;
    }
    cx.create_data_property_or_throw(opts, k_resist, Local::boolean(true))?;
    let k_add = tp_key(cx, data, Tp::KeyAddEventListener)?;
    let add_fn = cx.read_prop(signal, k_add)?;
    if !add_fn.is_callable() {
        return Err(cx.throw_type_error("signal.addEventListener is not a function"));
    }
    let abort_ev = tp_item(cx, data, Tp::KeyAbort)?;
    cx.call(add_fn, signal, &[abort_ev, listener, opts.into()])?;
    Ok(())
}

/// Reads and validates `(after?, options)` per Node.js `lib/timers/promises.js`.
/// Returns `Ok(Ok((signal, refed)))` on valid args, `Ok(Err(validation_err))` when validation
/// threw inside the `try` block (caller returns `Promise.reject(validation_err)`), or `Err(t)`
/// when a getter threw during destructuring after the `try` block (caller throws synchronously).
#[inline(never)]
fn read_options_slow<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
    check_after: Option<Local<'s>>,
    options: Local<'s>,
) -> JsResult<Result<(Local<'s>, bool), Local<'s>>> {
    let validated: JsResult<()> = (|| {
        if let Some(after) = check_after
            && !after.is_undefined()
        {
            validate::number(cx, after, "delay".into(), None, None)?;
        }
        validate::object(cx, options, "options".into(), 0)?;
        let k_sig = tp_key(cx, data, Tp::KeySignal)?;
        let k_ref = tp_key(cx, data, Tp::KeyRef)?;
        let sig1 = cx.read_prop(options, k_sig)?;
        if !sig1.is_undefined() {
            let sig2 = cx.read_prop(options, k_sig)?;
            validate_abort_signal(cx, sig2, "options.signal")?;
        }
        let ref1 = cx.read_prop(options, k_ref)?;
        if !ref1.is_undefined() {
            let ref2 = cx.read_prop(options, k_ref)?;
            validate::boolean(cx, ref2, "options.ref".into())?;
        }
        Ok(())
    })();
    if let Err(t) = validated {
        return Ok(Err(cx.catch_exception(t)?));
    }
    let k_sig = tp_key(cx, data, Tp::KeySignal)?;
    let k_ref = tp_key(cx, data, Tp::KeyRef)?;
    let signal = cx.read_prop(options, k_sig)?;
    let ref_val = cx.read_prop(options, k_ref)?;
    let refed = if ref_val.is_undefined() {
        true
    } else {
        cx.to_boolean(ref_val)
    };
    Ok(Ok((signal, refed)))
}

#[inline]
fn reject_new_promise<'s>(cx: &mut Cx<'s>, reason: Local<'s>) -> Local<'s> {
    let proto = cx.intrinsic(IntrinsicId::PromisePrototype);
    let p = cx.new_promise(proto);
    cx.reject_promise(p, reason);
    p.into()
}

// ---- SafePromisePrototypeFinally for signal cleanup --------------------------------------------

/// Safe `SafePromisePrototypeFinally(promise, () => signal.removeEventListener('abort', oncancel))`
/// using `%Promise%` capabilities and `perform_promise_then(..., None)`: immune to tampering with
/// `Promise.prototype.{then,finally}` or `Promise[Symbol.species]` while preserving `Get(res, "then")`
/// when `removeEventListener` returns a Promise with an own `.then`.
#[cold]
#[inline(never)]
fn attach_signal_finally<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
    promise: Local<'s, JsObject>,
    signal: Local<'s>,
    oncancel: Local<'s>,
) -> JsResult<Local<'s>> {
    let promise_ctor = cx.intrinsic(IntrinsicId::Promise);
    let out = cx.new_promise_capability(promise_ctor)?;
    let state = cx.new_record(&[data.into(), out.resolve, out.reject, signal, oncancel]);
    let on_ful = cx.new_builtin_closure(finally_react::<true>, "", 1, state);
    let on_rej = cx.new_builtin_closure(finally_react::<false>, "", 1, state);
    cx.perform_promise_then(promise, on_ful, on_rej, None);
    Ok(out.promise.into())
}

fn finally_react<'s, const IS_FULFILL: bool>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    finally_react_impl(cx, args, IS_FULFILL)
}

#[inline(never)]
fn finally_react_impl<'s>(
    cx: &mut Cx<'s>,
    args: Args<'s>,
    is_fulfill: bool,
) -> JsResult<Local<'s>> {
    let Some(state) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let Some(data) = slot_get(cx, state, 0)?.as_array() else {
        return Ok(Local::undefined());
    };
    let out_resolve = slot_get(cx, state, 1)?;
    let out_reject = slot_get(cx, state, 2)?;
    let signal = slot_get(cx, state, 3)?;
    let oncancel = slot_get(cx, state, 4)?;
    let outcome = args.get(0);

    let cleanup_res: JsResult<Local<'s>> = (|| {
        let k_rem = tp_key(cx, data, Tp::KeyRemoveEventListener)?;
        let rem_fn = cx.read_prop(signal, k_rem)?;
        if !rem_fn.is_callable() {
            return Err(cx.throw_type_error("signal.removeEventListener is not a function"));
        }
        let abort_ev = tp_item(cx, data, Tp::KeyAbort)?;
        cx.call(rem_fn, signal, &[abort_ev, oncancel])
    })();
    let res = match cleanup_res {
        Ok(v) => v,
        Err(t) => {
            let err = cx.catch_exception(t)?;
            cx.call(out_reject, Local::undefined(), &[err])?;
            return Ok(Local::undefined());
        }
    };
    let promise_ctor = cx.intrinsic(IntrinsicId::Promise);
    let inner = cx.new_promise_capability(promise_ctor)?;
    if let Err(t) = cx.call(inner.resolve, Local::undefined(), &[res]) {
        let err = cx.catch_exception(t)?;
        cx.call(out_reject, Local::undefined(), &[err])?;
        return Ok(Local::undefined());
    }
    let settle_fn = if is_fulfill { out_resolve } else { out_reject };
    let cont_state = cx.new_record(&[settle_fn, outcome]);
    let on_inner_ful = cx.new_builtin_closure(finally_settle, "", 0, cont_state);
    cx.perform_promise_then(inner.promise, on_inner_ful, out_reject, None);
    Ok(Local::undefined())
}

fn finally_settle<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(state) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let settle_fn = cx.dense_element(state, 0).unwrap_or(Local::undefined());
    let outcome = cx.dense_element(state, 1).unwrap_or(Local::undefined());
    cx.call(settle_fn, Local::undefined(), &[outcome])?;
    Ok(Local::undefined())
}

/// Abort listener attached to `options.signal` for `setTimeout` and `setImmediate`.
fn on_signal_cancel<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(st) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let Some(data) = slot_get(cx, st, 0)?.as_array() else {
        return Ok(Local::undefined());
    };
    let Some(entry) = slot_get(cx, st, 1)?.as_array() else {
        return Ok(Local::undefined());
    };
    let signal = slot_get(cx, st, 2)?;
    let k = tp_keep(cx, data)?;
    if timers::cancel_promise_entry(cx, k, entry)?
        && let Some(promise) = slot_get(cx, entry, 0)?.as_object()
    {
        let cause = if signal.is_undefined_or_null() {
            Local::undefined()
        } else {
            let k_reason = tp_key(cx, data, Tp::KeyReason)?;
            cx.read_prop(signal, k_reason)?
        };
        let err = make_abort_error(cx, data, cause)?;
        cx.reject_promise(promise, err);
    }
    Ok(Local::undefined())
}

// ---- setImmediate & setTimeout (F1 answer promises) --------------------------------------------

#[inline]
fn set_immediate_steps<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
    val: Local<'s>,
    options: Local<'s>,
) -> JsResult<Local<'s>> {
    // Fast path: `setImmediate()` / `setImmediate(val)` with no `options` argument.
    if options.is_undefined() {
        let k = tp_keep(cx, data)?;
        let proto = cx.intrinsic(IntrinsicId::PromisePrototype);
        let promise = cx.new_promise(proto);
        timers::schedule_promise_immediate(cx, k, promise, val, true, false)?;
        return Ok(promise.into());
    }
    set_immediate_with_options(cx, data, val, options)
}

#[cold]
#[inline(never)]
fn set_immediate_with_options<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
    val: Local<'s>,
    options: Local<'s>,
) -> JsResult<Local<'s>> {
    let (signal, refed) = match read_options_slow(cx, data, None, options)? {
        Ok(pair) => pair,
        Err(err) => return Ok(reject_new_promise(cx, err)),
    };
    if !signal.is_undefined_or_null() {
        let k_aborted = tp_key(cx, data, Tp::KeyAborted)?;
        let aborted = cx.read_prop(signal, k_aborted)?;
        if cx.to_boolean(aborted) {
            let k_reason = tp_key(cx, data, Tp::KeyReason)?;
            let reason = cx.read_prop(signal, k_reason)?;
            let err = make_abort_error(cx, data, reason)?;
            return Ok(reject_new_promise(cx, err));
        }
    }
    let has_signal = cx.to_boolean(signal);
    let k = tp_keep(cx, data)?;
    if !refed {
        return set_immediate_unref_slow(cx, data, k, val, signal, has_signal);
    }
    let proto = cx.intrinsic(IntrinsicId::PromisePrototype);
    let promise = cx.new_promise(proto);
    let entry = timers::schedule_promise_immediate(cx, k, promise, val, true, has_signal)?;
    if has_signal && let Some(entry) = entry {
        let cancel_st = cx.new_record(&[data.into(), entry.into(), signal]);
        let oncancel: Local<'s> = cx
            .new_builtin_closure(on_signal_cancel, "", 0, cancel_st)
            .into();
        add_abort_listener(cx, data, signal, oncancel, false)?;
        return attach_signal_finally(cx, data, promise, signal, oncancel);
    }
    Ok(promise.into())
}

/// Cold `setImmediate(val, { ref: false, signal })` path: constructs a real `Immediate` and
/// invokes `immediate.unref()` so `Immediate.prototype.unref` hooks and synchronous throws match
/// Node.js v24.22.1.
#[cold]
#[inline(never)]
fn set_immediate_unref_slow<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
    k: Local<'s, JsObject>,
    val: Local<'s>,
    signal: Local<'s>,
    has_signal: bool,
) -> JsResult<Local<'s>> {
    let promise_ctor = cx.intrinsic(IntrinsicId::Promise);
    let cap = cx.new_promise_capability(promise_ctor)?;
    let timers_rec = keep::timers(cx, k)?;
    let start_im = cx.new_builtin_closure(timers::set_immediate, "setImmediate", 1, timers_rec);
    let immediate = cx.call(start_im, Local::undefined(), &[cap.resolve, val])?;
    let k_unref = cx.key("unref");
    let unref_fn = cx.read_prop(immediate, k_unref)?;
    if !unref_fn.is_callable() {
        return Err(cx.throw_type_error("immediate.unref is not a function"));
    }
    cx.call(unref_fn, immediate, &[])?;
    if has_signal {
        let cancel_st = cx.new_record(&[data.into(), immediate, cap.reject, signal]);
        let oncancel: Local<'s> = cx
            .new_builtin_closure(on_immediate_unref_cancel, "", 0, cancel_st)
            .into();
        add_abort_listener(cx, data, signal, oncancel, false)?;
        return attach_signal_finally(cx, data, cap.promise, signal, oncancel);
    }
    Ok(cap.promise.into())
}

fn on_immediate_unref_cancel<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(st) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let Some(data) = slot_get(cx, st, 0)?.as_array() else {
        return Ok(Local::undefined());
    };
    let immediate = slot_get(cx, st, 1)?;
    let reject = slot_get(cx, st, 2)?;
    let signal = slot_get(cx, st, 3)?;
    let k_dest = cx.key("_destroyed");
    let destroyed = cx.read_prop(immediate, k_dest)?;
    if !cx.to_boolean(destroyed) {
        let k = tp_keep(cx, data)?;
        let timers_rec = keep::timers(cx, k)?;
        let clear_im =
            cx.new_builtin_closure(timers::clear_immediate, "clearImmediate", 1, timers_rec);
        cx.call(clear_im, Local::undefined(), &[immediate])?;
        let cause = if signal.is_undefined_or_null() {
            Local::undefined()
        } else {
            let k_reason = tp_key(cx, data, Tp::KeyReason)?;
            cx.read_prop(signal, k_reason)?
        };
        let err = make_abort_error(cx, data, cause)?;
        cx.call(reject, Local::undefined(), &[err])?;
    }
    Ok(Local::undefined())
}

#[inline]
fn set_timeout_steps<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
    after: Local<'s>,
    val: Local<'s>,
    options: Local<'s>,
) -> JsResult<Local<'s>> {
    // Fast path: valid numeric (or undefined) delay and no options object.
    if options.is_undefined() && (after.is_undefined() || after.is_number()) {
        let k = tp_keep(cx, data)?;
        let proto = cx.intrinsic(IntrinsicId::PromisePrototype);
        let promise = cx.new_promise(proto);
        timers::schedule_promise_timeout(cx, k, promise, val, after, true, false)?;
        return Ok(promise.into());
    }
    set_timeout_with_options(cx, data, after, val, options)
}

#[cold]
#[inline(never)]
fn set_timeout_with_options<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
    after: Local<'s>,
    val: Local<'s>,
    options: Local<'s>,
) -> JsResult<Local<'s>> {
    let (signal, refed) = if options.is_undefined() {
        if let Err(t) = validate::number(cx, after, "delay".into(), None, None) {
            let err = cx.catch_exception(t)?;
            return Ok(reject_new_promise(cx, err));
        }
        (Local::undefined(), true)
    } else {
        match read_options_slow(cx, data, Some(after), options)? {
            Ok(pair) => pair,
            Err(err) => return Ok(reject_new_promise(cx, err)),
        }
    };
    if !signal.is_undefined_or_null() {
        let k_aborted = tp_key(cx, data, Tp::KeyAborted)?;
        let aborted = cx.read_prop(signal, k_aborted)?;
        if cx.to_boolean(aborted) {
            let k_reason = tp_key(cx, data, Tp::KeyReason)?;
            let reason = cx.read_prop(signal, k_reason)?;
            let err = make_abort_error(cx, data, reason)?;
            return Ok(reject_new_promise(cx, err));
        }
    }
    let has_signal = cx.to_boolean(signal);
    let k = tp_keep(cx, data)?;
    let proto = cx.intrinsic(IntrinsicId::PromisePrototype);
    let promise = cx.new_promise(proto);
    let entry = timers::schedule_promise_timeout(cx, k, promise, val, after, refed, has_signal)?;
    if has_signal && let Some(entry) = entry {
        let cancel_st = cx.new_record(&[data.into(), entry.into(), signal]);
        let oncancel: Local<'s> = cx
            .new_builtin_closure(on_signal_cancel, "", 0, cancel_st)
            .into();
        add_abort_listener(cx, data, signal, oncancel, false)?;
        return attach_signal_finally(cx, data, promise, signal, oncancel);
    }
    Ok(promise.into())
}

fn host_set_immediate<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = tp_data(cx, &args)?;
    set_immediate_steps(cx, data, args.get(0), args.get(1))
}

fn host_set_timeout<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = tp_data(cx, &args)?;
    set_timeout_steps(cx, data, args.get(0), args.get(1), args.get(2))
}

// ---- Scheduler ---------------------------------------------------------------------------------

fn new_scheduler_class<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    if new_target.is_undefined() {
        return Err(
            cx.throw_type_error("Class constructor Scheduler cannot be invoked without 'new'")
        );
    }
    Err(errors::throw_with(cx, Code::IllegalConstructor, &[]))
}

fn check_scheduler_this<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
    this: Local<'s>,
) -> JsResult<()> {
    let k_sched = tp_key(cx, data, Tp::KScheduler)?;
    let v = cx.read_prop(this, k_sched)?;
    if !cx.to_boolean(v) {
        return Err(errors::invalid_this(cx, "Scheduler"));
    }
    Ok(())
}

fn scheduler_yield<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = tp_data(cx, &args)?;
    check_scheduler_this(cx, data, this)?;
    set_immediate_steps(cx, data, Local::undefined(), Local::undefined())
}

fn scheduler_wait<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = tp_data(cx, &args)?;
    check_scheduler_this(cx, data, this)?;
    set_timeout_steps(cx, data, args.get(0), Local::undefined(), args.get(1))
}

// ---- Host helpers for lazy strict-TS `lib/timers_interval.ts` ----------------------------------

fn host_validate_number<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    validate::number(cx, args.get(0), validate::Name::Js(args.get(1)), None, None)?;
    Ok(Local::undefined())
}

fn host_validate_object<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    validate::object(cx, args.get(0), validate::Name::Js(args.get(1)), 0)?;
    Ok(Local::undefined())
}

fn host_validate_abort_signal<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let name = cx.to_rust_string(args.get(1))?;
    validate_abort_signal(cx, args.get(0), &name)?;
    Ok(Local::undefined())
}

fn host_validate_boolean<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    validate::boolean(cx, args.get(0), validate::Name::Js(args.get(1)))?;
    Ok(Local::undefined())
}

fn host_abort_error<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = tp_data(cx, &args)?;
    make_abort_error(cx, data, args.get(0))
}

fn host_add_abort_once<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = tp_data(cx, &args)?;
    add_abort_listener(cx, data, args.get(0), args.get(1), true)?;
    Ok(Local::undefined())
}

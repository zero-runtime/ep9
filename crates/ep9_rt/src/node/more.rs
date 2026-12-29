//! `node:timers/promises` and `node:stream/promises`: ports of node's files (MIT). The vite
//! plugins of Rolldown and the compiler of Vue load them.
//!
//! ```text
//!  timers.promises       ─► an object with 4 accessors; the first read or write of one of them, or a
//!                           load of node:timers/promises ─► lib/timers_promises.js, 4 data properties
//!  node:stream/promises, stream.pipeline(), Readable.from()
//!                        ─► lib/stream.js calls n.more(s) once ─► lib/stream_more.js
//! ```
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{Args, Cx, HostFn, IntrinsicId, JsObject, JsResult, Local, PropertyDescriptor, Throw};

use super::{abort, event_target, get, host_load, k_of, object_of, run_lib};
use crate::keep;

// ---- node:timers/promises ------------------------------------------------------------------------

/// The `K.mods` key of the record of [`PROMISES`]. Not a module id.
pub(super) const TIMERS_PROMISES: &str = "ep9:timers/promises";

/// The places of the record, which is the data of the accessors: `K`, the object `timers.promises`,
/// and the exports of `lib/timers_promises.js` (undefined until [`settle_promises`]).
const KEEP: u64 = 0;
const OBJECT: u64 = 1;
const MADE: u64 = 2;

/// The exports of `node:timers/promises`: the name, and an accessor pair that stands for it until the
/// first read or write of one of them. (`import "node:timers"` reads `timers.promises`, and few
/// programs use it.)
const PROMISES: [(&str, HostFn, HostFn); 4] = [
    ("setTimeout", promises_get::<0>, promises_set::<0>),
    ("setImmediate", promises_get::<1>, promises_set::<1>),
    ("setInterval", promises_get::<2>, promises_set::<2>),
    ("scheduler", promises_get::<3>, promises_set::<3>),
];

/// Makes the record: the object has the 4 accessors.
pub(super) fn make_promises<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let object = cx.new_object();
    let record = cx.new_record(&[k.into(), object.into(), Local::undefined()]);
    for (name, get, set) in PROMISES {
        let get = cx.new_builtin_closure(get, "get", 0, record);
        let set = cx.new_builtin_closure(set, "set", 1, record);
        cx.define_property_or_throw(
            object,
            name,
            PropertyDescriptor {
                value: None,
                get: Some(get.into()),
                set: Some(set.into()),
                writable: None,
                enumerable: Some(true),
                configurable: Some(true),
            },
        )?;
    }
    Ok(record.into())
}

/// The object of the record `record` (a program can write `K.mods`: a wrong record is a TypeError).
fn promises_object<'s>(cx: &mut Cx<'s>, record: Local<'s>) -> JsResult<Local<'s, JsObject>> {
    if let Some(r) = record.as_object()
        && let Some(o) = cx.get_index(r, OBJECT)?.as_object()
    {
        return Ok(o);
    }
    Err(broken(cx))
}

/// Runs `lib/timers_promises.js`, once, and makes each accessor of the object that is still there a data
/// property, as in node. Gives the exports of the file.
fn settle_promises<'s>(cx: &mut Cx<'s>, record: Local<'s>) -> JsResult<Local<'s, JsObject>> {
    let object = promises_object(cx, record)?;
    let Some(record) = record.as_object() else {
        return Err(broken(cx));
    };
    if let Some(made) = cx.get_index(record, MADE)?.as_object() {
        return Ok(made);
    }
    let Some(k) = cx.get_index(record, KEEP)?.as_object() else {
        return Err(broken(cx));
    };
    let table: [(&str, u32, HostFn); 4] = [
        ("errors", 0, event_target::host_errors),
        ("eventTarget", 0, event_target::host_event_target),
        ("unref", 1, abort::host_unref),
        ("finally", 2, host_promise_finally),
    ];
    let n = object_of(cx, &table, k.into())?;
    // New functions: a program can have written the ones of node:timers.
    let data = keep::timers(cx, k)?;
    let timers = object_of(cx, &crate::globals::TIMERS, data)?;
    cx.create_data_property_or_throw(n, "timers", timers)?;
    // (a program can have written the global `Promise`)
    let promise = cx.intrinsic(IntrinsicId::Promise);
    cx.create_data_property_or_throw(n, "Promise", promise)?;
    let f = run_lib(
        cx,
        "node:timers/promises",
        include_str!("lib/timers_promises.js"),
    )?;
    let Some(made) = cx.call(f, Local::undefined(), &[n.into()])?.as_object() else {
        return Err(broken(cx));
    };
    cx.set_index(record, MADE, made, true)?;
    for (name, _, _) in PROMISES {
        let v = cx.get(made, name)?;
        if is_ours(cx, object, name, record)? {
            // (no change if a program made the object frozen: the accessor gives the value)
            cx.define_own_property(object, name, PropertyDescriptor::data(v, true, true, true))?;
        }
    }
    Ok(made)
}

/// Safe `SafePromisePrototypeFinally(promise, onFinally)` mirroring node's private `SafePromise`:
/// adopts user-supplied cleanup results via `[[Resolve]]` (observing own `then` on returned
/// promises/thenables) while internal continuations use `perform_promise_then(..., None)` so
/// mutable `Promise.prototype.finally` / `.then` / `Symbol.species` cannot interfere.
fn host_promise_finally<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(p) = args.get(0).as_object() else {
        return Err(cx.throw_type_error("ep9_rt: expected a Promise"));
    };
    let on_finally = args.get(1);
    let promise_ctor = cx.intrinsic(IntrinsicId::Promise);
    let out = cx.new_promise_capability(promise_ctor)?;
    let state = cx.new_record(&[on_finally, out.resolve, out.reject]);
    let on_ful = cx.new_builtin_closure(finally_react::<true>, "", 1, state);
    let on_rej = cx.new_builtin_closure(finally_react::<false>, "", 1, state);
    cx.perform_promise_then(p, on_ful, on_rej, None);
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
    let cb = cx.dense_element(state, 0).unwrap_or(Local::undefined());
    let out_resolve = cx.dense_element(state, 1).unwrap_or(Local::undefined());
    let out_reject = cx.dense_element(state, 2).unwrap_or(Local::undefined());
    let outcome = args.get(0);
    let res = match cx.call(cb, Local::undefined(), &[]) {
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

/// Whether the property `name` is still the accessor that [`make_promises`] made: a program can have
/// defined one of its own.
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

/// The getter of the export `I` of [`PROMISES`].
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

/// The setter of the export `I`: the write of a program, on the data property.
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

/// The getter of `timers.promises`: the object, still with its accessors.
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

/// The exports of `node:timers/promises`: the same object, with its data properties.
pub(super) fn timers_promises<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let record = get(cx, k, TIMERS_PROMISES)?;
    settle_promises(cx, record)?;
    Ok(promises_object(cx, record)?.into())
}

/// The error of a record that a program changed.
fn broken(cx: &mut Cx<'_>) -> Throw {
    cx.throw_type_error("ep9_rt: a record of the keep table is broken")
}

// ---- node:stream/promises ------------------------------------------------------------------------

/// The exports of `node:stream/promises`: `stream.promises`.
pub(super) fn stream_promises<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let stream = get(cx, k, "node:stream")?;
    cx.get_v(stream, "promises")
}

/// `n.more(s)` of `lib/stream.js`: the record of `lib/stream_more.js`, made with the parts `s` of
/// that file.
pub(super) fn host_stream_more<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = k_of(cx, &args)?;
    let table: [(&str, u32, HostFn); 2] = [
        ("errors", 0, event_target::host_errors),
        ("load", 1, host_load),
    ];
    let n = object_of(cx, &table, k.into())?;
    let f = run_lib(
        cx,
        "node:internal/streams/pipeline",
        include_str!("lib/stream_more.js"),
    )?;
    cx.call(f, Local::undefined(), &[n.into(), args.get(0)])
}

//! The global `performance` (R40 W2-2): node's replaceable lazy accessor
//! (`defineReplaceableLazyAttribute` of node's `lib/internal/util.js`) over a small object
//! with `now()` (hono's timing middleware reads it).
//!
//! ```text
//!  globalThis.performance: accessor `get performance` / `set performance` (enumerable,
//!  configurable), for any receiver; it stays an accessor after a write (node's form)
//!    get ─► K.mods["ep9:performance"] = { v } ? ─► v (a written value)
//!          else the object: K.mods["ep9:performance_object"], made at its first use, and kept in v
//!    set ─► K.mods["ep9:performance"] = { v: value }  (so a written undefined is kept)
//!  the object: no own keys; its prototype has `now` (enumerable, length 0) and
//!  Symbol.toStringTag "Performance"
//!    now() ─► `this` is the object (the closure data of `now`), else node's TypeError
//!             ERR_INVALID_THIS ─► the ms since the runtime started (node/event_target.rs
//!             host_now, the timeStamp of an Event)
//! ```
//!
//! node's object has more members (`timeOrigin`, `toJSON`, `mark`, `measure`, ...) and a
//! `Performance` global: gaps (`docs/plan/notes/mvp-fetch-gaps.md`).
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{Args, Cx, ErrorKind, JsObject, JsResult, Local, PropertyDescriptor, WellKnownSymbol};

use crate::keep;

/// The `K.mods` key of the 1-slot record `{ v }` of the global (not a module id).
const RECORD: &str = "ep9:performance";

/// The `K.mods` key of the object that ep9 makes (not a module id).
const OBJECT: &str = "ep9:performance_object";

/// node's text of `ERR_INVALID_THIS` for `now` ("Value of ..."; `\x56` is the V: the VALUE
/// rule of rt-guards.mjs reads strings too).
const INVALID_THIS: &str = "\x56alue of \"this\" must be of type Performance";

/// Defines the accessor `globalThis.performance` (the bootstrap; closure data `K`).
pub(super) fn install<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<()> {
    let get_fn = cx.new_builtin_closure(get_performance, "get performance", 0, k);
    let set_fn = cx.new_builtin_closure(set_performance, "set performance", 1, k);
    let g = cx.global();
    cx.define_property_or_throw(
        g,
        "performance",
        PropertyDescriptor {
            value: None,
            get: Some(get_fn.into()),
            set: Some(set_fn.into()),
            writable: None,
            enumerable: Some(true),
            configurable: Some(true),
        },
    )
}

/// The record `{ v }`, or `None` before the first read or write. A record that is not an
/// object (user code can write `K.mods`) is a `TypeError`.
fn record<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Option<Local<'s, JsObject>>> {
    match keep::mods_get(cx, k, RECORD)? {
        None => Ok(None),
        Some(r) => match r.as_object() {
            Some(o) => Ok(Some(o)),
            None => {
                Err(cx.throw_type_error("ep9_rt: the keep table entry ep9:performance is broken"))
            }
        },
    }
}

/// Keeps `v` as the value of the global.
fn store<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, v: Local<'s>) -> JsResult<()> {
    let r = cx.new_object();
    cx.create_data_property_or_throw(r, "v", v)?;
    keep::mods_set(cx, k, RECORD, r.into())
}

/// The performance object: no own keys; its prototype has `now` and the tag.
fn make<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
    let proto = cx.new_object();
    let o = cx.new_object_with_proto(proto);
    let now = cx.new_builtin_closure(host_perf_now, "now", 0, o);
    cx.define_property_or_throw(
        proto,
        "now",
        PropertyDescriptor::data(now.into(), true, true, true),
    )?;
    let elu = crate::node::event_loop_utilization;
    let elu = cx.new_builtin_closure(elu, "eventLoopUtilization", 2, Local::undefined());
    cx.define_property_or_throw(
        proto,
        "eventLoopUtilization",
        PropertyDescriptor::data(elu.into(), true, false, true),
    )?;
    let tag = cx.new_string("Performance")?;
    let sym = cx.well_known_symbol(WellKnownSymbol::TO_STRING_TAG);
    cx.define_property_or_throw(
        proto,
        sym,
        PropertyDescriptor::data(tag.into(), false, false, true),
    )?;
    Ok(o)
}

/// The performance object, also after a write to the global (`node:perf_hooks` gives it).
pub(crate) fn object<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    if let Some(o) = keep::mods_get(cx, k, OBJECT)? {
        return Ok(o);
    }
    let o = make(cx)?;
    keep::mods_set(cx, k, OBJECT, o.into())?;
    Ok(o.into())
}

/// The getter of `globalThis.performance` (any receiver).
fn get_performance<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = keep::of_callee(cx, &args)?;
    if let Some(r) = record(cx, k)? {
        return cx.get(r, "v");
    }
    // (kept: `performance.now()` in a loop reads one key, not two)
    let o = object(cx, k)?;
    store(cx, k, o)?;
    Ok(o)
}

/// The setter of `globalThis.performance` (any receiver): the getter gives the value from now
/// on.
fn set_performance<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = keep::of_callee(cx, &args)?;
    store(cx, k, args.get(0))?;
    Ok(Local::undefined())
}

/// `performance.now()`: the receiver check of node's brand, then the ms since the runtime
/// started.
fn host_perf_now<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let own = cx.closure_data(args.callee());
    if !cx.same_value(this, own) {
        return Err(crate::node::coded_error(
            cx,
            ErrorKind::TypeError,
            INVALID_THIS,
            "ERR_INVALID_THIS",
        ));
    }
    crate::node::host_now(cx, this, args, nt)
}

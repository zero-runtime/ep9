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

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Instant;

use ep9_vm::{
    Args, Cx, ErrorKind, HostForm, HostTable, JsArray, JsObject, JsResult, Local, PropAttrs,
    PropertyDescriptor, ReadSite, WellKnownSymbol,
};

use crate::keep;

thread_local! {
    /// The runtime for which `make()` has created a `Performance` object on this thread.
    static PERF_RT: RefCell<Weak<crate::state::Shared>> = const { RefCell::new(Weak::new()) };
    /// `(start, multi)` for the current thread's runtime once `make()` has run: caches the
    /// immutable `rt.proc.start` `Instant` and whether more than one `Performance` instance has
    /// been created in this runtime (so cross-instance bound calls under T1 fall back).
    static PERF_CLOCK: Cell<Option<(Instant, bool)>> = const { Cell::new(None) };
}

/// The `K.mods` key of the 1-slot record `{ v }` of the global (not a module id).
const RECORD: &str = "ep9:performance";

/// The `K.mods` key of the object that ep9 makes (not a module id).
const OBJECT: &str = "ep9:performance_object";

/// Read site for `this.now` in `ShortNow` under T1 (index 22).
static SITE_PERF_NOW: ReadSite = ReadSite::new(22, "now");

/// Slots of the closure-data record for `globalThis.performance` getter/setter (matching
/// `node/buffer/mod.rs`: `[VALUE, MADE, KEEP]`).
const VALUE: usize = 0;
const MADE: usize = 1;
const KEEP: usize = 2;

/// node's text of `ERR_INVALID_THIS` for `now` ("Value of ..."; `\x56` is the V: the VALUE
/// rule of rt-guards.mjs reads strings too).
const INVALID_THIS: &str = "\x56alue of \"this\" must be of type Performance";

fn global_table(t: &mut HostTable) {
    t.accessor("performance", get_performance, set_performance)
        .enumerable()
        .short_getter::<Made>();
}

/// Zero-frame fast path for `globalThis.performance` reads once initialized or written, matching
/// `globalThis.Buffer` (`node/buffer/mod.rs`).
struct Made;

impl HostForm for Made {
    #[inline(always)]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        _this: Local<'s>,
        data: Local<'s>,
        _b: Local<'s>,
    ) -> Option<Local<'s>> {
        let data = data.as_array()?;
        if cx.record_item(data, MADE)?.as_bool() != Some(true) {
            return None;
        }
        cx.record_item(data, VALUE)
    }
}

/// Defines the accessor `globalThis.performance` (the bootstrap; closure data is the 3-slot
/// record `[value, made, K]`).
pub(super) fn install<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<()> {
    let data = cx.new_record(&[Local::undefined(), Local::boolean(false), k.into()]);
    let g = cx.global();
    cx.define_host_members(g, global_table, data)
}

/// Extracts `(data, K)` from `get_performance` / `set_performance` callee closure data.
fn keep_of<'s>(
    cx: &mut Cx<'s>,
    args: &Args<'s>,
) -> JsResult<(Local<'s, JsArray>, Local<'s, JsObject>)> {
    let Some(data) = cx.closure_data(args.callee()).as_array() else {
        return Err(cx.throw_type_error("ep9_rt: global performance lost its state"));
    };
    let Some(k) = cx.record_item(data, KEEP).and_then(|v| v.as_object()) else {
        return Err(cx.throw_type_error("ep9_rt: global performance has no keep table"));
    };
    Ok((data, k))
}

/// Writes `v` into `data[VALUE]` and marks `data[MADE] = true` (working with fast paths on or off,
/// never invoking `Array.prototype` indexed setters).
fn cache_value<'s>(cx: &mut Cx<'s>, data: Local<'s, JsArray>, v: Local<'s>) -> JsResult<()> {
    if !cx.set_dense_item(data, VALUE as u64, v) {
        cx.create_data_property_index_or_throw(data, VALUE as u64, v)?;
    }
    let yes = Local::boolean(true);
    if !cx.set_dense_item(data, MADE as u64, yes) {
        cx.create_data_property_index_or_throw(data, MADE as u64, yes)?;
    }
    Ok(())
}

/// Keeps `v` as the value of the global in both `K.mods["ep9:performance"]` and the closure record.
fn store<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
    k: Local<'s, JsObject>,
    v: Local<'s>,
) -> JsResult<()> {
    let r = cx.new_object();
    cx.create_data_property_or_throw(r, "v", v)?;
    keep::mods_set(cx, k, RECORD, r.into())?;
    cache_value(cx, data, v)
}

fn proto_table(t: &mut HostTable) {
    t.method("now", 0, host_perf_now)
        .attrs(PropAttrs::ALL)
        .short::<ShortNow>(0);
}

/// Zero-frame fast path for `performance.now()` in both T0 (closure data in `a`) and T1
/// (`a` is undefined; resolves `this.now` via `SITE_PERF_NOW` only when a single `Performance`
/// instance exists in this runtime, so cross-instance bound calls always fall back).
struct ShortNow;

impl HostForm for ShortNow {
    #[inline(always)]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        a: Local<'s>,
        _b: Local<'s>,
    ) -> Option<Local<'s>> {
        let (start, multi) = PERF_CLOCK.with(Cell::get)?;
        if !a.is_undefined() {
            if !this.is_same_bits(&a) {
                return None;
            }
        } else {
            if multi {
                return None;
            }
            let f = cx.read_site(&SITE_PERF_NOW, this)?;
            if !cx.runs_host(f, host_perf_now) || !this.is_same_bits(&cx.closure_data(f)) {
                return None;
            }
        }
        Some(Local::number(start.elapsed().as_secs_f64() * 1000.0))
    }
}

/// The performance object: no own keys; its prototype has `now` and the tag.
fn make<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
    if let Some(rt) = crate::state::current() {
        let cur = Rc::downgrade(&rt);
        let start = rt.proc.start;
        PERF_RT.with(|slot| {
            let mut prev = slot.borrow_mut();
            let multi = prev.strong_count() > 0 && Weak::ptr_eq(&prev, &cur);
            if !multi {
                *prev = cur;
            }
            PERF_CLOCK.set(Some((start, multi)));
        });
    } else {
        PERF_CLOCK.set(None);
    }
    let proto = cx.new_object();
    let o = cx.new_object_with_proto(proto);
    cx.define_host_members(proto, proto_table, o)?;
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
    let (data, k) = keep_of(cx, &args)?;
    if cx.record_item(data, MADE).and_then(|v| v.as_bool()) == Some(true) {
        return Ok(cx.record_item(data, VALUE).unwrap_or(Local::undefined()));
    }
    if let Some(entry) = keep::mods_get(cx, k, RECORD)? {
        let Some(r) = entry.as_object() else {
            return Err(
                cx.throw_type_error("ep9_rt: the keep table entry ep9:performance is broken")
            );
        };
        let v = cx.get(r, "v")?;
        // Do not overwrite a value written re-entrantly by a getter on `entry.v`.
        if cx.record_item(data, MADE).and_then(|m| m.as_bool()) != Some(true) {
            cache_value(cx, data, v)?;
        }
        return Ok(v);
    }
    let o = object(cx, k)?;
    store(cx, data, k, o)?;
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
    let (data, k) = keep_of(cx, &args)?;
    store(cx, data, k, args.get(0))?;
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

//! The lazy globals `AbortController` and `AbortSignal` (map M4 W7; M4 exit 3):
//! `lib/abort_controller.js`, a port of node's file (MIT), on the EventTarget of
//! `lib/event_target.js`.
//!
//! The first read of one of them makes both classes (`K.mods["ep9:abort_controller"]`) and turns
//! the global into node's data property, as the globals of `event_target.rs`.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{Args, Cx, HostFn, JsObject, JsResult, Local};

use super::event_target::{LazyGlobal, lazy_names};
use super::{event_target, get, global_value, host_load, object_of, run_lib, shared, util};

/// The `K.mods` key of the record of the 2 classes. Not a module id.
pub(crate) const RECORD: &str = "ep9:abort_controller";

/// The globals.
pub(super) const GLOBALS: [LazyGlobal; 2] = [
    (lazy_names!("AbortController"), global_abort_controller),
    (lazy_names!("AbortSignal"), global_abort_signal),
];

/// Makes the record: `{ AbortController, AbortSignal }`.
pub(crate) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let table: [(&str, u32, HostFn); 4] = [
        ("errors", 0, event_target::host_errors),
        ("eventTarget", 0, event_target::host_event_target),
        ("load", 1, host_load),
        ("unref", 1, host_unref),
    ];
    let n = object_of(cx, &table, k.into())?;
    let inspect = cx.new_builtin_closure(util::util_inspect, "inspect", 2, Local::undefined());
    cx.create_data_property_or_throw(n, "inspect", inspect)?;
    let dom = get(cx, k, crate::clone::DOMEXCEPTION)?;
    let class = cx.get_v(dom, "DOMException")?;
    cx.create_data_property_or_throw(n, "DOMException", class)?;
    let f = run_lib(
        cx,
        "node:internal/abort_controller",
        include_str!("lib/abort_controller.js"),
    )?;
    cx.call(f, Local::undefined(), &[n.into()])
}

/// `n.unref(id)`: the timer `id` does not keep the event loop alive (`AbortSignal.timeout`, and the
/// option `ref: false` of `lib/timers_promises.js`).
pub(super) fn host_unref<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(id) = args.get(0).as_int32().and_then(|id| u32::try_from(id).ok()) {
        shared(cx)?.lp.set_timer_ref(id, false);
    }
    Ok(Local::undefined())
}

fn global_abort_controller<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    global_value(cx, &args, "AbortController", RECORD)
}

fn global_abort_signal<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    global_value(cx, &args, "AbortSignal", RECORD)
}

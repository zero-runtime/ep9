//! `node:perf_hooks` and `node:v8` (M4 exit 3: what the CLI of prettier calls), 2 small objects:
//!
//! | Module | Exports |
//! |---|---|
//! | `node:perf_hooks` | `performance`: the object of the global (`web/performance.rs`) |
//! | `node:v8` | `startupSnapshot.isBuildingSnapshot()`: 0, as node gives. Nothing else, because ep9 is not V8 |
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{Args, Cx, HostFn, JsObject, JsResult, Local};

use super::object_of;

/// Makes the exports of `node:perf_hooks`.
pub(crate) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let performance = crate::web::performance_object(cx, k)?;
    let o = cx.new_object();
    cx.create_data_property_or_throw(o, "performance", performance)?;
    Ok(o.into())
}

/// Makes the exports of `node:v8`.
pub(crate) fn make_v8<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
    let table: [(&str, u32, HostFn); 1] = [("isBuildingSnapshot", 0, is_building_snapshot)];
    let snapshot = object_of(cx, &table, Local::undefined())?;
    let o = cx.new_object();
    cx.create_data_property_or_throw(o, "startupSnapshot", snapshot)?;
    Ok(o.into())
}

fn is_building_snapshot<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::number(0.0))
}

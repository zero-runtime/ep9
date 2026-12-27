//! `node:perf_hooks` and `node:v8` (M4 exit 3: what the CLI of prettier calls), 2 small objects:
//!
//! | Module | Exports |
//! |---|---|
//! | `node:perf_hooks` | `performance`: the object of the global (`web/performance.rs`); its `eventLoopUtilization` |
//! | `node:v8` | `startupSnapshot.isBuildingSnapshot()`: 0, as node gives. Nothing else, because ep9 is not V8 |
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{Args, Cx, HostFn, JsObject, JsResult, Local};

use super::{object_of, shared};

/// Makes the exports of `node:perf_hooks`.
pub(crate) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let performance = crate::web::performance_object(cx, k)?;
    let o = cx.new_object();
    let elu = cx.get_v(performance, "eventLoopUtilization")?;
    cx.create_data_property_or_throw(o, "eventLoopUtilization", elu)?;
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

/// `performance.eventLoopUtilization(util1, util2)` (node's
/// lib/internal/perf/event_loop_utilization.js): `{ idle, active, utilization }` of the loop in ms.
pub(crate) fn event_loop_utilization<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    let start = match rt.lp.started() {
        Some(t) => t.saturating_duration_since(rt.proc.start).as_secs_f64() * 1000.0,
        None => 0.0,
    };
    let idle = rt.lp.idle().ms();
    utilization(cx, start, idle, args.get(0), args.get(1))
}

/// `n.elu(start, idle, util1, util2)` of `lib/worker.js`: the same for the loop of a worker.
pub(super) fn elu<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let number = |i| args.get(i).as_number().unwrap_or(0.0);
    utilization(cx, number(0), number(1), args.get(2), args.get(3))
}

/// node's `internalEventLoopUtilization`: `start` and `idle` in ms, `start` from the time origin on.
fn utilization<'s>(
    cx: &mut Cx<'s>,
    start: f64,
    idle: f64,
    util1: Local<'s>,
    util2: Local<'s>,
) -> JsResult<Local<'s>> {
    let read = |cx: &mut Cx<'s>, u: Local<'s>| -> JsResult<(f64, f64)> {
        let (idle, active) = (cx.get_v(u, "idle")?, cx.get_v(u, "active")?);
        Ok((cx.to_number(idle)?, cx.to_number(active)?))
    };
    let (idle, active, part) = if start <= 0.0 {
        (0.0, 0.0, 0.0)
    } else {
        let (idle, active) = if cx.to_boolean(util2) {
            let ((i1, a1), (i2, a2)) = (read(cx, util1)?, read(cx, util2)?);
            (i1 - i2, a1 - a2)
        } else {
            let now = shared(cx)?.proc.start.elapsed().as_secs_f64() * 1000.0;
            let active = (now - start - idle).max(0.0);
            if cx.to_boolean(util1) {
                let (i1, a1) = read(cx, util1)?;
                (idle - i1, active - a1)
            } else {
                (idle, active)
            }
        };
        (idle, active, active / (idle + active))
    };
    let o = cx.new_object();
    for (name, v) in [("idle", idle), ("active", active), ("utilization", part)] {
        cx.create_data_property_or_throw(o, name, Local::number(v))?;
    }
    Ok(o.into())
}

//! Module entrypoints for `node:timers/promises` (delegating to [`super::timers_promises`]) and
//! `node:stream/promises` (`stream.promises`).
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{Cx, JsObject, JsResult, Local};

use super::get;
pub(super) use super::timers_promises::{
    TIMERS_PROMISES, make_promises, timers_get_promises, timers_promises,
};

/// The exports of `node:stream/promises`: `stream.promises`.
pub(super) fn stream_promises<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let stream = get(cx, k, "node:stream")?;
    cx.get_v(stream, "promises")
}

//! `node:stream`, `node:stream/consumers` and `node:readline` (M4 exit 3: what fast-glob, merge2 and
//! the CLI of prettier call): `lib/stream.js` and `lib/readline.js`, ports of node's files (MIT).
//!
//! `lib/stream.js` gives the exports of both stream modules. Its parts that wait (nextTick) use
//! `node:process`, so a stream keeps no work in Rust.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{Cx, HostFn, JsObject, JsResult, Local};

use super::{event_target, get, host_load, more, object_of, run_lib};
use crate::keep;

/// The id of the consumers, which `lib/stream.js` makes with the streams.
const CONSUMERS: &str = "node:stream/consumers";

/// Not a module id: what `lib/stream.js` has for the streams of the process (`lib/tty.js`).
pub(super) const FAST: &str = "ep9:fast_writes";

/// The functions that both files use.
const HOST: [(&str, u32, HostFn); 2] = [
    ("errors", 0, event_target::host_errors),
    ("load", 1, host_load),
];

/// Makes `node:stream` and `node:stream/consumers`; gives the exports of `name`.
pub(crate) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, name: &str) -> JsResult<Local<'s>> {
    let n = object_of(cx, &HOST, k.into())?;
    let types = get(cx, k, "node:util/types")?;
    cx.create_data_property_or_throw(n, "types", types)?;
    let g = cx.global();
    let decoder = cx.get(g, "TextDecoder")?;
    cx.create_data_property_or_throw(n, "TextDecoder", decoder)?;
    let more = cx.new_builtin_closure(more::host_stream_more, "more", 1, k);
    cx.create_data_property_or_throw(n, "more", more)?;
    let f = run_lib(cx, "node:stream", include_str!("lib/stream.js"))?;
    let record = cx.call(f, Local::undefined(), &[n.into()])?;
    let stream = cx.get_v(record, "Stream")?;
    let text = cx.get_v(record, "text")?;
    let consumers = cx.new_object();
    cx.create_data_property_or_throw(consumers, "text", text)?;
    let fast = cx.get_v(record, "fastWrites")?;
    keep::mods_set(cx, k, FAST, fast)?;
    keep::mods_set(cx, k, "node:stream", stream)?;
    keep::mods_set(cx, k, CONSUMERS, consumers.into())?;
    Ok(if name == CONSUMERS {
        consumers.into()
    } else {
        stream
    })
}

/// Makes the exports of `node:readline`.
pub(crate) fn make_readline<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let n = object_of(cx, &HOST, k.into())?;
    let f = run_lib(cx, "node:readline", include_str!("lib/readline.js"))?;
    cx.call(f, Local::undefined(), &[n.into()])
}

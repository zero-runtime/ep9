//! `process.kill`, `process.abort` and `os.constants.signals` (node: `node_process_methods.cc`), on `ep9_platform`.
//! A listener of a signal (`process.on("SIGINT")`) is not called yet: the signal does what it does by default.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_platform::signal::{self, SIGNALS};
use ep9_vm::{Args, Cx, JsObject, JsResult, Local};

use super::{shared, uv};

/// `os.constants.signals`: a new object with no prototype.
pub(super) fn table<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
    let o = cx.new_object_with_proto(Local::null());
    for (name, n) in SIGNALS {
        cx.create_data_property_or_throw(o, *name, Local::int32(*n))?;
    }
    Ok(o)
}

/// `n.signals()`: a new [`table`].
pub(super) fn host_table<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(table(cx)?.into())
}

/// `process._kill(pid, signal)`: 0, or node's `errno`.
pub(super) fn kill<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    let (pid, sig) = (cx.to_int32(args.get(0))?, cx.to_int32(args.get(1))?);
    // It may end this process: what `print` wrote goes out first.
    rt.out.flush();
    Ok(Local::int32(match signal::kill(pid, sig) {
        Ok(()) => 0,
        Err(e) => uv::of(&e).1,
    }))
}

/// `process.abort()`: ends the process with SIGABRT (Windows: the status 134). node writes the 2 stacks
/// first; here is only the text of what happened.
pub(super) fn abort<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    rt.out.flush();
    rt.out.error_line("process.abort() was called");
    signal::abort()
}

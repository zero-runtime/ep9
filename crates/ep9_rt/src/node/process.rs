//! `process` (lane L5 design section 8, stage 3: "Rust + events"): the host functions here,
//! joined to an `EventEmitter` by `lib/process.js`.
//!
//! ```text
//!  make: events ─► lib/process.js (EventEmitter, n) ─► { process, hooks }
//!          K.mods["node:process"] = process; K.hooks = hooks
//!  n.reallyExit(code)   ExitState.stop = code (RT call C1), then terminate the isolate now
//!  n.nextTick(f, ...a)  K.ticks.push([f, ...a])                       (the turn's drain runs it)
//!  n.errors()           the record of lib/errors.js (K.mods["ep9:errors"]): node's
//!                       ERR_INVALID_ARG_TYPE for a bad argument of emitWarning
//!  hooks (the runtime calls them: turn.rs, runtime.rs)
//!    fatal(err, origin) ─► true if an 'uncaughtException' listener took the error
//!    beforeExit(code), exit(code)
//! ```
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{Args, Cx, ErrorKind, HostFn, IntrinsicId, JsObject, JsResult, Local};

use super::{get, k_of, object_of, shared};
use crate::keep;

/// The node version that `process.version` shows: the node that the e2e programs are checked
/// against (the setup-node pin of ci.yml). M4 exit items 3 and 4 compare ep9 to this node.
pub(crate) const NODE_VERSION: &str = "24.22.1";

/// node's name of the platform (`process.platform`, `os.platform()`).
pub(crate) fn platform() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    }
}

/// node's name of the CPU (`process.arch`, `os.arch()`).
pub(crate) fn arch() -> &'static str {
    match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        "x86" => "ia32",
        other => other,
    }
}

/// Makes `process`: `node:events`, then `lib/process.js` with the host functions; stores the
/// hooks in `K.hooks`. Gives the process object.
pub(crate) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let events = get(cx, k, "node:events")?;
    let rt = shared(cx)?;
    let table: [(&str, u32, HostFn); 12] = [
        ("env", 0, env),
        ("getExitCode", 0, get_exit_code),
        ("setExitCode", 1, set_exit_code),
        ("startExit", 0, start_exit),
        ("reallyExit", 1, really_exit),
        ("cwd", 0, cwd),
        ("nextTick", 1, next_tick),
        ("hrtimeNs", 0, hrtime_ns),
        ("hrtimeBigint", 0, hrtime_bigint),
        ("writeOut", 1, write_out),
        ("writeErr", 1, write_err),
        ("errors", 0, super::event_target::host_errors),
    ];
    let n = object_of(cx, &table, k.into())?;
    let v = cx.new_string(&format!("v{NODE_VERSION}"))?;
    cx.create_data_property_or_throw(n, "version", v)?;
    let versions = cx.new_object();
    let v = cx.new_string(NODE_VERSION)?;
    cx.create_data_property_or_throw(versions, "node", v)?;
    let v = cx.new_string(env!("CARGO_PKG_VERSION"))?;
    cx.create_data_property_or_throw(versions, "ep9", v)?;
    cx.create_data_property_or_throw(n, "versions", versions)?;
    let v = cx.new_string(arch())?;
    cx.create_data_property_or_throw(n, "arch", v)?;
    let v = cx.new_string(platform())?;
    cx.create_data_property_or_throw(n, "platform", v)?;
    let argv = cx.new_array();
    for (i, a) in (0u64..).zip(rt.proc.argv.iter()) {
        let s = cx.new_string(a)?;
        cx.create_data_property_index_or_throw(argv, i, s)?;
    }
    cx.create_data_property_or_throw(n, "argv", argv)?;
    let v = cx.new_string(&rt.proc.exec_path)?;
    cx.create_data_property_or_throw(n, "execPath", v)?;
    cx.create_data_property_or_throw(n, "pid", Local::number(f64::from(std::process::id())))?;
    let f = super::run_lib(cx, "node:process", include_str!("lib/process.js"))?;
    let r = cx.call(f, Local::undefined(), &[events, n.into()])?;
    let Some(r) = r.as_object() else {
        return Err(cx.throw_type_error("ep9_rt: lib/process.js gives no object"));
    };
    let process = cx.get(r, "process")?;
    let Some(hooks) = cx.get(r, "hooks")?.as_object() else {
        return Err(cx.throw_type_error("ep9_rt: lib/process.js gives no hooks"));
    };
    keep::set_hooks(cx, k, hooks)?;
    Ok(process)
}

/// Calls `K.hooks.fatal(err, origin)` (`origin` is `uncaughtException` or `unhandledRejection`):
/// true if an `uncaughtException` listener took the error. False with no process (then no
/// listener can exist).
pub(crate) fn fatal<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    err: Local<'s>,
    origin: &str,
) -> JsResult<bool> {
    let Some(f) = keep::hook(cx, k, "fatal")? else {
        return Ok(false);
    };
    let o = cx.new_string(origin)?;
    let r = cx.call(f, Local::undefined(), &[err, o.into()])?;
    Ok(cx.to_boolean(r))
}

/// Calls `K.hooks.rejected(reason, promise)`: `None` if an `unhandledRejection` listener took the
/// rejection, else the error of its uncaught error (node: a reason with no stack gets one).
pub(crate) fn rejected<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    reason: Local<'s>,
    promise: Local<'s>,
) -> JsResult<Option<Local<'s>>> {
    let Some(f) = keep::hook(cx, k, "rejected")? else {
        return Ok(Some(reason));
    };
    let r = cx.call(f, Local::undefined(), &[reason, promise])?;
    match r.as_object() {
        None => Ok(None),
        Some(o) => Ok(Some(cx.get(o, "error")?)),
    }
}

/// Emits `beforeExit` with `code` (only if `process` is made: else no listener exists).
pub(crate) fn before_exit<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, code: i32) -> JsResult<()> {
    if let Some(f) = keep::hook(cx, k, "beforeExit")? {
        cx.call(f, Local::undefined(), &[Local::int32(code)])?;
    }
    Ok(())
}

/// Emits `exit` with `code`, once per run (only if `process` is made).
pub(crate) fn exit_event<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, code: i32) -> JsResult<()> {
    if let Some(f) = keep::hook(cx, k, "exit")? {
        cx.call(f, Local::undefined(), &[Local::int32(code)])?;
    }
    Ok(())
}

/// True if `process` is made (its hooks are in `K.hooks`).
pub(crate) fn made<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<bool> {
    Ok(keep::hook(cx, k, "exit")?.is_some())
}

/// `n.env()`: a new object with the environment of the process (a copy made at the first read
/// of `process`; node's `process.env` is a live view).
fn env<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let o = cx.new_object();
    for (key, value) in std::env::vars_os() {
        if let (Some(key), Some(value)) = (key.to_str(), value.to_str()) {
            let v = cx.new_string(value)?;
            cx.create_data_property_or_throw(o, key, v)?;
        }
    }
    Ok(o.into())
}

/// `n.getExitCode()`: `process.exitCode` (undefined until set).
fn get_exit_code<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    Ok(match rt.exit.exit_code.get() {
        Some(c) => Local::int32(c),
        None => Local::undefined(),
    })
}

/// The largest safe integer, 2^53 - 1 (`Number.MAX_SAFE_INTEGER`).
const MAX_SAFE: f64 = 9_007_199_254_740_991.0;

/// An exit code from JS (`lib/process.js` checked it: undefined or a safe integer, as node's
/// check). A value out of the i32 range keeps its low 32 bits (ToInt32), as node's `int` exit
/// code (M: node 24.22.1 reads `process.exitCode = 2 ** 53 - 1` back as -1). For a safe
/// integer the i64 cast is exact and `as i32` keeps the low 32 bits (no fmod: H36). Any other
/// number (`lib/process.js` lets none through) gives 0.
fn code_of(v: Local<'_>) -> Option<i32> {
    let n = v.as_number()?;
    let t = n.trunc();
    if t.is_nan() || t.abs() > MAX_SAFE {
        return Some(0);
    }
    Some(t as i64 as i32)
}

/// `n.setExitCode(code)`: sets `process.exitCode` (undefined clears it).
fn set_exit_code<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    rt.exit.exit_code.set(code_of(args.get(0)));
    Ok(Local::undefined())
}

/// `n.startExit()`: true the first time (the `exit` event runs now), false after (node's
/// `process._exiting`).
fn start_exit<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    let first = !rt.exit.exit_emitted.replace(true);
    Ok(Local::boolean(first))
}

/// The most interrupt polls that [`really_exit`] makes. The VM polls once per budget of 10,000
/// units (`ep9_vm` `interp::BUDGET`), so a few more than that reach a poll; the bound only stops
/// a loop that never ends if the VM changes.
const MAX_POLLS: u32 = 1 << 20;

/// `n.reallyExit(code)`: stores `code` as the stop code (RT call C1: the end of the run reads
/// it first, so it wins over the status 1 of a termination), terminates the isolate and polls
/// at once, so no JS runs after the call: the termination cannot be caught, and `finally`
/// blocks do not run (node: `process.reallyExit` ends the process).
fn really_exit<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    rt.exit.stop.set(Some(code_of(args.get(0)).unwrap_or(0)));
    rt.terminate.terminate();
    // `Cx::poll_interrupt` takes one budget unit and polls when the budget is out (no `Cx` call
    // polls at once; an HH item could add one). The first poll sees the TERMINATE bit.
    for _ in 0..MAX_POLLS {
        cx.poll_interrupt()?;
    }
    Err(cx.throw_error(
        ErrorKind::Error,
        "ep9_rt: process.exit did not stop the isolate (this is an ep9 bug)",
    ))
}

/// `n.cwd()`.
fn cwd<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    let s = rt.proc.cwd.display().to_string();
    Ok(cx.new_string(&s)?.into())
}

/// `process.nextTick(callback, ...args)`: `[callback, ...args]` at the end of `K.ticks`.
fn next_tick<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = k_of(cx, &args)?;
    let f = args.get(0);
    if !f.is_callable() {
        return Err(super::arg_type_error(cx, "callback", "function", f));
    }
    let e = cx.new_array();
    cx.create_data_property_index_or_throw(e, 0, f)?;
    for (at, i) in (1..).zip(1..args.len()) {
        cx.create_data_property_index_or_throw(e, at, args.get(i))?;
    }
    let rt = shared(cx)?;
    keep::push_tick(cx, k, e, &rt.ticks_maybe)?;
    Ok(Local::undefined())
}

/// The ns since the runtime started.
fn since_start(cx: &mut Cx<'_>) -> JsResult<u128> {
    let rt = shared(cx)?;
    Ok(rt.proc.start.elapsed().as_nanos())
}

/// `n.hrtimeNs()`: the ns since the runtime started, as a number (exact for 104 days).
fn hrtime_ns<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let ns = since_start(cx)?;
    Ok(Local::number(ns as f64))
}

/// `process.hrtime.bigint()`.
fn hrtime_bigint<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let ns = since_start(cx)?;
    cx.bigint_from_i128(i128::try_from(ns).unwrap_or(i128::MAX))
}

/// The Table 71 row of Uint8 (`ep9_vm` abi/typed.rs: the element types).
const UINT8_ROW: u8 = 1;

/// The byte size of the elements of each Table 71 row (`ep9_vm` abi/typed.rs).
const ELEMENT_SIZES: [u64; 12] = [1, 1, 1, 2, 2, 4, 4, 8, 8, 2, 4, 8];

/// True if `v` is a TypedArray or a DataView (the views that [`chunk_bytes`] takes).
pub(crate) fn is_view<'s>(cx: &Cx<'s>, v: Local<'s>) -> bool {
    v.is_object() && (cx.typed_array_element(v).is_some() || cx.is_data_view(v))
}

/// The bytes of a chunk for `process.stdout.write` and the fs writes: a string as UTF-8; a
/// TypedArray or a DataView as the bytes that it views (node's form: a `Uint16Array` gives 2
/// bytes per element, in the memory order). A view that is out of bounds (a detached buffer
/// included) gives no bytes.
pub(crate) fn chunk_bytes<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Vec<u8>> {
    if let Some(s) = v.as_string() {
        return Ok(cx.to_rust_string(s)?.into_bytes());
    }
    if !is_view(cx, v) {
        return Err(super::arg_type_error(
            cx,
            "chunk",
            "string or an instance of Buffer, TypedArray, or DataView",
            v,
        ));
    }
    // A Uint8Array is read as it is; any other view through a Uint8Array on the same buffer,
    // byte offset and byte length.
    let (bytes, n): (Local<'s>, u64) = match cx.typed_array_element(v) {
        Some(UINT8_ROW) => (v, cx.typed_array_length(v)?.unwrap_or(0)),
        Some(row) => {
            let len = cx.typed_array_length(v)?.unwrap_or(0);
            let size = ELEMENT_SIZES.get(usize::from(row)).copied().unwrap_or(1);
            let len = len.saturating_mul(size);
            if len == 0 {
                // No bytes (an empty or out-of-bounds view): no view to make.
                (v, 0)
            } else {
                let buffer = cx.typed_array_buffer(v)?;
                let offset = cx.typed_array_byte_offset(v)?;
                (uint8_view(cx, buffer, offset, len)?, len)
            }
        }
        None => match (cx.data_view_byte_offset(v)?, cx.data_view_byte_length(v)?) {
            (Some(offset), Some(len)) if len > 0 => {
                let buffer = cx.data_view_buffer(v)?;
                (uint8_view(cx, buffer, offset, len)?, len)
            }
            _ => (v, 0),
        },
    };
    let mut out: Vec<u8> = Vec::with_capacity(usize::try_from(n).unwrap_or(0));
    let Some(o) = bytes.as_object() else {
        return Ok(out);
    };
    for i in 0..n {
        let b = cx.get_index(o, i)?;
        let b = cx.to_number(b)?;
        out.push(b as u8);
    }
    Ok(out)
}

/// A new `Uint8Array` (the realm's own prototype, not the global binding) on `buffer` from
/// `offset`, `len` bytes.
fn uint8_view<'s>(
    cx: &mut Cx<'s>,
    buffer: Local<'s, JsObject>,
    offset: u64,
    len: u64,
) -> JsResult<Local<'s>> {
    let proto = cx.intrinsic(IntrinsicId::Uint8ArrayPrototype);
    Ok(cx
        .new_typed_array(proto, UINT8_ROW, buffer, offset, Some(len))?
        .into())
}

/// `n.writeOut(chunk)`: to stdout (sync).
fn write_out<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let bytes = chunk_bytes(cx, args.get(0))?;
    let rt = shared(cx)?;
    rt.out.print(&bytes);
    Ok(Local::boolean(true))
}

/// `n.writeErr(chunk)`: to stderr (sync).
fn write_err<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let bytes = chunk_bytes(cx, args.get(0))?;
    let rt = shared(cx)?;
    rt.out.print_err(&bytes);
    Ok(Local::boolean(true))
}

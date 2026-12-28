//! `process` (lane L5 design section 8, stage 3: "Rust + events"): the host functions here,
//! joined to an `EventEmitter` by `lib/process.js`.
//!
//! ```text
//!  make: events ─► lib/process.js (EventEmitter, n) ─► { process, hooks }
//!          K.mods["node:process"] = process; K.hooks = hooks
//!  n.reallyExit(code)   ExitState.stop = code (RT call C1), then terminate the isolate now
//!  n.nextTick(f, ...a)  K.ticks.push([f, ...a])                       (the turn's drain runs it)
//!  n.errors()           the record of errors/ (K.mods["ep9:errors"]): node's
//!                       ERR_INVALID_ARG_TYPE for a bad argument of emitWarning
//!  hooks (the runtime calls them: turn.rs, runtime.rs)
//!    fatal(err, origin) ─► true if an 'uncaughtException' listener took the error
//!    beforeExit(code), exit(code)
//!    signal(id)                    signals.rs: a signal came that the program listens to
//!    stream(id, kind, value, data) stdio.rs: a read or a write of a standard stream ended
//!    console(fd, text), clear()     stdio.rs: a text of the console for a stream
//!  consoleState(fd, known) ─► K.console  stdio.rs: how the console writes now
//!  the calls of the system: sys.rs, signals.rs; the streams: stdio.rs, lib/tty.js; what few
//!  programs use: lib/process_more.js, loaded at its first use
//! ```
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{Args, Cx, ErrorKind, HostFn, JsObject, JsResult, Local, PropertyDescriptor};

use super::{addon, fs, get, k_of, object_of, shared, signals, stdio, sys, uv};
use crate::keep;

/// The node version that `process.version` shows: the node that the e2e programs are checked
/// against (the setup-node pin of ci.yml). M4 exit items 3 and 4 compare ep9 to this node.
pub(crate) const NODE_VERSION: &str = "24.22.1";

/// Not a module id: the record of `lib/process_more.js`.
pub(crate) const MORE: &str = "ep9:process_more";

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
    let table: [(&str, u32, HostFn); 29] = [
        ("load", 1, super::host_load),
        ("loaded", 1, loaded),
        ("keepEnv", 2, keep_env),
        ("builtin", 1, builtin),
        ("title", 0, title),
        ("setTitle", 1, set_title),
        ("ppid", 0, sys::ppid),
        ("mainModule", 0, main_module),
        ("exiting", 0, exiting),
        ("setExiting", 1, set_exiting),
        ("setTimeZone", 1, sys::set_time_zone),
        ("signals", 0, signals::host_table),
        ("watchSignal", 1, signals::watch),
        ("unwatchSignal", 1, signals::unwatch),
        ("kill", 0, signals::kill),
        ("abort", 0, signals::abort),
        ("dlopen", 0, addon::dlopen),
        ("isTTY", 1, stdio::is_tty),
        ("loadEnvFile", 0, super::dotenv::load_env_file),
        ("env", 0, env),
        ("getExitCode", 0, get_exit_code),
        ("setExitCode", 1, set_exit_code),
        ("startExit", 0, start_exit),
        ("reallyExit", 1, really_exit),
        ("cwd", 0, cwd),
        ("nextTick", 1, next_tick),
        ("hrtimeNs", 0, hrtime_ns),
        ("hrtimeBigint", 0, hrtime_bigint),
        ("errors", 0, super::event_target::host_errors),
    ];
    let n = object_of(cx, &table, k.into())?;
    let v = cx.new_string(&format!("v{NODE_VERSION}"))?;
    cx.create_data_property_or_throw(n, "version", v)?;
    let versions = cx.new_object();
    for (name, v) in VERSIONS {
        let v = cx.new_string(v)?;
        let fixed = PropertyDescriptor::data(v.into(), false, true, true);
        cx.define_property_or_throw(versions, *name, fixed)?;
    }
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
    let console = cx.get(r, "consoleState")?;
    keep::set_console_fn(cx, k, console)?;
    rt.stdio.process_made();
    super::worker::set_process(cx, k, process)?;
    Ok(process)
}

/// `process.versions`: node and ep9, and the 3 parts of node that programs ask for and whose
/// behaviour ep9 has (the module version, the system errors and signals of libuv, the errors of V8).
const VERSIONS: &[(&str, &str)] = &[
    ("node", NODE_VERSION),
    ("ep9", env!("CARGO_PKG_VERSION")),
    ("modules", "137"),
    // (in a build with no addons too: node has it with `--no-addons`)
    ("napi", "10"),
    ("uv", "1.52.1"),
    ("v8", "13.6.233.17-node.58"),
];

/// Makes the record of `lib/process_more.js`.
pub(super) fn make_more<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let process = get(cx, k, "node:process")?;
    let errors = get(cx, k, uv::RECORD)?;
    let n = object_of(cx, &sys::PROCESS, k.into())?;
    let table: [(&str, u32, HostFn); 12] = [
        ("load", 1, super::host_load),
        ("errors", 0, super::event_target::host_errors),
        ("signals", 0, signals::host_table),
        ("hasStreams", 0, stdio::has_streams),
        ("alive", 0, alive),
        ("nodeConfig", 0, node_config),
        ("writeErr", 1, write_err),
        ("chdir", 1, sys::chdir),
        ("umask", 1, sys::umask),
        ("ids", 0, sys::ids),
        ("memory", 0, sys::memory),
        ("rawDebug", 1, sys::raw_debug),
    ];
    for (name, length, f) in table {
        let f = cx.new_builtin_closure(f, name, length, k);
        cx.create_data_property_or_throw(n, name, f)?;
    }
    let f = super::run_lib(
        cx,
        "node:internal/process",
        include_str!("lib/process_more.js"),
    )?;
    cx.call(f, Local::undefined(), &[process, n.into(), errors])
}

/// The key of `[process.env, the object behind it]` in `K.mods`.
const ENV: &str = "ep9:env";

/// `n.keepEnv(proxy, env)`: for [`clone_form`].
fn keep_env<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = k_of(cx, &args)?;
    let pair = cx.new_array();
    for i in 0..2 {
        cx.create_data_property_index_or_throw(pair, i as u64, args.get(i))?;
    }
    keep::mods_set(cx, k, ENV, pair.into())?;
    Ok(Local::undefined())
}

/// What a structured clone copies for `o`: for `process.env`, which is a Proxy here and none in node, the
/// object behind it; else `o`.
pub(crate) fn clone_form<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
) -> JsResult<Local<'s, JsObject>> {
    if !cx.is_proxy(o) {
        return Ok(o);
    }
    let k = keep::of_global(cx)?;
    let Some(pair) = keep::mods_get(cx, k, ENV)?.and_then(|p| p.as_object()) else {
        return Ok(o);
    };
    let (proxy, env) = (cx.get_index(pair, 0)?, cx.get_index(pair, 1)?);
    Ok(match env.as_object() {
        Some(env) if proxy.is_same_bits(&o) => env,
        _ => o,
    })
}

/// `n.loaded(id)`: what `n.load(id)` gives if it was made before, else undefined.
fn loaded<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = k_of(cx, &args)?;
    let id = super::string_arg(cx, args.get(0), "id")?;
    Ok(keep::mods_get(cx, k, &id)?.unwrap_or(Local::undefined()))
}

/// `n.nodeConfig()`: the text of `lib/node_config.json`.
fn node_config<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(cx.new_string(include_str!("lib/node_config.json"))?.into())
}

/// `n.alive()`: `[timers, immediates]` that keep the process alive.
fn alive<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (timers, immediates) = shared(cx)?.lp.refed();
    let a = cx.new_array();
    for (i, n) in [(0, timers), (1, immediates)] {
        cx.create_data_property_index_or_throw(a, i, Local::number(n as f64))?;
    }
    Ok(a.into())
}

/// `n.builtin(id)`: the exports of a built-in module (rule R1), or undefined for another id.
fn builtin<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    use crate::module::builtin::{Builtin, lookup};
    let k = k_of(cx, &args)?;
    let id = super::string_arg(cx, args.get(0), "id")?;
    match lookup(&id) {
        Builtin::Known(name) => get(cx, k, &name),
        _ => Ok(Local::undefined()),
    }
}

/// The getter of `process.title`: `node` until the program sets one.
fn title<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    let t = rt.proc.title.borrow();
    Ok(cx.new_string(t.as_deref().unwrap_or("node"))?.into())
}

/// `n.setTitle(title)`: also the name that the system shows.
fn set_title<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let title = cx.to_rust_string(args.get(0))?;
    let rt = shared(cx)?;
    // (node: the title of a worker is a value of its own)
    if !rt.workers.is_worker() {
        ep9_os::set_title(&title);
    }
    *rt.proc.title.borrow_mut() = Some(title);
    Ok(Local::undefined())
}

/// `n.mainModule()`: the module object of a CommonJS entry, or undefined.
fn main_module<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = k_of(cx, &args)?;
    keep::main_module(cx, k)
}

/// The getter of `process._exiting`.
fn exiting<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::boolean(shared(cx)?.exit.exit_emitted.get()))
}

/// The setter of `process._exiting`.
fn set_exiting<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let on = cx.to_boolean(args.get(0));
    shared(cx)?.exit.exit_emitted.set(on);
    if on {
        // (`process.exit`: the event `exit` comes next)
        let k = k_of(cx, &args)?;
        fs::last_calls(cx, k)?;
    }
    Ok(Local::undefined())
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
    if let Some(f) = keep::hook(cx, k, "fatal")? {
        let o = cx.new_string(origin)?;
        let r = cx.call(f, Local::undefined(), &[err, o.into()])?;
        if cx.to_boolean(r) {
            return Ok(true);
        }
    }
    read_for_report(cx, err)?;
    Ok(false)
}

/// Before the report of the uncaught error `err`: its `stack` is read, as in node, so a
/// `prepareStackTrace` of the program makes the text of the report. If that throws, the report has the
/// engine's own text, and if it gives no string, the usual lines of the frames.
pub(crate) fn read_for_report<'s>(cx: &mut Cx<'s>, err: Local<'s>) -> JsResult<()> {
    let Some(e) = err.as_object().filter(|_| cx.is_error(err)) else {
        return Ok(());
    };
    let lines = cx.stack_lines(e);
    if let Err(t) = cx.get(e, "stack") {
        cx.catch_exception(t)?;
    }
    let is_no_text = cx.stack_value(e).is_some_and(|v| v.as_string().is_none());
    let place = crate::module::place_of(cx, err);
    if let Some(rt) = crate::state::current() {
        rt.uncaught_place.replace(place);
        rt.uncaught_lines
            .replace((is_no_text && !lines.is_empty()).then_some(lines));
    }
    Ok(())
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

/// Emits `exit` with `code`, once per run (only if `process` is made), then makes the calls of `node:fs` that
/// wait for their turn.
pub(crate) fn exit_event<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, code: i32) -> JsResult<()> {
    if let Some(f) = keep::hook(cx, k, "exit")? {
        cx.call(f, Local::undefined(), &[Local::int32(code)])?;
        stdio::hand_over(cx, k)?;
    }
    fs::last_calls(cx, k)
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
    let rt = shared(cx)?;
    if let Some(pairs) = rt.workers.env() {
        // A worker: the pairs that its parent gave it.
        for (key, value) in pairs {
            let v = cx.new_string(value)?;
            cx.create_data_property_or_throw(o, key.as_str(), v)?;
        }
        return Ok(o.into());
    }
    for (key, value) in std::env::vars_os() {
        let (key, value) = (key.to_string_lossy(), value.to_string_lossy());
        // (Windows keeps the current folder of each drive in names like `=C:`: node does not list them)
        if !key.starts_with('=') {
            let v = cx.new_string(&value)?;
            cx.create_data_property_or_throw(o, &*key, v)?;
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
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    let first = !rt.exit.exit_emitted.replace(true);
    if first {
        let k = k_of(cx, &args)?;
        fs::last_calls(cx, k)?;
    }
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
    let k = k_of(cx, &args)?;
    // (an error, a full stack, stops no exit: `run_main` does both again)
    let _ = fs::last_calls(cx, k);
    let _ = stdio::hand_over(cx, k);
    rt.exit.stop.set(Some(code_of(args.get(0)).unwrap_or(0)));
    Err(stop(cx, &rt))
}

/// Terminates the isolate now: the throw that goes on to the end of the turn, past each `catch`.
pub(super) fn stop(cx: &mut Cx<'_>, rt: &crate::state::Shared) -> ep9_vm::Throw {
    rt.terminate.terminate();
    // `Cx::poll_interrupt` takes one budget unit and polls when the budget is out (no `Cx` call
    // polls at once; an HH item could add one). The first poll sees the TERMINATE bit.
    for _ in 0..MAX_POLLS {
        if let Err(t) = cx.poll_interrupt() {
            return t;
        }
    }
    cx.throw_error(
        ErrorKind::Error,
        "ep9_rt: process.exit did not stop the isolate (this is an ep9 bug)",
    )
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
    let mut out: Vec<u8> = Vec::new();
    if let Some((buffer, start, len)) = crate::web::buffer_source(cx, v)? {
        cx.read_buffer_bytes(buffer, start, len, &mut out)?;
    }
    Ok(out)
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
    stdio::print_behind(&rt, 2, &bytes);
    Ok(Local::boolean(true))
}

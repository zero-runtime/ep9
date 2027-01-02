// Copyright Joyent, Inc. and other Node contributors.
//
// Permission is hereby granted, free of charge, to any person obtaining a
// copy of this software and associated documentation files (the
// "Software"), to deal in the Software without restriction, including
// without limitation the rights to use, copy, modify, merge, publish,
// distribute, sublicense, and/or sell copies of the Software, and to permit
// persons to whom the Software is furnished to do so, subject to the
// following conditions:
//
// The above copyright notice and this permission notice shall be included
// in all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS
// OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
// MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN
// NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
// DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
// OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE
// USE OR OTHER DEALINGS IN THE SOFTWARE.
//
// Ported for ep9 from Node.js (v24.22.1).

//! `node:process` (and global `process`) in Rust (`HostTable` form) on `node:events`.
//!
//! ```text
//!  make: node:events ─► Process prototype + HostTable members + env Proxy ─► K.mods["node:process"]
//!        K.hooks = hooks (HostTable); K.console = console::console_state
//!  reallyExit(code)     ExitState.stop = code (RT call C1), then terminate the isolate now
//!  nextTick(f, ...a)    K.ticks.push([f, ...a])                       (the turn's drain runs it)
//!  hooks (the runtime calls them: turn.rs, runtime.rs, stdio.rs, signals.rs)
//!    fatal(err, origin) ─► true if an 'uncaughtException' listener took the error
//!    rejected(reason, promise) ─► undefined if handled, else { error }
//!    beforeExit(code), exit(code)
//!    signal(id)                    signals.rs: a watched signal arrived
//!    stream(id, kind, val, data)   stdio.rs: a read or write of a standard stream ended
//!    console(fd, text), clear()    stdio.rs: console writes & console.clear()
//!  consoleState(fd, known) ─► K.console  stdio.rs: how the console writes now
//! ```
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

mod console;
mod env;
mod execve;
mod more;
mod report;
mod warning;
mod worker;

use ep9_vm::{
    Args, Cx, ErrorKind, HostForm, HostTable, IntrinsicId, JsArray, JsObject, JsResult, Local,
    PropAttrs, PropertyDescriptor, WellKnownSymbol,
};

use super::buffer::check::old_kind;
use super::errors::{self, validate};
use super::{addon, dotenv, fs, get, shared, signals, stdio};
use crate::{keep, state};

pub(super) use console::own_stream;
pub(crate) use env::{SharedEnv, Sharing, clone_form, share};
pub(crate) use more::freeze_one;
pub(crate) use worker::apply as apply_worker;

const FILE: &str = "node:internal/process/per_thread";
const FILE_SIGNALS: &str = "node:internal/process/signal";

/// The node version that `process.version` shows: the node that the e2e programs are checked
/// against (the setup-node pin of ci.yml). M4 exit items 3 and 4 compare ep9 to this node.
pub(crate) const NODE_VERSION: &str = "24.22.1";
pub(crate) const NODE_VERSION_V: &str = "v24.22.1";

/// The largest safe integer, 2^53 - 1 (`Number.MAX_SAFE_INTEGER`).
pub(super) const MAX_SAFE: f64 = 9_007_199_254_740_991.0;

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

/// `process.versions`: node and ep9, and the 3 parts of node that programs ask for and whose
/// behaviour ep9 has (the module version, the system errors and signals of libuv, the errors of V8),
/// and the one that says that node:crypto is there.
const VERSIONS: &[(&str, &str)] = &[
    ("node", NODE_VERSION),
    ("ep9", env!("CARGO_PKG_VERSION")),
    ("modules", "137"),
    // (in a build with no addons too: node has it with `--no-addons`)
    ("napi", "10"),
    ("uv", "1.52.1"),
    ("v8", "13.6.233.17-node.58"),
    // (node's answer for a library that is not OpenSSL itself: `GetOpenSSLVersion`, src/node_metadata.cc)
    ("openssl", "0.0.0"),
];

// ---- shared record slots (`proc_data`) -----------------------------------------------------------

pub(super) const KEEP: u64 = 0;
pub(super) const PROCESS: u64 = 1;
pub(super) const EE_EMIT: u64 = 2;
pub(super) const ENV_PROXY: u64 = 3;
pub(super) const ENV_TARGET: u64 = 4;
pub(super) const FORCED: u64 = 5;
pub(super) const MAIN_MODULE: u64 = 6;
pub(super) const CAPTURE_FN: u64 = 7;
pub(super) const STDIO_REC: u64 = 8;
pub(super) const STREAM_0: u64 = 9;
pub(super) const STREAM_1: u64 = 10;
pub(super) const STREAM_2: u64 = 11;
pub(super) const GET_STDOUT: u64 = 12;
pub(super) const GET_STDERR: u64 = 13;
pub(super) const FW_STATE: u64 = 14;
pub(super) const FW_FILE: u64 = 15;
pub(super) const FW_MASK: u64 = 16;
pub(super) const FW_READY: u64 = 17;
pub(super) const FW_WRITE: u64 = 18;
pub(super) const OTHER_1: u64 = 19;
pub(super) const OTHER_2: u64 = 20;
pub(super) const BOUND_1: u64 = 21;
pub(super) const BOUND_2: u64 = 22;
pub(super) const QUIET_1: u64 = 23;
pub(super) const QUIET_2: u64 = 24;
pub(super) const WATCHES: u64 = 25;
pub(super) const FINALIZATION: u64 = 26;
pub(super) const FLAGS: u64 = 27;
pub(super) const REPORT: u64 = 28;
pub(super) const WARN_HELPER: u64 = 29;
pub(super) const CWD_VER: u64 = 30;
pub(super) const CWD_STR: u64 = 31;
pub(super) const TPL_MEM: u64 = 32;
pub(super) const TPL_CPU: u64 = 33;
pub(super) const TPL_RUSAGE: u64 = 34;
pub(super) const UNHANDLED_CTOR: u64 = 35;
pub(super) const OBJ_TO_STR: u64 = 36;
pub(super) const FN_TO_STR: u64 = 37;
const SLOTS: usize = 38;

pub(super) fn data_of<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<Local<'s, JsArray>> {
    cx.closure_data(args.callee())
        .as_array()
        .ok_or_else(|| cx.throw_type_error("ep9_rt: process closure has no record"))
}

pub(super) fn keep_of<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
) -> JsResult<Local<'s, JsObject>> {
    cx.dense_element(data, KEEP)
        .and_then(|v| v.as_object())
        .ok_or_else(|| cx.throw_type_error("ep9_rt: process record has no keep"))
}

pub(super) fn proc_of<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
) -> JsResult<Local<'s, JsObject>> {
    cx.dense_element(data, PROCESS)
        .and_then(|v| v.as_object())
        .ok_or_else(|| cx.throw_type_error("ep9_rt: process record has no process"))
}

pub(super) fn set_slot<'s>(
    cx: &mut Cx<'s>,
    arr: Local<'s, JsArray>,
    slot: u64,
    val: Local<'s>,
) -> JsResult<()> {
    let _ = cx.set_index(arr, slot, val, true)?;
    Ok(())
}

// ---- shared non-generic property & template helpers (saves .text across process/* and os) --------

#[inline(never)]
pub(in crate::node) fn put_prop<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    key: &str,
    val: Local<'s>,
) -> JsResult<()> {
    cx.create_data_property_or_throw(o, key, val)
}

#[inline(never)]
pub(in crate::node) fn put_props<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    pairs: &[(&str, Local<'s>)],
) -> JsResult<()> {
    for &(k, v) in pairs {
        cx.create_data_property_or_throw(o, k, v)?;
    }
    Ok(())
}

#[inline(never)]
pub(in crate::node) fn put_nums<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    pairs: &[(&str, f64)],
) -> JsResult<()> {
    for &(k, n) in pairs {
        cx.create_data_property_or_throw(o, k, Local::number(n))?;
    }
    Ok(())
}

#[inline(never)]
pub(in crate::node) fn put_strs<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    pairs: &[(&str, &str)],
) -> JsResult<()> {
    for &(k, s) in pairs {
        let v = cx.new_string(s)?;
        cx.create_data_property_or_throw(o, k, v)?;
    }
    Ok(())
}

#[inline(never)]
pub(in crate::node) fn def_ro<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    key: &str,
    val: Local<'s>,
    configurable: bool,
) -> JsResult<()> {
    cx.define_property_or_throw(
        o,
        key,
        PropertyDescriptor::data(val, false, true, configurable),
    )
}

#[inline(never)]
pub(in crate::node) fn push_idx<'s>(
    cx: &mut Cx<'s>,
    a: Local<'s, JsArray>,
    i: u64,
    val: Local<'s>,
) -> JsResult<()> {
    cx.create_data_property_index_or_throw(a, i, val)
}

/// Lazy object template cached in `data[slot]` (supports up to 16 fields with zero monomorphization).
#[inline(never)]
pub(in crate::node) fn template_of<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
    slot: u64,
    names: &[&str],
) -> JsResult<Local<'s, JsObject>> {
    if let Some(t) = cx
        .record_item(data, slot as usize)
        .and_then(|v| v.as_object())
    {
        return Ok(t);
    }
    let proto = cx.intrinsic(IntrinsicId::ObjectPrototype);
    let empty = cx.key("");
    let mut buf = [(empty, Local::undefined()); 16];
    let count = names.len().min(buf.len());
    if let Some(dst) = buf.get_mut(..count) {
        for (pair, &name) in dst.iter_mut().zip(names) {
            pair.0 = cx.key(name);
        }
        let tpl = cx.new_template(proto, dst);
        if !cx.set_dense_item(data, slot, tpl) {
            cx.create_data_property_index_or_throw(data, slot, tpl)?;
        }
        return Ok(tpl);
    }
    Ok(cx.new_object())
}

#[cold]
#[inline(never)]
fn object_from_slow<'s>(
    cx: &mut Cx<'s>,
    proto: Option<Local<'s>>,
    names: &[&str],
    vals: &[Local<'s>],
) -> JsResult<Local<'s, JsObject>> {
    let o = match proto {
        Some(p) => cx.new_object_with_proto(p),
        None => cx.new_object(),
    };
    for (&name, &val) in names.iter().zip(vals) {
        cx.create_data_property_or_throw(o, name, val)?;
    }
    Ok(o)
}

#[inline]
pub(in crate::node) fn object_from_template<'s>(
    cx: &mut Cx<'s>,
    tpl: Local<'s, JsObject>,
    names: &[&str],
    vals: &[Local<'s>],
) -> JsResult<Local<'s, JsObject>> {
    if let Some(o) = cx.new_object_from(tpl, vals) {
        return Ok(o);
    }
    object_from_slow(cx, None, names, vals)
}

#[inline]
pub(in crate::node) fn object_from_template_below<'s>(
    cx: &mut Cx<'s>,
    proto: Local<'s>,
    tpl: Local<'s, JsObject>,
    names: &[&str],
    vals: &[Local<'s>],
) -> JsResult<Local<'s, JsObject>> {
    if let Some(o) = cx.new_object_below(proto, tpl, vals) {
        return Ok(o);
    }
    object_from_slow(cx, Some(proto), names, vals)
}

// ---- HostForm fast paths -------------------------------------------------------------------------

/// Fast path for `process.cwd()` with no host frame when the directory version counter matches
/// the cached JS string.
struct ShortCwd;

impl HostForm for ShortCwd {
    #[inline(always)]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        _this: Local<'s>,
        data: Local<'s>,
        _b: Local<'s>,
    ) -> Option<Local<'s>> {
        let data = data.as_array()?;
        let ver = state::with_current(|rt| rt.proc.cwd.version())??;
        let cached_ver = cx.record_item(data, CWD_VER as usize)?.as_number()?;
        if cached_ver == ver as f64 {
            let s = cx.record_item(data, CWD_STR as usize)?;
            if s.is_string() {
                return Some(s);
            }
        }
        None
    }
}

/// Fast path for `process.stdin`, `process.stdout`, `process.stderr` once created.
struct ShortStream<const SLOT: u64>;

impl<const SLOT: u64> HostForm for ShortStream<SLOT> {
    #[inline(always)]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        _this: Local<'s>,
        data: Local<'s>,
        _b: Local<'s>,
    ) -> Option<Local<'s>> {
        let s = cx.record_item(data.as_array()?, SLOT as usize)?;
        (!s.is_undefined()).then_some(s)
    }
}

// ---- HostTables ----------------------------------------------------------------------------------

old_kind! {
    cwd_fn => cwd_steps;
    next_tick_fn => next_tick_steps;
    load_env_file_fn => load_env_file_steps;
    hrtime_fn => hrtime_steps;
    hrtime_bigint_fn => hrtime_bigint_steps;
    get_builtin_module_fn => get_builtin_module_steps;
    set_capture_fn => more::set_capture_callback_steps;
    has_capture_fn => more::has_capture_callback_steps;
    memory_usage_fn => more::memory_usage_steps;
    resource_usage_fn => more::resource_usage_steps;
    open_stdin_fn => more::open_stdin_steps;
    execve_fn => execve::steps;
    cpu_usage_fn => more::cpu_usage_steps;
    thread_cpu_usage_fn => more::thread_cpu_usage_steps;
    set_source_maps_fn => more::set_source_maps_enabled_steps;
    ref_fn => more::ref_steps;
    unref_fn => more::unref_steps;
    binding_fn => more::binding_steps;
    kill_fn => more::kill_steps;
    chdir_fn => more::chdir_steps;
    umask_fn => more::umask_steps;
    raw_debug_fn => more::raw_debug_steps;
    emit_warning_fn => warning::emit_warning_steps;
    exit_fn => exit_steps;
    stdin_get_fn => console::stream_get_steps::<0>;
    stdout_get_fn => console::stream_get_steps::<1>;
    stderr_get_fn => console::stream_get_steps::<2>;
}

#[cfg(not(windows))]
old_kind! {
    set_uid_fn => more::set_id_steps::<0>;
    set_euid_fn => more::set_id_steps::<1>;
    set_gid_fn => more::set_id_steps::<2>;
    set_egid_fn => more::set_id_steps::<3>;
    set_groups_fn => more::set_groups_steps;
    init_groups_fn => more::init_groups_steps;
}

fn process_ctor<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(nt_obj) = nt.as_object() {
        return cx
            .ordinary_create_from_constructor(nt_obj, IntrinsicId::ObjectPrototype)
            .map(Into::into);
    }
    Ok(Local::undefined())
}

fn process_class_table(t: &mut HostTable) {
    t.file(FILE);
    t.function_class("process", 0, process_ctor);
}

fn features_table(t: &mut HostTable) {
    t.file(FILE);
    let all = PropAttrs::ALL;
    t.boolean("inspector", false).attrs(all);
    t.boolean("debug", false).attrs(all);
    t.boolean("uv", true).attrs(all);
    t.boolean("ipv6", true).attrs(all);
    t.boolean("tls_alpn", true).attrs(all);
    t.boolean("tls_sni", true).attrs(all);
    t.boolean("tls_ocsp", true).attrs(all);
    t.boolean("tls", true).attrs(all);
    t.boolean("openssl_is_boringssl", true).attrs(all);
    t.getter("cached_builtins", feature_true).enumerable();
    t.getter("require_module", feature_true).enumerable();
    t.getter("quic", feature_false).enumerable();
    t.getter("typescript", feature_typescript)
        .named("get")
        .enumerable();
}

fn hrtime_bigint_table(t: &mut HostTable) {
    t.file(FILE);
    t.method("bigint", 0, hrtime_bigint_fn)
        .named("hrtimeBigInt")
        .attrs(PropAttrs::ALL)
        .constructs();
}

fn memory_usage_rss_table(t: &mut HostTable) {
    t.file(FILE);
    t.method("rss", 0, more::rss).attrs(PropAttrs::ALL);
}

fn process_members_table(t: &mut HostTable) {
    t.file(FILE);
    let all = PropAttrs::ALL;
    let non_cfg_enum = PropAttrs {
        writable: false,
        enumerable: true,
        configurable: false,
    };

    t.accessor("title", get_title, set_title).enumerable();
    t.accessor("ppid", get_ppid, set_ppid_noop).enumerable();
    t.accessor("_exiting", get_exiting, set_exiting)
        .enumerable();
    t.accessor("mainModule", get_main_module, set_main_module)
        .enumerable();
    t.accessor("exitCode", get_exit_code, set_exit_code)
        .attrs(non_cfg_enum);

    t.method("cwd", 0, cwd_fn)
        .named("wrappedCwd")
        .attrs(all)
        .constructs()
        .short::<ShortCwd>(0);
    t.method("nextTick", 1, next_tick_fn)
        .attrs(all)
        .constructs();
    t.method("loadEnvFile", 0, load_env_file_fn)
        .attrs(all)
        .constructs();
    t.method("hrtime", 1, hrtime_fn).attrs(all).constructs();
    t.method("uptime", 0, uptime).attrs(all);

    t.getter("stdout", stdout_get_fn)
        .named("getStdout")
        .enumerable()
        .constructs()
        .short_getter::<ShortStream<STREAM_1>>();
    t.getter("stdin", stdin_get_fn)
        .named("getStdin")
        .enumerable()
        .constructs()
        .short_getter::<ShortStream<STREAM_0>>();
    t.getter("stderr", stderr_get_fn)
        .named("getStderr")
        .enumerable()
        .constructs()
        .short_getter::<ShortStream<STREAM_2>>();

    t.method("_kill", 0, signals::kill).attrs(all);
    t.method("abort", 0, signals::abort).attrs(all);
    t.method("dlopen", 0, addon::dlopen).attrs(all);
    t.method("getBuiltinModule", 1, get_builtin_module_fn)
        .attrs(all)
        .constructs();
    t.method("_fatalException", 2, fatal_exception)
        .named("")
        .attrs(all);
    t.method("setUncaughtExceptionCaptureCallback", 1, set_capture_fn)
        .attrs(all)
        .constructs();
    t.method("hasUncaughtExceptionCaptureCallback", 0, has_capture_fn)
        .attrs(all)
        .constructs();

    t.method("memoryUsage", 0, memory_usage_fn)
        .attrs(all)
        .constructs();
    t.method("resourceUsage", 0, resource_usage_fn)
        .attrs(all)
        .constructs();
    t.method("constrainedMemory", 0, more::constrained_memory)
        .attrs(all);
    t.method("availableMemory", 0, more::available_memory)
        .attrs(all);
    t.method("getActiveResourcesInfo", 0, more::get_active_resources_info)
        .attrs(all);
    t.method("_getActiveHandles", 0, more::get_active_handles)
        .attrs(all);
    t.method("_getActiveRequests", 0, more::get_active_requests)
        .attrs(all);
    t.method("openStdin", 0, open_stdin_fn)
        .named("")
        .attrs(all)
        .constructs();
    t.method("execve", 1, execve_fn).attrs(all).constructs();
    t.method("cpuUsage", 1, cpu_usage_fn)
        .attrs(all)
        .constructs();
    t.method("threadCpuUsage", 1, thread_cpu_usage_fn)
        .attrs(all)
        .constructs();
    t.method("setSourceMapsEnabled", 1, set_source_maps_fn)
        .attrs(all)
        .constructs();
    t.method("ref", 1, ref_fn).attrs(all).constructs();
    t.method("unref", 1, unref_fn).attrs(all).constructs();
    t.method("binding", 1, binding_fn).attrs(all).constructs();
    t.method("kill", 2, kill_fn).attrs(all).constructs();

    #[cfg(not(windows))]
    {
        t.method("getuid", 0, more::get_uid).attrs(all);
        t.method("geteuid", 0, more::get_euid).attrs(all);
        t.method("getgid", 0, more::get_gid).attrs(all);
        t.method("getegid", 0, more::get_egid).attrs(all);
        t.method("getgroups", 0, more::get_groups).attrs(all);
        t.method("setuid", 1, set_uid_fn)
            .named("")
            .attrs(all)
            .constructs();
        t.method("seteuid", 1, set_euid_fn)
            .named("")
            .attrs(all)
            .constructs();
        t.method("setgid", 1, set_gid_fn)
            .named("")
            .attrs(all)
            .constructs();
        t.method("setegid", 1, set_egid_fn)
            .named("")
            .attrs(all)
            .constructs();
        t.method("setgroups", 1, set_groups_fn)
            .attrs(all)
            .constructs();
        t.method("initgroups", 2, init_groups_fn)
            .attrs(all)
            .constructs();
    }

    t.method("chdir", 1, chdir_fn)
        .named("wrappedChdir")
        .attrs(all)
        .constructs();
    t.method("umask", 1, umask_fn)
        .named("wrappedUmask")
        .attrs(all)
        .constructs();
    t.method("_rawDebug", 0, raw_debug_fn)
        .attrs(all)
        .constructs();

    t.accessor("finalization", get_finalization, set_finalization)
        .enumerable();
    t.getter("report", get_report).enumerable();
    t.getter("sourceMapsEnabled", get_source_maps_enabled)
        .enumerable();
    t.accessor(
        "allowedNodeEnvironmentFlags",
        get_allowed_flags,
        set_allowed_flags,
    )
    .enumerable();
    t.getter("config", lazy_config).enumerable();

    t.method("emitWarning", 4, emit_warning_fn)
        .attrs(all)
        .constructs();
    t.method("reallyExit", 0, really_exit).attrs(all);
    t.method("exit", 1, exit_fn).attrs(all).constructs();
}

fn hooks_table(t: &mut HostTable) {
    t.file(FILE);
    let all = PropAttrs::ALL;
    t.method("rejected", 2, hook_rejected).attrs(all);
    t.method("fatal", 2, hook_fatal).attrs(all);
    t.method("beforeExit", 1, hook_before_exit).attrs(all);
    t.method("exit", 1, hook_exit).attrs(all);
    t.method("signal", 1, hook_signal).attrs(all);
    t.method("stream", 4, console::hook_stream).attrs(all);
    t.method("console", 2, console::hook_console).attrs(all);
    t.method("handOver", 0, console::hook_hand_over).attrs(all);
    t.method("clear", 0, console::hook_clear).attrs(all);
}

// ---- construction of `process` -------------------------------------------------------------------

/// Makes `process` on `node:events`, stores the runtime hooks in `K.hooks` and `consoleState`
/// in `K.console`, notifies `stdio`, and applies worker adjustments when running in a worker.
pub(crate) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let ee_ctor = get(cx, k, "node:events")?;
    let ee_proto = cx.get_v(ee_ctor, "prototype")?;
    let ee_emit = cx.get_v(ee_proto, "emit")?;

    let proc_cls = cx.new_host_class(process_class_table, Local::undefined(), None)?;
    let raw_proto = cx.get(proc_cls, "prototype")?;
    let proc_proto = cx.to_object(raw_proto)?;
    cx.set_prototype_of(proc_proto, ee_proto)?;

    let process = cx.new_object_with_proto(proc_proto);
    let tag = cx.well_known_symbol(WellKnownSymbol::TO_STRING_TAG);
    let tag_val = cx.new_string("process")?;
    cx.define_property_or_throw(
        process,
        tag,
        PropertyDescriptor::data(tag_val.into(), true, false, false),
    )?;

    let rt = shared(cx)?;
    let ver = cx.new_string(NODE_VERSION_V)?;
    let versions = cx.new_object();
    for &(name, v) in VERSIONS {
        let s = cx.new_string(v)?;
        def_ro(cx, versions, name, s.into(), true)?;
    }
    let arch_s = cx.new_string(arch())?;
    let plat_s = cx.new_string(platform())?;
    let pid_v = Local::number(f64::from(std::process::id()));
    // (`ep9 run` shows the name of the program that it stands for)
    let argv0_s = cx.new_string(rt.node.argv0.as_deref().unwrap_or("node"))?;

    for (k, v, cfg) in [
        ("version", ver.into(), true),
        ("versions", versions.into(), true),
        ("arch", arch_s.into(), true),
        ("platform", plat_s.into(), true),
        ("pid", pid_v, true),
        ("argv0", argv0_s.into(), false),
    ] {
        def_ro(cx, process, k, v, cfg)?;
    }

    // EventEmitter.call(process)
    cx.call(ee_ctor, process, &[])?;

    let obj_to_str = cx
        .get_own_property(cx.intrinsic(IntrinsicId::ObjectPrototype), "toString")?
        .and_then(|d| d.value)
        .unwrap_or(Local::undefined());
    let fn_to_str = cx
        .get_own_property(cx.intrinsic(IntrinsicId::FunctionPrototype), "toString")?
        .and_then(|d| d.value)
        .unwrap_or(Local::undefined());

    // Shared record for all host methods, getters, hooks, and consoleState.
    let items: [Local<'s>; SLOTS] = [
        k.into(),              // 0: KEEP
        process.into(),        // 1: PROCESS
        ee_emit,               // 2: EE_EMIT
        Local::undefined(),    // 3: ENV_PROXY
        Local::undefined(),    // 4: ENV_TARGET
        Local::boolean(false), // 5: FORCED
        Local::undefined(),    // 6: MAIN_MODULE
        Local::null(),         // 7: CAPTURE_FN
        Local::undefined(),    // 8: STDIO_REC
        Local::undefined(),    // 9: STREAM_0
        Local::undefined(),    // 10: STREAM_1
        Local::undefined(),    // 11: STREAM_2
        Local::undefined(),    // 12: GET_STDOUT
        Local::undefined(),    // 13: GET_STDERR
        Local::undefined(),    // 14: FW_STATE
        Local::undefined(),    // 15: FW_FILE
        Local::undefined(),    // 16: FW_MASK
        Local::undefined(),    // 17: FW_READY
        Local::undefined(),    // 18: FW_WRITE
        Local::undefined(),    // 19: OTHER_1
        Local::undefined(),    // 20: OTHER_2
        Local::boolean(false), // 21: BOUND_1
        Local::boolean(false), // 22: BOUND_2
        Local::undefined(),    // 23: QUIET_1
        Local::undefined(),    // 24: QUIET_2
        Local::undefined(),    // 25: WATCHES
        Local::undefined(),    // 26: FINALIZATION
        Local::undefined(),    // 27: FLAGS
        Local::undefined(),    // 28: REPORT
        Local::boolean(false), // 29: WARN_HELPER
        Local::undefined(),    // 30: CWD_VER
        Local::undefined(),    // 31: CWD_STR
        Local::undefined(),    // 32: TPL_MEM
        Local::undefined(),    // 33: TPL_CPU
        Local::undefined(),    // 34: TPL_RUSAGE
        Local::undefined(),    // 35: UNHANDLED_CTOR
        obj_to_str,            // 36: OBJ_TO_STR
        fn_to_str,             // 37: FN_TO_STR
    ];
    let data = cx.new_record(&items);

    // Lazy `release` before `argv` (matches Node's key order).
    let rel_getter = cx.new_builtin_closure(lazy_release, "get", 0, data);
    cx.define_property_or_throw(
        process,
        "release",
        PropertyDescriptor {
            get: Some(rel_getter.into()),
            enumerable: Some(true),
            configurable: Some(true),
            ..PropertyDescriptor::default()
        },
    )?;

    let argv = cx.new_array();
    for (i, a) in (0u64..).zip(rt.proc.argv.iter()) {
        let s = cx.new_string(a)?;
        push_idx(cx, argv, i, s.into())?;
    }
    let exec_argv = cx.new_array();
    for (i, a) in (0u64..).zip(&rt.node.exec_argv) {
        let a = cx.new_string(a)?;
        push_idx(cx, exec_argv, i, a.into())?;
    }
    // (a library gave the option, with no command line)
    if rt.source_maps.by_flag && rt.node.exec_argv.is_empty() {
        let flag = cx.new_string("--enable-source-maps")?;
        push_idx(cx, exec_argv, 0, flag.into())?;
    }
    let exec_path = cx.new_string(&rt.proc.exec_path)?;
    put_props(
        cx,
        process,
        &[
            ("argv", argv.into()),
            ("execArgv", exec_argv.into()),
            ("execPath", exec_path.into()),
        ],
    )?;

    let features = cx.new_object();
    cx.define_host_members(features, features_table, Local::undefined())?;
    def_ro(cx, process, "features", features.into(), false)?;
    let env_proxy = env::make(cx, k, data)?;
    put_props(
        cx,
        process,
        &[
            ("debugPort", Local::int32(9229)),
            ("domain", Local::null()),
            ("env", env_proxy.into()),
        ],
    )?;

    // All accessors & methods via HostTable (check right before installing, after all earlier JS
    // including `EventEmitter.init` and `env::make`'s `FORCE_COLOR` read, so a re-entrant mutation
    // or freeze can never hit the VM's duplicate-key assert).
    if has_only_initial_keys(cx, process)? {
        cx.define_host_members(process, process_members_table, data)?;
    } else {
        define_host_members_checked(cx, process, process_members_table, data)?;
    }

    // Sub-properties on `hrtime` and `memoryUsage`.
    if let Some(hrtime_obj) = cx
        .get_own_property(process, "hrtime")?
        .and_then(|d| d.value)
        .and_then(|v| v.as_object())
        && cx.is_extensible(hrtime_obj)?
        && !cx.has_own_property(hrtime_obj, "bigint")?
    {
        cx.define_host_members(hrtime_obj, hrtime_bigint_table, data)?;
    }
    if let Some(mem_obj) = cx
        .get_own_property(process, "memoryUsage")?
        .and_then(|d| d.value)
        .and_then(|v| v.as_object())
        && cx.is_extensible(mem_obj)?
        && !cx.has_own_property(mem_obj, "rss")?
    {
        cx.define_host_members(mem_obj, memory_usage_rss_table, Local::undefined())?;
    }

    // Record the original stdout/stderr getters so console::bind detects user replacements.
    if let Some(d) = cx.get_own_property(process, "stdout")?
        && let Some(g) = d.get
    {
        set_slot(cx, data, GET_STDOUT, g)?;
    }
    if let Some(d) = cx.get_own_property(process, "stderr")?
        && let Some(g) = d.get
    {
        set_slot(cx, data, GET_STDERR, g)?;
    }

    // Register signal & default warning listeners.
    let on = cx.get(process, "on")?;
    let start_sig =
        cx.new_builtin_closure(start_listening_if_signal, "startListeningIfSignal", 1, data);
    let stop_sig =
        cx.new_builtin_closure(stop_listening_if_signal, "stopListeningIfSignal", 1, data);
    let warn_fn = cx.new_builtin_closure(warning::on_warning, "", 1, data);
    let ev_new = cx.new_string("newListener")?;
    let ev_rem = cx.new_string("removeListener")?;
    let ev_warn = cx.new_string("warning")?;
    cx.call(on, process, &[ev_new.into(), start_sig.into()])?;
    cx.call(on, process, &[ev_rem.into(), stop_sig.into()])?;
    let quiet = cx.get(env_proxy, "NODE_NO_WARNINGS")?;
    let quiet = quiet.is_string() && cx.to_rust_string(quiet)? == "1";
    if rt.node.on("--warnings") && !quiet {
        cx.call(on, process, &[ev_warn.into(), warn_fn.into()])?;
    }
    super::line::name_options(cx, process, &rt.node, rt.workers.is_worker())?;

    // Store K.hooks and K.console.
    let hooks = cx.new_object();
    cx.define_host_members(hooks, hooks_table, data)?;
    keep::set_hooks(cx, k, hooks)?;
    let console_fn = cx.new_builtin_closure(console::console_state, "consoleState", 2, data);
    keep::set_console_fn(cx, k, console_fn.into())?;

    rt.stdio.process_made();
    drop(rt);
    super::worker::set_process(cx, k, process)?;
    Ok(process.into())
}

#[inline(never)]
fn has_only_initial_keys<'s>(cx: &mut Cx<'s>, proc: Local<'s, JsObject>) -> JsResult<bool> {
    if !cx.is_extensible(proc)? {
        return Ok(false);
    }
    let keys = cx.own_property_keys(proc)?;
    let len = cx.array_length(keys).unwrap_or(0);
    if len > 24 {
        return Ok(false);
    }
    for i in 0..len {
        let k = cx.get_index(keys, i)?;
        if let Some(s) = k.as_string() {
            let name = cx.to_rust_string(s)?;
            if !matches!(
                name.as_str(),
                "version"
                    | "versions"
                    | "arch"
                    | "platform"
                    | "pid"
                    | "argv0"
                    | "_preload_modules"
                    | "_events"
                    | "_eventsCount"
                    | "_maxListeners"
                    | "release"
                    | "argv"
                    | "execArgv"
                    | "execPath"
                    | "features"
                    | "debugPort"
                    | "domain"
                    | "env"
            ) {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

#[cold]
#[inline(never)]
fn define_host_members_checked<'s>(
    cx: &mut Cx<'s>,
    target: Local<'s, JsObject>,
    table: fn(&mut HostTable),
    data: Local<'s, JsArray>,
) -> JsResult<()> {
    let tmp = cx.new_object();
    cx.define_host_members(tmp, table, data)?;
    let keys = cx.own_property_keys(tmp)?;
    let len = cx.array_length(keys).unwrap_or(0);
    for i in 0..len {
        let k = cx.get_index(keys, i)?;
        let pk = cx.to_property_key(k)?;
        if let Some(desc) = cx.get_own_property(tmp, pk)? {
            cx.define_property_or_throw(target, pk, desc)?;
        }
    }
    Ok(())
}

// ---- feature getters & lazy properties -----------------------------------------------------------

fn feature_true<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::boolean(true))
}

fn feature_false<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::boolean(false))
}

fn feature_typescript<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(cx.new_string("transform")?.into())
}

fn lazy_release<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let proc = proc_of(cx, data)?;
    let val = more::make_release(cx)?;
    cx.define_property_or_throw(
        proc,
        "release",
        PropertyDescriptor::data(val.into(), false, true, true),
    )?;
    Ok(val.into())
}

fn lazy_config<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let k = keep_of(cx, data)?;
    let proc = proc_of(cx, data)?;
    let val = more::make_config(cx, k)?;
    cx.define_property_or_throw(
        proc,
        "config",
        PropertyDescriptor::data(val.into(), false, true, true),
    )?;
    Ok(val.into())
}

fn get_finalization<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let cached = cx
        .dense_element(data, FINALIZATION)
        .unwrap_or(Local::undefined());
    if !cached.is_undefined() {
        return Ok(cached);
    }
    let proc = proc_of(cx, data)?;
    let fin = more::make_finalization(cx, proc)?;
    set_slot(cx, data, FINALIZATION, fin.into())?;
    Ok(fin.into())
}

fn set_finalization<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    set_slot(cx, data, FINALIZATION, args.get(0))?;
    Ok(Local::undefined())
}

fn get_report<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let cached = cx.dense_element(data, REPORT).unwrap_or(Local::undefined());
    if !cached.is_undefined() {
        return Ok(cached);
    }
    let rep = report::make(cx, data)?;
    set_slot(cx, data, REPORT, rep.into())?;
    Ok(rep.into())
}

fn get_source_maps_enabled<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let on = crate::state::current().is_some_and(|rt| rt.source_maps.is_on());
    Ok(Local::boolean(on))
}

fn get_allowed_flags<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let cached = cx.dense_element(data, FLAGS).unwrap_or(Local::undefined());
    if !cached.is_undefined() {
        return Ok(cached);
    }
    let flags = more::make_allowed_flags(cx)?;
    set_slot(cx, data, FLAGS, flags.into())?;
    Ok(flags.into())
}

fn set_allowed_flags<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    set_slot(cx, data, FLAGS, args.get(0))?;
    Ok(Local::undefined())
}

// ---- core accessors ------------------------------------------------------------------------------

fn get_title<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    let t = rt.proc.title.borrow();
    Ok(cx.new_string(t.as_deref().unwrap_or("node"))?.into())
}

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

fn get_ppid<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::number(ep9_os::parent_pid() as f64))
}

fn set_ppid_noop<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::undefined())
}

fn get_exiting<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::boolean(shared(cx)?.exit.exit_emitted.get()))
}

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
        let data = data_of(cx, &args)?;
        let k = keep_of(cx, data)?;
        fs::last_calls(cx, k)?;
    }
    Ok(Local::undefined())
}

fn get_main_module<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let set_val = cx
        .dense_element(data, MAIN_MODULE)
        .unwrap_or(Local::undefined());
    if !set_val.is_undefined_or_null() {
        return Ok(set_val);
    }
    let k = keep_of(cx, data)?;
    keep::main_module(cx, k)
}

fn set_main_module<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    set_slot(cx, data, MAIN_MODULE, args.get(0))?;
    Ok(Local::undefined())
}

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

fn set_exit_code<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let code = more::exit_code_of(cx, args.get(0))?;
    shared(cx)?.exit.exit_code.set(code);
    Ok(Local::undefined())
}

// ---- core methods --------------------------------------------------------------------------------

fn cwd_steps<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    // Check cache first (used by T1 and .call() where ShortCwd declines).
    let (ver, s) = {
        let rt = shared(cx)?;
        let ver = rt.proc.cwd.version();
        if let Some(v) = ver
            && cx
                .record_item(data, CWD_VER as usize)
                .and_then(|x| x.as_number())
                == Some(v as f64)
            && let Some(cached) = cx.record_item(data, CWD_STR as usize)
            && cached.is_string()
        {
            return Ok(cached);
        }
        (ver, rt.proc.cwd.display().to_string())
    };
    if std::env::current_dir().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
        return Err(no_folder(cx));
    }
    let js_str = cx.new_string(&s)?;
    if let Some(v) = ver
        && v <= (1u64 << 53)
    {
        set_slot(cx, data, CWD_VER, Local::number(v as f64))?;
        set_slot(cx, data, CWD_STR, js_str.into())?;
    }
    Ok(js_str.into())
}

/// The error of `process.cwd()` in a folder that is gone.
#[cold]
fn no_folder(cx: &mut Cx<'_>) -> ep9_vm::Throw {
    let text = "process.cwd failed with error no such file or directory, the current working directory was \
                likely removed without changing the working directory";
    let errno = if cfg!(windows) { -4058 } else { -2 };
    let e = errors::uv_exception_on(cx, errno, Some(text), "uv_cwd", None);
    match e {
        Ok(e) => cx.throw(e),
        Err(throw) => throw,
    }
}

fn next_tick_steps<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let k = keep_of(cx, data)?;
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

#[inline(never)]
fn load_env_file_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let k = keep_of(cx, data)?;
    dotenv::load_env_file_with(cx, k, args)
}

/// The ns since the runtime started.
fn since_start(cx: &mut Cx<'_>) -> JsResult<u128> {
    let rt = shared(cx)?;
    Ok(rt.proc.start.elapsed().as_nanos())
}

fn hrtime_steps<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let t = since_start(cx)? as f64;
    let mut sec = (t / 1e9).floor();
    let mut ns = t - sec * 1e9;
    let time = args.get(0);
    if !time.is_undefined() {
        if !cx.is_array_or_throw(time)? {
            return Err(errors::invalid_arg_type(
                cx,
                &"time".into(),
                &["Array".into()],
                time,
            ));
        }
        let arr = cx.to_object(time)?;
        let len_val = cx.get(arr, "length")?;
        if len_val.as_number() != Some(2.0) {
            return Err(errors::out_of_range(cx, &"time".into(), "2", len_val));
        }
        let raw0 = cx.get_index(arr, 0)?;
        let t0 = cx.to_number(raw0)?;
        let raw1 = cx.get_index(arr, 1)?;
        let t1 = cx.to_number(raw1)?;
        sec -= t0;
        ns -= t1;
        if ns < 0.0 {
            sec -= 1.0;
            ns += 1e9;
        }
    }
    let out = cx.new_array();
    cx.create_data_property_index_or_throw(out, 0, Local::number(sec))?;
    cx.create_data_property_index_or_throw(out, 1, Local::number(ns))?;
    Ok(out.into())
}

fn hrtime_bigint_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let ns = since_start(cx)?;
    cx.bigint_from_i128(i128::try_from(ns).unwrap_or(i128::MAX))
}

fn uptime<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let ns = since_start(cx)? as f64;
    Ok(Local::number(ns / 1e9))
}

#[inline(never)]
fn get_builtin_module_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    use crate::module::builtin::{Builtin, lookup};
    let data = data_of(cx, &args)?;
    let k = keep_of(cx, data)?;
    let id_val = args.get(0);
    validate::string(cx, id_val, "id".into())?;
    let id = cx.to_rust_string(id_val)?;
    match lookup(&id) {
        Builtin::Known(name) => get(cx, k, &name),
        _ => Ok(Local::undefined()),
    }
}

/// An exit code from JS (`reallyExit`). A value out of i32 range keeps its low 32 bits (ToInt32),
/// as node's `int` exit code (`2 ** 53 - 1` -> `-1`). Any non-number gives `None`.
fn code_of(v: Local<'_>) -> Option<i32> {
    let n = v.as_number()?;
    let t = n.trunc();
    if t.is_nan() || t.abs() > MAX_SAFE {
        return Some(0);
    }
    Some(t as i64 as i32)
}

/// The most interrupt polls that [`stop`] makes.
const MAX_POLLS: u32 = 1 << 20;

/// Terminates the isolate now: the throw that goes on to the end of the turn, past each `catch`.
pub(super) fn stop(cx: &mut Cx<'_>, rt: &crate::state::Shared) -> ep9_vm::Throw {
    rt.terminate.terminate();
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

/// `process.reallyExit(code)`: stores `code` as the stop code (RT call C1), flushes fs & stdio,
/// and terminates the isolate immediately so no JS or `finally` runs after it.
fn really_exit<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    let data = data_of(cx, &args)?;
    let k = keep_of(cx, data)?;
    // (an error, a full stack, stops no exit: `run_main` does both again)
    let _ = fs::last_calls(cx, k);
    let _ = stdio::hand_over(cx, k);
    rt.exit.stop.set(Some(code_of(args.get(0)).unwrap_or(0)));
    Err(stop(cx, &rt))
}

/// `process.exit(code)`: respects replaced `process.exitCode`, `process._exiting`, `process.emit`,
/// and `process.reallyExit`.
#[inline(never)]
fn exit_steps<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let proc = proc_of(cx, data)?;
    if !args.is_empty() {
        cx.put(proc, "exitCode", args.get(0))?;
    }
    let exiting = cx.get(proc, "_exiting")?;
    if !cx.to_boolean(exiting) {
        cx.put(proc, "_exiting", Local::boolean(true))?;
        let emit = cx.get(proc, "emit")?;
        let ec = cx.get(proc, "exitCode")?;
        let code = if cx.to_boolean(ec) {
            ec
        } else {
            Local::int32(0)
        };
        let ev = cx.new_string("exit")?;
        cx.call(emit, proc, &[ev.into(), code])?;
    }
    let really = cx.get(proc, "reallyExit")?;
    let ec = cx.get(proc, "exitCode")?;
    let code = if cx.to_boolean(ec) {
        ec
    } else {
        Local::int32(0)
    };
    cx.call(really, proc, &[code])?;
    Ok(Local::undefined())
}

// ---- signal listeners ----------------------------------------------------------------------------

fn watches_list<'s>(cx: &mut Cx<'s>, data: Local<'s, JsArray>) -> JsResult<Local<'s, JsArray>> {
    if let Some(a) = cx.dense_element(data, WATCHES).and_then(|v| v.as_array()) {
        return Ok(a);
    }
    let a = cx.new_array();
    set_slot(cx, data, WATCHES, a.into())?;
    Ok(a)
}

fn find_watch_by_name<'s>(
    cx: &mut Cx<'s>,
    watches: Local<'s, JsArray>,
    type_val: Local<'s>,
) -> JsResult<Option<(u64, Local<'s, JsArray>)>> {
    let len = cx.array_length(watches).unwrap_or(0);
    for i in 0..len {
        let entry = cx.get_index(watches, i)?;
        if let Some(rec) = entry.as_array()
            && let Some(t) = cx.dense_element(rec, 0)
            && cx.is_strictly_equal(t, type_val)
        {
            return Ok(Some((i, rec)));
        }
    }
    Ok(None)
}

fn start_listening_if_signal<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let type_val = args.get(0);
    let Some(s) = type_val.as_string() else {
        return Ok(Local::undefined());
    };
    let name = cx.to_rust_string(s)?;
    if !name.starts_with("SIG") {
        return Ok(Local::undefined());
    }
    let Some(number) = signals::lookup(&name) else {
        return Ok(Local::undefined());
    };
    let data = data_of(cx, &args)?;
    let watches = watches_list(cx, data)?;
    if find_watch_by_name(cx, watches, type_val)?.is_some() {
        return Ok(Local::undefined());
    }
    // Resolve and validate `process.emit` before starting an OS watch so a throwing or
    // non-callable getter never leaks an untracked native signal handle.
    let proc = proc_of(cx, data)?;
    let emit_fn = cx.get(proc, "emit")?;
    if !emit_fn.is_callable() {
        return Err(cx.throw_type_error("process.emit is not a function"));
    }
    // Re-check in case the `emit` getter re-entrantly registered a listener for the same signal.
    if find_watch_by_name(cx, watches, type_val)?.is_some() {
        return Ok(Local::undefined());
    }
    // (0: this is a worker, which gets no signal)
    let id = signals::watch_signal(cx, number)?;
    if id < 0 {
        return Err(errors::throw_errno_exception(
            cx,
            id as i32,
            "uv_signal_start",
        ));
    }
    let rec = cx.new_record(&[
        type_val,
        Local::number(id as f64),
        emit_fn,
        Local::int32(number),
    ]);
    let idx = cx.array_length(watches).unwrap_or(0);
    if let Err(t) = cx.create_data_property_index_or_throw(watches, idx, rec) {
        if id > 0 {
            let _ = signals::unwatch_signal(cx, id as u32);
        }
        return Err(t);
    }
    Ok(Local::undefined())
}

fn stop_listening_if_signal<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let type_val = args.get(0);
    let data = data_of(cx, &args)?;
    let Some(watches) = cx.dense_element(data, WATCHES).and_then(|v| v.as_array()) else {
        return Ok(Local::undefined());
    };
    let Some((_, rec)) = find_watch_by_name(cx, watches, type_val)? else {
        return Ok(Local::undefined());
    };
    let proc = proc_of(cx, data)?;
    let lc = cx.get(proc, "listenerCount")?;
    let count = cx.call(lc, proc, &[type_val])?;
    if count.as_number() == Some(0.0) {
        // Re-locate `rec` by identity after `listenerCount` in case a hook mutated `watches`.
        let len = cx.array_length(watches).unwrap_or(0);
        let mut found_idx = None;
        for i in 0..len {
            let entry = cx.get_index(watches, i)?;
            if entry.is_same_bits(&rec) {
                found_idx = Some(i);
                break;
            }
        }
        if let Some(idx) = found_idx {
            let id = cx
                .dense_element(rec, 1)
                .and_then(|v| v.as_number())
                .unwrap_or(0.0) as u32;
            signals::unwatch_signal(cx, id)?;
            let last = len - 1;
            if idx != last {
                let tail = cx.get_index(watches, last)?;
                cx.set_index(watches, idx, tail, true)?;
            }
            cx.set(watches, "length", Local::number(last as f64), true)?;
        }
    }
    let _ = FILE_SIGNALS;
    Ok(Local::undefined())
}

// ---- runtime hooks (`K.hooks`) -------------------------------------------------------------------

fn start_exit_inner<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<bool> {
    let rt = shared(cx)?;
    let first = !rt.exit.exit_emitted.replace(true);
    if first {
        fs::last_calls(cx, k)?;
    }
    Ok(first)
}

fn hook_rejected<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let proc = proc_of(cx, data)?;
    let reason = args.get(0);
    let promise = args.get(1);
    let node = std::sync::Arc::clone(&shared(cx)?.node);
    let mode = node.text("--unhandled-rejections").unwrap_or("throw");
    // (`strict`: the error first, then `rejected_strict`, which gives a third argument)
    let strict = mode == "strict" && args.get(2).is_undefined();
    if !strict {
        let emit = cx.get(proc, "emit")?;
        let ev = cx.new_string("unhandledRejection")?;
        let handled = cx.call(emit, proc, &[ev.into(), reason, promise])?;
        let handled = cx.to_boolean(handled);
        if mode == "warn" || (!handled && matches!(mode, "strict" | "warn-with-error-code")) {
            more::warn_rejection(cx, data, reason)?;
        }
        if !handled && mode == "warn-with-error-code" {
            cx.put(proc, "exitCode", Local::int32(1))?;
        }
        if handled || mode != "throw" {
            return Ok(Local::undefined());
        }
    }
    let own = match reason.as_object().filter(|_| !reason.is_callable()) {
        Some(o) => cx.has_own_property(o, "stack")?,
        None => false,
    };
    let err = if own {
        reason
    } else {
        more::new_unhandled_rejection(cx, data, reason)?
    };
    let out = cx.new_object();
    cx.create_data_property_or_throw(out, "error", err)?;
    Ok(out.into())
}

/// node's status for a `process._fatalException` that is no function.
const EXIT_FATAL_PATCHED: i32 = 6;

fn hook_fatal<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let proc = proc_of(cx, data)?;
    let err = args.get(0);
    let origin = args.get(1);
    let own = cx.get(proc, "_fatalException")?;
    if !own.is_callable() {
        let rt = shared(cx)?;
        rt.exit.exit_emitted.set(true);
        rt.exit.no_handler.set(true);
        rt.exit.exit_code.set(Some(EXIT_FATAL_PATCHED));
        return Ok(Local::boolean(false));
    }
    let (data, ours) = (cx.closure_data(own), cx.closure_data(args.callee()));
    if data.is_object() && cx.is_strictly_equal(data, ours) {
        return on_uncaught(cx, &args, err, origin);
    }
    // (a function of the program: false means that nobody took the error)
    let name = cx.new_string("unhandledRejection")?;
    let rejected = Local::boolean(cx.is_strictly_equal(origin, name));
    let r = cx.call(own, proc, &[err, rejected])?;
    Ok(Local::boolean(r.as_bool() != Some(false)))
}

/// `process._fatalException(error, fromPromise)`.
fn fatal_exception<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let origin = match cx.to_boolean(args.get(1)) {
        true => "unhandledRejection",
        false => "uncaughtException",
    };
    let origin = cx.new_string(origin)?;
    on_uncaught(cx, &args, args.get(0), origin.into())
}

/// node's `onGlobalUncaughtException`.
fn on_uncaught<'s>(
    cx: &mut Cx<'s>,
    args: &Args<'s>,
    err: Local<'s>,
    origin: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, args)?;
    let k = keep_of(cx, data)?;
    let proc = proc_of(cx, data)?;
    let emit = cx.get(proc, "emit")?;
    let mon = cx.new_string("uncaughtExceptionMonitor")?;
    cx.call(emit, proc, &[mon.into(), err, origin])?;

    let cap = cx.dense_element(data, CAPTURE_FN).unwrap_or(Local::null());
    if !cap.is_null() {
        cx.call(cap, Local::undefined(), &[err])?;
        return Ok(Local::boolean(true));
    }

    let emit = cx.get(proc, "emit")?;
    let uncaught = cx.new_string("uncaughtException")?;
    let caught = cx.call(emit, proc, &[uncaught.into(), err, origin])?;
    if cx.to_boolean(caught) {
        return Ok(Local::boolean(true));
    }

    let exit_res: JsResult<()> = (|| {
        if start_exit_inner(cx, k)? {
            shared(cx)?.exit.exit_code.set(Some(1));
            let emit = cx.get(proc, "emit")?;
            let ev = cx.new_string("exit")?;
            cx.call(emit, proc, &[ev.into(), Local::int32(1)])?;
        }
        Ok(())
    })();
    if let Err(t) = exit_res {
        // node drops a JS error of an 'exit' listener here; catch_exception re-propagates termination.
        cx.catch_exception(t)?;
    }
    Ok(Local::boolean(false))
}

fn hook_before_exit<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let proc = proc_of(cx, data)?;
    let emit = cx.get(proc, "emit")?;
    let ev = cx.new_string("beforeExit")?;
    cx.call(emit, proc, &[ev.into(), args.get(0)])?;
    Ok(Local::undefined())
}

fn hook_exit<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let k = keep_of(cx, data)?;
    if start_exit_inner(cx, k)? {
        let proc = proc_of(cx, data)?;
        let emit = cx.get(proc, "emit")?;
        let ev = cx.new_string("exit")?;
        cx.call(emit, proc, &[ev.into(), args.get(0)])?;
    }
    Ok(Local::undefined())
}

fn hook_signal<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let Some(watches) = cx.dense_element(data, WATCHES).and_then(|v| v.as_array()) else {
        return Ok(Local::undefined());
    };
    let Some(target_id) = args.get(0).as_number() else {
        return Ok(Local::undefined());
    };
    let len = cx.array_length(watches).unwrap_or(0);
    for i in 0..len {
        let entry = cx.get_index(watches, i)?;
        if let Some(rec) = entry.as_array()
            && cx.dense_element(rec, 1).and_then(|v| v.as_number()) == Some(target_id)
        {
            let type_val = cx.dense_element(rec, 0).unwrap_or(Local::undefined());
            let emit_fn = cx.dense_element(rec, 2).unwrap_or(Local::undefined());
            let number = cx.dense_element(rec, 3).unwrap_or(Local::undefined());
            let proc = proc_of(cx, data)?;
            return cx.call(emit_fn, proc, &[type_val, type_val, number]);
        }
    }
    Ok(Local::undefined())
}

// ---- crate-public helpers called by turn.rs, runtime.rs, addon.rs, fs, stdio ---------------------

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

/// The form of node's command line: the text of the report for the uncaught value `err`, thrown at `at`
/// (`ReportFatalException` of node's `src/node_errors.cc`).
pub(crate) fn show_uncaught<'s>(
    cx: &mut Cx<'s>,
    err: Local<'s>,
    at: Option<ep9_vm::ThrownAt>,
) -> JsResult<()> {
    let rt = shared(cx)?;
    let Some(argv0) = &rt.node.argv0 else {
        return Ok(());
    };
    if rt.workers.is_worker() {
        return Ok(());
    }
    let at = at.and_then(|at| cx.thrown_place(at));
    let is_error = cx.is_error(err);
    let text = if let Some(o) = err.as_object() {
        // (process._fatalException is no function: the stack alone)
        if rt.exit.exit_code.get() == Some(EXIT_FATAL_PATCHED) {
            return Ok(());
        }
        let text = match super::inspect::inspect_fatal(cx, err) {
            Ok(text) => text,
            Err(t) => {
                cx.catch_exception(t)?;
                return Ok(());
            }
        };
        // (`inspect` puts a stack with no frame in brackets; in node each error has frames)
        let stack = match is_error {
            true => cx.get(o, "stack")?.as_string(),
            false => None,
        };
        let stack = match stack {
            Some(stack) => cx.to_rust_string(stack)?,
            None => String::new(),
        };
        let bare = text
            .strip_prefix('[')
            .and_then(|t| t.strip_prefix(stack.as_str()));
        match bare.and_then(|rest| rest.strip_prefix(']')) {
            Some(rest) if is_error => format!("{stack}{rest}"),
            _ => text,
        }
    } else {
        let text = match err.is_symbol() {
            // (node makes no text of one)
            true => String::new(),
            false => cx.to_rust_string(err)?,
        };
        let program = std::path::Path::new(argv0).file_stem();
        let program = program.map_or("node".into(), |name| name.to_string_lossy());
        let more = "--trace-uncaught ...` to show where the exception was thrown)";
        format!("{text}\n(Use `{program} {more}")
    };
    let shown = crate::state::Shown { text, at, is_error };
    rt.uncaught_shown.replace(Some(shown));
    Ok(())
}

/// Before the report of the uncaught error `err`: its `stack` is read, as in node, so a
/// `prepareStackTrace` of the program makes the text of the report. If that throws, the report
/// has the engine's own text, and if it gives no string, the usual lines of the frames.
pub(crate) fn read_for_report<'s>(cx: &mut Cx<'s>, err: Local<'s>) -> JsResult<()> {
    let Some(e) = err.as_object().filter(|_| cx.is_error(err)) else {
        return Ok(());
    };
    let lines = cx.stack_lines(e);
    let rt = crate::state::current();
    let mapped = rt.as_ref().filter(|rt| rt.source_maps.is_on());
    let mapped = mapped.map(|rt| (rt, cx.stack_frames(e)));
    if let Err(t) = cx.get(e, "stack") {
        cx.catch_exception(t)?;
    }
    let is_no_text = cx.stack_value(e).is_some_and(|v| v.as_string().is_none());
    let mut place = crate::module::place_of(cx, err);
    if let Some((rt, frames)) = mapped
        && place.is_none()
        && let Some((at, lines)) = mapped_place(cx, rt, frames)?
    {
        rt.source_maps.error_at.replace(Some(at));
        place = Some(lines);
    }
    if let Some(rt) = rt {
        rt.uncaught_place.replace(place);
        rt.uncaught_lines
            .replace((is_no_text && !lines.is_empty()).then_some(lines));
    }
    Ok(())
}

/// `source_map::error_place`, or `None` if it throws.
#[cold]
fn mapped_place<'s>(
    cx: &mut Cx<'s>,
    rt: &crate::state::Shared,
    frames: (Local<'s, JsObject>, u32),
) -> JsResult<Option<(ep9_vm::SourceLocation, String)>> {
    let k = keep::of_global(cx)?;
    match super::source_map::cache::error_place(cx, k, rt, frames) {
        Ok(place) => Ok(place),
        Err(t) => {
            cx.catch_exception(t)?;
            Ok(None)
        }
    }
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

/// `--unhandled-rejections=strict`: a listener took the error of a rejection, now the rejection itself comes.
pub(crate) fn rejected_strict<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    reason: Local<'s>,
    promise: Local<'s>,
) -> JsResult<()> {
    let strict = shared(cx)?.node.text("--unhandled-rejections") == Some("strict");
    if strict && let Some(f) = keep::hook(cx, k, "rejected")? {
        let again = Local::boolean(true);
        cx.call(f, Local::undefined(), &[reason, promise, again])?;
    }
    Ok(())
}

/// Emits `beforeExit` with `code` (only if `process` is made: else no listener exists).
pub(crate) fn before_exit<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, code: i32) -> JsResult<()> {
    if let Some(f) = keep::hook(cx, k, "beforeExit")? {
        cx.call(f, Local::undefined(), &[Local::int32(code)])?;
    }
    Ok(())
}

/// Emits `exit` with `code`, once per run (only if `process` is made), then makes the calls of
/// `node:fs` that wait for their turn.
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

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex, PoisonError};

    use crate::options::{ClockKind, Entry, EntryKind, RuntimeOptions, Stdio};
    use crate::runtime::Runtime;

    /// FASTDIFF: `ShortCwd`, `ShortStream`, `ShortProcessProp`, `ShortItem`, and the template
    /// constructors (`os.cpus`, `os.networkInterfaces`, `os.userInfo`, `process.memoryUsage`,
    /// `process.cpuUsage`, `process.resourceUsage`) produce identical output with the engine's
    /// fast paths (`Cx::set_human_fast_paths`) on or off.
    #[test]
    fn fast_paths_off_gives_the_same_results() {
        let code = "globalThis.process; globalThis.Buffer;\n\
            const s0 = process.stdout, s0e = process.stderr, s0i = process.stdin;\n\
            __setFast();\n\
            const os = require('node:os');\n\
            const rl = require('node:readline');\n\
            const out = [];\n\
            const a = process.cwd(), b = process.cwd();\n\
            out.push(a === b, a.length > 0);\n\
            const s1 = process.stdout, s2 = process.stdout;\n\
            out.push(s1 === s0, s1 === s2, process.stderr === s0e, process.stdin === s0i);\n\
            out.push(os.platform() === process.platform, os.arch() === process.arch);\n\
            out.push(os.platform(), os.arch(), os.type(), os.endianness(), os.machine());\n\
            out.push(os.version().length > 0, os.release().length > 0);\n\
            const cpus = os.cpus();\n\
            out.push(cpus.length > 0, Object.keys(cpus[0]).join(), Object.keys(cpus[0].times).join());\n\
            const user = os.userInfo();\n\
            out.push(Object.keys(user).join(), Object.getPrototypeOf(user) === null);\n\
            const mem = process.memoryUsage();\n\
            out.push(Object.keys(mem).join(), mem.rss > 0);\n\
            const cpu = process.cpuUsage();\n\
            out.push(Object.keys(cpu).join(), Object.keys(process.cpuUsage(cpu)).join());\n\
            const ru = process.resourceUsage();\n\
            out.push(Object.keys(ru).join());\n\
            const chunks = [];\n\
            rl.cursorTo({ write(s) { chunks.push(s); return true; } }, 2, 3);\n\
            rl.moveCursor({ write(s) { chunks.push(s); return true; } }, -1, 2);\n\
            rl.clearLine({ write(s) { chunks.push(s); return true; } }, 0);\n\
            rl.clearScreenDown({ write(s) { chunks.push(s); return true; } });\n\
            out.push(JSON.stringify(chunks));\n\
            print(out.join('|'));\n";
        let run = |on: bool| -> (u8, String) {
            let buf: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
            let opts = RuntimeOptions {
                entry: Entry::Eval {
                    code: code.to_string(),
                    kind: EntryKind::Auto,
                },
                stdio: Stdio::Capture(Arc::clone(&buf)),
                clock: ClockKind::Test,
                ..RuntimeOptions::default()
            };
            let status = std::thread::Builder::new()
                .stack_size(64 << 20)
                .spawn(move || {
                    let mut rt = Runtime::new(opts).ok()?;
                    let toggle: ep9_vm::HostFn = if on {
                        |cx, _, _, _| {
                            cx.set_human_fast_paths(true);
                            Ok(ep9_vm::Local::undefined())
                        }
                    } else {
                        |cx, _, _, _| {
                            cx.set_human_fast_paths(false);
                            Ok(ep9_vm::Local::undefined())
                        }
                    };
                    rt.isolate().register_host_function("__setFast", 0, toggle);
                    Some(rt.run_main())
                })
                .ok()
                .and_then(|t| t.join().ok())
                .flatten()
                .unwrap_or(u8::MAX);
            let out = String::from_utf8_lossy(&buf.lock().unwrap_or_else(PoisonError::into_inner))
                .into_owned();
            (status, out)
        };
        let (s_on, out_on) = run(true);
        let (s_off, out_off) = run(false);
        assert_eq!(s_on, 0, "fast=true failed: {out_on}");
        assert_eq!(s_off, 0, "fast=false failed: {out_off}");
        assert_eq!(out_on, out_off);
        assert_eq!(super::NODE_VERSION_V, format!("v{}", super::NODE_VERSION));
    }

    #[test]
    fn write_report_propagates_throwing_errno_getter() {
        let code = "\
            const fs = require('node:fs');\n\
            const orig = fs.writeFileSync;\n\
            fs.writeFileSync = () => {\n\
                const e = {};\n\
                Object.defineProperty(e, 'errno', { get() { throw new RangeError('boom-errno'); } });\n\
                throw e;\n\
            };\n\
            let caught = '';\n\
            try { process.report.writeReport('out.json'); }\n\
            catch (e) { caught = e.name + ':' + e.message; }\n\
            finally { fs.writeFileSync = orig; }\n\
            print(caught);\n";
        let buf: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
        let opts = RuntimeOptions {
            entry: Entry::Eval {
                code: code.to_string(),
                kind: EntryKind::Auto,
            },
            stdio: Stdio::Capture(Arc::clone(&buf)),
            clock: ClockKind::Test,
            ..RuntimeOptions::default()
        };
        let status = std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(move || Some(Runtime::new(opts).ok()?.run_main()))
            .ok()
            .and_then(|t| t.join().ok())
            .flatten()
            .unwrap_or(u8::MAX);
        let out = String::from_utf8_lossy(&buf.lock().unwrap_or_else(PoisonError::into_inner))
            .into_owned();
        assert_eq!(status, 0, "failed: {out}");
        assert!(
            out.trim_end().ends_with("RangeError:boom-errno"),
            "unexpected output: {out}"
        );
    }

    fn run_eval(code: &str) -> (u8, String) {
        let buf: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
        let opts = RuntimeOptions {
            entry: Entry::Eval {
                code: code.to_string(),
                kind: EntryKind::Auto,
            },
            stdio: Stdio::Capture(Arc::clone(&buf)),
            clock: ClockKind::Test,
            ..RuntimeOptions::default()
        };
        let status = std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(move || Some(Runtime::new(opts).ok()?.run_main()))
            .ok()
            .and_then(|t| t.join().ok())
            .flatten()
            .unwrap_or(u8::MAX);
        let out = String::from_utf8_lossy(&buf.lock().unwrap_or_else(PoisonError::into_inner))
            .into_owned();
        (status, out)
    }

    #[test]
    fn replaced_event_emitter_init_does_not_panic_process_creation() {
        let (status, out) = run_eval(
            "const { EventEmitter } = require('node:events');\n\
             const orig = EventEmitter.init;\n\
             EventEmitter.init = function() {\n\
                 orig.call(this);\n\
                 this.cwd = 123;\n\
                 this.hrtime = { bigint: 99 };\n\
                 this.memoryUsage = { rss: 99 };\n\
             };\n\
             print(typeof process.cwd, typeof process.hrtime.bigint, typeof process.memoryUsage.rss);\n",
        );
        assert_eq!(status, 0, "failed: {out}");
        assert_eq!(out.trim(), "function function function");
    }

    #[cfg(not(windows))]
    #[test]
    fn setgroups_fractional_proxy_length_rejects_second_entry() {
        let (status, out) = run_eval(
            "const p = new Proxy([0, null], {\n\
                 get(t, k, r) { return k === 'length' ? 1.5 : Reflect.get(t, k, r); }\n\
             });\n\
             try { process.setgroups(p); print('ok'); }\n\
             catch (e) { print(e.code, e.name, e.message); }\n",
        );
        assert_eq!(status, 0, "failed: {out}");
        assert_eq!(
            out.trim(),
            "ERR_INVALID_ARG_TYPE TypeError The \"groups[1]\" argument must be one of type number or string. Received null"
        );
    }

    #[test]
    fn write_report_catches_throwing_write_file_sync_getter() {
        let (status, out) = run_eval(
            "const fs = require('node:fs');\n\
             const orig = Object.getOwnPropertyDescriptor(fs, 'writeFileSync');\n\
             Object.defineProperty(fs, 'writeFileSync', {\n\
                 configurable: true,\n\
                 get() { const e = new Error('no-write'); e.errno = -13; throw e; }\n\
             });\n\
             const res = process.report.writeReport('out.json');\n\
             Object.defineProperty(fs, 'writeFileSync', orig);\n\
             print('res=' + JSON.stringify(res));\n",
        );
        assert_eq!(status, 0, "failed: {out}");
        assert!(
            out.contains("(errno: 13)") && out.trim_end().ends_with("res=\"\""),
            "unexpected output: {out}"
        );
    }

    #[test]
    fn reentrant_force_color_getter_does_not_panic_process_creation() {
        let (status, out) = run_eval(
            "const { EventEmitter } = require('node:events');\n\
             let captured;\n\
             const orig = EventEmitter.init;\n\
             EventEmitter.init = function() { orig.call(this); captured = this; };\n\
             Object.defineProperty(Object.prototype, 'FORCE_COLOR', {\n\
                 configurable: true,\n\
                 get() { if (captured) captured.cwd = 42; return undefined; }\n\
             });\n\
             const ok = typeof process.cwd === 'function';\n\
             delete Object.prototype.FORCE_COLOR;\n\
             print(ok);\n",
        );
        assert_eq!(status, 0, "failed: {out}");
        assert_eq!(out.trim(), "true");
    }

    #[test]
    fn throwing_emit_getter_leaves_no_signal_watch() {
        let (status, out) = run_eval(
            "const orig = Object.getOwnPropertyDescriptor(process, 'emit');\n\
             Object.defineProperty(process, 'emit', {\n\
                 configurable: true,\n\
                 get() { throw new RangeError('no-emit'); }\n\
             });\n\
             let err = '';\n\
             try { process.on('SIGWINCH', () => {}); }\n\
             catch (e) { err = e.name + ':' + e.message; }\n\
             if (orig) Object.defineProperty(process, 'emit', orig); else delete process.emit;\n\
             print(err, process.listenerCount('SIGWINCH'));\n",
        );
        assert_eq!(status, 0, "failed: {out}");
        assert_eq!(out.trim(), "RangeError:no-emit 0");
    }

    #[test]
    fn move_cursor_uses_default_primitive_coercion_and_kill_matches_node_order() {
        let (status, out) = run_eval(
            "const rl = require('node:readline');\n\
             let n = 0; const chunks = [];\n\
             rl.moveCursor({ write(s) { chunks.push(s); return true; } }, { valueOf() { n++; return 2; } }, 0);\n\
             const orig = Object.getOwnPropertyDescriptor(process, '_kill');\n\
             const steps = [];\n\
             Object.defineProperty(process, '_kill', {\n\
                 configurable: true,\n\
                 get() { steps.push('get-_kill'); return (p, s) => { steps.push('call:' + p + ':' + s); return 0; }; }\n\
             });\n\
             process.kill(123, { toString() { steps.push('toString'); return 'SIGTERM'; } });\n\
             Object.defineProperty(process, '_kill', orig);\n\
             print(n, JSON.stringify(chunks), steps.join(','));\n",
        );
        assert_eq!(status, 0, "failed: {out}");
        assert_eq!(
            out.trim(),
            "3 [\"\\u001b[2C\"] toString,toString,get-_kill,toString,call:123:15"
        );
    }

    #[test]
    fn tmpdir_null_fn_rejection_and_move_cursor_surrogate() {
        let (status, out) = run_eval(
            "const os = require('node:os');\n\
             const rl = require('node:readline');\n\
             const origEnv = Object.getOwnPropertyDescriptor(process, 'env');\n\
             if (process.platform !== 'win32') {\n\
                 Object.defineProperty(process, 'env', { configurable: true, writable: true, value: { TMPDIR: null, TMP: '/tmp/ok/' } });\n\
                 print('tmpdir=' + os.tmpdir());\n\
                 Object.defineProperty(process, 'env', origEnv);\n\
             } else {\n\
                 print('tmpdir=/tmp/ok');\n\
             }\n\
             let n = 0, got = '';\n\
             rl.moveCursor({ write(s) { got = s; return true; } }, { valueOf() { return ++n <= 2 ? 1 : '\\ud800'; } }, 0);\n\
             print('surr=' + got.charCodeAt(2).toString(16));\n\
             process.on('uncaughtException', (err, origin) => {\n\
                 print('rej=' + typeof err + ':' + err.code + ':' + origin);\n\
             });\n\
             function f() {}\n\
             f.stack = 'custom';\n\
             Promise.reject(f);\n",
        );
        assert_eq!(status, 0, "failed: {out}");
        assert_eq!(
            out.trim(),
            "tmpdir=/tmp/ok\nsurr=d800\nrej=object:ERR_UNHANDLED_REJECTION:unhandledRejection"
        );
    }

    #[test]
    fn tmpdir_preserves_lone_surrogate_and_rejection_ignores_to_string_getter() {
        let (status, out) = run_eval(
            "const os = require('node:os');\n\
             const origEnv = Object.getOwnPropertyDescriptor(process, 'env');\n\
             const sep = process.platform === 'win32' ? '\\\\' : '/';\n\
             const envObj = process.platform === 'win32'\n\
                 ? { TEMP: 'C:\\\\t\\\\\\ud800\\\\' }\n\
                 : { TMPDIR: '/t/\\ud800/' };\n\
             Object.defineProperty(process, 'env', { configurable: true, writable: true, value: envObj });\n\
             const td = os.tmpdir();\n\
             Object.defineProperty(process, 'env', origEnv);\n\
             print('td=' + td.charCodeAt(td.length - 1).toString(16) + ':' + (td.endsWith(sep)));\n\
             const origToStr = Object.getOwnPropertyDescriptor(Object.prototype, 'toString');\n\
             process.on('uncaughtException', (err, origin) => {\n\
                 Object.defineProperty(Object.prototype, 'toString', origToStr);\n\
                 print('rej=' + err.code + ':' + origin);\n\
             });\n\
             Object.defineProperty(Object.prototype, 'toString', {\n\
                 configurable: true,\n\
                 get() { throw new RangeError('poison'); }\n\
             });\n\
             Promise.reject({ a: 1 });\n",
        );
        assert_eq!(status, 0, "failed: {out}");
        assert_eq!(
            out.trim(),
            "td=d800:false\nrej=ERR_UNHANDLED_REJECTION:unhandledRejection"
        );
    }
}

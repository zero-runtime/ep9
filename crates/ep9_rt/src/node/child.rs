//! `node:child_process`: Rust `HostTable` port of Node.js v24.22.1 `lib/child_process.js`,
//! `lib/internal/child_process.js`, and child pipe `Socket` (`lib/net.js`) (MIT:
//! `THIRD-PARTY-LICENSE`, "Node.js") with zero embedded JS.
//!
//! ```text
//!  require('child_process') ─► make(): ChildData record + ChildProcess(HostTable) + exports(HostTable)
//!                              (Process, Socket, node:stream, node:buffer, node:process are lazy)
//!  spawnSync, execSync, execFileSync ─► api.rs ─► run.rs (direct Rust Options, cached templates)
//!  spawn, exec, execFile             ─► api.rs ─► process_handle.rs + socket.rs ─► watch.rs
//!     Task::Wake(id)  ─► [`turn`]       ─► socket::{on_data, on_end, on_written, on_shut}
//!     Task::End(id)   ─► [`end_turn`]   ─► process_handle::dispatch_ended ─► handle.onexit
//!     Task::Close(id) ─► [`close_turn`] ─► process_handle::dispatch_stream_closed / socket::on_written
//! ```
//!
//! | Not here | What a call does |
//! |---|---|
//! | `fork`, `stdio: 'ipc'`, `process.send` | throws `ERR_METHOD_NOT_IMPLEMENTED` naming it |
//! | a stream or a pipe for the descriptors from 3 on | throws `ERR_METHOD_NOT_IMPLEMENTED` naming it |
//! | a socket or a pipe object of this process as a stream of the child | throws `ERR_METHOD_NOT_IMPLEMENTED` / `ERR_INVALID_ARG_VALUE` |
//!
//! Gaps to node: on Windows the first argument (`argv0`) is the path of the program, and a child that
//! is not detached does not end with this process (node puts it into a job object).
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

mod api;
mod data;
mod process_handle;
mod run;
mod socket;
mod watch;
#[cfg(any(windows, test))]
mod windows;

use std::io::{Error, ErrorKind};

use ep9_platform::signal::SIGNALS;
use ep9_vm::{Cx, JsObject, JsResult, Local};

use self::data::{ChildData, Cp, put_d};
use self::process_handle::{
    child_process_table, dispatch_ended, dispatch_stream_closed, entry_stream, lookup_child,
    make_uv_pair,
};
use self::run::End;
use self::watch::{Closing, ERROR_OPERATION_ABORTED, Event};
use super::{buffer, fs, get, timers};
use crate::keep;
use crate::state::Shared;

pub(crate) use watch::Children;

/// The `K.mods` key of `ChildData` (the internal record array used by event-loop turns).
const DISPATCH: &str = "ep9:child_process";

/// Makes `node:child_process` (`HostTable`, zero embedded JS).
/// Defers `Process`, `Socket` (`node:stream`), `node:buffer`, `node:process`, and templates until
/// first use so `require('child_process')` stays well under the 80 us first-use gate.
#[cold]
pub(crate) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let emitter = get(cx, k, "node:events")?;
    let d = ChildData::make::<{ Cp::Len as usize }>(cx);
    put_d(cx, d, Cp::Keep, k.into())?;
    put_d(cx, d, Cp::EventEmitter, emitter)?;
    put_d(cx, d, Cp::EmittedDep0190, Local::boolean(false))?;

    // Match `const isWindows = process.platform === 'win32'` without eagerly loading `node:process`
    // if it has not been touched yet (if already loaded, read live `process.platform`).
    let is_win = match keep::mods_get(cx, k, "node:process")? {
        Some(proc) => {
            let plat = cx.get_v(proc, "platform")?;
            data::is_str_eq(cx, plat, "win32")?
        }
        None => cfg!(windows),
    };
    put_d(cx, d, Cp::IsWindows, Local::boolean(is_win))?;

    // Capture `Buffer` eagerly only if `node:buffer` is already loaded (respecting pre-import
    // replacements); otherwise `get_buffer_ctor` loads pristine `ep9:buffer` slot 3 on first use.
    if let Some(buf_mod) = keep::mods_get(cx, k, "node:buffer")? {
        let ctor = cx.get_v(buf_mod, "Buffer")?;
        put_d(cx, d, Cp::BufferCtor, ctor)?;
        put_d(cx, d, Cp::BufferCaptured, Local::boolean(true))?;
    } else {
        put_d(cx, d, Cp::BufferCaptured, Local::boolean(false))?;
    }

    // Capture `setTimeout`, `clearTimeout`, and `setImmediate` at module load time (matching
    // Node's `const { setTimeout, clearTimeout } = require('timers')` snapshot: honors pre-import
    // replacement and is immune to post-import mutation).
    if let Some(t_mod) = keep::mods_get(cx, k, "node:timers")? {
        let st = cx.get_v(t_mod, "setTimeout")?;
        let ct = cx.get_v(t_mod, "clearTimeout")?;
        let si = cx.get_v(t_mod, "setImmediate")?;
        put_d(cx, d, Cp::FnSetTimeout, st)?;
        put_d(cx, d, Cp::FnClearTimeout, ct)?;
        put_d(cx, d, Cp::FnSetImmediate, si)?;
    } else if let Ok(t_rec) = keep::timers(cx, k) {
        let st = data::mk_cb(cx, timers::set_timeout, "setTimeout", 1, t_rec);
        let ct = data::mk_cb(cx, timers::clear_timeout, "clearTimeout", 1, t_rec);
        let si = data::mk_cb(cx, timers::set_immediate, "setImmediate", 1, t_rec);
        put_d(cx, d, Cp::FnSetTimeout, st)?;
        put_d(cx, d, Cp::FnClearTimeout, ct)?;
        put_d(cx, d, Cp::FnSetImmediate, si)?;
    }

    for (slot, name) in [
        (Cp::KeyOnexit, "onexit"),
        (Cp::KeyPid, "pid"),
        (Cp::KeyEmit, "emit"),
        (Cp::KeySpawn, "spawn"),
        (Cp::KeyKill, "kill"),
        (Cp::KeyExecFile, "execFile"),
    ] {
        let key = cx.key(name);
        put_d(cx, d, slot, key.value())?;
    }

    let custom_name = cx.new_string("nodejs.util.promisify.custom")?;
    let custom_sym = cx.symbol_for(custom_name)?;
    put_d(cx, d, Cp::SymCustomPromisify, custom_sym.into())?;

    let cp_class = cx.new_host_class(child_process_table, d.value(), emitter.as_function())?;
    let cp_proto = cx.get(cp_class, "prototype")?;
    let cp_spawn_fn = cx.get_v(cp_proto, "spawn")?;
    put_d(cx, d, Cp::ChildProcessClass, cp_class.into())?;
    put_d(cx, d, Cp::ChildProcessProto, cp_proto)?;
    put_d(cx, d, Cp::SpawnProtoFn, cp_spawn_fn)?;

    let exports = cx.new_object();
    cx.define_host_members(exports, api::exports_table, d.value())?;
    put_d(cx, d, Cp::Exports, exports.into())?;
    api::attach_custom_promisify(cx, d, exports)?;

    keep::mods_set(cx, k, DISPATCH, d.value())?;
    Ok(exports.into())
}

// ---- system errors & signal names ----------------------------------------------------------------

/// The errors that this module makes itself: code, Linux errno, macOS errno, Windows libuv errno.
const ERRORS: [(&str, i32, i32, i32); 9] = [
    ("ENOEXEC", 8, 8, -4094),
    ("EOF", 4095, 4095, -4095),
    ("EFTYPE", 4028, 79, -4028),
    ("ECANCELED", 125, 89, -4081),
    ("EPIPE", 32, 32, -4047),
    ("ESRCH", 3, 3, -4040),
    ("ETIMEDOUT", 110, 60, -4039),
    ("ENOBUFS", 105, 55, -4060),
    ("ENOSYS", 38, 78, -4054),
];

/// The libuv `(code, errno)` for a code of [`ERRORS`].
fn system_code(code: &str) -> (&'static str, i32) {
    let row = ERRORS.iter().find(|r| r.0 == code);
    let &(code, linux, mac, windows) = row.unwrap_or(&("UNKNOWN", 4094, 4094, -4094));
    let errno = if cfg!(windows) {
        windows
    } else if cfg!(target_os = "macos") {
        -mac
    } else {
        -linux
    };
    (code, errno)
}

/// The libuv `(code, errno)` for an `std::io::Error`.
fn uv_of(e: &Error) -> (&'static str, i32) {
    match (e.raw_os_error(), e.kind()) {
        // Windows: ERROR_BROKEN_PIPE is the end of the other side during a write;
        // ERROR_BAD_EXE_FORMAT is a file that is no program (uv_translate_sys_error).
        (Some(109), _) if cfg!(windows) => system_code("EOF"),
        (Some(193), _) if cfg!(windows) => system_code("EFTYPE"),
        (Some(ERROR_OPERATION_ABORTED), _) if cfg!(windows) => system_code("ECANCELED"),
        (_, ErrorKind::BrokenPipe) => system_code("EPIPE"),
        (Some(3), _) if cfg!(unix) => system_code("ESRCH"),
        (Some(8), _) if cfg!(unix) => system_code("ENOEXEC"),
        _ => fs::system_error(e),
    }
}

/// The name of a signal; empty if node has no name for it (a real-time signal; SIGEMT of macOS).
fn signal_name(signal: i32) -> &'static str {
    let known = SIGNALS.iter().find(|(_, n)| *n == signal);
    known.map_or("", |(name, _)| name)
}

/// The exit code or null, and the name of the signal or null.
fn end_values<'s>(cx: &mut Cx<'s>, end: End) -> JsResult<(Local<'s>, Local<'s>)> {
    Ok(match end {
        End::Code(code) => (Local::number(code as f64), Local::null()),
        End::Signal(signal) => (Local::null(), data::js_str(cx, signal_name(signal))?),
    })
}

/// Name of a negative libuv errno (`util.getSystemErrorName` equivalent for `execFile`).
fn error_name_text(v: Local<'_>) -> String {
    let number = v.as_number().unwrap_or(0.0);
    let errno = v.as_int32().unwrap_or(0);
    let name = if cfg!(windows) {
        ERRORS.iter().find(|r| r.3 == errno).map(|r| r.0)
    } else {
        let e = Error::from_raw_os_error(errno.saturating_neg());
        Some(fs::system_error(&e).0).filter(|name| *name != "UNKNOWN")
    };
    name.map_or_else(|| format!("Unknown system error {number}"), str::to_string)
}

// ---- event loop turns ----------------------------------------------------------------------------

fn child_data<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Option<ChildData<'s>>> {
    let Some(v) = keep::mods_get(cx, k, DISPATCH)? else {
        return Ok(None);
    };
    Ok(ChildData::from(v))
}

/// The turn of an event of the child `id` ([`Children::events`]).
pub(crate) fn turn<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    rt: &Shared,
    id: u32,
) -> JsResult<()> {
    let Some(event) = rt.children.next(&rt.lp, id) else {
        return Ok(());
    };
    let Some(d) = child_data(cx, k)? else {
        return Ok(());
    };
    let Some((_, entry, _)) = lookup_child(cx, d, id)? else {
        return Ok(());
    };
    match event {
        Event::Data(i, bytes) => {
            if let Some(stream) = entry_stream(cx, entry, i)? {
                let len = bytes.len();
                let buf = buffer::new_buffer(cx, k, &bytes)?;
                socket::in_scope(cx, d, stream, |cx| socket::on_data(cx, d, stream, buf, len))?;
            }
        }
        Event::Closed(i, res) => {
            if let Some(stream) = entry_stream(cx, entry, i)? {
                let err = res.err().map(|e| uv_of(&e));
                socket::in_scope(cx, d, stream, |cx| socket::on_end(cx, d, stream, err))?;
            }
        }
        Event::Written(res, _) => {
            if let Some(stream) = entry_stream(cx, entry, 0)? {
                let err = res.err().map(|e| uv_of(&e));
                socket::on_written(cx, d, stream, err)?;
            }
        }
        Event::Shut => {
            if let Some(stream) = entry_stream(cx, entry, 0)? {
                socket::on_shut(cx, d, stream)?;
            }
        }
    }
    Ok(())
}

/// The turn of the end of the child `id`.
pub(crate) fn end_turn<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    rt: &Shared,
    id: u32,
) -> JsResult<()> {
    let Some(d) = child_data(cx, k)? else {
        return Ok(());
    };
    let (a, b) = match rt.children.take_end(&rt.lp, id) {
        Ok(End::Code(code)) => (Local::number(code as f64), data::js_str(cx, "")?),
        Ok(End::Signal(sig)) => (Local::null(), data::js_str(cx, signal_name(sig))?),
        Err(e) => {
            let (code, errno) = uv_of(&e);
            (make_uv_pair(cx, code, errno)?, Local::undefined())
        }
    };
    dispatch_ended(cx, d, id, a, b)
}

/// The turn of a handle that closed: a stream of a child, or a write to its stdin, may have it.
pub(crate) fn close_turn<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    rt: &Shared,
    handle: u32,
) -> JsResult<()> {
    let Some((id, what)) = rt.children.closed(handle) else {
        return Ok(());
    };
    let Some(d) = child_data(cx, k)? else {
        return Ok(());
    };
    match what {
        Closing::Stream(i) => dispatch_stream_closed(cx, d, id, i),
        Closing::Write => {
            if let Some((_, entry, _)) = lookup_child(cx, d, id)?
                && let Some(stream) = entry_stream(cx, entry, 0)?
            {
                socket::on_written(cx, d, stream, Some(system_code("ECANCELED")))?;
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::sync::{Arc, Mutex, PoisonError};

    use ep9_vm::{Args, Cx, JsResult, Local};

    use crate::{Entry, EntryKind, Runtime, RuntimeOptions, Stdio};

    fn host_set_fast_paths<'s>(
        cx: &mut Cx<'s>,
        _this: Local<'s>,
        args: Args<'s>,
        _nt: Local<'s>,
    ) -> JsResult<Local<'s>> {
        let on = cx.to_boolean(args.get(0));
        cx.set_human_fast_paths(on);
        Ok(Local::undefined())
    }

    /// Runs `code` with `globalThis.__setFastPaths(bool)` and `globalThis.__fastFlag` injected so
    /// sibling modules whose init uses unchecked `set_dense_item` (`node:events`) can be loaded
    /// before toggling `Cx::set_human_fast_paths(false)`.
    fn run_child_with_fast_paths(code: &str, fast: bool) -> (String, u8) {
        let code = code.to_owned();
        let handle = std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(move || {
                let buf: Arc<Mutex<Vec<u8>>> = Arc::default();
                let mut rt = Runtime::new(RuntimeOptions {
                    entry: Entry::Eval {
                        code,
                        kind: EntryKind::Auto,
                    },
                    stdio: Stdio::Capture(Arc::clone(&buf)),
                    ..RuntimeOptions::default()
                })
                .expect("runtime");
                let defined = rt.isolate().with_cx(|cx| {
                    let g = cx.global();
                    let f = cx.new_builtin_closure(
                        host_set_fast_paths,
                        "__setFastPaths",
                        1,
                        Local::undefined(),
                    );
                    cx.put(g, "__setFastPaths", f)?;
                    cx.put(g, "__fastFlag", Local::boolean(fast))?;
                    Ok(())
                });
                assert!(defined.is_ok());
                let status = rt.run_main();
                let _ = rt.isolate().with_cx(|cx| {
                    cx.set_human_fast_paths(true);
                    Ok(())
                });
                let out =
                    String::from_utf8_lossy(&buf.lock().unwrap_or_else(PoisonError::into_inner))
                        .into_owned();
                (out, status)
            })
            .expect("thread");
        handle.join().expect("join")
    }

    /// `node:child_process` produces identical behavior with `Cx::set_human_fast_paths(false)` and
    /// `true`, including sync/async spawning, replaced hooks, `promisify`, `AbortSignal`, and
    /// `ChildProcess.call(obj)`.
    #[test]
    fn child_process_matches_with_human_fast_paths_off() {
        let script = r#"
'use strict';
// Preload sibling modules whose own init uses unchecked set_dense_item (node:events, string_decoder).
const EventEmitter = require('node:events');
require('node:buffer');
require('node:string_decoder');
require('node:stream');
require('node:timers');
const { promisify } = require('node:util');
{
  const warmAc = new AbortController();
  const d = EventEmitter.addAbortListener(warmAc.signal, () => {});
  d[Symbol.dispose]();
}
globalThis.__setFastPaths(globalThis.__fastFlag);

const cp = require('node:child_process');
const isWin = process.platform === 'win32';
const out = [];

// 1. ChildProcess.call({}) + new ChildProcess() + own key order + proto mutation parity
const bare = {};
const callRet = cp.ChildProcess.call(bare);
out.push('call:' + String(callRet) + ':' + Object.keys(bare).join(','));
const inst = new cp.ChildProcess();
out.push('new:' + (inst instanceof cp.ChildProcess) + ':' + Reflect.ownKeys(inst).map(String).join(','));
EventEmitter.prototype._maxListeners = 42;
const instMax = new cp.ChildProcess();
out.push('maxProto:' + Object.prototype.hasOwnProperty.call(instMax, '_maxListeners') + ':' + instMax._maxListeners);
EventEmitter.prototype._maxListeners = undefined;
let setterHit = 0;
Object.defineProperty(cp.ChildProcess.prototype, 'killed', {
  configurable: true,
  set(v) { setterHit++; Object.defineProperty(this, 'killed', { value: v, writable: true, enumerable: true, configurable: true }); },
});
const instSet = new cp.ChildProcess();
delete cp.ChildProcess.prototype.killed;
out.push('setter:' + setterHit + ':' + instSet.killed);

// 2. spawnSync + encoding + env + error shape
const r1 = cp.spawnSync(isWin ? 'cmd' : '/bin/sh', isWin ? ['/d', '/c', 'echo %EP9_FP_TEST%'] : ['-c', 'printf %s "$EP9_FP_TEST"'], {
  encoding: 'utf8',
  env: { ...process.env, EP9_FP_TEST: 'hello' },
});
out.push('sync:' + r1.status + ':' + r1.stdout.trim() + ':' + Object.keys(r1).join(','));

const r2 = cp.spawnSync('ep9-no-such-binary-fastpath-test', ['arg1']);
out.push('syncErr:' + r2.error.code + ':' + r2.error.spawnargs.join(',') + ':' + Object.keys(r2).join(','));

// 3. execFileSync + execSync
const ef1 = cp.execFileSync(isWin ? 'cmd' : '/bin/sh', isWin ? ['/d', '/c', 'echo ef'] : ['-c', 'printf ef'], { encoding: 'utf8' }).trim();
const ex1 = cp.execSync('echo ex_ok', { encoding: 'utf8' }).trim();
out.push('execSync:' + ef1 + ':' + ex1);

// 4. Replaced exports.execFile hook
const origEF = cp.execFile;
let efHook = 0;
cp.execFile = function (...a) { efHook++; return origEF.apply(this, a); };
const pExec = promisify(cp.exec);

// 5. Async spawn + execFile + promisify(exec) + AbortSignal
(async () => {
  const { stdout } = await pExec('echo prom_ok');
  cp.execFile = origEF;
  out.push('pExec:' + efHook + ':' + stdout.trim());

  const c = cp.spawn(isWin ? 'cmd' : '/bin/sh', isWin ? ['/d', '/c', 'more'] : ['-c', 'cat']);
  let data = '';
  c.stdout.setEncoding('utf8').on('data', (s) => { data += s; });
  c.stdin.end('pipe_ok\n');
  const code = await new Promise((res) => c.on('close', (code) => res(code)));
  out.push('spawn:' + code + ':' + data.trim() + ':' + Object.keys(c).join(','));

  const ac = new AbortController();
  const c2 = cp.spawn(isWin ? 'ping' : '/bin/sh', isWin ? ['-n', '30', '127.0.0.1'] : ['-c', 'sleep 30'], { signal: ac.signal });
  const abortCode = await new Promise((res) => {
    c2.on('error', (e) => res(e.code));
    c2.on('spawn', () => ac.abort('stop'));
  });
  await new Promise((res) => c2.on('close', res));
  out.push('abort:' + abortCode + ':' + c2.killed);

  console.log(out.join('\n'));
})();
"#;
        let (out_on, st_on) = run_child_with_fast_paths(script, true);
        let (out_off, st_off) = run_child_with_fast_paths(script, false);
        assert_eq!(st_on, 0, "fast=true failed: {out_on}");
        assert_eq!(st_off, 0, "fast=false failed: {out_off}");
        assert_eq!(out_on, out_off, "fast=true vs fast=false mismatch");
        assert!(out_on.contains("pExec:1:prom_ok"), "{out_on}");
        assert!(out_on.contains("spawn:0:pipe_ok:"), "{out_on}");
        assert!(out_on.contains("abort:ABORT_ERR:true"), "{out_on}");
        assert!(out_on.contains("maxProto:false:42"), "{out_on}");
        assert!(out_on.contains("setter:1:false"), "{out_on}");
    }

    /// Malformed numeric stdio entries (`NaN`, `1.5`, `{ fd: NaN }`, `{ fd: 1.5 }`) must map to
    /// null streams rather than truncating to fd 0/1.
    #[test]
    fn malformed_numeric_stdio_is_null_stream() {
        let script = r#"
'use strict';
const cp = require('node:child_process');
const isWin = process.platform === 'win32';
const cmd = isWin ? 'cmd' : '/bin/sh';
const echoArgs = isWin ? ['/d', '/c', 'echo LEAKED'] : ['-c', 'printf LEAKED'];
for (const [label, stdio] of [
  ['NaN', [NaN, 'pipe', 'pipe']],
  ['1.5', ['ignore', 1.5, 'pipe']],
  ['fdNaN', ['ignore', { fd: NaN }, 'pipe']],
  ['fd1.5', ['ignore', { fd: 1.5 }, 'pipe']],
]) {
  const r = cp.spawnSync(cmd, echoArgs, { stdio, encoding: 'utf8' });
  console.log(label, r.status, r.stdout === null ? 'null' : r.stdout.trim());
}
"#;
        let (out, status) = run_child_with_fast_paths(script, true);
        assert_eq!(status, 0, "failed: {out}");
        assert_eq!(
            out.trim(),
            "NaN 0 LEAKED\n1.5 0 null\nfdNaN 0 null\nfd1.5 0 null"
        );
    }

    /// Replacing `Process.prototype.spawn` from a `stdio` array getter during `cp.spawn()` must
    /// run the hook without re-evaluating the getter, without seeing post-validation mutations of
    /// the caller's options object, and without launching the OS binary.
    #[test]
    fn stdio_getter_can_replace_handle_spawn_once() {
        let script = r#"
'use strict';
const cp = require('node:child_process');
const procProto = Object.getPrototypeOf(new cp.ChildProcess()._handle);
const origSpawn = procProto.spawn;
let getterCalls = 0;
let seen = null;
const stdio = ['ignore', 'ignore', 'ignore'];
const optsObj = { stdio, customTag: 'before' };
Object.defineProperty(stdio, 0, {
  enumerable: true,
  get() {
    getterCalls++;
    optsObj.customTag = 'mutated-after-validation';
    procProto.spawn = function (opts) {
      seen = [opts.file, Array.isArray(opts.stdio), opts.stdio.length, opts.customTag];
      return ['ENOENT', -2];
    };
    return 'ignore';
  },
});
const c = cp.spawn('should-not-exec', ['arg1'], optsObj);
procProto.spawn = origSpawn;
c.on('error', (e) => console.log('done', getterCalls, JSON.stringify(seen), e.code));
"#;
        let (out, status) = run_child_with_fast_paths(script, true);
        assert_eq!(status, 0, "failed: {out}");
        assert_eq!(
            out.trim(),
            r#"done 1 ["should-not-exec",true,3,"before"] ENOENT"#
        );
    }

    /// Duplicating numeric stdio descriptors must happen BEFORE non-shell `arg.toString()`
    /// coercion, so closing & reopening an fd inside `arg.toString()` cannot redirect the child's
    /// output to the newly opened file.
    #[test]
    fn arg_tostring_sees_duplicated_stdio_fd() {
        let script = r#"
'use strict';
const cp = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const isWin = process.platform === 'win32';
const cmd = isWin ? 'cmd' : '/bin/sh';
const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-cp-fd-'));
const fileA = path.join(dir, 'a.txt');
const fileB = path.join(dir, 'b.txt');
const fileC = path.join(dir, 'c.txt');
const fileD = path.join(dir, 'd.txt');
try {
  // 1. spawnSync
  let fdA = fs.openSync(fileA, 'w');
  let fdB = -1;
  const argSync = {
    toString() {
      fs.closeSync(fdA);
      fdA = -1;
      fdB = fs.openSync(fileB, 'w');
      return isWin ? 'echo SYNC_ORIG' : 'printf SYNC_ORIG';
    },
  };
  const r = cp.spawnSync(cmd, isWin ? ['/d', '/c', argSync] : ['-c', argSync], {
    stdio: ['ignore', fdA, 'ignore'],
  });
  if (fdB >= 0) { fs.closeSync(fdB); fdB = -1; }
  console.log('sync', r.status, fs.readFileSync(fileA, 'utf8').trim(), JSON.stringify(fs.readFileSync(fileB, 'utf8')));

  // 2. async spawn
  let fdC = fs.openSync(fileC, 'w');
  let fdD = -1;
  const argAsync = {
    toString() {
      fs.closeSync(fdC);
      fdC = -1;
      fdD = fs.openSync(fileD, 'w');
      return isWin ? 'echo ASYNC_ORIG' : 'printf ASYNC_ORIG';
    },
  };
  const c = cp.spawn(cmd, isWin ? ['/d', '/c', argAsync] : ['-c', argAsync], {
    stdio: ['ignore', fdC, 'ignore'],
  });
  c.on('close', (code) => {
    if (fdD >= 0) { fs.closeSync(fdD); fdD = -1; }
    console.log('async', code, fs.readFileSync(fileC, 'utf8').trim(), JSON.stringify(fs.readFileSync(fileD, 'utf8')));
    fs.rmSync(dir, { recursive: true, force: true });
  });
} catch (e) {
  fs.rmSync(dir, { recursive: true, force: true });
  throw e;
}
"#;
        let (out, status) = run_child_with_fast_paths(script, true);
        assert_eq!(status, 0, "failed: {out}");
        assert_eq!(out.trim(), "sync 0 SYNC_ORIG \"\"\nasync 0 ASYNC_ORIG \"\"");
    }

    /// `child_process` captures `setTimeout`/`clearTimeout` from `node:timers` at load time:
    /// pre-import replacement is honored, while post-import mutation cannot break or throw.
    #[test]
    fn timers_captured_at_require_time() {
        let post_script = r#"
'use strict';
const cp = require('node:child_process');
const timers = require('node:timers');
const isWin = process.platform === 'win32';
const cmd = isWin ? 'ping' : '/bin/sh';
const slowArgs = isWin ? ['-n', '30', '127.0.0.1'] : ['-c', 'sleep 30'];
timers.setTimeout = () => { throw new Error('post-import-setTimeout'); };
timers.clearTimeout = () => { throw new Error('post-import-clearTimeout'); };
const c = cp.spawn(cmd, slowArgs, { timeout: 30 });
c.on('close', () => {
  cp.execFile(cmd, slowArgs, { timeout: 30 }, (err) => {
    console.log('post_ok', Boolean(err), c.killed);
  });
});
"#;
        let (out_post, st_post) = run_child_with_fast_paths(post_script, true);
        assert_eq!(st_post, 0, "post failed: {out_post}");
        assert_eq!(out_post.trim(), "post_ok true true");

        let pre_script = r#"
'use strict';
const timers = require('node:timers');
const origSet = timers.setTimeout;
let preHits = 0;
timers.setTimeout = function (...a) { preHits++; return origSet.apply(this, a); };
const cp = require('node:child_process');
const isWin = process.platform === 'win32';
const cmd = isWin ? 'cmd' : '/bin/sh';
const quickArgs = isWin ? ['/d', '/c', 'echo ok'] : ['-c', 'printf ok'];
const c = cp.spawn(cmd, quickArgs, { timeout: 5000 });
c.on('close', (code) => console.log('pre_ok', code, preHits));
"#;
        let (out_pre, st_pre) = run_child_with_fast_paths(pre_script, true);
        assert_eq!(st_pre, 0, "pre failed: {out_pre}");
        assert_eq!(out_pre.trim(), "pre_ok 0 1");
    }

    /// Huge sparse `stdio` arrays must validate elements lazily without reserving gigabytes of
    /// native memory upfront (no host abort on `length = 2**32 - 1` when `stdio[0]` is invalid).
    #[test]
    fn sparse_stdio_validates_before_allocating() {
        let script = r#"
'use strict';
const cp = require('node:child_process');
const out = [];
for (const len of [0x7fffffff, 0xffffffff]) {
  const arr = [];
  arr.length = len;
  arr[0] = {};
  for (const fn of ['spawn', 'spawnSync']) {
    try {
      cp[fn]('ep9-never', [], { stdio: arr });
      out.push(fn + ':ok');
    } catch (e) {
      out.push(fn + ':' + e.code);
    }
  }
}
console.log(out.join(' '));
"#;
        let (out, status) = run_child_with_fast_paths(script, true);
        assert_eq!(status, 0, "failed: {out}");
        assert_eq!(
            out.trim(),
            "spawn:ERR_INVALID_ARG_VALUE spawnSync:ERR_INVALID_ARG_VALUE \
             spawn:ERR_INVALID_ARG_VALUE spawnSync:ERR_INVALID_ARG_VALUE"
        );
    }

    /// When `process.env.NODE_V8_COVERAGE` is set and `options.env` is a Proxy whose
    /// `getOwnPropertyDescriptor` trap throws, `spawn`/`spawnSync` must propagate the exception.
    #[test]
    fn coverage_env_proxy_error_propagates() {
        let script = r#"
'use strict';
const cp = require('node:child_process');
const prev = process.env.NODE_V8_COVERAGE;
process.env.NODE_V8_COVERAGE = '/tmp/ep9-cov';
const envProxy = new Proxy({}, {
  getOwnPropertyDescriptor(t, k) {
    if (k === 'NODE_V8_COVERAGE') throw new Error('proxy-gopd-boom');
    return Reflect.getOwnPropertyDescriptor(t, k);
  },
});
const out = [];
try {
  for (const fn of ['spawnSync', 'spawn']) {
    try {
      cp[fn]('ep9-never', [], { env: envProxy });
      out.push(fn + ':ok');
    } catch (e) {
      out.push(fn + ':' + e.message);
    }
  }
} finally {
  if (prev === undefined) delete process.env.NODE_V8_COVERAGE;
  else process.env.NODE_V8_COVERAGE = prev;
}
console.log(out.join(' '));
"#;
        let (out, status) = run_child_with_fast_paths(script, true);
        assert_eq!(status, 0, "failed: {out}");
        assert_eq!(
            out.trim(),
            "spawnSync:proxy-gopd-boom spawn:proxy-gopd-boom"
        );
    }

    /// `util.promisify(exec)` and `util.promisify(execFile)` must append the internal callback
    /// after caller args (`orig(...args, cb)`) rather than overwriting a trailing 3rd/4th arg.
    #[test]
    fn promisify_trailing_args_match_node() {
        let script = r#"
'use strict';
const cp = require('node:child_process');
const { promisify } = require('node:util');
const isWin = process.platform === 'win32';
const cmd = isWin ? 'cmd' : '/bin/sh';
const echoArgs = isWin ? ['/d', '/c', 'echo hi'] : ['-c', 'printf hi'];
const pExec = promisify(cp.exec);
const pEF = promisify(cp.execFile);

(async () => {
  const out = [];
  // 1. Non-function trailing arg throws synchronously (not overwritten by promisify cb)
  for (const [label, fn] of [
    ['execBad', () => pExec('echo hi', {}, 'bad')],
    ['efBad', () => pEF(cmd, echoArgs, {}, 'bad')],
  ]) {
    try {
      fn();
      out.push(label + ':no-throw');
    } catch (e) {
      out.push(label + ':' + e.code);
    }
  }

  // 2. Explicit trailing undefined leaves promise unsettled (callback is undefined)
  for (const [label, start] of [
    ['execUndef', () => pExec('echo hi', {}, undefined)],
    ['efUndef', () => pEF(cmd, echoArgs, {}, undefined)],
  ]) {
    let settled = 'pending';
    const p = start();
    p.then((r) => { settled = 'res:' + r.stdout.trim(); }, (e) => { settled = 'rej:' + e.code; });
    await new Promise((res) => p.child.on('close', () => setTimeout(res, 20)));
    out.push(label + ':' + settled);
  }

  // 3. Explicit trailing function runs as the callback while promise stays pending
  for (const [label, start] of [
    ['execFn', (cb) => pExec('echo hi', {}, cb)],
    ['efFn', (cb) => pEF(cmd, echoArgs, {}, cb)],
  ]) {
    let cbGot = 'none';
    let settled = 'pending';
    const p = start((err, stdout) => { cbGot = (err === null ? 'ok:' : 'err:') + stdout.trim(); });
    p.then((r) => { settled = 'res:' + r.stdout.trim(); }, (e) => { settled = 'rej:' + e.code; });
    await new Promise((res) => p.child.on('close', () => setTimeout(res, 20)));
    out.push(label + ':' + cbGot + ':' + settled);
  }

  console.log(out.join('\n'));
})();
"#;
        let (out, status) = run_child_with_fast_paths(script, true);
        assert_eq!(status, 0, "failed: {out}");
        assert_eq!(
            out.trim(),
            "execBad:ERR_INVALID_ARG_TYPE\n\
             efBad:ERR_INVALID_ARG_TYPE\n\
             execUndef:pending\n\
             efUndef:pending\n\
             execFn:ok:hi:pending\n\
             efFn:ok:hi:pending"
        );
    }
}

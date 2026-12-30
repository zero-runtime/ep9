//! ep9 as a library whose host asks for native addons (`RuntimeOptions::addons`), and lets a runtime go while the work
//! of an addon still runs. The addon is a jump into this program (`tests/addon/jump.rs`), so it needs no names from it.

#[cfg(feature = "napi")]
use std::ffi::c_void;
#[cfg(feature = "napi")]
use std::path::Path;
use std::path::PathBuf;
#[cfg(feature = "napi")]
use std::process::Command;
#[cfg(feature = "napi")]
use std::ptr::{null, null_mut};
#[cfg(feature = "napi")]
use std::sync::Condvar;
#[cfg(feature = "napi")]
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
#[cfg(feature = "napi")]
use std::thread::JoinHandle;
#[cfg(feature = "napi")]
use std::time::Duration;

use ep9_rt::{Entry, Runtime, RuntimeOptions, Stdio};
#[cfg(feature = "napi")]
use ep9_rt::{EntryKind, LoopState, RtError, RunMode};

#[cfg(feature = "napi")]
type Ptr = *mut c_void;

// (crates/ep9_napi, which is in this program)
#[cfg(feature = "napi")]
unsafe extern "C" {
    fn napi_create_object(env: Ptr, out: *mut Ptr) -> i32;
    fn napi_create_string_utf8(env: Ptr, text: *const u8, length: usize, out: *mut Ptr) -> i32;
    fn napi_create_function(
        env: Ptr,
        name: *const u8,
        length: usize,
        cb: unsafe extern "C-unwind" fn(Ptr, Ptr) -> Ptr,
        data: Ptr,
        out: *mut Ptr,
    ) -> i32;
    fn napi_set_named_property(env: Ptr, object: Ptr, name: *const u8, value: Ptr) -> i32;
    fn napi_get_cb_info(
        env: Ptr,
        info: Ptr,
        argc: *mut usize,
        argv: *mut Ptr,
        this: *mut Ptr,
        data: *mut Ptr,
    ) -> i32;
    fn napi_wrap(env: Ptr, o: Ptr, data: Ptr, end: Ptr, hint: Ptr, out: *mut Ptr) -> i32;
    fn napi_unwrap(env: Ptr, o: Ptr, out: *mut Ptr) -> i32;
    fn napi_add_env_cleanup_hook(env: Ptr, fun: unsafe extern "C-unwind" fn(Ptr), arg: Ptr) -> i32;
    fn napi_add_async_cleanup_hook(
        env: Ptr,
        hook: unsafe extern "C-unwind" fn(Ptr, Ptr),
        arg: Ptr,
        remove_handle: *mut Ptr,
    ) -> i32;
    fn napi_remove_async_cleanup_hook(remove_handle: Ptr) -> i32;
    fn napi_set_instance_data(
        env: Ptr,
        data: Ptr,
        finalize_cb: unsafe extern "C-unwind" fn(Ptr, Ptr, Ptr),
        finalize_hint: Ptr,
    ) -> i32;
    fn napi_get_instance_data(env: Ptr, data: *mut Ptr) -> i32;
    fn napi_create_async_work(
        env: Ptr,
        resource: Ptr,
        name: Ptr,
        execute: unsafe extern "C-unwind" fn(Ptr, Ptr),
        complete: *const c_void,
        data: Ptr,
        out: *mut Ptr,
    ) -> i32;
    fn napi_queue_async_work(env: Ptr, work: Ptr) -> i32;
    fn napi_create_threadsafe_function(
        env: Ptr,
        func: Ptr,
        async_resource: Ptr,
        async_resource_name: Ptr,
        max_queue_size: usize,
        initial_thread_count: usize,
        thread_finalize_data: Ptr,
        thread_finalize_cb: *const c_void,
        context: Ptr,
        call_js_cb: *const c_void,
        result: *mut Ptr,
    ) -> i32;
    fn napi_unref_threadsafe_function(env: Ptr, func: Ptr) -> i32;
    fn napi_call_threadsafe_function(func: Ptr, data: Ptr, is_blocking: i32) -> i32;
    fn napi_release_threadsafe_function(func: Ptr, mode: i32) -> i32;
}

/// The single place in this test file that enables `RuntimeOptions::addons` (dep-guards check 41).
fn opts_with_addons(entry: Entry, cwd: Option<PathBuf>, stdio: Stdio) -> RuntimeOptions {
    RuntimeOptions {
        entry,
        cwd,
        stdio,
        addons: true,
        ..RuntimeOptions::default()
    }
}

/// In a build without the `napi` feature, passing `RuntimeOptions::addons = true` must still omit the
/// `"node-addons"` export condition so packages resolve to their JS fallback in main and workers.
#[cfg(not(feature = "napi"))]
#[test]
fn non_napi_build_falls_back_to_js_exports_even_when_addons_option_is_true() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("addons_library_non_napi");
    let _ = std::fs::remove_dir_all(&dir);
    let pkg = dir.join("node_modules/pkg");
    std::fs::create_dir_all(&pkg).expect("pkg dir");
    std::fs::write(
        pkg.join("package.json"),
        r#"{"name":"pkg","exports":{".":{"node-addons":"./native.node","default":"./fallback.js"}}}"#,
    )
    .expect("package.json");
    std::fs::write(pkg.join("native.node"), "not a real addon").expect("native.node");
    std::fs::write(pkg.join("fallback.js"), "module.exports = 'js-fallback';\n")
        .expect("fallback.js");
    let worker = dir.join("worker.mjs");
    std::fs::write(
        &worker,
        "\
import { createRequire } from 'node:module';
import imp from 'pkg';
const req = createRequire(import.meta.url)('pkg');
console.log('worker', imp, req);
",
    )
    .expect("worker.mjs");
    let main = dir.join("main.mjs");
    std::fs::write(
        &main,
        "\
import { createRequire } from 'node:module';
import { Worker } from 'node:worker_threads';
import path from 'node:path';
import imp from 'pkg';
const req = createRequire(import.meta.url)('pkg');
console.log('main', imp, req);
await new Promise((resolve, reject) => {
  const w = new Worker(path.join(import.meta.dirname, 'worker.mjs'));
  w.on('error', reject);
  w.on('exit', (code) => code === 0 ? resolve() : reject(new Error('exit ' + code)));
});
",
    )
    .expect("main.mjs");

    let out = Arc::new(Mutex::new(Vec::new()));
    let out_clone = Arc::clone(&out);
    let cwd = dir.clone();
    let thread = std::thread::Builder::new().stack_size(64 << 20);
    thread
        .spawn(move || {
            let mut rt = Runtime::new(opts_with_addons(
                Entry::File(main),
                Some(cwd),
                Stdio::Capture(out_clone),
            ))
            .expect("a runtime");
            assert_eq!(rt.run_main(), 0);
            drop(rt);
        })
        .expect("a thread")
        .join()
        .expect("non-napi thread ok");
    let printed = String::from_utf8(out.lock().unwrap().clone()).unwrap();
    assert_eq!(
        printed,
        "main js-fallback js-fallback\nworker js-fallback js-fallback\n"
    );
}

/// Compiles `tests/addon/jump.rs` into `dir/<file>` pointing at `dir/at.txt` containing `entry`.
#[cfg(feature = "napi")]
fn build_jump(
    dir: &Path,
    file: &str,
    entry: unsafe extern "C-unwind" fn(Ptr, Ptr) -> Ptr,
) -> PathBuf {
    std::fs::create_dir_all(dir).expect("a folder for the addon");
    let at = dir.join("at.txt");
    std::fs::write(&at, (entry as usize).to_string()).expect("the address");
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let out_file = dir.join(file);
    let out = Command::new(rustc)
        .args(["--edition=2024", "--crate-type=cdylib"])
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/addon/jump.rs"))
        .arg("-o")
        .arg(&out_file)
        .env("AT", &at)
        .output()
        .expect("rustc runs");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    out_file
}

#[cfg(feature = "napi")]
static LOADED: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "napi")]
static ENDED: AtomicU32 = AtomicU32::new(0);

#[cfg(feature = "napi")]
unsafe extern "C-unwind" fn execute(_: Ptr, _: Ptr) {
    std::thread::sleep(Duration::from_millis(200));
    ENDED.fetch_add(1, Ordering::Relaxed);
}

/// The entry point of the addon: a wrap, which needs a private name of the runtime, and work for the pool.
#[cfg(feature = "napi")]
unsafe extern "C-unwind" fn entry(env: Ptr, exports: Ptr) -> Ptr {
    let (mut o, mut name, mut work, mut data) = (null_mut(), null_mut(), null_mut(), null_mut());
    let mine = (&raw const LOADED).cast_mut().cast();
    // SAFETY: the functions of Node-API with the env of this call, and places for their results.
    let statuses = unsafe {
        [
            napi_create_object(env, &raw mut o),
            napi_wrap(env, o, mine, null_mut(), null_mut(), null_mut()),
            napi_unwrap(env, o, &raw mut data),
            napi_create_string_utf8(env, b"work".as_ptr(), 4, &raw mut name),
            napi_create_async_work(
                env,
                null_mut(),
                name,
                execute,
                null(),
                null_mut(),
                &raw mut work,
            ),
            napi_queue_async_work(env, work),
        ]
    };
    if statuses == [0; 6] && data == mine {
        LOADED.fetch_add(1, Ordering::Relaxed);
    }
    exports
}

/// The work of an addon ends before its runtime is gone, and the next runtime of the thread finds nothing of the older
/// ones, also when its memory is where theirs was.
#[cfg(feature = "napi")]
#[test]
fn a_host_lets_runtimes_go_while_the_work_of_an_addon_runs() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("addons_library_work");
    let _ = build_jump(&dir, "jump.node", entry);
    let main = dir.join("main.cjs");
    std::fs::write(&main, "require('./jump.node');\n").expect("the program");
    let runtimes = move || {
        for round in 1..=3 {
            let mut rt = Runtime::new(opts_with_addons(
                Entry::File(main.clone()),
                None,
                Stdio::Inherit,
            ))
            .expect("a runtime");
            rt.run_entry().expect("the program runs");
            // (the loop did not run: nothing has asked for the end of the work)
            drop(rt);
            let seen = (
                LOADED.load(Ordering::Relaxed),
                ENDED.load(Ordering::Relaxed),
            );
            assert_eq!(
                seen,
                (round, round),
                "loads and ends of work after round {round}"
            );
        }
    };
    let thread = std::thread::Builder::new().stack_size(64 << 20);
    thread
        .spawn(runtimes)
        .expect("a thread")
        .join()
        .expect("no panic");
}

// ---- relative dlopen respects RuntimeOptions::cwd -----------------------------------------------

#[cfg(feature = "napi")]
static WHICH_CWD: AtomicU32 = AtomicU32::new(0);

#[cfg(feature = "napi")]
unsafe extern "C-unwind" fn entry_os(_: Ptr, exports: Ptr) -> Ptr {
    WHICH_CWD.store(1, Ordering::SeqCst);
    exports
}

#[cfg(feature = "napi")]
unsafe extern "C-unwind" fn entry_rt(_: Ptr, exports: Ptr) -> Ptr {
    WHICH_CWD.store(2, Ordering::SeqCst);
    exports
}

#[cfg(feature = "napi")]
#[test]
fn a_relative_dlopen_uses_runtime_cwd() {
    const CHILD: &str = "EP9_TEST_DLOPEN_CWD_CHILD";
    let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("addons_library_cwd");
    let os_dir = base.join("os_cwd");
    let rt_dir = base.join("rt_cwd");
    if std::env::var_os(CHILD).is_some() {
        // Update address files for this child process's ASLR layout.
        std::fs::write(
            os_dir.join("at.txt"),
            (entry_os as *const () as usize).to_string(),
        )
        .expect("os at");
        std::fs::write(
            rt_dir.join("at.txt"),
            (entry_rt as *const () as usize).to_string(),
        )
        .expect("rt at");
        let thread = std::thread::Builder::new().stack_size(64 << 20);
        let rt_dir_clone = rt_dir.clone();
        thread
            .spawn(move || {
                let code = "\
const m = { exports: {} };
process.dlopen(m, './same.node');
try {
  process.dlopen({ exports: {} }, 'ep9_missing_bare_lib_only.node');
  console.log('unexpected');
} catch (e) {
  console.log(e.code, e.message.includes('rt_cwd'));
}
";
                let out = Arc::new(Mutex::new(Vec::new()));
                let mut rt = Runtime::new(opts_with_addons(
                    Entry::Eval {
                        code: code.into(),
                        kind: EntryKind::Auto,
                    },
                    Some(rt_dir_clone),
                    Stdio::Capture(Arc::clone(&out)),
                ))
                .expect("a runtime");
                assert_eq!(rt.run_main(), 0);
                drop(rt);
                let printed = String::from_utf8(out.lock().unwrap().clone()).unwrap();
                assert_eq!(
                    WHICH_CWD.load(Ordering::SeqCst),
                    2,
                    "expected rt_cwd/same.node (2), not os_cwd/same.node (1)"
                );
                assert_eq!(printed, "ERR_DLOPEN_FAILED false\n");
            })
            .expect("a thread")
            .join()
            .expect("child thread ok");
        return;
    }

    let _ = build_jump(&os_dir, "same.node", entry_os);
    let _ = build_jump(&rt_dir, "same.node", entry_rt);
    let exe = std::env::current_exe().expect("test binary");
    let out = Command::new(exe)
        .args(["--exact", "a_relative_dlopen_uses_runtime_cwd"])
        .current_dir(&os_dir)
        .env(CHILD, "1")
        .output()
        .expect("child test runs");
    assert!(
        out.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

// ---- Drop runs env cleanup hooks & instance-data finalizers once; process.exit() unblocks TSFN --

#[cfg(feature = "napi")]
static CLEANUP_EVENTS: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
#[cfg(feature = "napi")]
static TSFN_READY: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "napi")]
static TSFN_UNBLOCKED: AtomicU32 = AtomicU32::new(0);

#[cfg(feature = "napi")]
unsafe extern "C-unwind" fn cleanup_hook(_: Ptr) {
    CLEANUP_EVENTS.lock().unwrap().push("cleanup");
}

#[cfg(feature = "napi")]
unsafe extern "C-unwind" fn instance_finalizer(_: Ptr, _: Ptr, _: Ptr) {
    CLEANUP_EVENTS.lock().unwrap().push("instance");
}

#[cfg(feature = "napi")]
unsafe extern "C-unwind" fn blocked_execute(_: Ptr, data: Ptr) {
    // Queue size is 1 and 1 item was already pushed on turn 0 (before the event loop can drain it),
    // so this blocking call parks until `finish_works` closes TSFNs during `process.exit(0)`.
    TSFN_READY.store(1, Ordering::SeqCst);
    // SAFETY: `data` is the `napi_threadsafe_function` handle created in `entry_blocking_exit`.
    let status = unsafe {
        let status = napi_call_threadsafe_function(data, null_mut(), 1);
        let _ = napi_release_threadsafe_function(data, 0);
        status
    };
    // napi_closing == 16
    if status == 16 {
        TSFN_UNBLOCKED.fetch_add(1, Ordering::SeqCst);
    }
}

#[cfg(feature = "napi")]
unsafe extern "C-unwind" fn noop_call_js(_: Ptr, _: Ptr, _: Ptr, _: Ptr) {}

#[cfg(feature = "napi")]
unsafe extern "C-unwind" fn entry_cleanup(env: Ptr, exports: Ptr) -> Ptr {
    // SAFETY: valid env from Node-API registration.
    let statuses = unsafe {
        [
            napi_add_env_cleanup_hook(env, cleanup_hook, null_mut()),
            napi_set_instance_data(
                env,
                (&raw const CLEANUP_EVENTS).cast_mut().cast(),
                instance_finalizer,
                null_mut(),
            ),
        ]
    };
    assert_eq!(statuses, [0, 0]);
    exports
}

#[cfg(feature = "napi")]
unsafe extern "C-unwind" fn entry_blocking_exit(env: Ptr, exports: Ptr) -> Ptr {
    let (mut name, mut tsfn, mut work) = (null_mut(), null_mut(), null_mut());
    // SAFETY: valid env; bounded queue of 1 filled immediately so `blocked_execute` waits on it.
    let statuses = unsafe {
        [
            napi_add_env_cleanup_hook(env, cleanup_hook, null_mut()),
            napi_set_instance_data(
                env,
                (&raw const CLEANUP_EVENTS).cast_mut().cast(),
                instance_finalizer,
                null_mut(),
            ),
            napi_create_string_utf8(env, b"blk".as_ptr(), 3, &raw mut name),
            napi_create_threadsafe_function(
                env,
                null_mut(),
                null_mut(),
                name,
                1,
                1,
                null_mut(),
                null(),
                null_mut(),
                noop_call_js as *const c_void,
                &raw mut tsfn,
            ),
            napi_unref_threadsafe_function(env, tsfn),
            napi_call_threadsafe_function(tsfn, null_mut(), 0),
            napi_create_async_work(
                env,
                null_mut(),
                name,
                blocked_execute,
                null(),
                tsfn,
                &raw mut work,
            ),
            napi_queue_async_work(env, work),
        ]
    };
    assert_eq!(statuses, [0; 8]);
    // Wait until the pool thread enters `blocked_execute` and parks on the full TSFN queue.
    while TSFN_READY.load(Ordering::SeqCst) == 0 {
        std::thread::sleep(Duration::from_millis(2));
    }
    std::thread::sleep(Duration::from_millis(20));
    exports
}

#[cfg(feature = "napi")]
#[test]
fn dropping_a_runtime_runs_cleanup_hooks_and_instance_data_finalizers() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("addons_library_cleanup");
    let clean_dir = dir.join("clean");
    let block_dir = dir.join("block");
    let _ = build_jump(&clean_dir, "clean.node", entry_cleanup);
    let _ = build_jump(&block_dir, "block.node", entry_blocking_exit);
    let main_clean = clean_dir.join("clean.cjs");
    std::fs::write(&main_clean, "require('./clean.node');\n").expect("clean.cjs");
    let main_exit = block_dir.join("exit.cjs");
    std::fs::write(&main_exit, "require('./block.node'); process.exit(0);\n").expect("exit.cjs");
    let timer_exit = clean_dir.join("timer_exit.cjs");
    std::fs::write(
        &timer_exit,
        "require('./clean.node'); setTimeout(() => process.exit(0), 5);\n",
    )
    .expect("timer_exit.cjs");

    let thread = std::thread::Builder::new().stack_size(64 << 20);
    thread
        .spawn(move || {
            // A: ordinary drop after run_entry + run_loop runs cleanup hook then instance-data finalizer (2 rounds).
            for round in 1..=2 {
                CLEANUP_EVENTS.lock().unwrap().clear();
                let mut rt = Runtime::new(opts_with_addons(
                    Entry::File(main_clean.clone()),
                    None,
                    Stdio::Inherit,
                ))
                .expect("a runtime");
                rt.run_entry().expect("entry runs");
                rt.run_loop(RunMode::Default);
                assert!(CLEANUP_EVENTS.lock().unwrap().is_empty());
                drop(rt);
                assert_eq!(
                    *CLEANUP_EVENTS.lock().unwrap(),
                    vec!["cleanup", "instance"],
                    "round {round}: ordinary drop must run cleanup hook then instance-data finalizer"
                );
            }

            // B: run_main() followed by drop() must run teardown exactly once (no double teardown).
            CLEANUP_EVENTS.lock().unwrap().clear();
            let mut rt = Runtime::new(opts_with_addons(
                Entry::File(main_clean.clone()),
                None,
                Stdio::Inherit,
            ))
            .expect("a runtime");
            assert_eq!(rt.run_main(), 0);
            assert_eq!(*CLEANUP_EVENTS.lock().unwrap(), vec!["cleanup", "instance"]);
            drop(rt);
            assert_eq!(
                *CLEANUP_EVENTS.lock().unwrap(),
                vec!["cleanup", "instance"],
                "drop after run_main must not re-run cleanup"
            );

            // C: run_main() ending via process.exit(0) skips cleanup hooks/finalizers as in CLI,
            // unblocks bounded napi_tsfn_blocking work, and leaves the thread clean for the next runtime.
            CLEANUP_EVENTS.lock().unwrap().clear();
            TSFN_READY.store(0, Ordering::SeqCst);
            TSFN_UNBLOCKED.store(0, Ordering::SeqCst);
            let mut rt = Runtime::new(opts_with_addons(
                Entry::File(main_exit.clone()),
                None,
                Stdio::Inherit,
            ))
            .expect("a runtime");
            assert_eq!(rt.run_main(), 0);
            drop(rt);
            assert!(
                CLEANUP_EVENTS.lock().unwrap().is_empty(),
                "process.exit() must not run cleanup hooks or instance-data finalizers"
            );
            assert_eq!(
                TSFN_UNBLOCKED.load(Ordering::SeqCst),
                1,
                "process.exit() must close TSFNs so blocked async work returns napi_closing"
            );

            // D: stepped run_entry() ending via process.exit(0) then drop(rt) must also take the abrupt path.
            CLEANUP_EVENTS.lock().unwrap().clear();
            TSFN_READY.store(0, Ordering::SeqCst);
            TSFN_UNBLOCKED.store(0, Ordering::SeqCst);
            let mut rt = Runtime::new(opts_with_addons(
                Entry::File(main_exit),
                None,
                Stdio::Inherit,
            ))
            .expect("a runtime");
            assert!(matches!(rt.run_entry(), Err(RtError::Js(0))));
            drop(rt);
            assert!(
                CLEANUP_EVENTS.lock().unwrap().is_empty(),
                "stepped drop after process.exit() in run_entry must not run cleanup hooks or finalizers"
            );
            assert_eq!(
                TSFN_UNBLOCKED.load(Ordering::SeqCst),
                1,
                "stepped drop after process.exit() must close TSFNs so blocked async work returns napi_closing"
            );

            // E: stepped run_entry() + run_loop() ending via process.exit(0) in timer then drop(rt) takes abrupt path.
            CLEANUP_EVENTS.lock().unwrap().clear();
            let mut rt = Runtime::new(opts_with_addons(
                Entry::File(timer_exit),
                None,
                Stdio::Inherit,
            ))
            .expect("a runtime");
            rt.run_entry().expect("timer entry runs");
            assert_eq!(rt.run_loop(RunMode::Default), LoopState::Done);
            drop(rt);
            assert!(
                CLEANUP_EVENTS.lock().unwrap().is_empty(),
                "stepped drop after process.exit() in run_loop must not run cleanup hooks or finalizers"
            );
        })
        .expect("a thread")
        .join()
        .expect("cleanup thread ok");
}

// ---- default-callback TSFN (call_js_cb == NULL) must not run JS after process.on('exit') --------

#[cfg(feature = "napi")]
unsafe extern "C-unwind" fn queue_default_tsfn(env: Ptr, info: Ptr) -> Ptr {
    let mut argc: usize = 1;
    let mut func: Ptr = null_mut();
    let (mut name, mut tsfn) = (null_mut(), null_mut());
    // SAFETY: called from JS with 1 function argument.
    let statuses = unsafe {
        [
            napi_get_cb_info(
                env,
                info,
                &raw mut argc,
                &raw mut func,
                null_mut(),
                null_mut(),
            ),
            napi_create_string_utf8(env, b"def".as_ptr(), 3, &raw mut name),
            napi_create_threadsafe_function(
                env,
                func,
                null_mut(),
                name,
                0,
                1,
                null_mut(),
                null(),
                null_mut(),
                null(),
                &raw mut tsfn,
            ),
            napi_unref_threadsafe_function(env, tsfn),
            napi_call_threadsafe_function(tsfn, null_mut(), 0),
            napi_release_threadsafe_function(tsfn, 0),
        ]
    };
    assert_eq!(statuses, [0; 6]);
    null_mut()
}

#[cfg(feature = "napi")]
unsafe extern "C-unwind" fn entry_default_tsfn(env: Ptr, exports: Ptr) -> Ptr {
    let mut f: Ptr = null_mut();
    // SAFETY: valid env from Node-API registration.
    let statuses = unsafe {
        [
            napi_create_function(
                env,
                b"queue".as_ptr(),
                5,
                queue_default_tsfn,
                null_mut(),
                &raw mut f,
            ),
            napi_set_named_property(env, exports, c"queue".as_ptr().cast(), f),
        ]
    };
    assert_eq!(statuses, [0, 0]);
    exports
}

#[cfg(feature = "napi")]
#[test]
fn default_tsfn_does_not_run_js_after_exit_event() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("addons_library_tsfn_exit");
    let _ = build_jump(&dir, "tsfn.node", entry_default_tsfn);
    let main = dir.join("main.cjs");
    std::fs::write(
        &main,
        "\
const { queue } = require('./tsfn.node');
process.on('exit', () => {
  console.log('on-exit');
  queue(() => console.log('RAN_AFTER_EXIT'));
});
",
    )
    .expect("main.cjs");
    let out = Arc::new(Mutex::new(Vec::new()));
    let out_clone = Arc::clone(&out);
    let thread = std::thread::Builder::new().stack_size(64 << 20);
    thread
        .spawn(move || {
            let mut rt = Runtime::new(opts_with_addons(
                Entry::File(main),
                None,
                Stdio::Capture(out_clone),
            ))
            .expect("a runtime");
            assert_eq!(rt.run_main(), 0);
            drop(rt);
        })
        .expect("a thread")
        .join()
        .expect("tsfn thread ok");
    let printed = String::from_utf8(out.lock().unwrap().clone()).unwrap();
    assert_eq!(
        printed, "on-exit\n",
        "default-callback TSFN must not execute JS during life::end()"
    );
}

// ---- async cleanup hooks defer instance-data finalization until napi_remove_async_cleanup_hook --

#[cfg(feature = "napi")]
static ASYNC_EVENTS: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
#[cfg(feature = "napi")]
static ASYNC_FINALIZED: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "napi")]
static ASYNC_THREADS: Mutex<Vec<JoinHandle<()>>> = Mutex::new(Vec::new());

#[cfg(feature = "napi")]
unsafe extern "C-unwind" fn async_sync_hook(_: Ptr) {
    ASYNC_EVENTS.lock().unwrap().push("sync_hook");
}

#[cfg(feature = "napi")]
unsafe extern "C-unwind" fn async_inst_finalizer(_: Ptr, _: Ptr, _: Ptr) {
    ASYNC_FINALIZED.store(1, Ordering::SeqCst);
    ASYNC_EVENTS.lock().unwrap().push("instance_finalized");
}

#[cfg(feature = "napi")]
fn spawn_async_remover(handle: Ptr, delay_ms: u64, label: &'static str) {
    let raw = handle as usize;
    let t = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(delay_ms));
        assert_eq!(
            ASYNC_FINALIZED.load(Ordering::SeqCst),
            0,
            "{label}: instance data was finalized before napi_remove_async_cleanup_hook"
        );
        ASYNC_EVENTS.lock().unwrap().push(label);
        // SAFETY: `raw` is the live `napi_async_cleanup_hook_handle` passed to this async cleanup hook.
        let status = unsafe { napi_remove_async_cleanup_hook(raw as Ptr) };
        assert_eq!(status, 0, "{label}: napi_remove_async_cleanup_hook status");
    });
    ASYNC_THREADS.lock().unwrap().push(t);
}

#[cfg(feature = "napi")]
unsafe extern "C-unwind" fn async_hook_thread_a(handle: Ptr, _: Ptr) {
    ASYNC_EVENTS.lock().unwrap().push("a_start");
    spawn_async_remover(handle, 45, "a_remove");
}

#[cfg(feature = "napi")]
unsafe extern "C-unwind" fn async_hook_thread_b(handle: Ptr, _: Ptr) {
    ASYNC_EVENTS.lock().unwrap().push("b_start");
    spawn_async_remover(handle, 15, "b_remove");
}

#[cfg(feature = "napi")]
unsafe extern "C-unwind" fn entry_async_threads(env: Ptr, exports: Ptr) -> Ptr {
    // SAFETY: valid env from Node-API registration.
    let statuses = unsafe {
        [
            napi_set_instance_data(
                env,
                (&raw const ASYNC_EVENTS).cast_mut().cast(),
                async_inst_finalizer,
                null_mut(),
            ),
            napi_add_env_cleanup_hook(env, async_sync_hook, null_mut()),
            napi_add_async_cleanup_hook(env, async_hook_thread_a, null_mut(), null_mut()),
            napi_add_async_cleanup_hook(env, async_hook_thread_b, null_mut(), null_mut()),
        ]
    };
    assert_eq!(statuses, [0; 4]);
    exports
}

#[cfg(feature = "napi")]
static WORK_EVENTS: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
#[cfg(feature = "napi")]
static WORK_FINALIZED: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "napi")]
static WORK_EXEC_SAW_FINALIZED: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "napi")]
static WORK_SENTINEL: AtomicU32 = AtomicU32::new(77);

#[cfg(feature = "napi")]
unsafe extern "C-unwind" fn work_inst_finalizer(_: Ptr, _: Ptr, _: Ptr) {
    WORK_FINALIZED.store(1, Ordering::SeqCst);
    WORK_EVENTS.lock().unwrap().push("work_instance_finalized");
}

#[cfg(feature = "napi")]
unsafe extern "C-unwind" fn async_work_execute(_: Ptr, _: Ptr) {
    std::thread::sleep(Duration::from_millis(20));
    if WORK_FINALIZED.load(Ordering::SeqCst) != 0 {
        WORK_EXEC_SAW_FINALIZED.store(1, Ordering::SeqCst);
    }
}

#[cfg(feature = "napi")]
unsafe extern "C-unwind" fn async_work_complete(env: Ptr, status: i32, handle: Ptr) {
    assert_eq!(status, 0);
    assert_eq!(WORK_FINALIZED.load(Ordering::SeqCst), 0);
    let mut got: Ptr = null_mut();
    // SAFETY: valid env during `napi_async_work` complete callback; `handle` is the async cleanup handle.
    let (get_st, rem_st) = unsafe {
        let g = napi_get_instance_data(env, &raw mut got);
        let r = napi_remove_async_cleanup_hook(handle);
        (g, r)
    };
    assert_eq!(get_st, 0);
    assert_eq!(got, (&raw const WORK_SENTINEL).cast_mut().cast());
    assert_eq!(rem_st, 0);
    WORK_EVENTS.lock().unwrap().push("work_complete");
}

#[cfg(feature = "napi")]
unsafe extern "C-unwind" fn async_hook_work(handle: Ptr, env: Ptr) {
    WORK_EVENTS.lock().unwrap().push("work_hook_start");
    let (mut name, mut work) = (null_mut(), null_mut());
    // SAFETY: `env` is the live addon env retained until `handle` is removed.
    let statuses = unsafe {
        [
            napi_create_string_utf8(env, b"cln".as_ptr(), 3, &raw mut name),
            napi_create_async_work(
                env,
                null_mut(),
                name,
                async_work_execute,
                async_work_complete as *const c_void,
                handle,
                &raw mut work,
            ),
            napi_queue_async_work(env, work),
        ]
    };
    assert_eq!(statuses, [0; 3]);
}

#[cfg(feature = "napi")]
unsafe extern "C-unwind" fn entry_async_work(env: Ptr, exports: Ptr) -> Ptr {
    // SAFETY: valid env from Node-API registration.
    let statuses = unsafe {
        [
            napi_set_instance_data(
                env,
                (&raw const WORK_SENTINEL).cast_mut().cast(),
                work_inst_finalizer,
                null_mut(),
            ),
            napi_add_async_cleanup_hook(env, async_hook_work, env, null_mut()),
        ]
    };
    assert_eq!(statuses, [0; 2]);
    exports
}

#[cfg(feature = "napi")]
#[test]
fn async_cleanup_hook_defers_instance_data_finalization() {
    let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("addons_library_async_cleanup");
    let bg_dir = base.join("bg");
    let work_dir = base.join("work");
    let _ = build_jump(&bg_dir, "bg.node", entry_async_threads);
    let _ = build_jump(&work_dir, "work.node", entry_async_work);
    let bg_main = bg_dir.join("main.cjs");
    std::fs::write(&bg_main, "require('./bg.node');\n").expect("bg main.cjs");
    let work_main = work_dir.join("main.cjs");
    std::fs::write(&work_main, "require('./work.node');\n").expect("work main.cjs");

    let thread = std::thread::Builder::new().stack_size(64 << 20);
    thread
        .spawn(move || {
            // Sub-case A: two concurrent background-thread async cleanup hooks + sync hook + instance data.
            ASYNC_EVENTS.lock().unwrap().clear();
            ASYNC_FINALIZED.store(0, Ordering::SeqCst);
            let mut rt = Runtime::new(opts_with_addons(Entry::File(bg_main), None, Stdio::Inherit))
                .expect("a runtime");
            assert_eq!(rt.run_main(), 0);
            drop(rt);
            for t in ASYNC_THREADS.lock().unwrap().drain(..) {
                t.join().expect("bg thread ok");
            }
            let events = ASYNC_EVENTS.lock().unwrap().clone();
            assert_eq!(
                events.last().copied(),
                Some("instance_finalized"),
                "instance finalizer must run last: {events:?}"
            );
            let pos = |label: &str| {
                events
                    .iter()
                    .position(|&e| e == label)
                    .unwrap_or_else(|| panic!("missing {label} in {events:?}"))
            };
            assert!(pos("b_start") < pos("a_start"), "{events:?}");
            assert!(pos("a_start") < pos("sync_hook"), "{events:?}");
            assert!(pos("b_remove") < pos("instance_finalized"), "{events:?}");
            assert!(pos("a_remove") < pos("instance_finalized"), "{events:?}");
            assert!(pos("a_start") < pos("a_remove"), "{events:?}");

            // Sub-case B: async cleanup hook queues napi_async_work that reads napi_get_instance_data
            // in `complete` before calling napi_remove_async_cleanup_hook (both run_main and drop).
            for via_drop in [false, true] {
                WORK_EVENTS.lock().unwrap().clear();
                WORK_FINALIZED.store(0, Ordering::SeqCst);
                WORK_EXEC_SAW_FINALIZED.store(0, Ordering::SeqCst);
                let mut rt = Runtime::new(opts_with_addons(
                    Entry::File(work_main.clone()),
                    None,
                    Stdio::Inherit,
                ))
                .expect("a runtime");
                if via_drop {
                    rt.run_entry().expect("entry runs");
                    rt.run_loop(RunMode::Default);
                } else {
                    assert_eq!(rt.run_main(), 0);
                }
                drop(rt);
                assert_eq!(WORK_EXEC_SAW_FINALIZED.load(Ordering::SeqCst), 0);
                assert_eq!(
                    *WORK_EVENTS.lock().unwrap(),
                    vec![
                        "work_hook_start",
                        "work_complete",
                        "work_instance_finalized",
                    ],
                    "via_drop={via_drop}"
                );
            }
        })
        .expect("a thread")
        .join()
        .expect("async cleanup thread ok");
}

// ---- abrupt process.exit() dispatches already-accepted TSFN items via call_js_cb(NULL, NULL) ----

#[cfg(feature = "napi")]
static ACCEPTED_LOCK: Mutex<bool> = Mutex::new(false);
#[cfg(feature = "napi")]
static ACCEPTED_WAKE: Condvar = Condvar::new();
#[cfg(feature = "napi")]
static ACCEPTED_POSTED: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "napi")]
static ACCEPTED_PUSH_STATUS: AtomicU32 = AtomicU32::new(u32::MAX);
#[cfg(feature = "napi")]
static ACCEPTED_TIMED_OUT: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "napi")]
static ACCEPTED_CALLS: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "napi")]
static ACCEPTED_JS_RAN: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "napi")]
static ACCEPTED_FINALIZED: AtomicU32 = AtomicU32::new(0);

#[cfg(feature = "napi")]
unsafe extern "C-unwind" fn accepted_js_fn(_: Ptr, _: Ptr) -> Ptr {
    ACCEPTED_JS_RAN.fetch_add(1, Ordering::SeqCst);
    null_mut()
}

#[cfg(feature = "napi")]
unsafe extern "C-unwind" fn accepted_call_js(env: Ptr, js_cb: Ptr, _: Ptr, _: Ptr) {
    if !env.is_null() || !js_cb.is_null() {
        ACCEPTED_JS_RAN.fetch_add(1, Ordering::SeqCst);
    }
    ACCEPTED_CALLS.fetch_add(1, Ordering::SeqCst);
    let mut done = ACCEPTED_LOCK.lock().unwrap();
    *done = true;
    ACCEPTED_WAKE.notify_all();
}

#[cfg(feature = "napi")]
unsafe extern "C-unwind" fn accepted_finalize(_: Ptr, _: Ptr, _: Ptr) {
    ACCEPTED_FINALIZED.fetch_add(1, Ordering::SeqCst);
}

#[cfg(feature = "napi")]
unsafe extern "C-unwind" fn accepted_execute(_: Ptr, tsfn: Ptr) {
    // SAFETY: `tsfn` is the valid thread-safe function handle passed by `entry_accepted_exit`.
    let push_st = unsafe { napi_call_threadsafe_function(tsfn, null_mut(), 0) };
    ACCEPTED_PUSH_STATUS.store(push_st as u32, Ordering::SeqCst);
    ACCEPTED_POSTED.store(1, Ordering::SeqCst);
    let guard = ACCEPTED_LOCK.lock().unwrap();
    let (guard, timed_out) = ACCEPTED_WAKE
        .wait_timeout_while(guard, Duration::from_secs(5), |done| !*done)
        .unwrap();
    let dispatched = *guard;
    drop(guard);
    // SAFETY: releasing our thread handle before leaving the pool callback.
    let _ = unsafe { napi_release_threadsafe_function(tsfn, 0) };
    if !dispatched || timed_out.timed_out() {
        ACCEPTED_TIMED_OUT.store(1, Ordering::SeqCst);
    }
}

#[cfg(feature = "napi")]
unsafe extern "C-unwind" fn entry_accepted_exit(env: Ptr, exports: Ptr) -> Ptr {
    let (mut name, mut js_fn, mut tsfn, mut work) =
        (null_mut(), null_mut(), null_mut(), null_mut());
    // SAFETY: valid env from Node-API registration.
    let statuses = unsafe {
        [
            napi_create_string_utf8(env, b"acc".as_ptr(), 3, &raw mut name),
            napi_create_function(
                env,
                b"noop".as_ptr(),
                4,
                accepted_js_fn,
                null_mut(),
                &raw mut js_fn,
            ),
            napi_create_threadsafe_function(
                env,
                js_fn,
                null_mut(),
                name,
                0,
                1,
                null_mut(),
                accepted_finalize as *const c_void,
                null_mut(),
                accepted_call_js as *const c_void,
                &raw mut tsfn,
            ),
            napi_unref_threadsafe_function(env, tsfn),
            napi_create_async_work(
                env,
                null_mut(),
                name,
                accepted_execute,
                null(),
                tsfn,
                &raw mut work,
            ),
            napi_queue_async_work(env, work),
        ]
    };
    assert_eq!(statuses, [0; 6]);
    while ACCEPTED_POSTED.load(Ordering::SeqCst) == 0 {
        std::thread::sleep(Duration::from_millis(1));
    }
    exports
}

#[cfg(feature = "napi")]
#[test]
fn process_exit_dispatches_accepted_tsfn_item_without_hanging() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("addons_library_accepted_exit");
    let _ = build_jump(&dir, "accepted.node", entry_accepted_exit);
    let main = dir.join("exit.cjs");
    std::fs::write(&main, "require('./accepted.node'); process.exit(0);\n").expect("exit.cjs");

    *ACCEPTED_LOCK.lock().unwrap() = false;
    ACCEPTED_POSTED.store(0, Ordering::SeqCst);
    ACCEPTED_PUSH_STATUS.store(u32::MAX, Ordering::SeqCst);
    ACCEPTED_TIMED_OUT.store(0, Ordering::SeqCst);
    ACCEPTED_CALLS.store(0, Ordering::SeqCst);
    ACCEPTED_JS_RAN.store(0, Ordering::SeqCst);
    ACCEPTED_FINALIZED.store(0, Ordering::SeqCst);

    let thread = std::thread::Builder::new().stack_size(64 << 20);
    thread
        .spawn(move || {
            let mut rt = Runtime::new(opts_with_addons(Entry::File(main), None, Stdio::Inherit))
                .expect("a runtime");
            assert_eq!(rt.run_main(), 0);
            drop(rt);
        })
        .expect("a thread")
        .join()
        .expect("accepted exit thread ok");

    assert_eq!(ACCEPTED_PUSH_STATUS.load(Ordering::SeqCst), 0);
    assert_eq!(ACCEPTED_TIMED_OUT.load(Ordering::SeqCst), 0);
    assert_eq!(ACCEPTED_CALLS.load(Ordering::SeqCst), 1);
    assert_eq!(ACCEPTED_JS_RAN.load(Ordering::SeqCst), 0);
    assert_eq!(ACCEPTED_FINALIZED.load(Ordering::SeqCst), 0);
    assert!(*ACCEPTED_LOCK.lock().unwrap());
}

// ---- worker teardown disposes an aborted TSFN with accepted work without hanging ----------------

#[cfg(feature = "napi")]
static ABORTED_LOCK: Mutex<bool> = Mutex::new(false);
#[cfg(feature = "napi")]
static ABORTED_WAKE: Condvar = Condvar::new();
#[cfg(feature = "napi")]
static ABORTED_READY: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "napi")]
static ABORTED_PUSH_ST: AtomicU32 = AtomicU32::new(u32::MAX);
#[cfg(feature = "napi")]
static ABORTED_REL_ST: AtomicU32 = AtomicU32::new(u32::MAX);
#[cfg(feature = "napi")]
static ABORTED_TIMED_OUT: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "napi")]
static ABORTED_CALLS: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "napi")]
static ABORTED_BAD_ARGS: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "napi")]
static ABORTED_FINALIZED: AtomicU32 = AtomicU32::new(0);

#[cfg(feature = "napi")]
unsafe extern "C-unwind" fn aborted_call_js(env: Ptr, js_cb: Ptr, _: Ptr, _: Ptr) {
    if !env.is_null() || !js_cb.is_null() {
        ABORTED_BAD_ARGS.fetch_add(1, Ordering::SeqCst);
    }
    ABORTED_CALLS.fetch_add(1, Ordering::SeqCst);
    let mut done = ABORTED_LOCK.lock().unwrap();
    *done = true;
    ABORTED_WAKE.notify_all();
}

#[cfg(feature = "napi")]
unsafe extern "C-unwind" fn aborted_finalize(_: Ptr, _: Ptr, _: Ptr) {
    ABORTED_FINALIZED.fetch_add(1, Ordering::SeqCst);
}

#[cfg(feature = "napi")]
unsafe extern "C-unwind" fn aborted_execute(_: Ptr, tsfn: Ptr) {
    // SAFETY: `tsfn` is the live TSFN handle created in `entry_aborted_worker_tsfn`; mode 1 is `napi_tsfn_abort`.
    let (push_st, rel_st) = unsafe {
        let p = napi_call_threadsafe_function(tsfn, null_mut(), 0);
        let r = napi_release_threadsafe_function(tsfn, 1);
        (p, r)
    };
    ABORTED_PUSH_ST.store(push_st as u32, Ordering::SeqCst);
    ABORTED_REL_ST.store(rel_st as u32, Ordering::SeqCst);
    ABORTED_READY.store(1, Ordering::SeqCst);
    let guard = ABORTED_LOCK.lock().unwrap();
    let (guard, timed_out) = ABORTED_WAKE
        .wait_timeout_while(guard, Duration::from_secs(5), |done| !*done)
        .unwrap();
    let disposed = *guard;
    drop(guard);
    if !disposed || timed_out.timed_out() {
        ABORTED_TIMED_OUT.store(1, Ordering::SeqCst);
    }
}

#[cfg(feature = "napi")]
unsafe extern "C-unwind" fn entry_aborted_worker_tsfn(env: Ptr, exports: Ptr) -> Ptr {
    let (mut name, mut tsfn, mut work) = (null_mut(), null_mut(), null_mut());
    // SAFETY: valid env from Node-API registration inside the worker.
    let statuses = unsafe {
        [
            napi_create_string_utf8(env, b"abt".as_ptr(), 3, &raw mut name),
            napi_create_threadsafe_function(
                env,
                null_mut(),
                null_mut(),
                name,
                0,
                1,
                null_mut(),
                aborted_finalize as *const c_void,
                null_mut(),
                aborted_call_js as *const c_void,
                &raw mut tsfn,
            ),
            napi_unref_threadsafe_function(env, tsfn),
            napi_create_async_work(
                env,
                null_mut(),
                name,
                aborted_execute,
                null(),
                tsfn,
                &raw mut work,
            ),
            napi_queue_async_work(env, work),
        ]
    };
    assert_eq!(statuses, [0; 5]);
    while ABORTED_READY.load(Ordering::SeqCst) == 0 {
        std::thread::sleep(Duration::from_millis(1));
    }
    exports
}

#[cfg(feature = "napi")]
#[test]
fn worker_teardown_disposes_aborted_tsfn_with_accepted_work() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("addons_library_aborted_worker");
    let _ = build_jump(&dir, "aborted.node", entry_aborted_worker_tsfn);
    let worker_js = dir.join("worker.cjs");
    std::fs::write(&worker_js, "require('./aborted.node'); process.exit(0);\n")
        .expect("worker.cjs");
    let main = dir.join("main.cjs");
    std::fs::write(
        &main,
        "\
const { Worker } = require('node:worker_threads');
const path = require('node:path');
const w = new Worker(path.join(__dirname, 'worker.cjs'));
w.on('exit', (code) => {
  if (code !== 0) process.exit(code);
});
",
    )
    .expect("main.cjs");

    *ABORTED_LOCK.lock().unwrap() = false;
    ABORTED_READY.store(0, Ordering::SeqCst);
    ABORTED_PUSH_ST.store(u32::MAX, Ordering::SeqCst);
    ABORTED_REL_ST.store(u32::MAX, Ordering::SeqCst);
    ABORTED_TIMED_OUT.store(0, Ordering::SeqCst);
    ABORTED_CALLS.store(0, Ordering::SeqCst);
    ABORTED_BAD_ARGS.store(0, Ordering::SeqCst);
    ABORTED_FINALIZED.store(0, Ordering::SeqCst);

    let thread = std::thread::Builder::new().stack_size(64 << 20);
    thread
        .spawn(move || {
            let mut rt = Runtime::new(opts_with_addons(Entry::File(main), None, Stdio::Inherit))
                .expect("a runtime");
            assert_eq!(rt.run_main(), 0);
            drop(rt);
        })
        .expect("a thread")
        .join()
        .expect("aborted worker thread ok");

    assert_eq!(ABORTED_PUSH_ST.load(Ordering::SeqCst), 0);
    assert_eq!(ABORTED_REL_ST.load(Ordering::SeqCst), 0);
    assert_eq!(ABORTED_TIMED_OUT.load(Ordering::SeqCst), 0);
    assert_eq!(ABORTED_BAD_ARGS.load(Ordering::SeqCst), 0);
    assert_eq!(ABORTED_CALLS.load(Ordering::SeqCst), 1);
    assert_eq!(ABORTED_FINALIZED.load(Ordering::SeqCst), 1);
}

// ---- chained follow-up async cleanup hooks keep instance data alive -----------------------------

#[cfg(feature = "napi")]
static CHAIN_EVENTS: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
#[cfg(feature = "napi")]
static CHAIN_FINALIZED: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "napi")]
static CHAIN_SENTINEL: AtomicU32 = AtomicU32::new(91);
#[cfg(feature = "napi")]
static CHAIN_THREADS: Mutex<Vec<JoinHandle<()>>> = Mutex::new(Vec::new());

#[cfg(feature = "napi")]
unsafe extern "C-unwind" fn chain_inst_finalizer(_: Ptr, _: Ptr, _: Ptr) {
    CHAIN_FINALIZED.store(1, Ordering::SeqCst);
    CHAIN_EVENTS
        .lock()
        .unwrap()
        .push("chain_instance_finalized");
}

#[cfg(feature = "napi")]
unsafe extern "C-unwind" fn chain_never_runs(_: Ptr, _: Ptr) {
    CHAIN_EVENTS.lock().unwrap().push("UNEXPECTED_REMOVED_HOOK");
}

#[cfg(feature = "napi")]
unsafe extern "C-unwind" fn chain_hook_2(handle: Ptr, env: Ptr) {
    assert_eq!(
        CHAIN_FINALIZED.load(Ordering::SeqCst),
        0,
        "instance data was finalized before follow-up async cleanup hook ran"
    );
    let mut got: Ptr = null_mut();
    let mut h3: Ptr = null_mut();
    // SAFETY: `env` is retained by `handle`; adding and immediately removing an unstarted hook `h3`
    // while `env.ended` is already true must release `h3`'s retain without running `h3`.
    let (get_st, add3_st, rem3_st) = unsafe {
        let g = napi_get_instance_data(env, &raw mut got);
        let a = napi_add_async_cleanup_hook(env, chain_never_runs, null_mut(), &raw mut h3);
        let r = napi_remove_async_cleanup_hook(h3);
        (g, a, r)
    };
    assert_eq!((get_st, add3_st, rem3_st), (0, 0, 0));
    assert_eq!(got, (&raw const CHAIN_SENTINEL).cast_mut().cast());
    CHAIN_EVENTS.lock().unwrap().push("h2_start");
    let raw = handle as usize;
    let t = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(
            CHAIN_FINALIZED.load(Ordering::SeqCst),
            0,
            "instance data finalized before h2 called napi_remove_async_cleanup_hook"
        );
        CHAIN_EVENTS.lock().unwrap().push("h2_remove");
        // SAFETY: `raw` is the live `napi_async_cleanup_hook_handle` passed to `chain_hook_2`.
        let st = unsafe { napi_remove_async_cleanup_hook(raw as Ptr) };
        assert_eq!(st, 0);
    });
    CHAIN_THREADS.lock().unwrap().push(t);
}

#[cfg(feature = "napi")]
unsafe extern "C-unwind" fn chain_work_execute(_: Ptr, _: Ptr) {
    std::thread::sleep(Duration::from_millis(15));
}

#[cfg(feature = "napi")]
unsafe extern "C-unwind" fn chain_work_complete(env: Ptr, status: i32, h1: Ptr) {
    assert_eq!(status, 0);
    assert_eq!(CHAIN_FINALIZED.load(Ordering::SeqCst), 0);
    let mut got: Ptr = null_mut();
    // SAFETY: valid env; registers follow-up async hook `h2` before removing `h1`.
    let (get_st, add2_st, rem1_st) = unsafe {
        let g = napi_get_instance_data(env, &raw mut got);
        let a = napi_add_async_cleanup_hook(env, chain_hook_2, env, null_mut());
        let r = napi_remove_async_cleanup_hook(h1);
        (g, a, r)
    };
    assert_eq!((get_st, add2_st, rem1_st), (0, 0, 0));
    assert_eq!(got, (&raw const CHAIN_SENTINEL).cast_mut().cast());
    CHAIN_EVENTS.lock().unwrap().push("h1_complete_adds_h2");
}

#[cfg(feature = "napi")]
unsafe extern "C-unwind" fn chain_hook_1(handle: Ptr, env: Ptr) {
    CHAIN_EVENTS.lock().unwrap().push("h1_start");
    let (mut name, mut work) = (null_mut(), null_mut());
    // SAFETY: `env` is retained by `handle`.
    let statuses = unsafe {
        [
            napi_create_string_utf8(env, b"chn".as_ptr(), 3, &raw mut name),
            napi_create_async_work(
                env,
                null_mut(),
                name,
                chain_work_execute,
                chain_work_complete as *const c_void,
                handle,
                &raw mut work,
            ),
            napi_queue_async_work(env, work),
        ]
    };
    assert_eq!(statuses, [0; 3]);
}

#[cfg(feature = "napi")]
unsafe extern "C-unwind" fn entry_chained_async(env: Ptr, exports: Ptr) -> Ptr {
    let mut early: Ptr = null_mut();
    // SAFETY: valid env from Node-API registration; verifies early add+remove does not leak refcount.
    let statuses = unsafe {
        [
            napi_set_instance_data(
                env,
                (&raw const CHAIN_SENTINEL).cast_mut().cast(),
                chain_inst_finalizer,
                null_mut(),
            ),
            napi_add_async_cleanup_hook(env, chain_never_runs, null_mut(), &raw mut early),
            napi_remove_async_cleanup_hook(early),
            napi_add_async_cleanup_hook(env, chain_hook_1, env, null_mut()),
        ]
    };
    assert_eq!(statuses, [0; 4]);
    exports
}

#[cfg(feature = "napi")]
#[test]
fn chained_async_cleanup_hook_keeps_instance_data_alive() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("addons_library_chained_async");
    let _ = build_jump(&dir, "chained.node", entry_chained_async);
    let main = dir.join("main.cjs");
    std::fs::write(&main, "require('./chained.node');\n").expect("main.cjs");

    CHAIN_EVENTS.lock().unwrap().clear();
    CHAIN_FINALIZED.store(0, Ordering::SeqCst);

    let thread = std::thread::Builder::new().stack_size(64 << 20);
    thread
        .spawn(move || {
            let mut rt = Runtime::new(opts_with_addons(Entry::File(main), None, Stdio::Inherit))
                .expect("a runtime");
            assert_eq!(rt.run_main(), 0);
            drop(rt);
        })
        .expect("a thread")
        .join()
        .expect("chained async thread ok");

    for t in CHAIN_THREADS.lock().unwrap().drain(..) {
        t.join().expect("chain bg thread ok");
    }
    assert_eq!(
        *CHAIN_EVENTS.lock().unwrap(),
        vec![
            "h1_start",
            "h1_complete_adds_h2",
            "h2_start",
            "h2_remove",
            "chain_instance_finalized",
        ]
    );
}

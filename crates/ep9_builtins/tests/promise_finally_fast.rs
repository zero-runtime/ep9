//! PROMISE-FINALLY-FAST (hono lever L2): Promise.prototype.finally (§27.2.5.3) of a plain
//! promise adds one reaction and makes no closure (`ep9_vm` `Cx::promise_finally_fast`; FASTDIFF
//! row `promise-finally`). Its jobs read `then` and the species path again where the spec steps
//! read them, and run the spec steps if user code changed them. The lines of each script are
//! node v24.22.1's and v26.15.0's for the same script (`createRealm` = a node:vm context's
//! global); each runs with the fast paths on and off and under GC stress. A hit is counted at
//! the call, at the job that calls onFinally and at the job that passes the value on.
//!
//! Each run has its own time guard: a thread with a 256 MiB stack, and the test waits for its
//! answer at most 120 s (300 s for a GC stress run), then fails.

mod common;

use std::cell::{Cell, RefCell};
use std::time::Duration;

use ep9_bytecode::{EvalContext, FunctionCtorKind};
use ep9_frontend::{CompileOptions, SourceOpts, Strictness};
use ep9_heap::HeapConfig;
use ep9_vm::{
    Args, CompileFailure, CompileResult, CompilerHooks, Cx, IntrinsicId, Isolate, IsolateConfig,
    JsObject, JsResult, Local, PromiseRejectionOperation, TerminateHandle,
};

thread_local! {
    static LOG: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// The lines of `checkpoint_tracker`.
    static TRACKED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// The `checkpoint_tracker` calls that run now.
    static TRACKER_DEPTH: Cell<u32> = const { Cell::new(0) };
    /// The handle that `stop()` uses.
    static TERM: RefCell<Option<TerminateHandle>> = const { RefCell::new(None) };
}

/// The time guard of one run without GC stress, and of one with it.
const GUARD: u64 = 120;
const GUARD_STRESS: u64 = 300;

/// Runs `f` on a new thread with a 256 MiB stack (debug builds have no tail calls) and gives
/// its result. Panics if `f` panics, or if it gives no answer in `secs` seconds: a job loop
/// fails here, not in a later test with no guard.
fn guarded<T: Send + 'static>(secs: u64, f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || {
            let _ = tx.send(f());
        })
        .expect("a thread");
    match rx.recv_timeout(Duration::from_secs(secs)) {
        Ok(v) => v,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => panic!("no answer in {secs} s"),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            panic!("the run panicked (its message is above)")
        }
    }
}

/// `log(...args)`: ToString of each argument, joined by a space, into `LOG`.
fn log<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let mut parts = Vec::new();
    for v in args.iter() {
        parts.push(cx.to_rust_string(v)?);
    }
    LOG.with(|o| o.borrow_mut().push(parts.join(" ")));
    Ok(Local::undefined())
}

/// `createRealm()`: a new realm (`Cx::create_realm`); its global object.
fn create_realm<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(cx.create_realm()?.into())
}

/// `stop()`: terminates the run (`TerminateHandle::terminate`); the next poll stops it.
fn stop<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    TERM.with(|t| t.borrow().as_ref().expect("TERM set").terminate());
    Ok(Local::undefined())
}

fn compile(src: &str) -> ep9_bytecode::VerifiedUnit {
    ep9_frontend::compile(
        src,
        SourceOpts::script(Strictness::Sloppy),
        CompileOptions::default(),
    )
    .expect("compiles")
}

fn take_log() -> Vec<String> {
    LOG.with(|o| core::mem::take(&mut *o.borrow_mut()))
}

fn hook_eval(_: &str, _: &EvalContext) -> CompileResult {
    unreachable!("no eval in these scripts")
}

fn hook_function(kind: FunctionCtorKind, params: &str, body: &str) -> CompileResult {
    ep9_frontend::compile_function_ctor(kind, params, body, CompileOptions::default())
        .map_err(|e| CompileFailure::Internal(format!("{e:?}")))
}

fn hook_script(_: &str) -> CompileResult {
    unreachable!("no evalScript in these scripts")
}

/// The compiler of `other.Function(...)`.
static HOOKS: CompilerHooks = CompilerHooks {
    compile_eval: hook_eval,
    compile_function: hook_function,
    compile_script: hook_script,
};

/// A fresh isolate with the table, `log`, `createRealm` and `stop`, and the tracker hook
/// `tracker`. `stress`: a collection before every allocation, then the heap verifier.
fn isolate(stress: bool, tracker: Option<ep9_vm::PromiseRejectionTracker>) -> Isolate {
    let mut i = Isolate::new(IsolateConfig {
        heap: HeapConfig {
            gc_stress: u32::from(stress),
            verify_after_gc: stress,
            ..HeapConfig::default()
        },
        builtins: Some(&ep9_builtins::TABLE),
        compiler: Some(&HOOKS),
        promise_rejection_tracker: tracker,
        ..IsolateConfig::default()
    })
    .expect("an isolate");
    i.register_host_function("log", 1, log);
    i.register_host_function("createRealm", 0, create_realm);
    i.register_host_function("stop", 0, stop);
    TERM.with(|t| *t.borrow_mut() = Some(i.terminate_handle()));
    take_log();
    i
}

/// The `promise-finally` hits since the last call (the ep9_vm feature `fastdiff-hits` is on in
/// this crate's tests).
fn hits() -> u64 {
    ep9_vm::internals::take_fastdiff_hits()
        .into_iter()
        .find(|(n, _)| *n == "promise-finally")
        .map_or(0, |(_, n)| n)
}

/// Turns the human fast paths on again before `i` drops (the switch is process-wide, keyed by
/// the isolate id), collects and verifies the heap.
fn finish(mut i: Isolate) {
    i.collect_garbage();
    i.verify_heap().expect("a valid heap");
    let _ = i.with_cx(|cx| {
        cx.set_human_fast_paths(true);
        Ok(())
    });
    TERM.with(|t| *t.borrow_mut() = None);
}

/// What one run gave: the logged lines (or the uncaught exception) and the hits.
type Run = (Result<Vec<String>, String>, u64);

/// The start of every script of [`check`]: `ticks(n)` logs t0, t1, ... in n jobs one after the
/// other; `micro(f)` queues `f` as a job; `show(p)` logs how `p` settles, with the stock `then`.
const PRELUDE: &str = "\
function ticks(n) { var t = Promise.resolve(); for (let i = 0; i < n; i++) t = t.then(function () { log('t' + i); }); }
function micro(f) { new Promise(function (r) { r(); }).then(f); }
function show(p) { then0.call(p, function (v) { log('ok', v); }, function (e) { log('no', e && e.message || e); }); }
var then0 = Promise.prototype.then, proto = Promise.prototype;
";

/// Runs `PRELUDE` and `src` with the human fast paths `on`, then a microtask checkpoint, under
/// its time guard.
fn run(src: &'static str, on: bool, stress: bool) -> Run {
    guarded(if stress { GUARD_STRESS } else { GUARD }, move || {
        let mut i = isolate(stress, None);
        let _ = hits();
        let r = i.with_cx_checkpoint(|cx| {
            cx.set_human_fast_paths(on);
            cx.run_script(compile(&format!("{PRELUDE}{src}")), "finally.js")
                .map(|_| ())
        });
        let h = hits();
        let out = take_log();
        finish(i);
        (r.map(|_| out).map_err(|e| e.message), h)
    })
}

/// One case: (name, script, node's lines, `promise-finally` hits).
type Case = (&'static str, &'static str, &'static [&'static str], u64);

/// Runs each case on, off and under GC stress, and checks the lines (node's) and the exact
/// hits of each run (0 with the fast paths off). It reports every wrong case, then fails.
fn check(cases: &[Case]) {
    let mut bad = Vec::new();
    for &(name, src, want, hits) in cases {
        let want: Vec<String> = want.iter().map(|s| s.to_string()).collect();
        for (on, stress) in [(true, false), (false, false), (true, true)] {
            let (out, h) = run(src, on, stress);
            let want_hits = if on { hits } else { 0 };
            if out.as_ref() != Ok(&want) || h != want_hits {
                bad.push(format!(
                    "{name}: on {on} stress {stress}: {out:?} hits {h}; want {want:?} hits {want_hits}"
                ));
            }
        }
    }
    assert!(bad.is_empty(), "{} wrong:\n{}", bad.len(), bad.join("\n"));
}

/// The receiver, the callback and the value: the place of each job between the ticks. 3 hits
/// for a fulfilled plain promise and a callback that gives no object; 1 hit (the call) for a
/// rejected receiver and for a callback that throws or gives an object; no hit for a callback
/// that is not callable, a subclass and a thenable. A case with more calls has the sum.
#[test]
fn finally_takes_the_fast_path_only_for_a_plain_promise_and_a_plain_result() {
    let cases: &[Case] = &[
        (
            "a value",
            "ticks(7); show(Promise.resolve(1).finally(function () { return 5; }));",
            &["t0", "t1", "t2", "t3", "ok 1", "t4", "t5", "t6"],
            3,
        ),
        (
            "a callback that gives undefined",
            "ticks(7); show(Promise.resolve('a').finally(function () { log('cb'); }));",
            &["t0", "cb", "t1", "t2", "t3", "ok a", "t4", "t5", "t6"],
            3,
        ),
        (
            "a rejected receiver",
            "ticks(7); show(Promise.reject(new Error('e1')).finally(function () { log('cb'); return 5; }));",
            &["t0", "cb", "t1", "t2", "t3", "no e1", "t4", "t5", "t6"],
            1,
        ),
        (
            "a callback that throws",
            "ticks(7); show(Promise.resolve(1).finally(function () { throw new Error('e2'); }));",
            &["t0", "t1", "no e2", "t2", "t3", "t4", "t5", "t6"],
            1,
        ),
        (
            "a rejected receiver and a callback that throws",
            "ticks(7); show(Promise.reject(new Error('e1')).finally(function () { throw new Error('e3'); }));",
            &["t0", "t1", "no e3", "t2", "t3", "t4", "t5", "t6"],
            1,
        ),
        (
            "a callback that gives a promise",
            "ticks(9); show(Promise.resolve(1).finally(function () { return Promise.resolve(7); }));",
            &["t0", "t1", "t2", "t3", "ok 1", "t4", "t5", "t6", "t7", "t8"],
            1,
        ),
        (
            "a callback that gives a rejected promise",
            "ticks(9); show(Promise.resolve(1).finally(function () { return Promise.reject(new Error('e4')); }));",
            &[
                "t0", "t1", "t2", "t3", "no e4", "t4", "t5", "t6", "t7", "t8",
            ],
            1,
        ),
        (
            "a rejected receiver and a callback that gives a promise",
            "ticks(9); show(Promise.reject(new Error('e5')).finally(function () { return Promise.resolve(7); }));",
            &[
                "t0", "t1", "t2", "t3", "no e5", "t4", "t5", "t6", "t7", "t8",
            ],
            1,
        ),
        (
            "a callback that gives a thenable",
            "ticks(9); show(Promise.resolve(1).finally(function () { return { get then() { log('get then'); return function (r) { log('then called'); r(3); }; } }; }));",
            &[
                "t0",
                "get then",
                "t1",
                "then called",
                "t2",
                "t3",
                "t4",
                "ok 1",
                "t5",
                "t6",
                "t7",
                "t8",
            ],
            1,
        ),
        (
            "a callback that gives an object and a function",
            "ticks(7); show(Promise.resolve(1).finally(function () { return { a: 1 }; })); show(Promise.resolve(2).finally(function () { return function () {}; }));",
            &["t0", "t1", "t2", "t3", "ok 1", "ok 2", "t4", "t5", "t6"],
            2,
        ),
        (
            "the value is an object",
            "ticks(7); show(Promise.resolve({ toString: function () { return 'obj'; } }).finally(function () { return 1; }));",
            &["t0", "t1", "t2", "t3", "ok obj", "t4", "t5", "t6"],
            3,
        ),
        (
            "the value gets then = undefined",
            "ticks(7); var o = { toString: function () { return 'O'; } }; var a = Promise.resolve(o); o.then = undefined; show(a.finally(function () { return 1; }));",
            &["t0", "t1", "t2", "t3", "ok O", "t4", "t5", "t6"],
            3,
        ),
        (
            "the value gets a then getter that gives undefined",
            "ticks(7); var o = { toString: function () { return 'O'; } }; var a = Promise.resolve(o); Object.defineProperty(o, 'then', { get: function () { log('get then of the value'); } }); show(a.finally(function () { return 1; }));",
            &[
                "t0",
                "t1",
                "get then of the value",
                "t2",
                "get then of the value",
                "t3",
                "ok O",
                "t4",
                "t5",
                "t6",
            ],
            3,
        ),
        (
            "a pending receiver",
            "var res; var a = new Promise(function (r) { res = r; }); show(a.finally(function () { log('cb'); })); micro(function () { log('resolve'); res(9); }); ticks(7);",
            &[
                "resolve", "t0", "cb", "t1", "t2", "t3", "ok 9", "t4", "t5", "t6",
            ],
            3,
        ),
        (
            "a pending receiver that rejects",
            "var rej; var a = new Promise(function (r, j) { rej = j; }); show(a.finally(function () { log('cb'); })); micro(function () { log('reject'); rej('R'); }); ticks(7);",
            &[
                "reject", "t0", "cb", "t1", "t2", "t3", "no R", "t4", "t5", "t6",
            ],
            1,
        ),
        (
            "a callback that is not callable",
            "ticks(7); show(Promise.resolve(1).finally(3)); show(Promise.resolve(2).finally()); show(Promise.reject(3).finally({}));",
            &[
                "t0", "t1", "ok 1", "ok 2", "no 3", "t2", "t3", "t4", "t5", "t6",
            ],
            0,
        ),
        (
            "the callback gets no argument and no this",
            "show(Promise.resolve(1).finally(function () { 'use strict'; log(arguments.length, this === undefined); }));",
            &["0 true", "ok 1"],
            3,
        ),
        (
            "callbacks that are a class, a builtin and a bound function",
            "ticks(7); show(Promise.resolve(1).finally(class {}).then(null, function (e) { log(e instanceof TypeError); })); show(Promise.resolve(2).finally(Math.max)); show(Promise.resolve(3).finally(log.bind(null, 'bound')));",
            &[
                "t0",
                "bound",
                "t1",
                "true",
                "t2",
                "ok undefined",
                "t3",
                "ok 2",
                "ok 3",
                "t4",
                "t5",
                "t6",
            ],
            7,
        ),
        (
            "a chain of 2",
            "ticks(9); show(Promise.resolve(1).finally(function () { return 1; }).finally(function () { return 2; }).then(function (v) { return v + 1; }));",
            &["t0", "t1", "t2", "t3", "t4", "t5", "t6", "t7", "ok 2", "t8"],
            6,
        ),
        (
            "2 finally calls on one promise",
            "ticks(7); var a = Promise.resolve(1); show(a.finally(function () { log('x'); })); show(a.finally(function () { log('y'); }));",
            &[
                "t0", "x", "y", "t1", "t2", "t3", "ok 1", "ok 1", "t4", "t5", "t6",
            ],
            6,
        ),
        (
            "a subclass",
            "ticks(7); class Sub extends Promise {} var a = Sub.resolve(1).finally(function () { return 1; }); log(a instanceof Sub); show(a);",
            &["true", "t0", "t1", "t2", "t3", "ok 1", "t4", "t5", "t6"],
            0,
        ),
        (
            "finally on a thenable",
            "ticks(7); show(Promise.prototype.finally.call({ then: function (a, b) { log('then', typeof a, typeof b); return Promise.resolve('T'); } }, function () { return 1; }));",
            &[
                "then function function",
                "t0",
                "ok T",
                "t1",
                "t2",
                "t3",
                "t4",
                "t5",
                "t6",
            ],
            0,
        ),
        (
            "nested async functions",
            "ticks(20); async function f(i) { if (i) await f(i - 1).finally(function () { log('f' + i); }); return i; } show(f(4));",
            &[
                "t0", "f1", "t1", "t2", "t3", "t4", "f2", "t5", "t6", "t7", "t8", "f3", "t9",
                "t10", "t11", "t12", "f4", "t13", "t14", "t15", "t16", "ok 4", "t17", "t18", "t19",
            ],
            12,
        ),
        (
            "nested async functions that reject",
            "ticks(20); async function f(i) { if (i === 0) throw new Error('deep'); try { return await f(i - 1).finally(function () { log('f' + i); }); } finally { log('g' + i); } } show(f(3));",
            &[
                "t0", "f1", "t1", "t2", "t3", "g1", "t4", "f2", "t5", "t6", "t7", "g2", "t8", "f3",
                "t9", "t10", "t11", "g3", "t12", "no deep", "t13", "t14", "t15", "t16", "t17",
                "t18", "t19",
            ],
            3,
        ),
        (
            "a callback that is an async function",
            "ticks(9); show(Promise.resolve(1).finally(async function () { log('cb'); await 1; log('after'); return 2; }));",
            &[
                "t0", "cb", "t1", "after", "t2", "t3", "t4", "ok 1", "t5", "t6", "t7", "t8",
            ],
            1,
        ),
        (
            "await of a finally",
            "ticks(7); (async function () { log(await Promise.resolve(1).finally(function () { log('cb'); })); })();",
            &["t0", "cb", "t1", "t2", "t3", "1", "t4", "t5", "t6"],
            3,
        ),
        (
            "a receiver in dictionary mode with no own then",
            "ticks(7); var a = Promise.resolve(1); a.x = 1; for (var i = 0; i < 40; i++) a['k' + i] = i; for (i = 0; i < 40; i++) delete a['k' + i]; delete a.x; show(a.finally(function () { return 1; }));",
            &["t0", "t1", "t2", "t3", "ok 1", "t4", "t5", "t6"],
            3,
        ),
        (
            "the value is the promise of the finally",
            "var res; var a = new Promise(function (r) { res = r; }); var d = a.finally(function () { log('cb'); }); d.then = null; ticks(7); res(d); show(a); then0.call(d, null, function (e) { log(e instanceof TypeError); });",
            &[
                "t0",
                "cb",
                "ok [object Promise]",
                "t1",
                "t2",
                "t3",
                "true",
                "t4",
                "t5",
                "t6",
            ],
            3,
        ),
    ];
    check(cases);
}

/// User code changes `then`, `constructor` or `@@species` before the call (no hit), in the
/// callback (1 hit), or in a job or a `then` getter between the jobs (2 hits, or 3 when the spec
/// steps no longer read the changed property): each patched function runs as often as in node,
/// at the same place. A value that gets a `then` after it settled its promise is asked for it
/// twice, as in node.
#[test]
fn each_job_of_the_fast_path_reads_the_lookups_again() {
    let cases: &[Case] = &[
        (
            "an own then on the receiver",
            "ticks(7); var a = Promise.resolve(1); a.then = function (x, y) { log('own then'); return then0.call(this, x, y); }; show(a.finally(function () { return 1; }));",
            &["own then", "t0", "t1", "t2", "t3", "ok 1", "t4", "t5", "t6"],
            0,
        ),
        (
            "an own then on a receiver in dictionary mode",
            "ticks(7); var a = Promise.resolve(1); a.x = 1; for (var i = 0; i < 40; i++) a['k' + i] = i; for (i = 0; i < 40; i++) delete a['k' + i]; a.then = function (x, y) { log('own then'); return then0.call(this, x, y); }; delete a.x; show(a.finally(function () { return 1; }));",
            &["own then", "t0", "t1", "t2", "t3", "ok 1", "t4", "t5", "t6"],
            0,
        ),
        (
            "then is patched during the call",
            "ticks(7); proto.then = function (a, b) { log('patched', typeof a, typeof b); return then0.call(this, a, b); }; var d = Promise.resolve(1).finally(function () { return 1; }); proto.then = then0; show(d);",
            &[
                "patched function function",
                "t0",
                "t1",
                "t2",
                "t3",
                "ok 1",
                "t4",
                "t5",
                "t6",
            ],
            0,
        ),
        (
            "then is an accessor during the call",
            "ticks(7); Object.defineProperty(proto, 'then', { get: function () { log('get then'); return then0; }, configurable: true }); var d = Promise.resolve(1).finally(function () { return 1; }); Object.defineProperty(proto, 'then', { value: then0, writable: true, configurable: true }); show(d);",
            &["get then", "t0", "t1", "t2", "t3", "ok 1", "t4", "t5", "t6"],
            0,
        ),
        (
            "constructor is a getter before the call",
            "ticks(7); var a = Promise.resolve(1); Object.defineProperty(proto, 'constructor', { get: function () { log('ctor'); return Promise; }, configurable: true }); var d = a.finally(function () { return 1; }); log('called'); Object.defineProperty(proto, 'constructor', { value: Promise, writable: true, configurable: true }); show(d);",
            &[
                "ctor", "ctor", "called", "t0", "t1", "t2", "t3", "ok 1", "t4", "t5", "t6",
            ],
            0,
        ),
        (
            "an own constructor getter on the receiver",
            "ticks(7); var a = Promise.resolve(1); Object.defineProperty(a, 'constructor', { get: function () { log('own ctor'); return Promise; } }); show(a.finally(function () { return 1; }));",
            &[
                "own ctor", "own ctor", "t0", "t1", "t2", "t3", "ok 1", "t4", "t5", "t6",
            ],
            0,
        ),
        (
            "then is patched in the callback",
            "ticks(9); show(Promise.resolve(1).finally(function () { var n = 0; proto.then = function (a, b) { if (n++ < 2) log('patched', typeof a, typeof b); return then0.call(this, a, b); }; return 5; }));",
            &[
                "t0",
                "patched function undefined",
                "t1",
                "patched function function",
                "t2",
                "t3",
                "ok 1",
                "t4",
                "t5",
                "t6",
                "t7",
                "t8",
            ],
            1,
        ),
        (
            "then is patched after the call",
            "ticks(9); var d = Promise.resolve(1).finally(function () { return 5; }); var n = 0; proto.then = function (a, b) { if (n++ < 3) log('patched', typeof a, typeof b); return then0.call(this, a, b); }; show(d);",
            &[
                "t0",
                "patched function undefined",
                "t1",
                "patched function function",
                "t2",
                "t3",
                "ok 1",
                "t4",
                "t5",
                "t6",
                "t7",
                "t8",
            ],
            1,
        ),
        (
            "then is patched after the call, then put back by the patch",
            "ticks(7); var d = Promise.resolve(1).finally(function () { log('cb'); return 1; }); show(d); proto.then = function (a, b) { log('patched', typeof a, typeof b, a.length, a.name === ''); proto.then = then0; return then0.call(this, a, b); };",
            &[
                "t0",
                "cb",
                "patched function undefined 0 true",
                "t1",
                "t2",
                "t3",
                "ok 1",
                "t4",
                "t5",
                "t6",
            ],
            1,
        ),
        (
            "then is not callable in the job",
            "ticks(7); var d = Promise.resolve(1).finally(function () { proto.then = 5; return 1; }); then0.call(d, null, function (e) { log(e instanceof TypeError); });",
            &["t0", "t1", "true", "t2", "t3", "t4", "t5", "t6"],
            1,
        ),
        (
            "then is patched between the callback and the next job",
            "ticks(7); var d = Promise.resolve(1).finally(function () { micro(function () { log('patch'); proto.then = function () { log('new then'); return then0.apply(this, arguments); }; }); return 1; }); show(d);",
            &["t0", "t1", "patch", "t2", "t3", "ok 1", "t4", "t5", "t6"],
            3,
        ),
        (
            "constructor is patched in the callback",
            "ticks(7); show(Promise.resolve(1).finally(function () { Object.defineProperty(proto, 'constructor', { get: function () { log('ctor'); return Promise; }, configurable: true }); return 1; }));",
            &[
                "t0", "ctor", "t1", "ctor", "t2", "t3", "ok 1", "t4", "t5", "t6",
            ],
            1,
        ),
        (
            "constructor is patched between the callback and the next job",
            "ticks(7); show(Promise.resolve(1).finally(function () { micro(function () { log('patch'); Object.defineProperty(proto, 'constructor', { get: function () { log('ctor'); return Promise; }, configurable: true }); }); return 5; }));",
            &[
                "t0", "t1", "patch", "ctor", "t2", "t3", "ok 1", "t4", "t5", "t6",
            ],
            2,
        ),
        (
            "the species getter is patched between the callback and the next job",
            "ticks(7); show(Promise.resolve(1).finally(function () { micro(function () { log('patch'); Object.defineProperty(Promise, Symbol.species, { get: function () { log('species'); return this; }, configurable: true }); }); return 5; }));",
            &[
                "t0", "t1", "patch", "species", "t2", "t3", "ok 1", "t4", "t5", "t6",
            ],
            2,
        ),
        (
            "a job between the jobs keeps its place",
            "ticks(7); show(Promise.resolve(1).finally(function () { micro(function () { log('m1'); micro(function () { log('m2'); micro(function () { log('m3'); }); }); }); return 5; }));",
            &[
                "t0", "t1", "m1", "t2", "m2", "t3", "m3", "ok 1", "t4", "t5", "t6",
            ],
            3,
        ),
        (
            "the then getter of the value patches constructor",
            "ticks(7); var o = { toString: function () { return 'O'; } }, n = 0; var a = Promise.resolve(o); Object.defineProperty(o, 'then', { get: function () { n++; log('get then', n); if (n === 1) { micro(function () { log('m'); }); Object.defineProperty(proto, 'constructor', { get: function () { log('ctor'); return Promise; }, configurable: true }); } } }); show(a.finally(function () { return 1; }));",
            &[
                "t0",
                "t1",
                "get then 1",
                "ctor",
                "t2",
                "m",
                "get then 2",
                "t3",
                "ok O",
                "t4",
                "t5",
                "t6",
            ],
            2,
        ),
        (
            "the value gets a callable then after it settled",
            "ticks(7); var o = {}; var a = Promise.resolve(o); o.then = function (r) { log('then called'); r('adopted'); }; show(a.finally(function () { return 1; }));",
            &[
                "t0",
                "t1",
                "t2",
                "then called",
                "t3",
                "t4",
                "ok adopted",
                "t5",
                "t6",
            ],
            2,
        ),
        (
            "the value gets a then that rejects",
            "ticks(7); var o = {}; var a = Promise.resolve(o); o.then = function (r, j) { log('then called'); j('refused'); }; show(a.finally(function () { return 1; }));",
            &[
                "t0",
                "t1",
                "t2",
                "then called",
                "t3",
                "t4",
                "no refused",
                "t5",
                "t6",
            ],
            2,
        ),
        (
            "then of the value is callable at the second read only",
            "ticks(7); var o = {}, n = 0; var a = Promise.resolve(o); Object.defineProperty(o, 'then', { get: function () { n++; log('get', n); return n < 2 ? undefined : function (r) { log('called'); r('late'); }; } }); show(a.finally(function () { return 1; }));",
            &[
                "t0", "t1", "get 1", "t2", "get 2", "t3", "called", "t4", "ok late", "t5", "t6",
            ],
            3,
        ),
        (
            "the then getter of the value throws",
            "ticks(7); var o = {}; var a = Promise.resolve(o); Object.defineProperty(o, 'then', { get: function () { log('get'); throw 'bad'; } }); show(a.finally(function () { return 1; }));",
            &["t0", "t1", "get", "t2", "t3", "no bad", "t4", "t5", "t6"],
            2,
        ),
        (
            "the then getter of the value throws at the second read",
            "ticks(7); var o = {}, n = 0; var a = Promise.resolve(o); Object.defineProperty(o, 'then', { get: function () { n++; log('get', n); if (n === 2) throw 'bad'; } }); show(a.finally(function () { return 1; }));",
            &[
                "t0", "t1", "get 1", "t2", "get 2", "t3", "no bad", "t4", "t5", "t6",
            ],
            3,
        ),
        (
            "an own constructor on the new promise, deleted before the jobs",
            "ticks(7); var d = Promise.resolve(1).finally(function () { return 1; }); d.constructor = 5; delete d.constructor; show(d);",
            &["t0", "t1", "t2", "t3", "ok 1", "t4", "t5", "t6"],
            3,
        ),
        (
            "the new promise keeps an own constructor getter",
            "ticks(7); var d = Promise.resolve(1).finally(function () { return 1; }); Object.defineProperty(d, 'constructor', { get: function () { log('own ctor'); return Promise; } }); show(d);",
            &["own ctor", "t0", "t1", "t2", "t3", "ok 1", "t4", "t5", "t6"],
            1,
        ),
        (
            "the callback gives a promise with its own then",
            "ticks(9); show(Promise.resolve(1).finally(function () { var q = Promise.resolve(7); q.then = function (a, b) { log('own then of q', typeof a, typeof b); return then0.call(this, a, b); }; return q; }));",
            &[
                "t0",
                "own then of q function undefined",
                "t1",
                "t2",
                "t3",
                "ok 1",
                "t4",
                "t5",
                "t6",
                "t7",
                "t8",
            ],
            1,
        ),
        (
            "the callback gives a subclass promise",
            "ticks(12); class Sub extends Promise { then(a, b) { log('Sub then'); return super.then(a, b); } } show(Promise.resolve(1).finally(function () { return Sub.resolve(7); }));",
            &[
                "t0", "t1", "Sub then", "t2", "t3", "t4", "t5", "ok 1", "t6", "t7", "t8", "t9",
                "t10", "t11",
            ],
            1,
        ),
        (
            "the callback gives a promise with an own constructor getter",
            "ticks(9); show(Promise.resolve(1).finally(function () { var q = Promise.resolve(7); Object.defineProperty(q, 'constructor', { get: function () { log('get constructor of q'); return Promise; } }); return q; }));",
            &[
                "t0",
                "get constructor of q",
                "get constructor of q",
                "t1",
                "t2",
                "t3",
                "ok 1",
                "t4",
                "t5",
                "t6",
                "t7",
                "t8",
            ],
            1,
        ),
    ];
    check(cases);
}

/// 2 realms: a callback of another realm (the call takes the fast path, and the TypeError of a
/// callback that cannot be called is of the realm of `finally`); `finally` of another realm, or
/// on a promise of another realm, or both (no hit: the fast path knows the first realm only).
#[test]
fn the_jobs_of_finally_run_in_the_realm_of_finally() {
    let cases: &[Case] = &[
        (
            "a proxy of another realm with a bad apply trap as the callback",
            "var other = createRealm(); var h = new Proxy(other.Function('return 1'), { apply: 5 }); Promise.resolve(1).finally(h).then(null, function (e) { log(e instanceof TypeError, e instanceof other.TypeError); });",
            &["true false"],
            1,
        ),
        (
            "a callback of another realm gives a number",
            "ticks(7); var other = createRealm(); var d = Promise.resolve(1).finally(other.Function('return 2')); log(d instanceof Promise); show(d);",
            &["true", "t0", "t1", "t2", "t3", "ok 1", "t4", "t5", "t6"],
            3,
        ),
        (
            "a callback of another realm gives a promise of that realm",
            r#"var other = createRealm(); var cb = other.Function('log', 'return function () { log("cb"); return Promise.resolve(9); }')(log); var th = other.Promise.prototype.then; other.Promise.prototype.then = function (a, b) { log('other then', typeof a, typeof b); return th.call(this, a, b); }; ticks(9); var d = Promise.resolve(1).finally(cb); log(d instanceof Promise); show(d);"#,
            &[
                "true",
                "t0",
                "cb",
                "t1",
                "other then function function",
                "t2",
                "t3",
                "t4",
                "t5",
                "ok 1",
                "t6",
                "t7",
                "t8",
            ],
            1,
        ),
        (
            "finally of another realm on a promise of this realm",
            "ticks(7); var other = createRealm(); var d = other.Promise.prototype.finally.call(Promise.resolve(1), function () { return 2; }); log(d instanceof Promise); show(d);",
            &["true", "t0", "t1", "t2", "t3", "ok 1", "t4", "t5", "t6"],
            0,
        ),
        (
            "finally of this realm on a promise of another realm",
            "ticks(7); var other = createRealm(); var d = proto.finally.call(other.Promise.resolve(1), function () { return 2; }); log(d instanceof other.Promise, d instanceof Promise); show(d);",
            &[
                "true false",
                "t0",
                "t1",
                "t2",
                "t3",
                "ok 1",
                "t4",
                "t5",
                "t6",
            ],
            0,
        ),
        (
            "finally in the other realm only",
            "ticks(7); var other = createRealm(); var d = other.Promise.resolve(1).finally(other.Function('return 2')); log(d instanceof other.Promise); show(d); show(other.Promise.reject(3).finally(function () { log('cb'); }));",
            &[
                "true", "t0", "cb", "t1", "t2", "t3", "ok 1", "no 3", "t4", "t5", "t6",
            ],
            0,
        ),
        (
            "the value is the promise of the finally: the realm of the TypeError",
            "var other = createRealm(); var res; var a = new Promise(function (r) { res = r; }); var d = a.finally(other.Function('return 2')); d.then = null; res(d); then0.call(d, null, function (e) { log(e instanceof TypeError, e instanceof other.TypeError); });",
            &["true false"],
            3,
        ),
        (
            "the then getter of the value is of another realm",
            r#"ticks(7); var other = createRealm(); var o = { toString: function () { return 'O'; } }; var a = Promise.resolve(o); Object.defineProperty(o, 'then', { get: other.Function('log', 'return function () { log("get then"); return null; }')(log) }); show(a.finally(function () { return 1; }));"#,
            &[
                "t0", "t1", "get then", "t2", "get then", "t3", "ok O", "t4", "t5", "t6",
            ],
            3,
        ),
    ];
    check(cases);
}

/// Runs `src` (it sets `var other = createRealm()`), then the checkpoint with the other realm
/// current, as an embedder may. Gives the log, whether the checkpoint terminated, and whether
/// the other realm was still current after it.
fn run_with_other_realm_current(
    src: &'static str,
    on: bool,
    stress: bool,
) -> (Vec<String>, bool, bool) {
    guarded(if stress { GUARD_STRESS } else { GUARD }, move || {
        let mut i = isolate(stress, None);
        let mut kept = false;
        let r = i.with_cx(|cx| {
            cx.set_human_fast_paths(on);
            cx.run_script(compile(&format!("{PRELUDE}{src}")), "other.js")?;
            let other = cx.global_binding("other")?.and_then(|o| o.as_object());
            cx.with_realm(other.expect("other"), |cx| {
                let before = cx.intrinsic(IntrinsicId::Promise);
                let r = cx.perform_microtask_checkpoint();
                kept = cx.intrinsic(IntrinsicId::Promise).is_same_bits(&before);
                r
            })
        });
        let out = take_log();
        finish(i);
        (out, r.is_err_and(|e| e.terminated), kept)
    })
}

/// The checkpoint runs while another realm is current: the jobs of `finally` still run in the
/// realm of `finally` (its TypeError for a callback that cannot be called, and for a value that
/// is the promise itself; its %Promise% for the spec steps of a rejected receiver), and the
/// other realm is current again after the jobs, also after a termination in the callback and
/// in the `then` getter of the value.
#[test]
fn a_checkpoint_in_another_realm_gets_its_realm_back() {
    let cases: &[(&'static str, &[&str], bool)] = &[
        (
            "var other = createRealm(); Promise.resolve(1).finally(new Proxy(function () {}, { apply: 5 })).then(null, function (e) { log(e instanceof TypeError, e instanceof other.TypeError); });",
            &["true false"],
            false,
        ),
        (
            "var other = createRealm(); var res; var a = new Promise(function (r) { res = r; }); var d = a.finally(function () { log('cb'); }); d.then = null; res(d); then0.call(d, null, function (e) { log(e instanceof TypeError, e instanceof other.TypeError); });",
            &["cb", "true false"],
            false,
        ),
        (
            "var other = createRealm(); ticks(5); show(Promise.resolve(1).finally(function () { log('cb'); })); show(Promise.reject(2).finally(function () { log('cb2'); }));",
            &["t0", "cb", "cb2", "t1", "t2", "t3", "ok 1", "no 2", "t4"],
            false,
        ),
        (
            "var other = createRealm(); Promise.resolve(1).finally(function () { log('cb'); stop(); for (;;) {} });",
            &["cb"],
            true,
        ),
        (
            "var other = createRealm(); var o = {}; var a = Promise.resolve(o); Object.defineProperty(o, 'then', { get: function () { log('get'); stop(); for (;;) {} } }); a.finally(function () { log('cb'); });",
            &["cb", "get"],
            true,
        ),
    ];
    for &(src, want, terminated) in cases {
        for (on, stress) in [(true, false), (false, false), (true, true)] {
            let got = run_with_other_realm_current(src, on, stress);
            let want: Vec<String> = want.iter().map(|s| s.to_string()).collect();
            assert_eq!(
                got,
                (want, terminated, true),
                "on {on} stress {stress}: {src}"
            );
        }
    }
}

// ---- a tracker hook that runs a checkpoint -------------------------------------------------

/// A HostPromiseRejectionTracker hook that, on each call ("reject" and "handle"), runs the 3
/// steps that need an empty JS stack: a microtask checkpoint (a hook must not; it gets an
/// Error with JS on the stack), the FinalizationRegistry cleanup, and a module run (`m.js`:
/// its body runs once; with JS on the stack a settled module gives its result with no
/// checkpoint). One line per call: "<depth> <op> <reason>: <checkpoint>; <cleanup>;
/// <module>", each "ok" or the message of its Error; the depth is the hook calls that run (2
/// or more: a hook ran inside the checkpoint of another).
fn checkpoint_tracker<'s>(cx: &mut Cx<'s>, p: Local<'s, JsObject>, op: PromiseRejectionOperation) {
    fn outcome<'s, T>(cx: &mut Cx<'s>, r: JsResult<T>) -> String {
        match r {
            Ok(_) => "ok".to_string(),
            Err(t) => match cx.catch_exception(t) {
                Ok(e) => cx.to_rust_string(e).expect("a message"),
                Err(_) => "terminated".to_string(),
            },
        }
    }
    let depth = TRACKER_DEPTH.with(|d| {
        d.set(d.get() + 1);
        d.get()
    });
    let r = cx.promise_result(p).expect("a promise");
    let reason = cx.to_rust_string(r).expect("a reason");
    let name = match op {
        PromiseRejectionOperation::Handle => "handle",
        PromiseRejectionOperation::Reject => "reject",
    };
    let r = cx.perform_microtask_checkpoint();
    let checkpoint = outcome(cx, r);
    let r = cx.cleanup_finalization_registries();
    let cleanup = outcome(cx, r);
    let unit = ep9_frontend::compile(
        "log('module body');",
        SourceOpts::module(),
        CompileOptions::default(),
    )
    .expect("compiles");
    let mut resolve = |_: &str, _: &str| -> Result<String, String> { Err("no import".into()) };
    let mut load = |_: &str| -> CompileResult { unreachable!("no import") };
    let r = cx.run_module(unit, "m.js", &mut resolve, &mut load);
    let module = outcome(cx, r);
    let line = format!("{depth} {name} {reason}: {checkpoint}; {cleanup}; {module}");
    TRACKED.with(|t| t.borrow_mut().push(line));
    TRACKER_DEPTH.with(|d| d.set(d.get() - 1));
}

/// What one script on a `checkpoint_tracker` isolate gave.
#[derive(Debug, PartialEq)]
struct Tracked {
    /// The run's result: `Ok`, or the message of its exception and whether it terminated.
    result: Result<(), (String, bool)>,
    /// The lines of `checkpoint_tracker`, then of `log`.
    hook: Vec<String>,
    log: Vec<String>,
    /// `Isolate::take_unhandled_rejections` after the run.
    unhandled: Vec<String>,
    /// The result of the embedder's checkpoint after the run, then of a second script
    /// (`Promise.reject('z')`) with its hook lines.
    after: Result<(), String>,
    again: Result<Vec<String>, String>,
}

/// Runs `src` on an isolate with the hook `checkpoint_tracker` and the human fast paths `on`,
/// then a microtask checkpoint; then the embedder's checkpoint and a second script on the
/// same isolate, under the time guard. With the hits of `src`.
fn run_tracked(src: &'static str, on: bool, stress: bool) -> (Tracked, u64) {
    guarded(if stress { GUARD_STRESS } else { GUARD }, move || {
        let mut i = isolate(stress, Some(checkpoint_tracker));
        TRACKED.with(|t| t.borrow_mut().clear());
        let _ = hits();
        let result = i
            .with_cx_checkpoint(|cx| {
                cx.set_human_fast_paths(on);
                cx.run_script(compile(src), "tracked.js").map(|_| ())
            })
            .map_err(|e| (e.message, e.terminated));
        let h = hits();
        let hook = TRACKED.with(|t| core::mem::take(&mut *t.borrow_mut()));
        let log = take_log();
        let unhandled = i
            .take_unhandled_rejections()
            .into_iter()
            .map(|e| e.message)
            .collect();
        let after = i.perform_microtask_checkpoint().map_err(|e| e.message);
        let again = i
            .with_cx_checkpoint(|cx| {
                cx.set_human_fast_paths(on);
                cx.run_script(compile("Promise.reject('z');"), "again.js")
                    .map(|_| ())
            })
            .map(|()| TRACKED.with(|t| core::mem::take(&mut *t.borrow_mut())))
            .map_err(|e| e.message);
        assert_eq!(TRACKER_DEPTH.with(Cell::get), 0);
        finish(i);
        let tracked = Tracked {
            result,
            hook,
            log,
            unhandled,
            after,
            again,
        };
        (tracked, h)
    })
}

/// The hook line of the operation `op` on a promise with the reason `reason`: the checkpoint and
/// the cleanup give their Error (a host frame, or the mark that stands for it, is on), and no
/// hook runs inside another (depth 1).
fn hooked(op: &str, reason: &str) -> String {
    format!(
        "1 {op} {reason}: Error: a microtask checkpoint needs an empty JS stack; \
         Error: FinalizationRegistry cleanup needs an empty JS stack; ok"
    )
}

/// One tracker case: (name, script, the hook's (operation, reason) lines, the log, the unhandled
/// reasons, `promise-finally` hits).
type TrackedCase = (
    &'static str,
    &'static str,
    &'static [(&'static str, &'static str)],
    &'static [&'static str],
    &'static [&'static str],
    u64,
);

/// The tracker hook hears of each promise that the spec steps make, in the same order on both
/// paths and under GC stress: the promise that the inner `then` makes is rejected with no
/// handler, and the thenable job then handles it (§27.2.1.9 "reject", "handle"). Each hook gets
/// the checkpoint's Error.
#[test]
fn the_tracker_hears_the_inner_promise() {
    let cases: &[TrackedCase] = &[
        (
            "a plain finally: no rejection",
            "Promise.resolve(1).finally(function () { log('cb'); });",
            &[],
            &["cb"],
            &[],
            3,
        ),
        (
            "a rejected receiver: the receiver, the inner promise, the result",
            "Promise.reject('r').finally(function () { log('cb'); });",
            &[
                ("reject", "r"),
                ("handle", "r"),
                ("reject", "r"),
                ("handle", "r"),
                ("reject", "r"),
            ],
            &["module body", "cb"],
            &["r"],
            1,
        ),
        (
            "a rejected receiver whose result has a handler",
            "Promise.reject('h').finally(function () {}).then(null, function (e) { log('no', e); });",
            &[
                ("reject", "h"),
                ("handle", "h"),
                ("reject", "h"),
                ("handle", "h"),
            ],
            &["module body", "no h"],
            &[],
            1,
        ),
        (
            "the callback throws",
            "Promise.resolve(1).finally(function () { log('cb'); throw 't'; });",
            &[("reject", "t")],
            &["cb", "module body"],
            &["t"],
            1,
        ),
        (
            "the callback gives a rejected promise",
            "Promise.resolve(1).finally(function () { return Promise.reject('z'); });",
            &[
                ("reject", "z"),
                ("handle", "z"),
                ("reject", "z"),
                ("handle", "z"),
                ("reject", "z"),
            ],
            &["module body"],
            &["z"],
            1,
        ),
        (
            "the then getter of the value throws: the inner promise, the result",
            "var o = {}, a = Promise.resolve(o); Object.defineProperty(o, 'then', { get: function () { log('get'); throw 'bad'; } }); a.finally(function () {});",
            &[("reject", "bad"), ("handle", "bad"), ("reject", "bad")],
            &["get", "module body"],
            &["bad"],
            2,
        ),
        (
            "the then getter of the value throws at the second read",
            "var n = 0, o = {}, a = Promise.resolve(o); Object.defineProperty(o, 'then', { get: function () { log('get'); if (++n === 2) throw 'bad'; } }); a.finally(function () {});",
            &[("reject", "bad")],
            &["get", "get", "module body"],
            &["bad"],
            3,
        ),
        (
            "the then of the value rejects: the inner promise has its handler",
            "var o = {}, a = Promise.resolve(o); o.then = function (r, j) { log('then'); j('x'); }; a.finally(function () {});",
            &[("reject", "x")],
            &["then", "module body"],
            &["x"],
            2,
        ),
    ];
    for &(name, src, hook, log, unhandled, hits) in cases {
        let want = Tracked {
            result: Ok(()),
            hook: hook.iter().map(|(op, why)| hooked(op, why)).collect(),
            log: log.iter().map(|s| s.to_string()).collect(),
            unhandled: unhandled.iter().map(|s| s.to_string()).collect(),
            after: Ok(()),
            again: Ok(vec![hooked("reject", "z")]),
        };
        for (on, stress) in [(true, false), (false, false), (true, true)] {
            let (got, h) = run_tracked(src, on, stress);
            assert_eq!(got, want, "{name}: on {on} stress {stress}");
            assert_eq!(
                h,
                if on { hits } else { 0 },
                "{name}: on {on} stress {stress}"
            );
        }
    }
}

/// The callback, and the `then` getter of the value, terminate inside a job of `finally`: the
/// run ends terminated with the same log on both paths and under GC stress, the embedder's next
/// checkpoint runs (the mark is off), and a later rejection gives the hook its line.
#[test]
fn a_termination_restores_the_mark() {
    let cases: &[(&'static str, &[&str], u64)] = &[
        (
            "log('sync'); Promise.resolve(1).finally(function () { log('cb'); stop(); for (;;) {} });",
            &["sync", "cb"],
            1,
        ),
        (
            "var o = {}, a = Promise.resolve(o); Object.defineProperty(o, 'then', { get: function () { log('get'); stop(); for (;;) {} } }); a.finally(function () { log('cb'); });",
            &["cb", "get"],
            2,
        ),
    ];
    for &(src, log, hits) in cases {
        for (on, stress) in [(true, false), (false, false), (true, true)] {
            let (got, h) = run_tracked(src, on, stress);
            assert!(matches!(got.result, Err((_, true))), "{got:?}");
            assert_eq!(got.hook, Vec::<String>::new());
            assert_eq!(got.log, log);
            assert_eq!(
                got.after,
                Ok(()),
                "on {on} stress {stress}: the embedder's checkpoint runs"
            );
            assert_eq!(
                got.again,
                Ok(vec![hooked("reject", "z")]),
                "on {on} stress {stress}"
            );
            assert_eq!(h, if on { hits } else { 0 }, "on {on} stress {stress}");
        }
    }
}

/// An embedder calls `Cx::promise_finally_fast` with no JS frame on a rejected promise: the hook
/// "handle" gets the checkpoint's Error, as in a call of the function `finally` (its host
/// frame), and the mark is off after it (the embedder's checkpoint runs). With the fast paths
/// off, and for a callback that is not callable, it gives `None` and adds no reaction.
#[test]
fn an_embedder_call_with_no_frame_keeps_the_checkpoint_error() {
    for (on, stress) in [(true, false), (false, false), (true, true)] {
        let secs = if stress { GUARD_STRESS } else { GUARD };
        let (hook, made, after, log) = guarded(secs, move || {
            let mut i = isolate(stress, Some(checkpoint_tracker));
            TRACKED.with(|t| t.borrow_mut().clear());
            let setup = "var a = Promise.reject('r'); var f = function () { log('cb'); };";
            i.with_cx(|cx| cx.run_script(compile(setup), "setup.js").map(|_| ()))
                .expect("the setup runs");
            let made = i
                .with_cx(|cx| {
                    cx.set_human_fast_paths(on);
                    let a = cx.global_binding("a")?.and_then(|a| a.as_object());
                    let a = a.expect("a");
                    let f = cx.global_binding("f")?.expect("f");
                    let none = cx.promise_finally_fast(a, Local::undefined());
                    assert!(none.is_none(), "undefined is not callable");
                    Ok(cx.promise_finally_fast(a, f).is_some())
                })
                .map_err(|e| e.message);
            let hook = TRACKED.with(|t| core::mem::take(&mut *t.borrow_mut()));
            let after = i.perform_microtask_checkpoint().map_err(|e| e.message);
            let log = take_log();
            finish(i);
            (hook, made, after, log)
        });
        let mut want = vec![hooked("reject", "r")];
        let mut want_log = vec!["module body".to_string()];
        if on {
            want.push(hooked("handle", "r"));
            want_log.push("cb".to_string());
        }
        assert_eq!(hook, want, "on {on} stress {stress}");
        assert_eq!(made, Ok(on), "on {on} stress {stress}");
        assert_eq!(after, Ok(()), "on {on} stress {stress}");
        assert_eq!(log, want_log, "on {on} stress {stress}");
    }
}

// ---- the cost, and long chains ---------------------------------------------------------------

/// The bytes that the script `src` allocates, with the human fast paths `on`.
fn allocated(src: &'static str, on: bool) -> u64 {
    guarded(GUARD, move || {
        let mut i = isolate(false, None);
        let before = i.gc_stats().allocated_bytes;
        i.with_cx_checkpoint(|cx| {
            cx.set_human_fast_paths(on);
            cx.run_script(compile(src), "alloc.js").map(|_| ())
        })
        .expect("runs");
        let bytes = i.gc_stats().allocated_bytes - before;
        finish(i);
        bytes
    })
}

/// The bytes of one `Promise.resolve(i).finally(f)` and its jobs on the fast path (arm64, what
/// this test prints in debug and in release), and the room above them.
const BYTES: u64 = 474;
const ROOM: u64 = 100;

/// `Promise.resolve(i).finally(f)` with its jobs allocates at most `BYTES + ROOM` bytes on the
/// fast path: no closure, no record of the 2 closures and no inner promise. Before
/// PROMISE-FINALLY-FAST the same loop took 1208 bytes per call. Measured as the difference
/// between 20,000 and 10,000 calls of the same loop, so the script's own cells cancel out.
#[test]
fn a_finally_allocates_less() {
    let ten =
        "var f = function () {}; for (var i = 0; i < 10000; i++) Promise.resolve(i).finally(f);";
    let twenty =
        "var f = function () {}; for (var i = 0; i < 20000; i++) Promise.resolve(i).finally(f);";
    let per_call = |on| (allocated(twenty, on) - allocated(ten, on)) / 10_000;
    let (fast, spec) = (per_call(true), per_call(false));
    println!("bytes per Promise.resolve(i).finally(f): {fast} on, {spec} with the fast paths off");
    assert!(
        fast <= BYTES + ROOM,
        "{fast} bytes per call, more than {BYTES} + {ROOM}"
    );
}

/// 10,000 levels of `finally` on one chain (500 under GC stress): every callback runs once, the
/// value passes through, and the heap verifies after the run ([`finish`]).
#[test]
fn a_long_finally_chain_runs_and_the_heap_verifies() {
    let long = "var n = 0; var p = Promise.resolve('v'); for (var i = 0; i < 10000; i++) p = p.finally(function () { n++; }); p.then(function (v) { log(v, n); });";
    let short = "var n = 0; var p = Promise.resolve('v'); for (var i = 0; i < 500; i++) p = p.finally(function () { n++; }); p.then(function (v) { log(v, n); });";
    for (src, on, stress, n) in [
        (long, true, false, 10_000),
        (long, false, false, 10_000),
        (short, true, true, 500),
    ] {
        let (out, h) = run(src, on, stress);
        assert_eq!(out, Ok(vec![format!("v {n}")]), "on {on} stress {stress}");
        assert_eq!(h, if on { 3 * n } else { 0 }, "on {on} stress {stress}");
    }
}

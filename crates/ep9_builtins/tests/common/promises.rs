//! The harness of the promise set's tests (`promise_cells.rs`, `promise_all_fast.rs`,
//! `promise_direct.rs`): scripts
//! on an isolate with `ep9_builtins::TABLE` and the host functions `log`, `createRealm` and
//! `stop`, with the human fast paths on, off, and on under GC stress, each under its own time
//! guard; the hit counts; a tracker hook that writes into the log, and one that tries to run a
//! checkpoint; the bytes of a script. A test file includes it with
//! `#[path = "common/promises.rs"] mod promises;`.
#![allow(dead_code)] // each test file uses a part

use std::cell::{Cell, RefCell};
use std::time::Duration;

use ep9_bytecode::{EvalContext, FunctionCtorKind};
use ep9_frontend::{CompileOptions, SourceOpts, Strictness};
use ep9_heap::HeapConfig;
use ep9_vm::{
    Args, CompileFailure, CompileResult, CompilerHooks, Cx, Isolate, IsolateConfig, JsObject,
    JsResult, Local, PromiseRejectionOperation, PromiseRejectionTracker, TerminateHandle,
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

/// The time guard of a run.
fn secs(stress: bool) -> u64 {
    if stress { GUARD_STRESS } else { GUARD }
}

/// Runs `f` on a new thread with a 256 MiB stack (debug builds have no tail calls) and gives
/// its result. Panics if `f` panics, or if it gives no answer in `secs` seconds: a job loop
/// fails here, not in a later test with no guard.
pub fn guarded<T: Send + 'static>(secs: u64, f: impl FnOnce() -> T + Send + 'static) -> T {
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

pub fn compile(src: &str) -> ep9_bytecode::VerifiedUnit {
    ep9_frontend::compile(
        src,
        SourceOpts::script(Strictness::Sloppy),
        CompileOptions::default(),
    )
    .expect("compiles")
}

pub fn take_log() -> Vec<String> {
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
pub fn isolate(stress: bool, tracker: Option<PromiseRejectionTracker>) -> Isolate {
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

/// Turns the human fast paths on again before `i` drops (the switch is process-wide, keyed by
/// the isolate id), collects and verifies the heap.
pub fn finish(mut i: Isolate) {
    i.collect_garbage();
    i.verify_heap().expect("a valid heap");
    let _ = i.with_cx(|cx| {
        cx.set_human_fast_paths(true);
        Ok(())
    });
    TERM.with(|t| *t.borrow_mut() = None);
}

/// The fast paths that [`hits`] counts, in its order.
pub const COUNTED: [&str; 6] = [
    "promise-then",
    "await-resume",
    "promise-thenable-job",
    "promise-resolve",
    "promise-finally",
    "promise-all-element",
];

/// The hits of each path of [`COUNTED`] since the last call (the ep9_vm feature
/// `fastdiff-hits` is on in this crate's tests).
pub type Hits = [u64; COUNTED.len()];

pub fn hits() -> Hits {
    let all = ep9_vm::internals::take_fastdiff_hits();
    COUNTED.map(|want| all.iter().find(|(n, _)| *n == want).map_or(0, |(_, n)| *n))
}

/// What one run gave: the logged lines (or the uncaught exception) and the hits.
pub type Run = (Result<Vec<String>, String>, Hits);

/// The start of every script of [`check`]: `ticks(n)` logs t0, t1, ... in n jobs one after the
/// other; `micro(f)` queues `f` as a job; `show(p)` logs how `p` settles, with the stock `then`;
/// `defer()` gives a pending promise with its 2 functions.
pub const PRELUDE: &str = "\
function ticks(n) { var t = Promise.resolve(); for (let i = 0; i < n; i++) t = t.then(function () { log('t' + i); }); }
function micro(f) { new Promise(function (r) { r(); }).then(f); }
function show(p) { then0.call(p, function (v) { log('ok', v); }, function (e) { log('no', e && e.message || e); }); }
function defer() { var d = {}; d.p = new Promise(function (r, j) { d.res = r; d.rej = j; }); return d; }
var then0 = Promise.prototype.then, proto = Promise.prototype;
";

/// `warm()` runs the fast paths 20 times each, so a cache of their lookups is full. It stands
/// for `@V` at the start of a case's script; `@W` is [`WARM`] and [`USE`].
pub const WARM: &str = "\
function warm() { var f = function (v) { return v; }; for (var i = 0; i < 20; i++) { Promise.resolve(i).then(f).finally(f); } (async function () { for (var i = 0; i < 20; i++) await Promise.resolve(i); })(); } warm();
";

/// `use(tag, p)`: an await, a `then`, a `Promise.resolve` and a `finally` of `p`, beside ticks.
pub const USE: &str = "\
function use(tag, p) { ticks(7); (async function () { log(tag, 'await', await p); })(); then0.call(p.then(function (v) { log(tag, 'then', v); return v; }), function (v) { log(tag, 'end', v); }); Promise.resolve(p).then(function (v) { log(tag, 'resolve', v); }); p.finally(function () { log(tag, 'finally'); }); }
";

/// The text of the script `src` of a case ([`WARM`]).
pub fn text_of(src: &str) -> String {
    let (head, rest) = match (src.strip_prefix("@W"), src.strip_prefix("@V")) {
        (Some(rest), _) => ([WARM, USE].concat(), rest),
        (_, Some(rest)) => (WARM.to_string(), rest),
        _ => (String::new(), src),
    };
    [PRELUDE, &head, rest].concat()
}

/// Runs `PRELUDE` and `src` with the human fast paths `on`, then a microtask checkpoint, under
/// its time guard.
pub fn run(src: &str, on: bool, stress: bool) -> Run {
    run_with(src, on, stress, None)
}

/// [`run`] with the tracker hook `tracker`.
pub fn run_with(
    src: &str,
    on: bool,
    stress: bool,
    tracker: Option<PromiseRejectionTracker>,
) -> Run {
    let text = text_of(src);
    guarded(secs(stress), move || {
        let mut i = isolate(stress, tracker);
        let _ = hits();
        let r = i.with_cx_checkpoint(|cx| {
            cx.set_human_fast_paths(on);
            cx.run_script(compile(&text), "promises.js").map(|_| ())
        });
        let h = hits();
        let out = take_log();
        finish(i);
        (r.map(|_| out).map_err(|e| e.message), h)
    })
}

/// The cases of `golden/promise-set.txt`: a line `# <group>`, then 3 lines per case: `= <name>
/// <hits>` (the 6 counts of [`COUNTED`]), the script, and `> ` with node's lines, joined by `|`.
/// A plain element of `Promise.all`, `allSettled`, `any` and `race` counts in the last one alone. A
/// `then` counts when it makes its promise with no capability.
pub const CASES: &str = include_str!("../golden/promise-set.txt");

/// Runs each case of `group` on, off and under GC stress, and checks the lines (node's) and the
/// hits: a guard that takes a fast path more or less often than the case says is wrong, and with
/// the fast paths off no path may hit. It reports every wrong case, then fails.
pub fn check(group: &str) {
    check_in(CASES, group);
}

/// [`check`] for the cases `cases`, a text in the form of `golden/promise-set.txt`.
pub fn check_in(cases: &str, group: &str) {
    let mut bad = Vec::new();
    let mut count = 0;
    let mut lines = cases.lines();
    lines.find(|l| l.strip_prefix("# ") == Some(group));
    let mut lines = lines.take_while(|l| !l.starts_with("# "));
    while let Some(name) = lines.next() {
        let name = name.strip_prefix("= ").expect("a name line");
        let (name, hits) = name.rsplit_once(' ').expect("the hits");
        let src = lines.next().expect("a script");
        let want = lines.next().and_then(|l| l.strip_prefix("> "));
        let want: Vec<String> = want.expect("lines").split('|').map(String::from).collect();
        count += 1;
        for (on, stress) in [(true, false), (false, false), (true, true)] {
            let (out, h) = run(src, on, stress);
            let h = h.map(|n| n.to_string()).join(",");
            let want_hits = if on { hits } else { "0,0,0,0,0,0" };
            if out.as_ref() != Ok(&want) || h != want_hits {
                bad.push(format!(
                    "{name}: on {on} stress {stress}: {out:?} hits {h}; want {want:?} hits {want_hits}"
                ));
            }
        }
    }
    assert!(count > 0, "no case in group {group}");
    assert!(bad.is_empty(), "{} wrong:\n{}", bad.len(), bad.join("\n"));
}

/// Runs each (name, script, lines) with the hook [`log_tracker`] on, off and under GC stress,
/// and checks the lines.
pub fn check_tracker(cases: &[(&str, &str, &[&str])]) {
    for &(name, src, want) in cases {
        for (on, stress) in [(true, false), (false, false), (true, true)] {
            let out = run_with(src, on, stress, Some(log_tracker))
                .0
                .expect("runs");
            assert_eq!(out, want, "{name}: on {on} stress {stress}");
        }
    }
}

/// One case of [`check_hook`]: the script, its hook calls (operation, reason), its log, and the
/// reasons that stay unhandled.
pub type HookCase<'a> = (
    &'a str,
    &'a [(&'a str, &'a str)],
    &'a [&'a str],
    &'a [&'a str],
);

/// Runs each (script, hook calls, log, unhandled reasons) with the hook [`checkpoint_tracker`]
/// on, off and under GC stress.
pub fn check_hook(cases: &[HookCase<'_>]) {
    let owned = |l: &[&str]| -> Vec<String> { l.iter().map(|s| s.to_string()).collect() };
    for &(src, hook, log, unhandled) in cases {
        let want = Tracked {
            result: Ok(()),
            hook: hook.iter().map(|(op, why)| hooked(op, why)).collect(),
            log: owned(log),
            unhandled: owned(unhandled),
            after: Ok(()),
            again: Ok(vec![hooked("reject", "z")]),
        };
        for (on, stress) in [(true, false), (false, false), (true, true)] {
            let got = run_tracked(src, on, stress);
            assert_eq!(got, want, "on {on} stress {stress}: {src}");
        }
    }
}

// ---- tracker hooks ---------------------------------------------------------------------------

/// The name of `op`.
fn name_of(op: PromiseRejectionOperation) -> &'static str {
    match op {
        PromiseRejectionOperation::Handle => "handle",
        PromiseRejectionOperation::Reject => "reject",
    }
}

/// A HostPromiseRejectionTracker hook that writes "<op> <reason>" into the log, so a test sees
/// its place between the jobs.
pub fn log_tracker<'s>(cx: &mut Cx<'s>, p: Local<'s, JsObject>, op: PromiseRejectionOperation) {
    let r = cx.promise_result(p).expect("a promise");
    let reason = cx.to_rust_string(r).expect("a reason");
    LOG.with(|o| o.borrow_mut().push(format!("<{} {reason}>", name_of(op))));
}

/// A hook that, on each call ("reject" and "handle"), runs the 3 steps that need an empty JS
/// stack: a microtask checkpoint (a hook must not; it gets an Error with JS on the stack), the
/// FinalizationRegistry cleanup, and a module run (`m.js`: its body runs once; with JS on the
/// stack a settled module gives its result with no checkpoint). One line per call: "<depth>
/// <op> <reason>: <checkpoint>; <cleanup>; <module>", each "ok" or the message of its Error;
/// the depth is the hook calls that run (2 or more: a hook ran inside the checkpoint of
/// another).
pub fn checkpoint_tracker<'s>(
    cx: &mut Cx<'s>,
    p: Local<'s, JsObject>,
    op: PromiseRejectionOperation,
) {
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
    let line = format!(
        "{depth} {} {reason}: {checkpoint}; {cleanup}; {module}",
        name_of(op)
    );
    TRACKED.with(|t| t.borrow_mut().push(line));
    TRACKER_DEPTH.with(|d| d.set(d.get() - 1));
}

/// What one script on a `checkpoint_tracker` isolate gave.
#[derive(Debug, PartialEq)]
pub struct Tracked {
    /// The run's result: `Ok`, or the message of its exception and whether it terminated.
    pub result: Result<(), (String, bool)>,
    /// The lines of `checkpoint_tracker`, then of `log`.
    pub hook: Vec<String>,
    pub log: Vec<String>,
    /// `Isolate::take_unhandled_rejections` after the run.
    pub unhandled: Vec<String>,
    /// The result of the embedder's checkpoint after the run, then of a second script
    /// (`Promise.reject('z')`) with its hook lines.
    pub after: Result<(), String>,
    pub again: Result<Vec<String>, String>,
}

/// Runs `src` on an isolate with the hook `checkpoint_tracker` and the human fast paths `on`,
/// then a microtask checkpoint; then the embedder's checkpoint and a second script on the
/// same isolate, under the time guard.
pub fn run_tracked(src: &str, on: bool, stress: bool) -> Tracked {
    let src = src.to_string();
    guarded(secs(stress), move || {
        let mut i = isolate(stress, Some(checkpoint_tracker));
        TRACKED.with(|t| t.borrow_mut().clear());
        let result = i
            .with_cx_checkpoint(|cx| {
                cx.set_human_fast_paths(on);
                cx.run_script(compile(&src), "tracked.js").map(|_| ())
            })
            .map_err(|e| (e.message, e.terminated));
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
        Tracked {
            result,
            hook,
            log,
            unhandled,
            after,
            again,
        }
    })
}

/// The hook line of the operation `op` on a promise with the reason `reason`: the checkpoint and
/// the cleanup give their Error (a host frame, or the mark that stands for it, is on), and no
/// hook runs inside another (depth 1).
pub fn hooked(op: &str, reason: &str) -> String {
    format!(
        "1 {op} {reason}: Error: a microtask checkpoint needs an empty JS stack; \
         Error: FinalizationRegistry cleanup needs an empty JS stack; ok"
    )
}

/// Runs each script on, off and under GC stress. It terminates inside a job: the run ends
/// terminated with the same log and no hook call, the queue is dropped (the jobs behind it log
/// nothing), the embedder's next checkpoint runs (the marks are off), and a later rejection
/// gives the hook its line.
pub fn check_terminations(cases: &[(&str, &[&str])]) {
    for &(src, log) in cases {
        for (on, stress) in [(true, false), (false, false), (true, true)] {
            let got = run_tracked(src, on, stress);
            let at = format!("on {on} stress {stress}: {src}");
            assert!(matches!(got.result, Err((_, true))), "{at}: {got:?}");
            assert_eq!(got.hook, Vec::<String>::new(), "{at}");
            assert_eq!(got.log, log, "{at}");
            assert_eq!(got.after, Ok(()), "{at}: the embedder's checkpoint runs");
            assert_eq!(got.again, Ok(vec![hooked("reject", "z")]), "{at}");
        }
    }
}

// ---- the cost ----------------------------------------------------------------------------------

/// The bytes that the script `src` allocates with its checkpoint, with the human fast paths
/// `on`.
pub fn allocated(src: String, on: bool) -> u64 {
    guarded(GUARD, move || {
        let mut i = isolate(false, None);
        let before = i.gc_stats().allocated_bytes;
        i.with_cx_checkpoint(|cx| {
            cx.set_human_fast_paths(on);
            cx.run_script(compile(&src), "alloc.js").map(|_| ())
        })
        .expect("runs");
        let bytes = i.gc_stats().allocated_bytes - before;
        finish(i);
        bytes
    })
}

/// What a number of [`bytes_per`] can be over the bytes of the cells: the heap counts a whole
/// hole (a page of 256 KiB at most) when it takes it, and takes a new one after each collection.
/// Less than the smallest cell of a step, so one more cell shows.
pub const SLACK: u64 = 8;

/// The bytes of one step of the script `src`, whose `N` is the count of steps, with the fast
/// paths on and off: the difference between 100,000 and 50,000 steps, so the script's own cells
/// cancel out. It prints both. A test allows [`SLACK`] more than the bytes of the cells.
pub fn bytes_per(name: &str, src: &str) -> (u64, u64) {
    let per = |on| {
        let all = |n: &str| allocated(src.replace('N', n), on);
        (all("100000") - all("50000")) / 50_000
    };
    let (on, off) = (per(true), per(false));
    println!("BYTES {name}: {on} on, {off} with the fast paths off");
    (on, off)
}

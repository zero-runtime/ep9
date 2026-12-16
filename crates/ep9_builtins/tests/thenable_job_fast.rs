//! THENABLE-JOB-SHORTCUT (R35 B1): the Job of NewPromiseResolveThenableJob (§27.2.2.2) of a
//! native promise whose `then` is this realm's builtin `Promise.prototype.then`, while its
//! species chain is intact, adds one reaction with the promise to resolve as its capability:
//! no resolving functions and no call of `then` (`ep9_vm` `Cx::promise_resolve_thenable_job_in`
//! and its guard `thenable_job_shortcut`; FASTDIFF row `promise-thenable-job`). With the human
//! fast paths off, the job makes the functions and calls `then` (the spec steps). The lines of
//! each script are node v26.15.0's for the same script (`createRealm` = a node:vm context's
//! global); each runs with the fast paths on and off and under GC stress.
//!
//! Each run has its own time guard: a thread with a 256 MiB stack, and the test waits for its
//! answer at most 120 s (300 s for a GC stress run), then fails.

mod common;

use std::cell::{Cell, RefCell};
use std::sync::OnceLock;
use std::time::Duration;

use ep9_frontend::{CompileOptions, SourceOpts, Strictness};
use ep9_heap::HeapConfig;
use ep9_vm::{
    Args, BuiltinDef, BuiltinModule, BuiltinTable, CompileResult, Cx, IntrinsicId, Isolate,
    IsolateConfig, JsObject, JsResult, Local, PromiseRejectionOperation, PropDef, PropKey,
    PropValue, TerminateHandle,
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

/// A fresh isolate with the table, `log`, `createRealm` and `stop`, and the tracker hook
/// `tracker`. `stress`: a collection before every allocation, then the heap verifier.
fn isolate(stress: bool, tracker: Option<ep9_vm::PromiseRejectionTracker>) -> Isolate {
    isolate_in(&ep9_builtins::TABLE, stress, tracker)
}

/// [`isolate`] with the builtin table `table`.
fn isolate_in(
    table: &'static BuiltinTable,
    stress: bool,
    tracker: Option<ep9_vm::PromiseRejectionTracker>,
) -> Isolate {
    let mut i = Isolate::new(IsolateConfig {
        heap: HeapConfig {
            gc_stress: u32::from(stress),
            verify_after_gc: stress,
            ..HeapConfig::default()
        },
        builtins: Some(table),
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

/// The hits since the last call (the ep9_vm feature `fastdiff-hits` is on in this crate's
/// tests): (`promise-thenable-job`, `promise-then`).
fn hits() -> (u64, u64) {
    let h = ep9_vm::internals::take_fastdiff_hits();
    let of = |name: &str| h.iter().find(|(n, _)| *n == name).map_or(0, |(_, n)| *n);
    (of("promise-thenable-job"), of("promise-then"))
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
type Run = (Result<Vec<String>, String>, (u64, u64));

/// Runs `src` with the human fast paths `on`, then a microtask checkpoint, under its time
/// guard.
fn run(src: &'static str, on: bool, stress: bool) -> Run {
    run_in(&ep9_builtins::TABLE, src, on, stress)
}

/// [`run`] with the builtin table `table`.
fn run_in(table: &'static BuiltinTable, src: &'static str, on: bool, stress: bool) -> Run {
    guarded(if stress { GUARD_STRESS } else { GUARD }, move || {
        let mut i = isolate_in(table, stress, None);
        let _ = hits();
        let r = i.with_cx_checkpoint(|cx| {
            cx.set_human_fast_paths(on);
            cx.run_script(compile(src), "thenable.js").map(|_| ())
        });
        let h = hits();
        let out = take_log();
        finish(i);
        (r.map(|_| out).map_err(|e| e.message), h)
    })
}

fn lines(v: &[&str]) -> Result<Vec<String>, String> {
    Ok(v.iter().map(|s| s.to_string()).collect())
}

/// One case: (name, script, node's lines, `promise-thenable-job` hits, `promise-then` hits).
type Case = (
    &'static str,
    &'static str,
    &'static [&'static str],
    u64,
    u64,
);

/// Runs each case on, off and under GC stress, and checks the lines (node's) and the exact
/// hits of each run (0 with the fast paths off). It reports every wrong case, then fails.
fn check(cases: &[Case]) {
    check_in(&ep9_builtins::TABLE, cases);
}

/// [`check`] with the builtin table `table`.
fn check_in(table: &'static BuiltinTable, cases: &[Case]) {
    let mut bad = Vec::new();
    for &(name, src, want, b1, then) in cases {
        let want = lines(want);
        let (out, h) = run_in(table, src, true, false);
        if out != want || h != (b1, then) {
            bad.push(format!(
                "{name}: on {out:?} hits {h:?}; want {want:?} hits {:?}",
                (b1, then)
            ));
        }
        let (spec, h_off) = run_in(table, src, false, false);
        if spec != want || h_off != (0, 0) {
            bad.push(format!("{name}: off {spec:?} hits {h_off:?}"));
        }
        let (stressed, h_st) = run_in(table, src, true, true);
        if stressed != want || h_st != (b1, then) {
            bad.push(format!("{name}: GC stress {stressed:?} hits {h_st:?}"));
        }
    }
    assert!(bad.is_empty(), "{} wrong:\n{}", bad.len(), bad.join("\n"));
}

/// The job takes the shortcut (B1 hits) for a native promise and the builtin `then`: a handler
/// that returns a settled, a pending or a rejected promise, `new Promise` resolved with a
/// promise, an async function that returns one, an own `then` that is the builtin one, a
/// self-resolution through the job (the TypeError of this realm), a promise of another realm
/// that the job of this realm's `then` resolves with itself (the TypeError is of the realm of
/// `then`, not of the promise: R35 test idea (f) on the shortcut), a chain of 50. It takes the
/// spec steps (0 B1 hits) for each other case (R35 test ideas (a)-(e)): a counting wrapper as
/// `Promise.prototype.then` (its count is node's), an own `then`, a subclass promise (its
/// constructor runs as in node), `Promise.prototype.constructor` or `Promise[Symbol.species]`
/// made a getter after the resolve and before the job (one getter call, as in node), an
/// object that is not a promise. The `promise-then` hits are the `then` calls of the scripts
/// (with a wrapper, its inner calls): the shortcut calls no `then`.
#[test]
fn the_thenable_job_takes_the_shortcut_only_when_each_guard_holds() {
    let cases: &[Case] = &[
        (
            "a handler returns a settled native promise",
            r#"Promise.resolve(1).then(function (v) { log('a', v); return Promise.resolve(v + 1); }).then(function (v) { log('a', v); }); Promise.resolve().then(function () { log('t1'); }).then(function () { log('t2'); }).then(function () { log('t3'); }).then(function () { log('t4'); });"#,
            &["a 1", "t1", "t2", "t3", "a 2", "t4"],
            1,
            6,
        ),
        (
            "a handler returns a pending promise resolved later",
            r#"var res; var pend = new Promise(function (r) { res = r; }); Promise.resolve().then(function () { log('b0'); return pend; }).then(function (v) { log('b', v); }); Promise.resolve().then(function () { log('t1'); }).then(function () { log('t2'); res('late'); }).then(function () { log('t3'); }).then(function () { log('t4'); }).then(function () { log('t5'); });"#,
            &["b0", "t1", "t2", "t3", "b late", "t4", "t5"],
            1,
            7,
        ),
        (
            "a handler returns a rejected promise",
            r#"Promise.resolve().then(function () { return Promise.reject('no'); }).then(function () { log('not run'); }, function (e) { log('c', e); }); Promise.resolve().then(function () { log('t1'); }).then(function () { log('t2'); }).then(function () { log('t3'); }).then(function () { log('t4'); });"#,
            &["t1", "t2", "t3", "c no", "t4"],
            1,
            6,
        ),
        (
            "new Promise resolved with a promise",
            r#"var p = Promise.resolve('d'); new Promise(function (r) { r(p); }).then(function (v) { log('d', v); }); Promise.resolve().then(function () { log('t1'); }).then(function () { log('t2'); }).then(function () { log('t3'); }).then(function () { log('t4'); });"#,
            &["t1", "t2", "d d", "t3", "t4"],
            1,
            5,
        ),
        (
            "an async function returns a promise",
            r#"async function f() { return Promise.resolve('e'); } f().then(function (v) { log('e', v); }); Promise.resolve().then(function () { log('t1'); }).then(function () { log('t2'); }).then(function () { log('t3'); }).then(function () { log('t4'); });"#,
            &["t1", "t2", "e e", "t3", "t4"],
            1,
            5,
        ),
        (
            "an own then that is the builtin then",
            r#"var p = Promise.resolve('g'); p.then = Promise.prototype.then; new Promise(function (r) { r(p); }).then(function (v) { log('g', v); }); Promise.resolve().then(function () { log('t1'); }).then(function () { log('t2'); }).then(function () { log('t3'); }).then(function () { log('t4'); });"#,
            &["t1", "t2", "g g", "t3", "t4"],
            1,
            5,
        ),
        (
            "a self-resolution through the job",
            r#"var res; var p2 = new Promise(function (r) { res = r; }); var d = Promise.resolve().then(function () { return p2; }); d.then = undefined; res(d); delete d.then; d.then(null, function (e) { log(e.name, e.message, e instanceof TypeError); });"#,
            &["TypeError Chaining cycle detected for promise #<Promise> true"],
            1,
            2,
        ),
        (
            "a promise of another realm resolved through the then of this realm",
            r#"var other = createRealm(); var res; var p1 = new Promise(function (r) { res = r; }); var d = new other.Promise(function (r) { r(p1); }); d.then = undefined; res(d); delete d.then; d.then(null, function (e) { log(e.name, e instanceof TypeError, e instanceof other.TypeError); });"#,
            &["TypeError true false"],
            1,
            0,
        ),
        (
            "a chain of 50 handlers that return promises",
            r#"var d = Promise.resolve(0); for (var i = 0; i < 50; i++) d = d.then(function (v) { return Promise.resolve(v + 1); }); d.then(function (v) { log('chain', v); });"#,
            &["chain 50"],
            50,
            51,
        ),
        (
            "Promise.prototype.then replaced by a counting wrapper",
            r#"var calls = 0, saved = Promise.prototype.then; Promise.prototype.then = function (f, r) { calls++; return saved.call(this, f, r); }; Promise.resolve(1).then(function (v) { return Promise.resolve(v + 1); }).then(function (v) { log('h', v, calls); });"#,
            &["h 2 3"],
            0,
            3,
        ),
        (
            "an own then on the promise",
            r#"var p = Promise.resolve('i'); p.then = function (f, r) { log('own then'); return Promise.prototype.then.call(this, f, r); }; new Promise(function (r) { r(p); }).then(function (v) { log('i', v); });"#,
            &["own then", "i i"],
            0,
            2,
        ),
        (
            "a subclass promise as the thenable",
            r#"class Sub extends Promise { constructor(ex) { log('Sub'); super(ex); } } var s = Sub.resolve('j'); new Promise(function (r) { r(s); }).then(function (v) { log('j', v); });"#,
            &["Sub", "Sub", "j j"],
            0,
            1,
        ),
        (
            "Promise.prototype.constructor made a getter before the job",
            r#"var gets = 0, p = Promise.resolve('k'); new Promise(function (r) { r(p); }).then(function (v) { log('k', v, gets); }); Object.defineProperty(Promise.prototype, 'constructor', { get: function () { gets++; return Promise; }, configurable: true });"#,
            &["k k 1"],
            0,
            1,
        ),
        (
            "Promise[Symbol.species] made a getter before the job",
            r#"var sp = 0, p = Promise.resolve('l'); new Promise(function (r) { r(p); }).then(function (v) { log('l', v, sp); }); Object.defineProperty(Promise, Symbol.species, { get: function () { sp++; return Promise; }, configurable: true });"#,
            &["l l 1"],
            0,
            1,
        ),
        (
            "a plain object thenable",
            r#"new Promise(function (r) { r({ then: function (f) { log('obj then'); f('m'); } }); }).then(function (v) { log('m', v); });"#,
            &["obj then", "m m"],
            0,
            1,
        ),
    ];
    check(cases);
}

/// A `then` of another realm runs the job in that realm, where no builtin is the first realm's
/// `then` (`builtins::existing_function`): the spec steps run (0 B1 hits). Also a promise of
/// another realm whose own `then` is this realm's (its species check fails). A
/// self-resolution through a `then` of another realm gives the TypeError of that realm (the
/// realm of its resolving functions), as node does and as the run with the fast paths off
/// does (R35 test idea (f)).
#[test]
fn a_cross_realm_thenable_takes_the_spec_steps() {
    let cases: &[Case] = &[
        (
            "a promise of another realm as the thenable",
            r#"var other = createRealm(); var op = other.Promise.resolve('r1'); Promise.resolve().then(function () { return op; }).then(function (v) { log('r1', v); }); Promise.resolve().then(function () { log('t1'); }).then(function () { log('t2'); }).then(function () { log('t3'); }).then(function () { log('t4'); });"#,
            &["t1", "t2", "t3", "r1 r1", "t4"],
            0,
            6,
        ),
        (
            "a promise with an own then of another realm",
            r#"var other = createRealm(); var p = Promise.resolve('r2'); p.then = other.Promise.prototype.then; new Promise(function (r) { r(p); }).then(function (v) { log('r2', v); });"#,
            &["r2 r2"],
            0,
            1,
        ),
        (
            "a promise of another realm with the then of this realm",
            r#"var other = createRealm(); var op = other.Promise.resolve('r3'); op.then = Promise.prototype.then; new Promise(function (r) { r(op); }).then(function (v) { log('r3', v); });"#,
            &["r3 r3"],
            0,
            1,
        ),
        (
            "a self-resolution through a then of another realm",
            r#"var other = createRealm(); var res; var op = new other.Promise(function (r) { res = r; }); var d = Promise.resolve().then(function () { return op; }); d.then = undefined; res(d); delete d.then; d.then(null, function (e) { log(e.name, e instanceof TypeError, e instanceof other.TypeError); });"#,
            &["TypeError false true"],
            0,
            2,
        ),
    ];
    check(cases);
}

// ---- an embedder table with its own function at the id of the stock `then` ------------------

/// `hostThen(f)`: an embedder's host function that calls `f(2)` at once and gives undefined.
fn host_then<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    cx.call(args.get(0), Local::undefined(), &[Local::int32(2)])?;
    Ok(Local::undefined())
}

/// An embedder table made of public items only: `ep9_builtins::TABLE` with its promise module
/// changed. Definition 10 (the id 10.10 of the stock `then`) is [`host_then`], installed as the
/// global `hostThen`; the stock `then` is appended as definition 16 and installed as
/// `Promise.prototype.then`. %Promise% (10.0) and the `Promise[Symbol.species]` getter (10.9)
/// stay the stock ones. Built once per process.
fn host_then_table() -> &'static BuiltinTable {
    static TABLE: OnceLock<BuiltinTable> = OnceLock::new();
    TABLE.get_or_init(|| {
        use ep9_builtins::promise;
        let mut defs = promise::DEFS.to_vec();
        let stock_then = defs[10];
        defs[10] = BuiltinDef::method("hostThen", 1, host_then);
        defs.push(stock_then);
        let mut props = promise::PROPS.to_vec();
        for op in &mut props {
            let mut list = op.props.to_vec();
            for p in &mut list {
                if op.target == IntrinsicId::PromisePrototype && p.key == PropKey::Str("then") {
                    p.value = PropValue::Builtin(16);
                }
            }
            if op.target == IntrinsicId::GlobalObject {
                list.push(PropDef::method(PropKey::Str("hostThen"), 10));
            }
            op.props = Box::leak(list.into_boxed_slice());
        }
        let module = BuiltinModule {
            defs: Box::leak(defs.into_boxed_slice()),
            props: Box::leak(props.into_boxed_slice()),
            ..promise::MODULE
        };
        let modules: Vec<BuiltinModule> = ep9_builtins::MODULES
            .iter()
            .map(|m| {
                if m.block == promise::BLOCK {
                    module
                } else {
                    *m
                }
            })
            .collect();
        BuiltinTable::new("host-then", Box::leak(modules.into_boxed_slice()))
    })
}

/// An embedder table ([`host_then_table`]) puts its own function `hostThen` at the id 10.10 of
/// the stock `then`, and the stock `then` at 10.16 as `Promise.prototype.then` (Codex finding
/// on B1: the guard took `then` and the species getter by the fixed ids 10.10 and 10.9). A
/// promise whose own `then` is `hostThen` takes the spec steps: the job calls `hostThen`, which
/// resolves with 2 at once, so `x 2` comes before `t2` (node: `hostThen` as a plain function
/// with the same steps). The shortcut would settle with the promise's own value 1, one job
/// later. The stock `then` at 10.16 takes the shortcut (1 B1 hit): the guard reads the 2 ids
/// from what the table installs, not fixed ids.
#[test]
fn an_embedder_function_at_the_id_of_the_stock_then_takes_the_spec_steps() {
    let cases: &[Case] = &[
        (
            "an embedder function at the id 10.10 as an own then",
            r#"var p = Promise.resolve(1); p.then = hostThen; new Promise(function (r) { r(p); }).then(function (v) { log('x', v); }); Promise.resolve().then(function () { log('t1'); }).then(function () { log('t2'); }).then(function () { log('t3'); });"#,
            &["t1", "x 2", "t2", "t3"],
            0,
            4,
        ),
        (
            "the stock then at the id 10.16 takes the shortcut",
            r#"var p = Promise.resolve('n'); new Promise(function (r) { r(p); }).then(function (v) { log('n', v); }); Promise.resolve().then(function () { log('t1'); }).then(function () { log('t2'); }).then(function () { log('t3'); }).then(function () { log('t4'); });"#,
            &["t1", "t2", "n n", "t3", "t4"],
            1,
            5,
        ),
    ];
    check_in(host_then_table(), cases);
}

// ---- a tracker hook that runs a checkpoint while the job adds its reaction -------------------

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
    /// The result of the embedder's checkpoint after the run, then of a second script (a
    /// promise resolved with a rejected promise: the shortcut adds the reaction) with its
    /// hook lines.
    after: Result<(), String>,
    again: Result<Vec<String>, String>,
}

/// Runs `src` on an isolate with the hook `checkpoint_tracker` and the human fast paths `on`,
/// then a microtask checkpoint; then the embedder's checkpoint and a second script on the
/// same isolate, under the time guard. With the `promise-thenable-job` hits of `src`.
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
        let (b1, _) = hits();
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
                let src = "var z = Promise.reject('z'); new Promise(function (r) { r(z); });";
                cx.run_script(compile(src), "again.js").map(|_| ())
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
        (tracked, b1)
    })
}

/// The hook lines of a rejected promise `r` with no handler that resolves a new promise `P`
/// (R35 test idea (g)): "reject" of `r` (JS on the stack), "handle" of `r` when the job adds
/// its reaction, "reject" of `P` when the reaction job settles it. Each hook gets the
/// checkpoint's Error.
fn reject_handle_reject(reason: &str) -> Vec<String> {
    let err = "Error: a microtask checkpoint needs an empty JS stack; \
               Error: FinalizationRegistry cleanup needs an empty JS stack; ok";
    ["reject", "handle", "reject"]
        .map(|op| format!("1 {op} {reason}: {err}"))
        .to_vec()
}

/// A promise resolved with a rejected promise that has no handler: the tracker gets "reject"
/// (the rejected promise), then "handle" (the job adds its reaction), then "reject" (the new
/// promise), on both paths and under GC stress. In the spec steps "handle" runs in the host
/// frame of `then`, and the hook's checkpoint gets the Error; on the shortcut the mark
/// `settling_derived` stands for that frame, so the hook gets the same Error (no checkpoint
/// runs inside another: depth 1 at every line), and the FinalizationRegistry cleanup its
/// Error, and a module run its result. The embedder's checkpoint after the run runs (the mark
/// is back to false), and a second script gives the same 3 lines.
#[test]
fn a_rejected_thenable_with_no_handler_tracks_reject_then_handle() {
    let src = "var r = Promise.reject('a'); new Promise(function (res) { res(r); }); log('sync');";
    let want = Tracked {
        result: Ok(()),
        hook: reject_handle_reject("a"),
        log: ["module body", "sync"].map(String::from).to_vec(),
        unhandled: vec!["a".to_string()],
        after: Ok(()),
        again: Ok(reject_handle_reject("z")),
    };
    let (fast, hits) = run_tracked(src, true, false);
    assert_eq!(fast, want, "the fast path");
    assert_eq!(hits, 1, "the job takes the shortcut");
    let (spec, spec_hits) = run_tracked(src, false, false);
    assert_eq!(spec, want, "the spec steps (fast paths off)");
    assert_eq!(spec_hits, 0);
    assert_eq!(run_tracked(src, true, true).0, want, "GC stress");
}

/// A handler in a chain of handlers that return promises (each a shortcut job) terminates:
/// the run ends terminated with the same log on both paths, the job queue is cleared, the
/// embedder's next checkpoint runs (no mark is left set), and a later shortcut job gives the
/// hook lines of the test above.
#[test]
fn a_termination_in_a_thenable_chain_clears_the_queue() {
    let src = "function step(v) { log('step', v); if (v === 3) { stop(); for (;;) {} } return Promise.resolve(v + 1); } \
               Promise.resolve(0).then(step).then(step).then(step).then(step).then(step); log('sync');";
    for on in [true, false] {
        let (got, hits) = run_tracked(src, on, false);
        assert!(matches!(got.result, Err((_, true))), "{got:?}");
        assert_eq!(got.hook, Vec::<String>::new());
        assert_eq!(got.log, ["sync", "step 0", "step 1", "step 2", "step 3"]);
        assert_eq!(got.after, Ok(()), "on {on}: the embedder's checkpoint runs");
        assert_eq!(got.again, Ok(reject_handle_reject("z")), "on {on}");
        // The jobs of the promises that step 0, 1 and 2 return.
        assert_eq!(hits, if on { 3 } else { 0 });
    }
}

// ---- allocation per thenable job -------------------------------------------------------------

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

/// A thenable job on the shortcut allocates at least 450 bytes less than the spec steps. The
/// run with the fast paths off turns PROMISE-SPECIES-FAST off too, so its `then` also makes
/// the capability of d'. Off minus on (D, the sizes of `area-b-promise-async.md` 2.2): the
/// resolving record and 2 closures of `promise` (72 + 144 B), the promise d' of `then` (96 B)
/// and the record and 2 closures of its capability (72 + 144 B), 528 B. A shortcut that still
/// made the resolving functions would save 312 B, and no shortcut (PROMISE-SPECIES-FAST alone)
/// 216 B: each fails the bound. Measured as the difference between 20,000 and 10,000 jobs of
/// the same loop, so the script's own cells cancel out; the test prints both values.
#[test]
fn a_thenable_job_on_the_fast_path_allocates_less() {
    let ten = "var p = Promise.resolve(1); for (var i = 0; i < 10000; i++) new Promise(function (r) { r(p); });";
    let twenty = "var p = Promise.resolve(1); for (var i = 0; i < 20000; i++) new Promise(function (r) { r(p); });";
    let per_job = |on| (allocated(twenty, on) - allocated(ten, on)) / 10_000;
    let fast = per_job(true);
    let spec = per_job(false);
    println!("bytes per thenable job: {spec} with the fast paths off, {fast} on");
    assert!(
        spec >= fast + 450,
        "{spec} bytes per job with the fast paths off, {fast} on"
    );
}

// ---- a long chain ------------------------------------------------------------------------------

/// 10,000 handlers that each return `Promise.resolve(i)`: each settle takes a shortcut job, the
/// last handler gets the last value, and the heap verifies; the same with the fast paths off.
/// Under GC stress (a collection at each allocation, the verifier after each) a chain of 500:
/// the live chain grows with its length, so the stress run of 10,000 would take too long.
#[test]
fn a_long_thenable_chain_runs_and_the_heap_verifies() {
    const LONG: &str = "var d = Promise.resolve(0); for (var i = 0; i < 10000; i++) d = d.then(function (v) { return Promise.resolve(v + 1); }); d.then(function (v) { log('last', v); });";
    const SHORT: &str = "var d = Promise.resolve(0); for (var i = 0; i < 500; i++) d = d.then(function (v) { return Promise.resolve(v + 1); }); d.then(function (v) { log('last', v); });";
    let (out, (b1, _)) = run(LONG, true, false);
    assert_eq!(out, lines(&["last 10000"]));
    assert_eq!(b1, 10_000);
    let (spec, (b1_off, _)) = run(LONG, false, false);
    assert_eq!(spec, out, "the spec steps");
    assert_eq!(b1_off, 0);
    let (stressed, (b1_st, _)) = run(SHORT, true, true);
    assert_eq!(stressed, lines(&["last 500"]), "GC stress");
    assert_eq!(b1_st, 500);
}

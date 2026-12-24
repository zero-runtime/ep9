//! PROMISE-RESOLVE-FAST (R35 B2): PromiseResolve (§27.2.4.7.1) skips the `constructor` Get of
//! step 1.a for a plain native promise, and PromiseResolve and Promise.reject (§27.2.4.6) of
//! the current realm's %Promise% make a new promise and settle it in place, with no
//! capability (`ep9_vm` `Cx::promise_resolve`, `Cx::promise_reject`; FASTDIFF row
//! `promise-resolve`). With the human fast paths off, both make the capability and call its
//! function (the spec steps). The lines of each script are node v26.15.0's for the same
//! script (`createRealm` = a node:vm context's global); each runs with the fast paths on and
//! off and under GC stress.
//!
//! Each run has its own time guard: a thread with a 256 MiB stack, and the test waits for its
//! answer at most 120 s (300 s for a GC stress run), then fails.

mod common;

use std::cell::{Cell, RefCell};
use std::time::Duration;

use ep9_frontend::{CompileOptions, SourceOpts, Strictness};
use ep9_heap::HeapConfig;
use ep9_vm::{
    Args, CompileResult, Cx, IntrinsicId, Isolate, IsolateConfig, JsObject, JsResult, Local,
    PromiseRejectionOperation, TerminateHandle,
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
    let mut i = Isolate::new(IsolateConfig {
        heap: HeapConfig {
            gc_stress: u32::from(stress),
            verify_after_gc: stress,
            ..HeapConfig::default()
        },
        builtins: Some(&ep9_builtins::TABLE),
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

/// The `promise-resolve` hits since the last call (the ep9_vm feature `fastdiff-hits` is on
/// in this crate's tests).
fn hits() -> u64 {
    ep9_vm::internals::take_fastdiff_hits()
        .into_iter()
        .find(|(n, _)| *n == "promise-resolve")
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

/// Runs `src` with the human fast paths `on`, then a microtask checkpoint, under its time
/// guard.
fn run(src: &'static str, on: bool, stress: bool) -> Run {
    guarded(if stress { GUARD_STRESS } else { GUARD }, move || {
        let mut i = isolate(stress, None);
        let _ = hits();
        let r = i.with_cx_checkpoint(|cx| {
            cx.set_human_fast_paths(on);
            cx.run_script(compile(src), "resolve.js").map(|_| ())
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

/// One case: (name, script, node's lines, `promise-resolve` hits).
type Case = (&'static str, &'static str, &'static [&'static str], u64);

/// Runs each case on, off and under GC stress, and checks the lines (node's) and the exact
/// hits of each run (0 with the fast paths off). It reports every wrong case, then fails.
fn check(cases: &[Case]) {
    let mut bad = Vec::new();
    for &(name, src, want, hits) in cases {
        let want = lines(want);
        let (out, h) = run(src, true, false);
        if out != want || h != hits {
            bad.push(format!(
                "{name}: on {out:?} hits {h}; want {want:?} hits {hits}"
            ));
        }
        let (spec, h_off) = run(src, false, false);
        if spec != want || h_off != 0 {
            bad.push(format!("{name}: off {spec:?} hits {h_off}"));
        }
        let (stressed, h_st) = run(src, true, true);
        if stressed != want || h_st != hits {
            bad.push(format!("{name}: GC stress {stressed:?} hits {h_st}"));
        }
    }
    assert!(bad.is_empty(), "{} wrong:\n{}", bad.len(), bad.join("\n"));
}

/// PromiseResolve takes the fast steps (hits) for a promise of %Promise.prototype% with no own
/// `constructor` (step 1.a: no Get) and for C = the current realm's %Promise% (steps 2-4: no
/// capability): `Promise.resolve` of a promise (the same object), of a value, of a thenable
/// (its `then` in a job, at node's place), of a thenable whose `then` getter throws (a
/// rejection); `await` of a promise, a value and a thenable; `finally`; `Promise.try` (its
/// value step; a throw makes a capability, as before); `other.Promise.resolve` in that realm
/// (the fast steps are not first-realm only). It takes the spec steps for each other case: a
/// subclass `P` (its constructor runs as in node; a plain promise still skips its Get), an
/// own `constructor` getter (called once), `Promise.prototype.constructor` a getter (called
/// once per call) or another value (a new promise), `Promise.resolve.call(other.Promise, x)`,
/// a promise of another realm (its `constructor` Get).
#[test]
fn promise_resolve_skips_the_constructor_get_and_the_capability_only_when_each_guard_holds() {
    let cases: &[Case] = &[
        (
            "Promise.resolve of a native promise gives it back",
            r#"var p = Promise.resolve(1); log(Promise.resolve(p) === p);"#,
            &["true"],
            2,
        ),
        (
            "Promise.resolve of a value and of undefined",
            r#"Promise.resolve(1).then(function (v) { log('v', v); }); Promise.resolve().then(function (v) { log('u', v); });"#,
            &["v 1", "u undefined"],
            2,
        ),
        (
            "Promise.resolve of a thenable: its then in a job",
            r#"Promise.resolve({ then: function (r) { log('then'); r('t'); } }).then(function (v) { log('t', v); }); Promise.resolve().then(function () { log('t1'); }).then(function () { log('t2'); }).then(function () { log('t3'); }); log('sync');"#,
            &["sync", "then", "t1", "t t", "t2", "t3"],
            2,
        ),
        (
            "Promise.resolve of a thenable whose then getter throws",
            r#"var t = {}; Object.defineProperty(t, 'then', { get: function () { log('get'); throw 'bad'; } }); Promise.resolve(t).then(null, function (e) { log('rejected', e); }); log('sync');"#,
            &["get", "sync", "rejected bad"],
            1,
        ),
        (
            "await of a promise, a value and a thenable",
            r#"async function f() { log('a', await Promise.resolve(1)); log('b', await 2); log('c', await { then: function (r) { r(3); } }); } f(); Promise.resolve().then(function () { log('t1'); }).then(function () { log('t2'); }).then(function () { log('t3'); }).then(function () { log('t4'); }).then(function () { log('t5'); }); log('sync');"#,
            &["sync", "a 1", "t1", "b 2", "t2", "t3", "c 3", "t4", "t5"],
            5,
        ),
        (
            "finally after a fulfil and a reject",
            r#"Promise.resolve(1).finally(function () { log('fin'); }).then(function (v) { log('fv', v); }); Promise.reject(2).finally(function () { log('fin2'); }).then(null, function (e) { log('fe', e); });"#,
            &["fin", "fin2", "fv 1", "fe 2"],
            // Promise.resolve(1), Promise.reject(2), and the PromiseResolve of the callback's
            // result for the rejected receiver. The fulfilled one makes no inner promise
            // (PROMISE-FINALLY-FAST).
            3,
        ),
        (
            "Promise.try with a value and a throw",
            r#"Promise.try(function () { return 5; }).then(function (v) { log('try', v); }); Promise.try(function () { throw 'x'; }).then(null, function (e) { log('caught', e); });"#,
            &["try 5", "caught x"],
            1,
        ),
        (
            "a subclass: P.resolve of a promise and of a value",
            r#"class P extends Promise { constructor(ex) { log('P'); super(ex); } } var p = Promise.resolve(1); var a = P.resolve(p); var b = P.resolve(5); log(a !== p, a instanceof P, b instanceof P); var q = P.resolve(1); log(P.resolve(q) === q);"#,
            &["P", "P", "true true true", "P", "true"],
            2,
        ),
        (
            "an own constructor getter on the promise: one call",
            r#"var p = Promise.resolve(1), gets = 0; Object.defineProperty(p, 'constructor', { get: function () { gets++; return Promise; } }); log(Promise.resolve(p) === p, gets);"#,
            &["true 1"],
            1,
        ),
        (
            "Promise.prototype.constructor a getter: one call per resolve",
            r#"var gets = 0; var p = Promise.resolve(1); Object.defineProperty(Promise.prototype, 'constructor', { get: function () { gets++; return Promise; }, configurable: true }); log(Promise.resolve(p) === p, Promise.resolve(p) === p, gets);"#,
            &["true true 2"],
            1,
        ),
        (
            "Promise.prototype.constructor another value: a new promise",
            r#"var p = Promise.resolve(1); Object.defineProperty(Promise.prototype, 'constructor', { value: Object, writable: true, configurable: true }); var r = Promise.resolve(p); log(r !== p); r.then(function (v) { log('r', v); });"#,
            &["true", "r 1"],
            2,
        ),
        (
            "Promise.resolve with another realm's Promise or promise",
            r#"var other = createRealm(); var op = other.Promise.resolve(1); var a = Promise.resolve(op); log(a !== op, a instanceof Promise); var b = Promise.resolve.call(other.Promise, 2); log(b instanceof other.Promise, b instanceof Promise); log(other.Promise.resolve(op) === op);"#,
            &["true true", "true false", "true"],
            3,
        ),
    ];
    check(cases);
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

/// The hook line of a rejection of `reason`: the checkpoint and the cleanup give their Error.
fn rejected(reason: &str) -> String {
    format!(
        "1 reject {reason}: Error: a microtask checkpoint needs an empty JS stack; \
         Error: FinalizationRegistry cleanup needs an empty JS stack; ok"
    )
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

/// Promise.reject of %Promise% makes a new promise and rejects it in place (a hit); of a
/// subclass, of another realm's %Promise% (from this realm) and of a value that is not a
/// constructor (a TypeError) it takes the spec steps; `other.Promise.reject` in that realm
/// takes the fast steps. A rejection with no handler gives the tracker "reject" once, with the
/// checkpoint's Error, in the same order on both paths and under GC stress, and its reason in
/// the unhandled list.
#[test]
fn promise_reject_of_promise_makes_no_capability() {
    let cases: &[Case] = &[
        (
            "Promise.reject of Promise",
            r#"Promise.reject('r1').then(null, function (e) { log('c1', e); }); log('sync');"#,
            &["sync", "c1 r1"],
            1,
        ),
        (
            "Promise.reject of a subclass",
            r#"class P extends Promise { constructor(ex) { log('P'); super(ex); } } var q = Promise.reject.call(P, 'r2'); log(q instanceof P); q.then(null, function (e) { log('c2', e); });"#,
            &["P", "true", "P", "c2 r2"],
            0,
        ),
        (
            "Promise.reject of a value that is not a constructor",
            r#"try { Promise.reject.call(1, 'x'); } catch (e) { log(e.name, e instanceof TypeError); } try { Promise.reject.call(undefined, 'x'); } catch (e) { log(e.name); }"#,
            &["TypeError true", "TypeError"],
            0,
        ),
        (
            "Promise.reject of another realm's Promise",
            r#"var other = createRealm(); var a = Promise.reject.call(other.Promise, 'o'); log(a instanceof other.Promise); var b = other.Promise.reject('p'); log(b instanceof other.Promise); a.then(null, function (e) { log('a', e); }); b.then(null, function (e) { log('b', e); });"#,
            &["true", "true", "a o", "b p"],
            1,
        ),
    ];
    check(cases);
    let src = "Promise.reject('a'); log('sync'); Promise.reject('b').then(null, function () {});";
    let want = Tracked {
        result: Ok(()),
        hook: vec![
            rejected("a"),
            rejected("b"),
            "1 handle b: Error: a microtask checkpoint needs an empty JS stack; \
             Error: FinalizationRegistry cleanup needs an empty JS stack; ok"
                .to_string(),
        ],
        log: ["module body", "sync"].map(String::from).to_vec(),
        unhandled: vec!["a".to_string()],
        after: Ok(()),
        again: Ok(vec![rejected("z")]),
    };
    let (fast, hits) = run_tracked(src, true, false);
    assert_eq!(fast, want, "the fast path");
    assert_eq!(hits, 2);
    let (spec, spec_hits) = run_tracked(src, false, false);
    assert_eq!(spec, want, "the spec steps (fast paths off)");
    assert_eq!(spec_hits, 0);
    assert_eq!(run_tracked(src, true, true).0, want, "GC stress");
}

/// What the embedder calls of the test below gave.
#[derive(Debug, PartialEq)]
struct Embedded {
    /// The lines of `checkpoint_tracker`.
    hook: Vec<String>,
    /// The state and result of each promise (or the uncaught exception).
    states: Result<Vec<String>, String>,
    /// The result of the embedder's checkpoint after the calls.
    after: Result<(), String>,
}

/// Calls `Cx::promise_resolve(%Promise%, t)` (a thenable whose `then` getter throws `bad`) and
/// `Cx::promise_reject(%Promise%, why)` from `Isolate::with_cx`, with no JS frame, with the
/// human fast paths `on`, on an isolate with the hook `checkpoint_tracker`, under the time
/// guard. With the hits of the 2 calls.
fn embedder_calls(on: bool, stress: bool) -> (Embedded, u64) {
    guarded(if stress { GUARD_STRESS } else { GUARD }, move || {
        let mut i = isolate(stress, Some(checkpoint_tracker));
        TRACKED.with(|t| t.borrow_mut().clear());
        let setup = "var t = {}; Object.defineProperty(t, 'then', { get: function () { throw 'bad'; } }); var why = 'r';";
        i.with_cx_checkpoint(|cx| cx.run_script(compile(setup), "setup.js").map(|_| ()))
            .expect("the setup runs");
        let _ = hits();
        let states = i
            .with_cx(|cx| {
                cx.set_human_fast_paths(on);
                let c = cx.intrinsic(IntrinsicId::Promise);
                let t = cx.global_binding("t")?.expect("t");
                let why = cx.global_binding("why")?.expect("why");
                let a = cx.promise_resolve(c, t)?;
                let b = cx.promise_reject(c, why)?;
                let mut out = Vec::new();
                for p in [a, b] {
                    let state = cx.promise_state(p)?;
                    let result = cx.promise_result(p)?;
                    out.push(format!("{state:?} {}", cx.to_rust_string(result)?));
                }
                Ok(out)
            })
            .map_err(|e| e.message);
        let h = hits();
        let hook = TRACKED.with(|t| core::mem::take(&mut *t.borrow_mut()));
        let after = i.perform_microtask_checkpoint().map_err(|e| e.message);
        assert_eq!(TRACKER_DEPTH.with(Cell::get), 0);
        finish(i);
        (
            Embedded {
                hook,
                states,
                after,
            },
            h,
        )
    })
}

/// An embedder calls `Cx::promise_resolve` and `Cx::promise_reject` of %Promise% with no JS
/// frame, and each rejects its new promise (a `then` getter that throws; the reason). In the
/// spec steps the rejection runs in the host frame of the capability's function, so a
/// tracker hook that runs a checkpoint gets the Error; on the fast steps the mark
/// `settling_derived` stands for that frame, so the hook gets the same Error (depth 1: no
/// checkpoint inside another), on both paths and under GC stress. The embedder's checkpoint
/// after the calls runs (the mark is back to false).
#[test]
fn an_embedder_call_with_no_frame_keeps_the_checkpoint_error() {
    let want = Embedded {
        hook: vec![rejected("bad"), rejected("r")],
        states: Ok(vec!["Rejected bad".to_string(), "Rejected r".to_string()]),
        after: Ok(()),
    };
    for (on, stress) in [(true, false), (false, false), (true, true)] {
        let (got, hits) = embedder_calls(on, stress);
        assert_eq!(got, want, "on {on}, GC stress {stress}");
        assert_eq!(hits, if on { 2 } else { 0 }, "on {on}, GC stress {stress}");
    }
}

/// A `then` getter of `x` in `Promise.resolve(x)` terminates inside the fast steps: the run
/// ends terminated with the same log on both paths, the mark is back to false (the
/// embedder's next checkpoint runs), and a later rejection gives the hook its line.
#[test]
fn a_termination_in_a_then_getter_restores_the_mark() {
    let src = "var t = {}; Object.defineProperty(t, 'then', { get: function () { log('get'); stop(); for (;;) {} } }); \
               log('sync'); Promise.resolve(t); log('not reached');";
    for on in [true, false] {
        let (got, hits) = run_tracked(src, on, false);
        assert!(matches!(got.result, Err((_, true))), "{got:?}");
        assert_eq!(got.hook, Vec::<String>::new());
        assert_eq!(got.log, ["sync", "get"]);
        assert_eq!(got.after, Ok(()), "on {on}: the embedder's checkpoint runs");
        assert_eq!(got.again, Ok(vec![rejected("z")]), "on {on}");
        assert_eq!(hits, u64::from(on));
    }
}

/// `Promise.resolve(1)` runs in a `then` getter of the value that a handler returns, so it
/// runs inside the settle of the promise of `then` (`settle_derived`, PROMISE-SPECIES-FAST),
/// where the mark `settling_derived` is already on: the fast steps put the mark back to on,
/// not off. Then the getter throws, the settle rejects that promise (no handler), and the
/// tracker hook "reject" still gets the checkpoint's Error, as in the spec steps (the host
/// frame of the resolving function). Fast steps that set the mark off would let that
/// checkpoint run ("ok"). The same on both paths and under GC stress. node v26.15.0 logs
/// "get" and reports `bad` as an unhandled rejection.
#[test]
fn promise_resolve_inside_a_derived_settle_keeps_the_mark() {
    let src = "Promise.resolve().then(function () { var x = {}; Object.defineProperty(x, 'then', { get: function () { log('get'); Promise.resolve(1); throw 'bad'; } }); return x; });";
    let want = Tracked {
        result: Ok(()),
        hook: vec![rejected("bad")],
        log: ["get", "module body"].map(String::from).to_vec(),
        unhandled: vec!["bad".to_string()],
        after: Ok(()),
        again: Ok(vec![rejected("z")]),
    };
    let (fast, hits) = run_tracked(src, true, false);
    assert_eq!(fast, want, "the fast path");
    assert_eq!(hits, 2, "Promise.resolve() and Promise.resolve(1)");
    let (spec, spec_hits) = run_tracked(src, false, false);
    assert_eq!(spec, want, "the spec steps (fast paths off)");
    assert_eq!(spec_hits, 0);
    assert_eq!(run_tracked(src, true, true).0, want, "GC stress");
}

// ---- allocation per Promise.resolve ----------------------------------------------------------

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

/// `Promise.resolve(i)` on the fast steps allocates at least 140 bytes less than the spec
/// steps: not the 2 resolving functions of the capability (144 B; they share a flag of the promise, so
/// they have no record). Measured as the difference between 20,000 and 10,000 calls of the same loop,
/// so the script's own cells cancel out.
#[test]
fn promise_resolve_of_a_value_allocates_less() {
    let ten = "for (var i = 0; i < 10000; i++) Promise.resolve(i);";
    let twenty = "for (var i = 0; i < 20000; i++) Promise.resolve(i);";
    let per_call = |on| (allocated(twenty, on) - allocated(ten, on)) / 10_000;
    let fast = per_call(true);
    let spec = per_call(false);
    assert!(
        spec >= fast + 140,
        "{spec} bytes per call with the fast paths off, {fast} on"
    );
}

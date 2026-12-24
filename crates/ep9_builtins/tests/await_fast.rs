//! ASYNC-AWAIT-FAST: an `await` makes no closures. With the human fast paths on, Await
//! (§6.2.3.1) puts the async function or async generator object in the reaction in place of
//! its two closures (or, for a settled promise, in an AWAIT job with no reaction record), and
//! the job resumes it (`ep9_vm` `Cx::perform_await`, `Cx::await_job`, `Cx::resume_await`;
//! FASTDIFF row `await-resume`). With them off, Await makes the closures (the spec steps). The
//! lines of each script are node v26.13.1's for the same script; each runs with the fast paths
//! on and off and under GC stress.

mod common;

use std::cell::{Cell, RefCell};

use ep9_bytecode::{EvalContext, FunctionCtorKind};
use ep9_frontend::{CodegenError, CompileError, CompileOptions, SourceOpts, Strictness};
use ep9_heap::HeapConfig;
use ep9_vm::{
    Args, CompileFailure, CompileResult, CompilerHooks, Cx, Isolate, IsolateConfig, JsObject,
    JsResult, Local, PromiseRejectionOperation, TerminateHandle,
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

fn failure(e: CodegenError) -> CompileFailure {
    match e {
        CodegenError::Compile(CompileError::Syntax(errors)) => {
            CompileFailure::Syntax(errors.first().message.clone())
        }
        CodegenError::Compile(CompileError::Range(r)) => CompileFailure::Range(r.message),
        CodegenError::Unsupported(u) => CompileFailure::Unsupported(u.feature.to_string()),
        CodegenError::Limit(m) => CompileFailure::Range(m),
        CodegenError::Internal(m) => CompileFailure::Internal(m),
    }
}

fn hook_eval(source: &str, ctx: &EvalContext) -> CompileResult {
    ep9_frontend::compile_eval(source, ctx, CompileOptions::default()).map_err(failure)
}

fn hook_function(kind: FunctionCtorKind, params: &str, body: &str) -> CompileResult {
    ep9_frontend::compile_function_ctor(kind, params, body, CompileOptions::default())
        .map_err(failure)
}

fn hook_script(source: &str) -> CompileResult {
    let opts = SourceOpts::script(Strictness::Sloppy);
    ep9_frontend::compile(source, opts, CompileOptions::default()).map_err(failure)
}

/// The compiler hooks, so `eval` of another realm makes that realm's functions.
static HOOKS: CompilerHooks = CompilerHooks {
    compile_eval: hook_eval,
    compile_function: hook_function,
    compile_script: hook_script,
};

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

/// A fresh isolate with the table, the hooks, `log`, `createRealm` and `stop`, and the
/// tracker hook `tracker`. `stress`: a collection before every allocation, then the heap
/// verifier.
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
    common::lazy_default(&mut i);
    i.register_host_function("log", 1, log);
    i.register_host_function("createRealm", 0, create_realm);
    i.register_host_function("stop", 0, stop);
    TERM.with(|t| *t.borrow_mut() = Some(i.terminate_handle()));
    take_log();
    i
}

/// The hits of the FASTDIFF row `await-resume` since the last call (the ep9_vm feature
/// `fastdiff-hits` is on in this crate's tests).
fn await_hits() -> u64 {
    ep9_vm::internals::take_fastdiff_hits()
        .into_iter()
        .find(|(n, _)| *n == "await-resume")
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

/// Runs `src` with the human fast paths `on`, then a microtask checkpoint: the logged lines
/// (or the uncaught exception) and the `await-resume` hits.
fn run_await(src: &'static str, on: bool, stress: bool) -> (Result<Vec<String>, String>, u64) {
    common::on_big_stack(move || {
        let mut i = isolate(stress, None);
        let _ = await_hits();
        let r = i.with_cx_checkpoint(|cx| {
            cx.set_human_fast_paths(on);
            cx.run_script(compile(src), "await.js").map(|_| ())
        });
        let hits = await_hits();
        let out = take_log();
        finish(i);
        (r.map(|_| out).map_err(|e| e.message), hits)
    })
}

/// Each `await` (of a pending promise, a settled one, a rejected one, a value, a thenable; in
/// async functions, methods, arrows and async generators, `yield`, `for await`) takes the fast
/// path, and the script prints node's lines; with the fast paths off (0 hits) and under GC
/// stress it prints the same lines. The cases check what the closures did and what Await does
/// around them: the job order (an await of a promise takes 1 job, of a thenable 2 more), no
/// call of a replaced `Promise.prototype.then`, the `constructor` read of PromiseResolve (a
/// getter, a throw, a subclass, an own `constructor`), rejections into `catch` and `finally`,
/// the requests of an async generator after its body throws or returns, the realm of an async
/// function and an async generator of another realm (the closures' realm: the job runs
/// there), recursion, the combinators, and the `stack` of an error made after an `await`.
#[test]
fn every_await_takes_the_fast_path_and_prints_the_spec_lines() {
    let cases: &[(&str, &'static str, &[&str], u64)] = &[
        (
            "the job order of await on a pending, a settled, a rejected and a non-promise value, and a thenable (2 more jobs)",
            r##"var pend; var pp = new Promise(function (r) { pend = r; });
async function a() { log('a0'); await 1; log('a1'); await Promise.resolve(2); log('a2'); await pp; log('a3'); await { then: function (r) { log('then'); r(9); } }; log('a4'); return 'A'; }
async function b() { log('b0'); try { await Promise.reject(new Error('x')); } catch (e) { log('b1 ' + e.message); } await null; log('b2'); }
a().then(function (v) { log('a = ' + v); });
b().then(function () { log('b done'); });
Promise.resolve().then(function () { log('t1'); pend('P'); }).then(function () { log('t2'); }).then(function () { log('t3'); }).then(function () { log('t4'); }).then(function () { log('t5'); }).then(function () { log('t6'); });
log('sync');"##,
            &[
                "a0", "b0", "sync", "a1", "b1 x", "t1", "a2", "b2", "t2", "a3", "b done", "t3",
                "then", "t4", "a4", "t5", "a = A", "t6",
            ],
            6,
        ),
        (
            "a replaced Promise.prototype.then is not called by an await of a promise or a value, only by the thenable job of a thenable",
            r##"var calls = 0; var saved = Promise.prototype.then;
Promise.prototype.then = function (f, r) { calls++; log('then called'); return saved.call(this, f, r); };
async function f() { var x = await Promise.resolve(1); var y = await 2; var z = await { then: function (r) { log('own then'); r(3); } }; return x + y + z; }
var p = f(); saved.call(p, function (v) { log('v', v, 'calls', calls); Promise.prototype.then = saved; });"##,
            &["own then", "v 6 calls 0"],
            3,
        ),
        (
            "PromiseResolve reads constructor once per await of a promise (a getter on Promise.prototype), not for a value",
            r##"var gets = 0;
Object.defineProperty(Promise.prototype, 'constructor', { get: function () { gets++; log('get constructor'); return Promise; }, configurable: true });
async function f() { await Promise.resolve(1); log('after 1'); await 2; log('after 2'); await Promise.resolve(3); log('after 3'); return gets; }
var p = f(); log('sync gets', gets);
Promise.prototype.then.call(p, function (v) { log('gets', v); });"##,
            &[
                "get constructor",
                "sync gets 1",
                "get constructor",
                "after 1",
                "after 2",
                "get constructor",
                "after 3",
                "gets 3",
            ],
            3,
        ),
        (
            "a constructor getter that throws is a throw at the await, and a constructor that is not %Promise% wraps the promise (2 more jobs)",
            r##"var p = Promise.resolve(1);
Object.defineProperty(p, 'constructor', { get: function () { throw new RangeError('ctor'); } });
async function f() { try { await p; return 'no'; } catch (e) { return e.name + ': ' + e.message; } }
f().then(function (v) { log(v); });
class Sub extends Promise {}
var s = Sub.resolve(5); var q = Promise.resolve(6); q.constructor = Object;
async function g() { log('g0'); var a = await s; log('g1 ' + a); var b = await q; log('g2 ' + b); }
g();
Promise.resolve().then(function () { log('t1'); }).then(function () { log('t2'); }).then(function () { log('t3'); }).then(function () { log('t4'); }).then(function () { log('t5'); }).then(function () { log('t6'); });"##,
            &[
                "g0",
                "RangeError: ctor",
                "t1",
                "t2",
                "g1 5",
                "t3",
                "t4",
                "t5",
                "g2 6",
                "t6",
            ],
            2,
        ),
        (
            "rejections after an await, in try, catch and finally, and a returned rejected promise",
            r##"async function t1() { await 1; throw new TypeError('after await'); }
t1().catch(function (e) { log('t1', e.name, e.message); });
async function t2() { try { await Promise.reject(7); } catch (e) { return 'caught ' + e; } finally { log('t2 finally'); await 0; log('t2 after'); } }
t2().then(function (v) { log('t2', v); });
async function t3() { try { return await Promise.reject(8); } catch (e) { return 'c' + e; } }
t3().then(function (v) { log('t3', v); });
async function t4() { return Promise.reject(9); }
t4().catch(function (e) { log('t4', e); });
async function t5() { await Promise.reject(10); }
t5().then(null, function (e) { log('t5', e); });
async function t6() { var e = new Error('kept'); try { await Promise.reject(e); } catch (x) { return x === e; } }
t6().then(function (v) { log('t6', v); });"##,
            &[
                "t2 finally",
                "t1 TypeError after await",
                "t2 after",
                "t3 c8",
                "t5 10",
                "t6 true",
                "t2 caught 7",
                "t4 9",
            ],
            6,
        ),
        (
            "async generators: yield, await, a rejected await, a yielded promise, and the queued next requests",
            r##"async function* g() { log('g0'); var x = yield 1; log('g1 ' + x); await Promise.resolve(); log('g2'); try { yield await Promise.reject('r'); } catch (e) { log('g3 ' + e); } yield Promise.resolve(3); return 'R'; }
var it = g();
it.next('a').then(function (r) { log('n1', r.value, r.done); });
it.next('b').then(function (r) { log('n2', r.value, r.done); });
it.next('c').then(function (r) { log('n3', r.value, r.done); });
it.next('d').then(function (r) { log('n4', r.value, r.done); });
it.next('e').then(function (r) { log('n5', r.value, r.done); });
Promise.resolve().then(function () { log('t1'); }).then(function () { log('t2'); }).then(function () { log('t3'); }).then(function () { log('t4'); }).then(function () { log('t5'); }).then(function () { log('t6'); });"##,
            &[
                "g0",
                "g1 b",
                "t1",
                "n1 1 false",
                "g2",
                "t2",
                "g3 r",
                "t3",
                "t4",
                "n2 3 false",
                "t5",
                "n3 R true",
                "n4 undefined true",
                "n5 undefined true",
                "t6",
            ],
            5,
        ),
        (
            "for await over an async generator, a sync iterable of promises, values and a thenable, and an async iterator that breaks",
            r##"async function* src() { yield 1; await null; yield 2; yield Promise.resolve(3); }
async function f() {
  for await (var v of src()) log('a' + v);
  for await (var w of [Promise.resolve(4), 5, { then: function (r) { r(6); } }]) log('b' + w);
  var it = { [Symbol.asyncIterator]() { var i = 0; return { next() { i++; return i < 3 ? Promise.resolve({ value: i * 10, done: false }) : { value: undefined, done: true }; }, return() { log('return'); return {}; } }; } };
  for await (var x of it) { log('c' + x); if (x === 20) break; }
  return 'end';
}
f().then(function (s) { log(s); });
Promise.resolve().then(function () { log('T1'); }).then(function () { log('T2'); });"##,
            &[
                "T1", "a1", "T2", "a2", "a3", "b4", "b5", "b6", "c10", "c20", "return", "end",
            ],
            15,
        ),
        (
            "an async generator whose body throws or returns after an await settles its requests; return() of a promise",
            r##"async function* g() { await 0; throw new Error('boom'); }
var it = g();
it.next().then(function (r) { log('no', r); }, function (e) { log('rejected', e.message); });
it.next().then(function (r) { log('second', r.value, r.done); });
async function* h() { try { await Promise.reject('x'); } finally { log('h finally'); } }
h().next().catch(function (e) { log('h rejected', e); });
async function* k() { yield 1; }
var kk = k(); kk.return(Promise.resolve('rv')).then(function (r) { log('k return', r.value, r.done); });
var k2 = k(); k2.next(); k2.return(Promise.reject('rr')).catch(function (e) { log('k2 return rejected', e); });
async function* m() { await null; return 'mv'; }
m().next().then(function (r) { log('m', r.value, r.done); });"##,
            &[
                "h finally",
                "rejected boom",
                "second undefined true",
                "h rejected x",
                "k return rv true",
                "k2 return rejected rr",
                "m mv true",
            ],
            6,
        ),
        (
            "methods, arrows, this, arguments and new.target-free async bodies",
            r##"var obj = { v: 1, async m() { await 0; return this.v; }, n: async () => { await 0; return typeof this; } };
class C { constructor() { this.z = 5; } async m(a, b) { await null; return this.z + arguments.length + a + b; } static async s() { return await 'S'; } }
obj.m().then(function (v) { log('m', v); });
obj.n().then(function (v) { log('n', v); });
new C().m(1, 2).then(function (v) { log('C', v); });
C.s().then(function (v) { log('s', v); });
var af = async function named(x) { return await x * 2; }; af(21).then(function (v) { log('named', v, af.name, af.length); });"##,
            &["m 1", "n object", "C 10", "s S", "named 42 named 1"],
            5,
        ),
        (
            "an async function and an async generator of another realm resume in that realm",
            r##"var other = createRealm();
var of = other.eval('(async function (p) { var a = await p; var e; try { await Promise.reject(1); } catch (x) { e = new TypeError("t"); } return [a, e, {}]; })');
of(Promise.resolve('main')).then(function (v) { log(v[0], v instanceof Array, v instanceof other.Array, v[1] instanceof other.TypeError, Object.getPrototypeOf(v[2]) === other.Object.prototype); });
var thrower = other.eval('(async function () { await 0; null.x; })');
thrower().catch(function (e) { log('thrower', e instanceof TypeError, e instanceof other.TypeError); });
var og = other.eval('(async function* () { var x = await Promise.resolve(1); yield x; await null; return 2; })');
var it = og();
it.next().then(function (r) { log('og1', r.value, r.done, Object.getPrototypeOf(r) === other.Object.prototype, Object.getPrototypeOf(r) === Object.prototype); });
it.next().then(function (r) { log('og2', r.value, r.done, Object.getPrototypeOf(r) === other.Object.prototype, Object.getPrototypeOf(r) === Object.prototype); });
async function mainAwaitsOther() { var r = await of(1); log('main', r[0], r instanceof other.Array); }
mainAwaitsOther();"##,
            &[
                "thrower false true",
                "og1 1 false true false",
                "main 1 true",
                "main false true true true",
                "og2 2 true true false",
            ],
            10,
        ),
        (
            "many awaits in a loop, a recursion of awaits, and a mix of promises, values and thenables",
            r##"async function many(n) { var s = 0; for (var i = 0; i < n; i++) { s += await i; } return s; }
many(500).then(function (v) { log('sum', v); });
async function rec(n) { if (n === 0) return 0; return 1 + await rec(n - 1); }
rec(100).then(function (v) { log('rec', v); });
async function mix(n) { var s = 0; for (var i = 0; i < n; i++) { s += await (i % 3 === 0 ? Promise.resolve(i) : i % 3 === 1 ? i : { then: function (r) { r(1); } }); } return s; }
mix(90).then(function (v) { log('mix', v); });"##,
            &["rec 100", "mix 2670", "sum 124750"],
            690,
        ),
        (
            "awaits inside Promise.all, race and allSettled",
            r##"async function d(i) { await null; log('d' + i); return i * 2; }
Promise.all([d(1), d(2), d(3)]).then(function (v) { log('all', v); });
Promise.race([d(4), Promise.resolve('r')]).then(function (v) { log('race', v); });
Promise.allSettled([d(5), (async function () { await 0; throw 'x'; })()]).then(function (r) { log('settled', r.map(function (x) { return x.status; })); });"##,
            &[
                "d1",
                "d2",
                "d3",
                "d4",
                "d5",
                "race r",
                "all 2,4,6",
                "settled fulfilled,rejected",
            ],
            6,
        ),
        (
            "a stack captured after an await names the resumed function, as before",
            r##"async function inner() { await 0; throw new Error('deep'); }
async function outer() { await inner(); }
outer().catch(function (e) { var l = String(e.stack).split('\n'); log(l[0], /inner/.test(l[1] || '')); });"##,
            &["Error: deep true"],
            2,
        ),
    ];
    for &(name, src, want, hits) in cases {
        let want: Result<Vec<String>, String> = Ok(want.iter().map(|s| s.to_string()).collect());
        let (fast, fast_hits) = run_await(src, true, false);
        assert_eq!(fast, want, "{name}: fast paths on");
        assert_eq!(
            fast_hits, hits,
            "{name}: the awaits that took the fast path"
        );
        let (spec, spec_hits) = run_await(src, false, false);
        assert_eq!(spec, want, "{name}: fast paths off");
        assert_eq!(spec_hits, 0, "{name}: fast paths off");
        let (stress, stress_hits) = run_await(src, true, true);
        assert_eq!(stress, want, "{name}: GC stress");
        assert_eq!(stress_hits, hits, "{name}: GC stress");
    }
}

// ---- a tracker hook that runs a checkpoint while an await resumes --------------------------

/// A HostPromiseRejectionTracker hook that, on "reject", runs the 3 steps that need an empty JS
/// stack: a microtask checkpoint (a hook must not; it gets an Error with JS on the stack), the
/// FinalizationRegistry cleanup, and a module run (`m.js`: its body runs once; with JS on the
/// stack a settled module gives its result with no checkpoint). One line per call: "<depth>
/// handle <reason>" or "<depth> reject <reason>: <checkpoint>; <cleanup>; <module>", each "ok"
/// or the message of its Error; the depth is the hook calls that run (2 or more: a hook ran
/// inside the checkpoint of another).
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
    let line = match op {
        PromiseRejectionOperation::Handle => format!("{depth} handle {reason}"),
        PromiseRejectionOperation::Reject => {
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
            let mut resolve =
                |_: &str, _: &str| -> Result<String, String> { Err("no import".into()) };
            let mut load = |_: &str| -> CompileResult { unreachable!("no import") };
            let r = cx.run_module(unit, "m.js", &mut resolve, &mut load);
            let module = outcome(cx, r);
            format!("{depth} reject {reason}: {checkpoint}; {cleanup}; {module}")
        }
    };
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
    /// The result of the embedder's checkpoint after the run, then of a second script (an
    /// async generator that rejects after an await) with its hook lines.
    after: Result<(), String>,
    again: Result<Vec<String>, String>,
}

/// Runs `src` on an isolate with the hook `checkpoint_tracker` and the human fast paths `on`,
/// then a microtask checkpoint; then the embedder's checkpoint and a second script on the
/// same isolate. With the `await-resume` hits of `src`.
fn run_tracked(src: &'static str, on: bool, stress: bool) -> (Tracked, u64) {
    common::on_big_stack(move || {
        let mut i = isolate(stress, Some(checkpoint_tracker));
        TRACKED.with(|t| t.borrow_mut().clear());
        let _ = await_hits();
        let result = i
            .with_cx_checkpoint(|cx| {
                cx.set_human_fast_paths(on);
                cx.run_script(compile(src), "tracked.js").map(|_| ())
            })
            .map_err(|e| (e.message, e.terminated));
        let hits = await_hits();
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
                let src = "async function* z() { await 0; throw 'z'; } z().next();";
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
        (tracked, hits)
    })
}

/// The reaction job resumes an async generator with no frame on the VM stack, and after its
/// frame the generator settles its requests there (AsyncGeneratorCompleteStep in the
/// resumer's realm). Before, the await closure's host frame was on the stack, so a tracker
/// hook that runs a microtask checkpoint on "reject" got the checkpoint's Error ("needs an
/// empty JS stack"). The mark `resuming_await` stands for that frame: the hook gets the
/// Error on the fast path too, and the FinalizationRegistry cleanup gives its Error and a
/// module run its result with no checkpoint, so no checkpoint runs inside another (depth 1 at
/// every line); the lines, the rejections and their order are the same with the fast paths
/// off and under GC stress. An async function rejects in its own frame (JS on the stack
/// either way). An await of a rejected promise with no handler (an AWAIT job, no reaction
/// record) gives "handle" once, as PerformPromiseThen does, and a second await of it none
/// (`[[PromiseIsHandled]]`). A termination inside a resumed frame leaves no mark: the
/// embedder's next checkpoint runs, and a later rejection after an await gets the Error again.
#[test]
fn a_tracker_hook_cannot_run_a_checkpoint_while_an_await_resumes() {
    let src = "var q = Promise.reject('q'); \
               async function c() { try { await q; } catch (e) { log('caught ' + e); } } c(); c(); \
               async function* g() { await 0; throw 'g'; } g().next(); \
               async function* h() { await null; return 'h'; } h().next(); \
               async function f() { await 0; throw 'f'; } f(); log('sync');";
    let err = "Error: a microtask checkpoint needs an empty JS stack; \
               Error: FinalizationRegistry cleanup needs an empty JS stack; ok";
    let want = Tracked {
        result: Ok(()),
        hook: vec![
            format!("1 reject q: {err}"),
            "1 handle q".to_string(),
            format!("1 reject g: {err}"),
            format!("1 reject f: {err}"),
        ],
        log: ["module body", "sync", "caught q", "caught q"]
            .map(String::from)
            .to_vec(),
        unhandled: vec!["g".to_string(), "f".to_string()],
        after: Ok(()),
        again: Ok(vec![format!("1 reject z: {err}")]),
    };
    let (fast, hits) = run_tracked(src, true, false);
    assert_eq!(fast, want, "the fast path");
    // 6: the awaits of c (twice), g, h and f, and `return 'h'`, which an async generator
    // awaits (ReturnStatement, §15.6.2: Await(exprValue)).
    assert_eq!(hits, 6, "each await takes the fast path");
    let (spec, spec_hits) = run_tracked(src, false, false);
    assert_eq!(spec, want, "the spec steps (fast paths off)");
    assert_eq!(spec_hits, 0);
    assert_eq!(run_tracked(src, true, true).0, want, "GC stress");

    // A resumed frame terminates.
    let stopped =
        "async function t() { await 0; log('resumed'); stop(); for (;;) {} } t(); log('sync');";
    for on in [true, false] {
        let (got, hits) = run_tracked(stopped, on, false);
        assert!(matches!(got.result, Err((_, true))), "{got:?}");
        assert_eq!(got.hook, Vec::<String>::new());
        assert_eq!(got.log, ["sync", "resumed"]);
        assert_eq!(got.after, Ok(()), "on {on}: the embedder's checkpoint runs");
        assert_eq!(got.again, want.again, "on {on}");
        assert_eq!(hits, u64::from(on));
    }
}

// ---- a full native stack ---------------------------------------------------------------------

/// A hook that asks for a checkpoint: one line for each call, with the messages of the reason and of
/// what it got. It reads the `message` fields, because a ToString of an Error needs a frame.
fn asking_tracker<'s>(cx: &mut Cx<'s>, p: Local<'s, JsObject>, op: PromiseRejectionOperation) {
    fn message<'s>(cx: &mut Cx<'s>, e: Local<'s>) -> String {
        let e = e.as_object().expect("an Error");
        let m = cx.get(e, "message").expect("a data property");
        cx.to_rust_string(m).expect("a string")
    }
    assert_eq!(op, PromiseRejectionOperation::Reject);
    let reason = cx.promise_result(p).expect("a promise");
    let reason = message(cx, reason);
    let got = match cx.perform_microtask_checkpoint() {
        Ok(()) => "ok".to_string(),
        Err(t) => {
            let e = cx.catch_exception(t).expect("no termination");
            message(cx, e)
        }
    };
    TRACKED.with(|t| t.borrow_mut().push(format!("{reason}; {got}")));
}

/// About the address of the stack pointer of the caller.
#[inline(never)]
fn stack_now() -> usize {
    let here = 0u8;
    std::ptr::from_ref(std::hint::black_box(&here)).addr()
}

/// Runs `f` with the stack pointer at `target` or up to 1 KiB below it.
#[inline(never)]
fn at_stack(target: usize, f: &mut dyn FnMut()) {
    let mut pad = [0u8; 256];
    std::hint::black_box(&mut pad);
    if stack_now() > target {
        at_stack(target, f);
    } else {
        f();
    }
    std::hint::black_box(&mut pad);
}

/// The job of an `await` with little native stack left: at each depth around the limit the function
/// goes on, or its promise is rejected with the RangeError. The frame that no stack was left for is
/// not there when the tracker hook hears that, and the mark `resuming_await` stands for the host frame
/// of the spec steps, so a hook that asks for a checkpoint gets its Error at each depth. After the
/// job the mark is off: the next checkpoint runs. (Not with the fast paths off: there the closure of
/// the `await` is the call that does not fit, and its throw goes nowhere.)
#[test]
fn an_await_with_a_full_stack_rejects_and_the_hook_gets_the_error() {
    const FULL: &str =
        "Maximum call stack size exceeded; a microtask checkpoint needs an empty JS stack";
    let run = |start: &'static str| {
        std::thread::Builder::new()
            .stack_size(4 << 20)
            .spawn(move || {
                let mut i = isolate(false, Some(asking_tracker));
                TRACKED.with(|t| t.borrow_mut().clear());
                i.with_cx(|cx| {
                    let src = "async function f() { await 0; log('body'); } function g() {} \
                               async function* h() { await 0; log('body'); }";
                    cx.run_script(
                        compile(&format!("{src} function start() {{ {start} }}")),
                        "full.js",
                    )
                    .map(|_| ())
                })
                .expect("runs");
                // The first depth, in steps of 1 KiB, where no call of a function fits.
                let (mut limit, mut target) = (0, stack_now());
                while limit == 0 {
                    target -= 1 << 10;
                    at_stack(target, &mut || {
                        let r = i.with_cx(|cx| {
                            let g = cx.global_binding("g")?.expect("g");
                            cx.call(g, Local::undefined(), &[]).map(|_| ())
                        });
                        if r.is_err() {
                            limit = target;
                        }
                    });
                }
                // From there up, to the depth from which the body has run 32 times in turn. That is
                // some KiB in a release build and more in a build with no optimization.
                let (mut ran, mut full, top) = (0, 0, stack_now());
                let mut target = limit - (8 << 10);
                while ran < 32 {
                    assert!(target < top, "the body never runs 32 times in turn");
                    i.with_cx(|cx| {
                        let start = cx.global_binding("start")?.expect("start");
                        cx.call(start, Local::undefined(), &[]).map(|_| ())
                    })
                    .expect("the part before the await runs");
                    let mut r = Ok(());
                    at_stack(target, &mut || r = i.perform_microtask_checkpoint());
                    assert!(r.is_ok(), "{r:?}");
                    let hook = TRACKED.with(|t| core::mem::take(&mut *t.borrow_mut()));
                    let log = take_log();
                    // The call of `log` in the body can be the one that does not fit.
                    let at = limit as isize - target as isize;
                    match hook.as_slice() {
                        [] => {
                            assert_eq!(log, ["body"], "{at} bytes below the limit");
                            ran += 1;
                        }
                        [line] => {
                            assert_eq!((line.as_str(), log.len()), (FULL, 0), "{at} below");
                            (ran, full) = (0, full + 1);
                        }
                        more => panic!("{more:?}"),
                    }
                    let _ = i.take_unhandled_rejections();
                    assert_eq!(
                        i.perform_microtask_checkpoint().map_err(|e| e.message),
                        Ok(())
                    );
                    target += 128;
                }
                finish(i);
                full
            })
            .expect("a thread")
            .join()
            .expect("no panic")
    };
    for start in ["f();", "h().next();"] {
        assert!(run(start) > 0, "{start} fits at each depth");
    }
}

// ---- what a waiting object keeps alive ---------------------------------------------------------

/// Runs `src` on `i` with a checkpoint, below a pad of zeros: its native frames leave no stale words
/// where the next collection reads the stack.
#[inline(never)]
fn run_below_a_pad(i: &mut Isolate, src: &str) {
    let mut pad = [0u8; 64 << 10];
    std::hint::black_box(&mut pad);
    i.with_cx_checkpoint(|cx| cx.run_script(compile(src), "waits.js").map(|_| ()))
        .expect("runs");
    std::hint::black_box(&mut pad);
}

/// An object that waits stands in the reaction list of its promise and holds the entry behind it
/// (AWAIT-SELF). A program can hold an async generator, and through a closure the body of a module
/// that waits at its top level. Such an object must not keep the older waiters of its promise, with
/// all their locals, when nothing else reaches that promise (node frees them too).
#[test]
fn an_object_that_a_program_holds_keeps_no_other_waiter() {
    // `take()` gives the promise of the round; after its last waiter took it, only the reaction lists
    // of the waiters lead to it. `older` is the waiter that must go.
    const START: &str = "var kept = [], freed = 0, slot = null; \
        var reg = new FinalizationRegistry(function () { freed++; }); \
        function take() { var p = slot[0]; if (--slot[1] === 0) slot = null; return p; } \
        function start(n) { slot = [new Promise(function () {}), n]; } \
        async function older() { var big = { v: 1 }; reg.register(big, 0); await take(); log(big); } \
        async function* held() { var own = { v: 2 }; await take(); log(own); } \
        function keep(g) { g.next(); kept.push(g); }";
    const ROUNDS: usize = 20;
    let cases = [
        (
            "an async generator behind a function",
            "start(2); older(); keep(held());",
        ),
        (
            "an async generator behind 2 functions",
            "start(3); older(); older(); keep(held());",
        ),
        (
            "a function behind an async generator",
            "start(3); older(); keep(held()); older();",
        ),
        ("the body of a module", ""),
    ];
    let freed = |round: &'static str| {
        common::on_big_stack(move || {
            let mut i = isolate(false, None);
            run_below_a_pad(&mut i, START);
            for n in 0..ROUNDS {
                if !round.is_empty() {
                    run_below_a_pad(&mut i, &format!("(function () {{ {round} }})();"));
                    continue;
                }
                let unit = ep9_frontend::compile(
                    "start(2); older(); kept.push(function () { return import.meta; }); await take();",
                    SourceOpts::module(),
                    CompileOptions::default(),
                )
                .expect("compiles");
                let mut resolve =
                    |_: &str, _: &str| -> Result<String, String> { Err("no import".into()) };
                let mut load = |_: &str| -> CompileResult { unreachable!("no import") };
                let ended = i.with_cx(|cx| {
                    let name = format!("m{n}.js");
                    match cx.run_module(unit, &name, &mut resolve, &mut load) {
                        Ok(_) => Ok(true),
                        Err(t) => cx.catch_exception(t).map(|_| false),
                    }
                });
                assert!(matches!(ended, Ok(false)), "the module waits for ever");
            }
            for _ in 0..2 {
                common::scrub_and_collect(&mut i);
                i.perform_microtask_checkpoint().expect("the cleanup jobs");
            }
            run_below_a_pad(&mut i, "log(kept.length, freed);");
            let out = take_log();
            finish(i);
            out
        })
    };
    for (name, round) in cases {
        let out = freed(round);
        let n: Vec<usize> = out[0]
            .split(' ')
            .map(|n| n.parse().expect("a number"))
            .collect();
        let each = round.matches("older()").count().max(1);
        assert_eq!(n[0], ROUNDS, "{name}");
        // A stale word of the stack may keep one of them.
        assert!(
            n[1] + 2 >= each * ROUNDS,
            "{name}: {} of {} freed",
            n[1],
            each * ROUNDS
        );
    }
}

// ---- allocation per await ----------------------------------------------------------------

/// The bytes that the script `src` allocates, with the human fast paths `on`.
fn allocated(src: &'static str, on: bool) -> u64 {
    common::on_big_stack(move || {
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

/// An `await` of a settled promise allocates one job record (one cell) and nothing else: no
/// closures and no reaction record. With the fast paths off it allocates the 2 closures, the
/// reaction record and a job record. Measured as the difference between 20,000 and 10,000
/// awaits of the same loop, so the script's own cells cancel out.
#[test]
fn an_await_of_a_settled_promise_allocates_one_job_cell() {
    let ten = "var p = Promise.resolve(1); async function f(n) { for (var i = 0; i < n; i++) await p; } f(10000);";
    let twenty = "var p = Promise.resolve(1); async function f(n) { for (var i = 0; i < n; i++) await p; } f(20000);";
    let per_await = |on| (allocated(twenty, on) - allocated(ten, on)) / 10_000;
    let fast = per_await(true);
    let spec = per_await(false);
    assert!(fast <= 64, "{fast} bytes per await on the fast path");
    assert!(
        spec >= 4 * fast,
        "{spec} bytes per await with the fast paths off, {fast} on"
    );
}

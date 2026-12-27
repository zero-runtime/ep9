//! Promise and AggregateError (§27.2, §20.5.7.1): the job order of scripts, checked against
//! node v24.22.1 output. Every script runs with and without GC stress (`common::run_both`); the
//! isolate drains the job queue after each script (`Isolate::with_cx_checkpoint`).

mod common;

use common::run_both;

fn lines(v: &[&str]) -> Result<Vec<String>, String> {
    Ok(v.iter().map(|s| s.to_string()).collect())
}

/// The order of reaction jobs, thenable jobs (one extra job) and a promise resolved with a promise (two extra jobs).
#[test]
fn job_order_follows_the_spec() {
    assert_eq!(
        run_both(
            r#"
var log = [];
function p(x) { log.push(x); }
Promise.resolve(1).then(function (v) { p('a' + v); return 2; }).then(function (v) { p('b' + v); });
Promise.reject(3).catch(function (e) { p('c' + e); }).finally(function () { p('fin'); });
var t = { then: function (r) { p('then-called'); r(4); } };
Promise.resolve(t).then(function (v) { p('t' + v); });
new Promise(function (r) { p('exec'); r(Promise.resolve(5)); }).then(function (v) { p('nested' + v); });
p('sync');
Promise.resolve().then(function(){}).then(function(){}).then(function(){}).then(function(){}).then(function(){}).then(function () { print(log.join(',')); });
"#
        ),
        lines(&["exec,sync,a1,c3,then-called,b2,fin,t4,nested5",])
    );
}

/// Promise.all, race, any, allSettled, withResolvers and try, with their job order.
#[test]
fn the_combinators_withresolvers_and_try() {
    assert_eq!(
        run_both(
            r#"
var t = { then: function (r) { r(4); } };
Promise.all([1, Promise.resolve(2), t]).then(function (v) { print('all', v.join('|'), v.length); });
Promise.race([new Promise(function () {}), Promise.resolve('r')]).then(function (v) { print('race', v); });
Promise.any([Promise.reject(1), Promise.reject(2)]).catch(function (e) { print(e.name, e.errors.join('|'), e instanceof AggregateError, e instanceof Error, e.message); });
Promise.any([Promise.reject(1), Promise.resolve(2)]).then(function (v) { print('any', v); });
Promise.allSettled([Promise.resolve(1), Promise.reject(2)]).then(function (r) { print(r[0].status, r[0].value, r[1].status, r[1].reason); });
var w = Promise.withResolvers(); w.promise.then(function (v) { print('wr', v); }); w.resolve(9);
Promise.try(function (a, b) { return a + b; }, 3, 4).then(function (v) { print('try', v); });
Promise.try(function () { throw 'x'; }).catch(function (e) { print('tryerr', e); });
Promise.all([]).then(function (v) { print('empty', v.length); });
Promise.race([]).then(function () { print('never'); });
Promise.any([]).catch(function (e) { print('anyempty', e.errors.length); });
"#
        ),
        lines(&[
            "wr 9",
            "try 7",
            "tryerr x",
            "empty 0",
            "anyempty 0",
            "race r",
            "AggregateError 1|2 true true All promises were rejected",
            "any 2",
            "fulfilled 1 rejected 2",
            "all 1|2|4 3",
        ])
    );
}

/// Lengths, names, @@toStringTag, @@species, AggregateError, and the TypeErrors of the constructor and `then`.
#[test]
fn the_shapes_and_the_type_errors() {
    assert_eq!(
        run_both(
            r#"
print(typeof Promise, Promise.length, Promise.name, Promise.prototype.then.length, Promise.prototype.catch.length, Promise.prototype.finally.length);
print(Promise.all.length, Promise.race.length, Promise.resolve.length, Promise.reject.length, Promise.withResolvers.length, Promise.try.length);
print(Promise.prototype[Symbol.toStringTag], Promise[Symbol.species] === Promise, AggregateError.length, AggregateError.prototype.name, AggregateError.prototype.message === '');
try { Promise(function () {}); } catch (e) { print(e.name); }
try { new Promise(1); } catch (e) { print(e.name); }
try { Promise.resolve.call(1, 2); } catch (e) { print(e.name); }
try { Promise.prototype.then.call({}, function () {}); } catch (e) { print(e.name); }
var e = new AggregateError([1, 2], 'msg', { cause: 'c' });
print(e.message, e.errors.length, e.cause, e.name, String(e));
var p = Promise.resolve(1);
print(Promise.resolve(p) === p, p instanceof Promise, p.constructor === Promise);
"#
        ),
        lines(&[
            "function 1 Promise 2 1 1",
            "1 1 1 1 0 1",
            "Promise true 2 AggregateError true",
            "TypeError",
            "TypeError",
            "TypeError",
            "TypeError",
            "msg 2 c AggregateError AggregateError: msg",
            "true true true",
        ])
    );
}

/// A subclass gets its own promises from `then`; a non-Promise constructor goes through NewPromiseCapability; `constructor` undefined falls back to %Promise%.
#[test]
fn subclasses_and_species() {
    assert_eq!(
        run_both(
            r#"
class MyP extends Promise {}
var m = MyP.resolve(1);
var m2 = m.then(function (v) { return v + 1; });
print(m instanceof MyP, m2 instanceof MyP, m2.constructor === MyP);
m2.then(function (v) { print('sub', v); });
var calls = 0;
function C(executor) { calls++; return new Promise(executor); }
var r = Promise.resolve.call(C, 5);
print(calls, r instanceof Promise);
var q = Promise.resolve(2);
q.constructor = undefined;
q.then(function (v) { print('ctor-undefined', v); });
"#
        ),
        lines(&["true true true", "1 true", "ctor-undefined 2", "sub 2",])
    );
}

/// A 300-long `then` chain and a 100-element Promise.all that allocate in every job: the reactions and jobs live only in heap records.
#[test]
fn long_chains_under_collections() {
    assert_eq!(
        run_both(
            r#"
var head = Promise.resolve(0);
for (var i = 0; i < 300; i++) {
  head = head.then(function (v) { return { n: v.n === undefined ? v + 1 : v.n + 1, pad: [v, 'x' + v] }; });
}
head.then(function (v) { print('chain', v.n); });
var all = [];
for (var j = 0; j < 100; j++) all.push(new Promise(function (r) { r('s' + j); }));
Promise.all(all).then(function (v) { print('all', v.length, v[0], v[99]); });
var seen = '';
for (var k = 0; k < 5; k++) (function (k) { Promise.resolve().then(function () { seen += k; }); })(k);
Promise.resolve().then(function () {}).then(function () { print('seen', seen); });
"#
        ),
        lines(&["all 100 s0 s99", "seen 01234", "chain 300",])
    );
}

/// `finally` keeps the value or overrides with its throw; the first resolve wins; an executor throw rejects; self-resolution is a TypeError.
#[test]
fn finally_executor_and_self_resolution() {
    assert_eq!(
        run_both(
            r#"
var log = '';
Promise.reject(new Error('boom')).finally(function () { log += 'f'; }).catch(function (e) { print('caught', e.message, log); });
Promise.resolve(1).finally(function () { return 99; }).then(function (v) { print('keeps', v); });
Promise.resolve(1).finally(function () { throw 'over'; }).catch(function (e) { print('overrides', e); });
var p = new Promise(function (res, rej) { res(1); rej(2); res(3); });
p.then(function (v) { print('first wins', v); });
new Promise(function () { throw 'exec-throw'; }).catch(function (e) { print('exec', e); });
new Promise(function (res) { res(); throw 'ignored'; }).then(function () { print('resolved before throw'); });
var self; self = new Promise(function (r) { Promise.resolve().then(function () { r(self); }); });
self.catch(function (e) { print(e.name); });
"#
        ),
        lines(&[
            "first wins 1",
            "exec exec-throw",
            "resolved before throw",
            "overrides over",
            "TypeError",
            "caught boom f",
            "keeps 1",
        ])
    );
}

// ---- M2-P4-RF1: termination and the job queue (Q1, Q2); handled rejections (Q3) ----------

thread_local! {
    static LOG: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    static GCS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// `log(...args)`: like `print`, into `LOG`.
fn log<'s>(
    cx: &mut ep9_vm::Cx<'s>,
    _this: ep9_vm::Local<'s>,
    args: ep9_vm::Args<'s>,
    _nt: ep9_vm::Local<'s>,
) -> ep9_vm::JsResult<ep9_vm::Local<'s>> {
    let mut parts = Vec::new();
    for v in args.iter() {
        parts.push(cx.to_rust_string(v)?);
    }
    LOG.with(|o| o.borrow_mut().push(parts.join(" ")));
    Ok(ep9_vm::Local::undefined())
}

/// `gc()`: a full collection now (its marked bytes stay in the heap stats).
fn gc<'s>(
    cx: &mut ep9_vm::Cx<'s>,
    _this: ep9_vm::Local<'s>,
    _args: ep9_vm::Args<'s>,
    _nt: ep9_vm::Local<'s>,
) -> ep9_vm::JsResult<ep9_vm::Local<'s>> {
    cx.collect_garbage();
    GCS.with(|g| g.set(g.get() + 1));
    Ok(ep9_vm::Local::undefined())
}

fn compile(src: &str) -> ep9_bytecode::VerifiedUnit {
    ep9_frontend::compile(
        src,
        ep9_frontend::SourceOpts::script(ep9_frontend::Strictness::Sloppy),
        ep9_frontend::CompileOptions::default(),
    )
    .expect("compiles")
}

fn take_log() -> Vec<String> {
    LOG.with(|o| core::mem::take(&mut *o.borrow_mut()))
}

/// A fresh isolate with `log` and `gc`.
fn log_isolate(stress: bool) -> ep9_vm::Isolate {
    let mut i = common::isolate(stress);
    i.register_host_function("log", 1, log);
    i.register_host_function("gc", 0, gc);
    take_log();
    i
}

/// Runs the script `src` (named `file`), then a microtask checkpoint.
fn run(i: &mut ep9_vm::Isolate, src: &str, file: &str) -> Result<(), ep9_vm::Exception> {
    i.with_cx_checkpoint(|cx| cx.run_script(compile(src), file).map(|_| ()))
}

/// The next interrupt poll terminates the run.
fn terminate_at_next_poll(i: &ep9_vm::Isolate) {
    let t = i.terminate_handle();
    i.interrupt_handle()
        .request(Box::new(move || t.terminate()));
}

/// Q1: a script that queues a reaction and is then terminated drops the reaction: the next
/// script on the same isolate does not run it (it ran there before the fix).
#[test]
fn a_terminated_script_drops_its_reactions() {
    for stress in [false, true] {
        common::on_big_stack(move || {
            let mut i = log_isolate(stress);
            terminate_at_next_poll(&i);
            let e = run(
                &mut i,
                "Promise.resolve().then(function () { log('abandoned'); }); for (;;) {}",
                "a.js",
            )
            .unwrap_err();
            assert!(e.terminated, "{e:?}");
            run(&mut i, "log('second');", "b.js").unwrap();
            assert_eq!(take_log(), ["second"]);
        });
    }
}

/// Q1 for `Cx::call` (in `Isolate::with_cx_checkpoint`): a terminated call drops the
/// reactions it queued.
#[test]
fn a_terminated_call_drops_its_reactions() {
    for stress in [false, true] {
        common::on_big_stack(move || {
            let mut i = log_isolate(stress);
            run(
                &mut i,
                "function f() { Promise.resolve().then(function () { log('abandoned'); }); for (;;) {} }",
                "def.js",
            )
            .unwrap();
            terminate_at_next_poll(&i);
            let e = i
                .with_cx_checkpoint(|cx| {
                    let f = cx.global_binding("f")?.expect("f");
                    cx.call(f, ep9_vm::Local::undefined(), &[]).map(|_| ())
                })
                .unwrap_err();
            assert!(e.terminated, "{e:?}");
            run(&mut i, "log('next');", "b.js").unwrap();
            assert_eq!(take_log(), ["next"]);
        });
    }
}

/// Q2: a script throws, and a reaction that runs after it is terminated: the result is the
/// termination, not the script's TypeError. The isolate works on.
#[test]
fn a_termination_after_a_script_error_is_reported_as_one() {
    for stress in [false, true] {
        common::on_big_stack(move || {
            let mut i = log_isolate(stress);
            terminate_at_next_poll(&i);
            let e = run(
                &mut i,
                "Promise.resolve().then(function () { log('job'); for (;;) {} }); null.x;",
                "a.js",
            )
            .unwrap_err();
            assert!(e.terminated, "{e:?}");
            assert_eq!(take_log(), ["job"]);
            // An ordinary job error after a script error: the script's error stays.
            let e = run(
                &mut i,
                "Promise.resolve().then(function () { log('job2'); }); null.y;",
                "b.js",
            )
            .unwrap_err();
            assert!(!e.terminated);
            assert_eq!(e.constructor.as_deref(), Some("TypeError"));
            assert_eq!(take_log(), ["job2"]);
        });
    }
}

/// `n` jobs in one drain, each `Promise.reject(new Error(..)).catch(next)`; the last job runs a
/// full collection. The marked bytes of that collection.
fn marked_at_the_last_job(n: u32) -> usize {
    let src = format!(
        "function loop(i) {{ if (i === 0) {{ gc(); return; }} \
         Promise.reject(new Error('x' + i)).catch(function () {{ loop(i - 1); }}); }}\nloop({n});"
    );
    let mut i = log_isolate(false);
    GCS.with(|g| g.set(0));
    run(&mut i, &src, "q3.js").unwrap();
    assert_eq!(GCS.with(std::cell::Cell::get), 1);
    assert!(i.take_unhandled_rejections().is_empty());
    i.gc_stats().last_marked_bytes
}

/// Q3: a long drain of handled rejections keeps a bounded heap: each handled rejection
/// leaves the rejected list when its handler is attached, so the live heap at the last job
/// does not grow with the number of jobs (it grew by about 320 bytes per rejection).
#[test]
fn a_long_reject_and_catch_drain_keeps_a_bounded_heap() {
    let (small, big) =
        common::on_big_stack(|| (marked_at_the_last_job(100), marked_at_the_last_job(3100)));
    assert!(
        big < small + 64 * 1024,
        "the live heap grew with the drain: {small} B at 100 jobs, {big} B at 3100 jobs"
    );
}

// ---- Promise.allKeyed, Promise.allSettledKeyed (the await-dictionary proposal) -------------
//
// No shell of `third_party/shells.toml` has them (node v26.13.0, QuickJS 2026-06-04), so the
// expected lines come from node with a polyfill that follows the proposal steps one by one
// (PerformPromiseAllKeyed: [[OwnPropertyKeys]], [[GetOwnProperty]], Get, C.resolve, Invoke
// "then"); ep9 gives the same lines, the job order included.

/// The keys (own, enumerable, string and symbol, in [[OwnPropertyKeys]] order; no inherited
/// or non-enumerable key), the null-prototype result, the first rejection, the settled
/// records, an empty object (resolved in the call), a non-object argument (a rejection with a
/// TypeError), getters and proxy traps in step order, and the job order with the other jobs.
#[test]
fn all_keyed_and_all_settled_keyed() {
    assert_eq!(
        run_both(
            r#"
var log = [];
function p(x) { log.push(x); }
function show(o) { return Object.getPrototypeOf(o) + ':' + Reflect.ownKeys(o).map(function (k) { var v = o[k]; return String(k) + '=' + (v && typeof v === 'object' ? v.status + '/' + ('value' in v ? v.value : v.reason) : v); }).join(','); }
var s = Symbol('s');
var src = { b: Promise.resolve(2), a: 1, 3: { then: function (r) { p('thenable'); r(3); } } };
src[s] = Promise.resolve('sym');
Object.defineProperty(src, 'hidden', { value: Promise.resolve('no'), enumerable: false });
Object.setPrototypeOf(src, { inherited: 9 });
Promise.allKeyed(src).then(function (o) { p('all ' + show(o)); });
Promise.allKeyed({ x: Promise.resolve(1), y: Promise.reject('E'), z: Promise.reject('F') }).then(function () { p('never'); }, function (e) { p('rej ' + e); });
Promise.allSettledKeyed({ ok: Promise.resolve(1), bad: Promise.reject(2), plain: 'v' }).then(function (o) { p('settled ' + show(o)); });
Promise.allKeyed({}).then(function (o) { p('empty ' + show(o)); });
Promise.allSettledKeyed({}).then(function (o) { p('empty2 ' + show(o)); });
Promise.allKeyed(1).catch(function (e) { p(e.constructor.name + '1'); });
Promise.allSettledKeyed('str').catch(function (e) { p(e.constructor.name + '2'); });
Promise.allKeyed(null).catch(function (e) { p(e.constructor.name + '3'); });
var g = { get a() { p('get a'); return 1; }, get b() { p('get b'); return 2; } };
Promise.allKeyed(g).then(function (o) { p('getters ' + show(o)); });
var order = { 2: 'two', 1: 'one', b: 'b', a: 'a' };
Promise.allSettledKeyed(order).then(function (o) { p('order ' + show(o)); });
Promise.allKeyed(new Proxy({ k: 1 }, { ownKeys: function () { p('ownKeys'); return ['k']; }, getOwnPropertyDescriptor: function (t, k) { p('gopd ' + k); return Reflect.getOwnPropertyDescriptor(t, k); }, get: function (t, k) { p('get ' + String(k)); return t[k]; } })).then(function (o) { p('proxy ' + show(o)); });
p('sync');
var done = Promise.resolve(); for (var i = 0; i < 12; i++) done = done.then(function () {});
done.then(function () { log.forEach(function (l) { print(l); }); });
"#
        ),
        lines(&[
            "get a",
            "get b",
            "ownKeys",
            "gopd k",
            "get k",
            "sync",
            "thenable",
            "empty null:",
            "empty2 null:",
            "TypeError1",
            "TypeError2",
            "TypeError3",
            "rej E",
            "settled null:ok=fulfilled/1,bad=rejected/2,plain=fulfilled/v",
            "getters null:a=1,b=2",
            "order null:1=fulfilled/one,2=fulfilled/two,b=fulfilled/b,a=fulfilled/a",
            "proxy null:k=1",
            "all null:3=3,b=2,a=1,Symbol(s)=sym",
        ])
    );
}

/// Lengths, names, the attributes {w, c}, the key order on %Promise% (after allSettled), the
/// receiver checks (NewPromiseCapability), a custom constructor and its `resolve`, and a
/// `resolve` that is not callable (a rejection with a TypeError).
#[test]
fn all_keyed_shapes_and_custom_constructors() {
    assert_eq!(
        run_both(
            r#"
var r = function (f) { try { f(); return 'ok'; } catch (e) { return e.constructor.name; } };
print(Promise.allKeyed.length, Promise.allKeyed.name, Promise.allSettledKeyed.length, Promise.allSettledKeyed.name);
print(Object.getOwnPropertyNames(Promise).filter(function (k) { return typeof Promise[k] === 'function'; }).slice(0, 4).join());
var d = Object.getOwnPropertyDescriptor(Promise, 'allKeyed'); print(d.writable, d.enumerable, d.configurable);
print(r(function () { Promise.allKeyed.call(1, {}); }), r(function () { Promise.allKeyed.call(function () {}, {}); }), r(function () { new Promise.allKeyed({}); }));
var thenCalls = 0;
function C(ex) { ex(function (v) { print('C resolve', typeof v, Object.keys(v).join()); }, function (e) { print('C reject', e); }); }
C.resolve = function (v) { return { then: function (f, rj) { thenCalls++; f(v * 10); } }; };
Promise.allKeyed.call(C, { a: 1, b: 2 });
Promise.allSettledKeyed.call(C, { c: 3 });
print('thenCalls', thenCalls);
var C2 = function (ex) { ex(function () {}, function (e) { print('C2 reject', e.constructor.name); }); };
C2.resolve = 5; Promise.allKeyed.call(C2, { a: 1 });
"#
        ),
        lines(&[
            "1 allKeyed 1 allSettledKeyed",
            "all,allSettled,allKeyed,allSettledKeyed",
            "true false true",
            "TypeError TypeError TypeError",
            "C resolve object a,b",
            "C resolve object c",
            "thenCalls 3",
            "C2 reject TypeError",
        ])
    );
}

/// The key loop of Promise.allKeyed and allSettledKeyed polls (H23 "Interrupt poll": a builtin
/// loop with no unit of its own; M7-P0 Codex r1 SPEC-POST-3): 200,000 non-enumerable keys
/// (made before the termination) stop the call, and the termination is not turned into a
/// rejection. Before the fix the call ran to its end.
#[test]
fn a_long_keyed_combinator_key_loop_stops_on_a_termination() {
    for f in ["allKeyed", "allSettledKeyed"] {
        let (terminated, stage) = common::on_big_stack(move || {
            let mut i = log_isolate(false);
            run(
                &mut i,
                "var o = {}; for (var k = 0; k < 200000; k++) Object.defineProperty(o, 'k' + k, { value: k });",
                "make.js",
            )
            .unwrap();
            i.terminate_handle().terminate();
            let src = format!(
                "var stage = 'before'; Promise.{f}(o).then(function () {{ log('settled'); }}, function () {{ log('rejected'); }}); stage = 'after';"
            );
            let r = run(&mut i, &src, "keyed.js");
            let terminated = r.is_err_and(|e| e.terminated);
            (terminated, common::global_text(&mut i, "stage"))
        });
        assert!(terminated, "{f}");
        assert_eq!(stage.as_deref(), Some("before"), "{f}");
        assert!(take_log().is_empty(), "{f}");
    }
}

// ---- PROMISE-SPECIES-FAST: the guard of the `then` fast path --------------------------------

/// `createRealm()`: a new realm (`Cx::create_realm`); its global object.
fn create_realm<'s>(
    cx: &mut ep9_vm::Cx<'s>,
    _this: ep9_vm::Local<'s>,
    _args: ep9_vm::Args<'s>,
    _nt: ep9_vm::Local<'s>,
) -> ep9_vm::JsResult<ep9_vm::Local<'s>> {
    Ok(cx.create_realm()?.into())
}

/// Runs `src` with `log`, `gc` and `createRealm`, the human fast paths `on` (off: only the
/// spec steps of `then`), then a microtask checkpoint: the logged lines (or the uncaught
/// exception) and the hits of the FASTDIFF row `promise-then` (the ep9_vm feature
/// `fastdiff-hits` is on in this crate's tests). `stress`: a collection before every
/// allocation, then the heap verifier.
fn run_then(src: &'static str, on: bool, stress: bool) -> (Result<Vec<String>, String>, u64) {
    common::on_big_stack(move || {
        let mut i = log_isolate(stress);
        i.register_host_function("createRealm", 0, create_realm);
        let _ = ep9_vm::internals::take_fastdiff_hits();
        let r = i.with_cx_checkpoint(|cx| {
            cx.set_human_fast_paths(on);
            cx.run_script(compile(src), "then.js").map(|_| ())
        });
        let hits = ep9_vm::internals::take_fastdiff_hits()
            .into_iter()
            .find(|(n, _)| *n == "promise-then")
            .map_or(0, |(_, n)| n);
        let out = take_log();
        i.collect_garbage();
        i.verify_heap().expect("a valid heap");
        // The switch is process-wide, keyed by the isolate id: on again before the drop.
        let _ = i.with_cx(|cx| {
            cx.set_human_fast_paths(true);
            Ok(())
        });
        (r.map(|_| out).map_err(|e| e.message), hits)
    })
}

/// `then` makes its new promise directly (`Cx::promise_species_is_intrinsic`, then
/// `Cx::perform_promise_then_derived`; FASTDIFF row `promise-then`) for an ordinary promise
/// of %Promise.prototype% with no own `constructor`, while `Promise.prototype.constructor` and
/// `Promise[Symbol.species]` are the intrinsic ones: settled and pending promises, empty
/// handlers, a throw, a thenable, a self-resolution, an own property that is not
/// `constructor`, a promise in dictionary mode (more deletes than the fast mode takes;
/// `Object.freeze`), `catch` (through its Invoke of `then`), and the `then` after a `finally`
/// (that `finally` itself calls no `then`: PROMISE-FINALLY-FAST). It takes the spec
/// steps of SpeciesConstructor for each other case: a subclass instance, an own `constructor` (a getter, %Promise%,
/// a number; on a promise in dictionary mode, where the shape counts 0 properties, by deletes
/// or by `Object.freeze`), `Promise.prototype.constructor` stored or made a getter or deleted
/// (and the fast path again once it is put back), `Promise[Symbol.species]` changed (a getter,
/// a getter that is not the builtin, a capability constructor, deleted), a promise or a `then`
/// of another realm, a receiver that is not a promise. When these steps end at the %Promise% of the
/// realm of `then`, the new promise is made directly too (`Cx::promise_then_steps`). The hits are
/// the `then` calls that made their promise directly. The lines are node v26.13.1's for the same script (`createRealm` = a node:vm
/// context's global); the run with the fast paths off and the run under GC stress print the
/// same lines.
#[test]
fn then_takes_the_species_fast_path_only_when_each_guard_holds() {
    let cases: &[(&str, &'static str, &[&str], u64)] = &[
        (
            "an ordinary promise",
            "var p = Promise.resolve(1); var d = p.then(function (v) { log('v', v); return v + 1; }); log(Object.getPrototypeOf(d) === Promise.prototype, d instanceof Promise, d !== p);",
            &["true true true", "v 1"],
            1,
        ),
        (
            "a pending promise, an empty handler",
            "var r; var p = new Promise(function (res) { r = res; }); var d = p.then(); var e = d.then(function (v) { log('got', v); }); r(5); log('sync');",
            &["sync", "got 5"],
            2,
        ),
        (
            "a rejection through an empty handler, a throw, a thenable",
            "var a = Promise.reject('no').then(function () { log('not run'); }); a.then(null, function (e) { log('reason', e); throw 'again'; }).then(null, function (e) { log('thrown', e); return { then: function (f) { log('thenable then'); f('t'); } }; }).then(function (v) { log('adopted', v); });",
            &["reason no", "thrown again", "thenable then", "adopted t"],
            4,
        ),
        (
            "a promise with an own property that is not constructor",
            "var p = Promise.resolve(2); p.tag = 1; p.then(function (v) { log('tagged', v); });",
            &["tagged 2"],
            1,
        ),
        (
            "a dictionary-mode promise with no own constructor",
            "var p = Promise.resolve(1); p.a = 1; for (var i = 0; i < 40; i++) p['k' + i] = i; for (i = 0; i < 40; i++) delete p['k' + i]; delete p.a; var d = p.then(function (v) { log('dict', v); }); log(Object.getPrototypeOf(d) === Promise.prototype);",
            &["true", "dict 1"],
            1,
        ),
        (
            "a frozen promise",
            "var p = Object.freeze(Promise.resolve(3)); var d = p.then(function (v) { log('frozen', v); }); log(Object.getPrototypeOf(d) === Promise.prototype);",
            &["true", "frozen 3"],
            1,
        ),
        (
            "the handler returns its own promise",
            "var d = Promise.resolve(3).then(function () { return d; }); d.then(null, function (e) { log(e.name, e.message, e instanceof TypeError); });",
            &["TypeError Chaining cycle detected for promise #<Promise> true"],
            2,
        ),
        (
            "a subclass instance",
            "class Sub extends Promise { constructor(ex) { log('Sub'); super(ex); } } var s = Sub.resolve(1); var d = s.then(function () {}); log(d instanceof Sub, d.constructor === Sub);",
            &["Sub", "Sub", "true true"],
            0,
        ),
        (
            "an own constructor getter on the promise",
            "class Sub extends Promise {} var p = Promise.resolve(1); Object.defineProperty(p, 'constructor', { get: function () { log('own get'); return Sub; } }); var d = p.then(); log(d instanceof Sub);",
            &["own get", "true"],
            0,
        ),
        (
            "an own constructor that is %Promise%",
            "var p = Promise.resolve(1); p.constructor = Promise; var d = p.then(); log(Object.getPrototypeOf(d) === Promise.prototype);",
            &["true"],
            1,
        ),
        (
            "an own constructor that is not an object",
            "var p = Promise.resolve(1); p.constructor = 5; try { p.then(); } catch (e) { log(e.name); }",
            &["TypeError"],
            0,
        ),
        (
            "a dictionary-mode promise with an own constructor",
            "class Sub extends Promise { constructor(ex) { log('Sub'); super(ex); } } var p = Promise.resolve(1); p.a = 1; for (var i = 0; i < 40; i++) p['k' + i] = i; for (i = 0; i < 40; i++) delete p['k' + i]; delete p.a; p.constructor = Sub; var d = p.then(); log(d instanceof Sub);",
            &["Sub", "true"],
            0,
        ),
        (
            "an own constructor, then frozen",
            "class Sub extends Promise {} var p = Promise.resolve(4); p.constructor = Sub; Object.freeze(p); log(p.then() instanceof Sub);",
            &["true"],
            0,
        ),
        (
            "Promise.prototype.constructor stored, then put back",
            "class Sub extends Promise {} var p = Promise.resolve(1); Promise.prototype.constructor = Sub; var a = p.then(); Promise.prototype.constructor = Promise; var b = p.then(); log(a instanceof Sub, b instanceof Sub, Object.getPrototypeOf(b) === Promise.prototype);",
            &["true false true"],
            1,
        ),
        (
            "a constructor getter on Promise.prototype",
            "var p = Promise.resolve(1); Object.defineProperty(Promise.prototype, 'constructor', { get: function () { log('proto get'); return Promise; }, configurable: true }); var d = p.then(); log(Object.getPrototypeOf(d) === Promise.prototype);",
            &["proto get", "true"],
            1,
        ),
        (
            "Promise.prototype.constructor deleted",
            "var p = Promise.resolve(1); delete Promise.prototype.constructor; var d = p.then(); log(Object.getPrototypeOf(d) === Promise.prototype, 'constructor' in Promise.prototype);",
            &["true true"],
            1,
        ),
        (
            "Promise[Symbol.species] changed, then put back",
            "class Sub extends Promise {} var p = Promise.resolve(1); var desc = Object.getOwnPropertyDescriptor(Promise, Symbol.species); Object.defineProperty(Promise, Symbol.species, { get: function () { log('species'); return Sub; }, configurable: true }); var a = p.then(); Object.defineProperty(Promise, Symbol.species, desc); var b = p.then(); log(a instanceof Sub, Object.getPrototypeOf(b) === Promise.prototype);",
            &["species", "true true"],
            1,
        ),
        (
            "a species getter that is not the builtin",
            "var p = Promise.resolve(1); Object.defineProperty(Promise, Symbol.species, { get: function () { log('own species'); return this; }, configurable: true }); var d = p.then(); log(Object.getPrototypeOf(d) === Promise.prototype);",
            &["own species", "true"],
            1,
        ),
        (
            "Promise[Symbol.species] a constructor of capabilities",
            "var made = 0; function Fake(ex) { made++; ex(function (v) { log('fake resolve', v); }, function () {}); } Object.defineProperty(Promise, Symbol.species, { value: Fake, configurable: true }); var d = Promise.resolve(7).then(function (v) { return v; }); log(made, d instanceof Fake);",
            &["1 true", "fake resolve 7"],
            0,
        ),
        (
            "Promise[Symbol.species] deleted",
            "var p = Promise.resolve(1); delete Promise[Symbol.species]; var d = p.then(); log(Object.getPrototypeOf(d) === Promise.prototype);",
            &["true"],
            1,
        ),
        (
            "a promise and a then of another realm",
            "var other = createRealm(); var op = other.Promise.resolve(1); var d1 = Promise.prototype.then.call(op, function () {}); var d2 = other.Promise.prototype.then.call(Promise.resolve(2), function () {}); var d3 = op.then(function () {}); log(d1 instanceof other.Promise, d1 instanceof Promise, d2 instanceof Promise, d3 instanceof other.Promise);",
            &["true false true true"],
            1,
        ),
        (
            "not a promise: a thenable and a number",
            "try { Promise.prototype.then.call({ then: function () {} }); } catch (e) { log('thenable', e.name); } try { Promise.prototype.then.call(1); } catch (e) { log('number', e.name); }",
            &["thenable TypeError", "number TypeError"],
            0,
        ),
        (
            "catch reaches then by Invoke, and a then after finally",
            "Promise.reject(1).catch(function (e) { log('caught', e); }); Promise.resolve(2).finally(function () { log('fin'); }).then(function (v) { log('fin value', v); });",
            &["caught 1", "fin", "fin value 2"],
            // catch's then and the then after finally. finally itself calls no then here: it
            // adds its reaction directly, and its jobs make no inner promise
            // (PROMISE-FINALLY-FAST).
            2,
        ),
        (
            "catch calls a then that user code replaced",
            "var p = Promise.reject(1); var saved = Promise.prototype.then; Promise.prototype.then = function (a, b) { log('patched', typeof a, typeof b); return saved.call(this, a, b); }; p.catch(function (e) { log('caught', e); }); Promise.prototype.then = saved;",
            &["patched undefined function", "caught 1"],
            1,
        ),
        (
            "await and async functions",
            "async function f(x) { var v = await x; log('awaited', v); return v + 1; } f(Promise.resolve(1)).then(function (v) { log('result', v); }); f(2);",
            &["awaited 1", "awaited 2", "result 2"],
            1,
        ),
    ];
    for &(name, src, want, hits) in cases {
        let (out, got) = run_then(src, true, false);
        assert_eq!(out, lines(want), "{name}");
        assert_eq!(got, hits, "{name}: fast path hits");
        let (spec, spec_hits) = run_then(src, false, false);
        assert_eq!(spec, out, "{name}: the spec steps (fast paths off)");
        assert_eq!(spec_hits, 0, "{name}: no hit with the fast paths off");
        let (stressed, stress_hits) = run_then(src, true, true);
        assert_eq!(stressed, out, "{name}: GC stress");
        assert_eq!(stress_hits, hits, "{name}: GC stress hits");
    }
}

/// A self-resolution of a new promise that the fast path made, whose handler is of another
/// realm: the reaction job runs in the handler's realm, and the TypeError is made in the realm
/// of `then` (the realm of the resolving functions that the fast path does not make,
/// §27.2.1.3.2 step 7.a, CreateBuiltinFunction's current realm), as with the fast paths off.
/// node v26.13.1 prints "TypeError false true" here (V8 makes it in the handler's realm); the
/// spec steps of ep9 (fast paths off) print "TypeError true false", and so must the fast path.
#[test]
fn a_self_resolution_error_is_made_in_the_realm_of_then() {
    let src = "var other = createRealm(); var d; var h = other.Reflect.apply.bind(null, function () { return d; }, undefined, []); d = Promise.resolve(3).then(h); d.then(null, function (e) { log(e.name, e instanceof TypeError, e instanceof other.TypeError); });";
    let want = lines(&["TypeError true false"]);
    let (out, hits) = run_then(src, true, false);
    assert_eq!(out, want);
    assert_eq!(hits, 2, "both `then` calls take the fast path");
    let (spec, spec_hits) = run_then(src, false, false);
    assert_eq!(spec, want, "the spec steps");
    assert_eq!(spec_hits, 0);
    assert_eq!(run_then(src, true, true).0, want, "GC stress");
}

// ---- PROMISE-SPECIES-FAST: a tracker hook that runs a checkpoint ---------------------------

thread_local! {
    /// The lines of `checkpoint_tracker`.
    static TRACKED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    /// The `checkpoint_tracker` calls that run now.
    static TRACKER_DEPTH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    /// The handle that `stop()` uses.
    static TERM: std::cell::RefCell<Option<ep9_vm::TerminateHandle>> =
        const { std::cell::RefCell::new(None) };
}

/// A HostPromiseRejectionTracker hook that, on "reject", runs the 3 steps that need an empty JS
/// stack: a microtask checkpoint (the hook doc says a hook must not; it gets an Error with JS
/// on the stack), the FinalizationRegistry cleanup, and a module run (`m.js`: its body runs
/// once; with JS on the stack a settled module gives its result with no checkpoint). One line
/// per call: "<depth> handle <reason>" or "<depth> reject <reason>: <checkpoint>; <cleanup>;
/// <module>", each "ok" or the message of its Error; the depth is the hook calls that run (2
/// or more: a hook ran inside the checkpoint of another).
fn checkpoint_tracker<'s>(
    cx: &mut ep9_vm::Cx<'s>,
    p: ep9_vm::Local<'s, ep9_vm::JsObject>,
    op: ep9_vm::PromiseRejectionOperation,
) {
    fn outcome<'s, T>(cx: &mut ep9_vm::Cx<'s>, r: ep9_vm::JsResult<T>) -> String {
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
        ep9_vm::PromiseRejectionOperation::Handle => format!("{depth} handle {reason}"),
        ep9_vm::PromiseRejectionOperation::Reject => {
            let r = cx.perform_microtask_checkpoint();
            let checkpoint = outcome(cx, r);
            let r = cx.cleanup_finalization_registries();
            let cleanup = outcome(cx, r);
            let unit = ep9_frontend::compile(
                "log('module body');",
                ep9_frontend::SourceOpts::module(),
                ep9_frontend::CompileOptions::default(),
            )
            .expect("compiles");
            let mut resolve =
                |_: &str, _: &str| -> Result<String, String> { Err("no import".into()) };
            let mut load = |_: &str| -> ep9_vm::CompileResult { unreachable!("no import") };
            let r = cx.run_module(unit, "m.js", &mut resolve, &mut load);
            let module = outcome(cx, r);
            format!("{depth} reject {reason}: {checkpoint}; {cleanup}; {module}")
        }
    };
    TRACKED.with(|t| t.borrow_mut().push(line));
    TRACKER_DEPTH.with(|d| d.set(d.get() - 1));
}

/// `stop()`: terminates the run (`TerminateHandle::terminate`); the next poll stops it.
fn stop<'s>(
    _cx: &mut ep9_vm::Cx<'s>,
    _this: ep9_vm::Local<'s>,
    _args: ep9_vm::Args<'s>,
    _nt: ep9_vm::Local<'s>,
) -> ep9_vm::JsResult<ep9_vm::Local<'s>> {
    TERM.with(|t| t.borrow().as_ref().expect("TERM set").terminate());
    Ok(ep9_vm::Local::undefined())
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
    /// (`Promise.reject('z').then()`) with its hook lines.
    after: Result<(), String>,
    again: Result<Vec<String>, String>,
}

/// Runs `src` on an isolate with `log`, `stop` and the hook `checkpoint_tracker`, the human
/// fast paths `on`, then a microtask checkpoint; then the embedder's checkpoint and a second
/// script on the same isolate. With the hits of the FASTDIFF row `promise-then` of `src`.
/// `stress`: a collection before every allocation, then the heap verifier.
fn run_tracked(src: &'static str, on: bool, stress: bool) -> (Tracked, u64) {
    common::on_big_stack(move || {
        let mut i = ep9_vm::Isolate::new(ep9_vm::IsolateConfig {
            heap: ep9_heap::HeapConfig {
                gc_stress: u32::from(stress),
                verify_after_gc: stress,
                ..ep9_heap::HeapConfig::default()
            },
            builtins: Some(&ep9_builtins::TABLE),
            promise_rejection_tracker: Some(checkpoint_tracker),
            ..ep9_vm::IsolateConfig::default()
        })
        .expect("an isolate");
        i.register_host_function("log", 1, log);
        i.register_host_function("stop", 0, stop);
        TERM.with(|t| *t.borrow_mut() = Some(i.terminate_handle()));
        TRACKED.with(|t| t.borrow_mut().clear());
        take_log();
        let _ = ep9_vm::internals::take_fastdiff_hits();
        let result = i
            .with_cx_checkpoint(|cx| {
                cx.set_human_fast_paths(on);
                cx.run_script(compile(src), "tracked.js").map(|_| ())
            })
            .map_err(|e| (e.message, e.terminated));
        let hits = ep9_vm::internals::take_fastdiff_hits()
            .into_iter()
            .find(|(n, _)| *n == "promise-then")
            .map_or(0, |(_, n)| n);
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
                cx.run_script(compile("Promise.reject('z').then();"), "again.js")
                    .map(|_| ())
            })
            .map(|()| TRACKED.with(|t| core::mem::take(&mut *t.borrow_mut())))
            .map_err(|e| e.message);
        assert_eq!(TRACKER_DEPTH.with(std::cell::Cell::get), 0);
        i.collect_garbage();
        i.verify_heap().expect("a valid heap");
        // The switch is process-wide, keyed by the isolate id: on again before the drop.
        let _ = i.with_cx(|cx| {
            cx.set_human_fast_paths(true);
            Ok(())
        });
        TERM.with(|t| *t.borrow_mut() = None);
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

/// L2-B1 of the review: a tracker hook that runs a microtask checkpoint on "reject" gets the
/// checkpoint's Error ("needs an empty JS stack") also when the promise is one that the `then`
/// fast path made and its reaction job settles (`settle_derived`, which runs with no frame of
/// the resolving functions), on both of its paths (a handler's throw or an empty handler
/// rejects; a self-resolution resolves, then rejects), as the spec steps (fast paths off) give
/// it from the resolving function's host frame. The FinalizationRegistry cleanup gives its
/// Error too, and a module run gives its result with no checkpoint. So no checkpoint runs
/// inside another (depth 1 at every line), and the calls, the rejections and the unhandled list
/// come in the same order on both paths and under GC stress. The `Err` path of `settle_derived`
/// (a `then` getter of the resolution terminates) leaves no mark: the embedder's next
/// checkpoint runs, and a later fast-path rejection gets the Error again.
#[test]
fn a_tracker_hook_cannot_run_a_checkpoint_while_a_derived_promise_settles() {
    let src = "var a = Promise.reject('a'); var d1 = a.then(); \
               var d2 = Promise.resolve(1).then(function () { throw 'b'; }); \
               var d3 = Promise.resolve(2).then(function () { return d3; }); log('sync');";
    let err = "Error: a microtask checkpoint needs an empty JS stack; \
               Error: FinalizationRegistry cleanup needs an empty JS stack; ok";
    let chain = "TypeError: Chaining cycle detected for promise #<Promise>";
    let want = Tracked {
        result: Ok(()),
        hook: vec![
            format!("1 reject a: {err}"),
            "1 handle a".to_string(),
            format!("1 reject a: {err}"),
            format!("1 reject b: {err}"),
            format!("1 reject {chain}: {err}"),
        ],
        log: vec!["module body".to_string(), "sync".to_string()],
        unhandled: vec!["a".to_string(), "b".to_string(), chain.to_string()],
        after: Ok(()),
        again: Ok(vec![
            format!("1 reject z: {err}"),
            "1 handle z".to_string(),
            format!("1 reject z: {err}"),
        ]),
    };
    let (fast, hits) = run_tracked(src, true, false);
    assert_eq!(fast, want, "the fast path");
    assert_eq!(hits, 3, "each `then` takes the fast path");
    let (spec, spec_hits) = run_tracked(src, false, false);
    assert_eq!(spec, want, "the spec steps (fast paths off)");
    assert_eq!(spec_hits, 0);
    assert_eq!(run_tracked(src, true, true).0, want, "GC stress");

    // A `then` getter of the resolution terminates inside the settle.
    let stopped = "var t = {}; Object.defineProperty(t, 'then', { get: function () { stop(); for (;;) {} } }); \
                   Promise.resolve(1).then(function () { return t; }); log('sync');";
    for on in [true, false] {
        let (got, hits) = run_tracked(stopped, on, false);
        assert!(matches!(got.result, Err((_, true))), "{got:?}");
        assert_eq!(got.hook, Vec::<String>::new());
        assert_eq!(got.log, ["sync"]);
        assert_eq!(got.after, Ok(()), "on {on}: the embedder's checkpoint runs");
        assert_eq!(got.again, want.again, "on {on}");
        assert_eq!(hits, u64::from(on));
    }
}

//! The iterator result object `{ value, done }` (§7.4.14) of every maker: the array, string,
//! TypedArray, Map, Set, matchAll and Intl segment iterators, the iterator helpers, generators,
//! async generators and async-from-sync iterators (`for await`, `yield*`, Array.fromAsync).
//! Each takes the kept shape of the current realm (ITER-RESULT-SHAPE, hono lever L5:
//! `ep9_vm` `object::new_iter_result`, `Cx::create_iterator_result`; FASTDIFF row
//! `iter-result`).
//! The tests check what user code can see: the keys and their order, the attributes, the
//! prototype (2 realms too), that each result is a new object, and that a change of one result,
//! of a literal with the same keys or of %Object.prototype% changes no later result.
//!
//! The lines of each script are node v24.22.1's and v26.15.0's for the same script
//! (`createRealm` = a node:vm context's global); each runs with the human fast paths on and off
//! and under GC stress.
//!
//! Each run has its own time guard: a thread with a 256 MiB stack, and the test waits for its
//! answer at most 120 s (300 s for a GC stress run), then fails.

use std::cell::RefCell;
use std::time::Duration;

use ep9_bytecode::{EvalContext, FunctionCtorKind};
use ep9_frontend::{CompileOptions, SourceOpts, Strictness};
use ep9_heap::HeapConfig;
use ep9_vm::{
    Args, CompileFailure, CompileResult, CompilerHooks, Cx, Isolate, IsolateConfig, JsResult, Local,
};

thread_local! {
    static LOG: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// The time guard of one run without GC stress, and of one with it.
const GUARD: u64 = 120;
const GUARD_STRESS: u64 = 300;

/// Runs `f` on a new thread with a 256 MiB stack (debug builds have no tail calls) and gives
/// its result. Panics if `f` panics, or if it gives no answer in `secs` seconds.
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

/// The compiler of `Function(...)`, in each realm.
static HOOKS: CompilerHooks = CompilerHooks {
    compile_eval: hook_eval,
    compile_function: hook_function,
    compile_script: hook_script,
};

/// A fresh isolate with the table, `log` and `createRealm`. `stress`: a collection before every
/// allocation, then the heap verifier.
fn isolate(stress: bool) -> Isolate {
    let mut i = Isolate::new(IsolateConfig {
        heap: HeapConfig {
            gc_stress: u32::from(stress),
            verify_after_gc: stress,
            ..HeapConfig::default()
        },
        builtins: Some(&ep9_builtins::TABLE),
        compiler: Some(&HOOKS),
        ..IsolateConfig::default()
    })
    .expect("an isolate");
    i.register_host_function("log", 1, log);
    i.register_host_function("createRealm", 0, create_realm);
    take_log();
    i
}

/// The `iter-result` hits since the last call (the ep9_vm feature `fastdiff-hits` is on in
/// this crate's tests).
fn hits() -> u64 {
    ep9_vm::internals::take_fastdiff_hits()
        .into_iter()
        .find(|(n, _)| *n == "iter-result")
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
}

/// What one run gave: the logged lines (or the uncaught exception) and the hits.
type Run = (Result<Vec<String>, String>, u64);

/// The start of every script of [`check`]: `show(r)` gives each own key of a result with its
/// value and attributes, and says if its prototype is not %Object.prototype% of this realm;
/// `steps(it, n)` and `pair(n, it)` log the results of `n` and 2 calls of `next`; `makers(g)`
/// gives one function per maker, made in the realm of the global `g`.
const PRELUDE: &str = r#"var P0 = Object.prototype, gpo = Object.getPrototypeOf, gopd = Object.getOwnPropertyDescriptor;
function txt(v) { return typeof v === 'string' ? JSON.stringify(v) : Array.isArray(v) ? '[' + v.map(txt) + ']' : String(v); }
function show(r) {
  var ks = Reflect.ownKeys(r), out = [];
  for (var i = 0; i < ks.length; i++) {
    var d = gopd(r, ks[i]);
    out.push(String(ks[i]) + '=' + (Object.hasOwn(d, 'value') ? txt(d.value) : 'accessor') + (d.writable ? ' w' : ' -') + (d.enumerable ? 'e' : '-') + (d.configurable ? 'c' : '-'));
  }
  return out.join(', ') + (gpo(r) === P0 ? '' : ', other proto') + (Object.isExtensible(r) ? '' : ', not extensible');
}
function steps(it, n) {
  var all = [];
  for (var i = 0; i < n; i++) { all[i] = it.next(); log(show(all[i])); }
  for (var i = 1; i < n; i++) if (all[i] === all[i - 1]) log('one object twice');
}
function pair(n, it) { var a = it.next(), b = it.next(); log(n, show(a), '|', show(b) + (a === b ? ' one object twice' : '')); }
var MAKERS = 'return {' +
  'array: function () { return ["a", 1.5].values(); },' +
  'keys: function () { return ["a"].keys(); },' +
  'entries: function () { return ["a"].entries(); },' +
  'string: function () { return "a\\u{1F600}"[Symbol.iterator](); },' +
  'typed: function () { return new Float64Array([1.5, 2]).values(); },' +
  'map: function () { var m = new Map(); m.set("k", 1); return m.entries(); },' +
  'set: function () { var s = new Set(); s.add("s"); return s.values(); },' +
  'matchAll: function () { return "a1b2".matchAll(/[0-9]/g); },' +
  'helperMap: function () { return [1].values().map(function (x) { return x + 0.5; }); },' +
  'helperFilter: function () { return [1, 2].values().filter(function (x) { return x > 1; }); },' +
  'helperTake: function () { return [1, 2].values().take(1); },' +
  'helperDrop: function () { return [1, 2].values().drop(1); },' +
  'helperFlatMap: function () { return [1].values().flatMap(function (x) { return [x, "f"]; }); },' +
  'generator: function () { return (function* () { yield "y"; return "r"; })(); }' +
  '}';
function makers(g) { return g.Function(MAKERS)(); }
"#;

/// Runs `PRELUDE` and `src` with the human fast paths `on`, then a microtask checkpoint, under
/// its time guard.
fn run(src: &'static str, on: bool, stress: bool) -> Run {
    guarded(if stress { GUARD_STRESS } else { GUARD }, move || {
        let mut i = isolate(stress);
        let _ = hits();
        let r = i.with_cx_checkpoint(|cx| {
            cx.set_human_fast_paths(on);
            cx.run_script(compile(&format!("{PRELUDE}{src}")), "iter.js")
                .map(|_| ())
        });
        let h = hits();
        let out = take_log();
        finish(i);
        (r.map(|_| out).map_err(|e| e.message), h)
    })
}

/// One case: (name, script, node's lines, `iter-result` hits).
type Case = (&'static str, &'static str, &'static [&'static str], u64);

/// Runs each case on, off and under GC stress, and checks the lines (node's) and the exact
/// hits of each run (0 with the fast paths off): one for each result that §7.4.14 makes, the ones
/// that a helper or a constructor reads from an inner iterator too. A built-in that reads the values
/// of an Array makes none (ITER-DIRECT, `ep9_vm` abi/iter.rs), as an iterator helper over an Array
/// Iterator and `new Float64Array([1.5, 2])` of
/// `typed`; nor does a step of `for await` in the first realm. It reports every wrong case, then fails.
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

/// Each maker: the keys `value` and `done` in this order, both writable, enumerable and
/// configurable, on an extensible new object of %Object.prototype%. The results of async
/// generators and of async-from-sync iterators are seen by a `then` getter too.
#[test]
fn each_maker_gives_a_new_plain_object_with_value_and_done() {
    let cases: &[Case] = &[
        (
            "array",
            "steps(makers(globalThis).array(), 4);",
            &[
                "value=\"a\" wec, done=false wec",
                "value=1.5 wec, done=false wec",
                "value=undefined wec, done=true wec",
                "value=undefined wec, done=true wec",
            ],
            4,
        ),
        (
            "keys",
            "steps(makers(globalThis).keys(), 4);",
            &[
                "value=0 wec, done=false wec",
                "value=undefined wec, done=true wec",
                "value=undefined wec, done=true wec",
                "value=undefined wec, done=true wec",
            ],
            4,
        ),
        (
            "entries",
            "steps(makers(globalThis).entries(), 4);",
            &[
                "value=[0,\"a\"] wec, done=false wec",
                "value=undefined wec, done=true wec",
                "value=undefined wec, done=true wec",
                "value=undefined wec, done=true wec",
            ],
            4,
        ),
        (
            "string",
            "steps(makers(globalThis).string(), 4);",
            &[
                "value=\"a\" wec, done=false wec",
                "value=\"\u{1f600}\" wec, done=false wec",
                "value=undefined wec, done=true wec",
                "value=undefined wec, done=true wec",
            ],
            4,
        ),
        (
            "typed",
            "steps(makers(globalThis).typed(), 4);",
            &[
                "value=1.5 wec, done=false wec",
                "value=2 wec, done=false wec",
                "value=undefined wec, done=true wec",
                "value=undefined wec, done=true wec",
            ],
            4,
        ),
        (
            "map",
            "steps(makers(globalThis).map(), 4);",
            &[
                "value=[\"k\",1] wec, done=false wec",
                "value=undefined wec, done=true wec",
                "value=undefined wec, done=true wec",
                "value=undefined wec, done=true wec",
            ],
            4,
        ),
        (
            "set",
            "steps(makers(globalThis).set(), 4);",
            &[
                "value=\"s\" wec, done=false wec",
                "value=undefined wec, done=true wec",
                "value=undefined wec, done=true wec",
                "value=undefined wec, done=true wec",
            ],
            4,
        ),
        (
            "matchAll",
            "steps(makers(globalThis).matchAll(), 4);",
            &[
                "value=[\"1\"] wec, done=false wec",
                "value=[\"2\"] wec, done=false wec",
                "value=undefined wec, done=true wec",
                "value=undefined wec, done=true wec",
            ],
            4,
        ),
        (
            "helperMap",
            "steps(makers(globalThis).helperMap(), 4);",
            &[
                "value=1.5 wec, done=false wec",
                "value=undefined wec, done=true wec",
                "value=undefined wec, done=true wec",
                "value=undefined wec, done=true wec",
            ],
            4,
        ),
        (
            "helperFilter",
            "steps(makers(globalThis).helperFilter(), 4);",
            &[
                "value=2 wec, done=false wec",
                "value=undefined wec, done=true wec",
                "value=undefined wec, done=true wec",
                "value=undefined wec, done=true wec",
            ],
            4,
        ),
        (
            "helperTake",
            "steps(makers(globalThis).helperTake(), 4);",
            &[
                "value=1 wec, done=false wec",
                "value=undefined wec, done=true wec",
                "value=undefined wec, done=true wec",
                "value=undefined wec, done=true wec",
            ],
            4,
        ),
        (
            "helperDrop",
            "steps(makers(globalThis).helperDrop(), 4);",
            &[
                "value=2 wec, done=false wec",
                "value=undefined wec, done=true wec",
                "value=undefined wec, done=true wec",
                "value=undefined wec, done=true wec",
            ],
            5,
        ),
        (
            "helperFlatMap",
            "steps(makers(globalThis).helperFlatMap(), 4);",
            &[
                "value=1 wec, done=false wec",
                "value=\"f\" wec, done=false wec",
                "value=undefined wec, done=true wec",
                "value=undefined wec, done=true wec",
            ],
            4,
        ),
        (
            "generator",
            "steps(makers(globalThis).generator(), 4);",
            &[
                "value=\"y\" wec, done=false wec",
                "value=\"r\" wec, done=true wec",
                "value=undefined wec, done=true wec",
                "value=undefined wec, done=true wec",
            ],
            4,
        ),
        (
            "an array iterator over an array-like object and one that grows",
            "steps(Array.prototype.values.call({ length: 1, 0: 'z' }), 2); var a = [1], it = a.values(); log(show(it.next())); a.push({ toString: function () { return 'obj'; } }); log(show(it.next()), show(it.next())); a.push(3); log(show(it.next()));",
            &[
                "value=\"z\" wec, done=false wec",
                "value=undefined wec, done=true wec",
                "value=1 wec, done=false wec",
                "value=obj wec, done=false wec value=undefined wec, done=true wec",
                "value=undefined wec, done=true wec",
            ],
            6,
        ),
        (
            "values of each type",
            "var a = [0, -0, 1.5, NaN, 'x', true, null, undefined, , Symbol.iterator, 10n]; var it = a.values(); for (var i = 0; i < 12; i++) log(show(it.next()));",
            &[
                "value=0 wec, done=false wec",
                "value=0 wec, done=false wec",
                "value=1.5 wec, done=false wec",
                "value=NaN wec, done=false wec",
                "value=\"x\" wec, done=false wec",
                "value=true wec, done=false wec",
                "value=null wec, done=false wec",
                "value=undefined wec, done=false wec",
                "value=undefined wec, done=false wec",
                "value=Symbol(Symbol.iterator) wec, done=false wec",
                "value=10 wec, done=false wec",
                "value=undefined wec, done=true wec",
            ],
            12,
        ),
        (
            "a generator: return before the start, next after the end",
            "function* f() { log('body'); yield 1; } var it = f(); log(show(it.return('v'))); steps(it, 2);",
            &[
                "value=\"v\" wec, done=true wec",
                "value=undefined wec, done=true wec",
                "value=undefined wec, done=true wec",
            ],
            3,
        ),
        (
            "a generator: return at a yield, return after the end",
            "function* f() { try { yield 1; } finally { log('finally'); } } var it = f(); log(show(it.next())); log(show(it.return(2.5))); log(show(it.return('again')));",
            &[
                "value=1 wec, done=false wec",
                "finally",
                "value=2.5 wec, done=true wec",
                "value=\"again\" wec, done=true wec",
            ],
            3,
        ),
        (
            "a generator: a yield in finally, then the return value",
            "function* f() { try { yield 1; } finally { yield 'f'; } } var it = f(); log(show(it.next())); log(show(it.return('v'))); steps(it, 2);",
            &[
                "value=1 wec, done=false wec",
                "value=\"f\" wec, done=false wec",
                "value=\"v\" wec, done=true wec",
                "value=undefined wec, done=true wec",
            ],
            4,
        ),
        (
            "a generator: throw at a yield that is caught",
            "function* f() { try { yield 1; } catch (e) { yield e; } } var it = f(); log(show(it.next())); log(show(it.throw('t'))); steps(it, 1);",
            &[
                "value=1 wec, done=false wec",
                "value=\"t\" wec, done=false wec",
                "value=undefined wec, done=true wec",
            ],
            3,
        ),
        (
            "yield * gives the result object of the inner iterator as it is",
            "var inner = { value: 'i', done: false, x: 1 }; function* f() { return yield* { [Symbol.iterator]: function () { return { next: function (v) { return v ? { done: 1, value: v } : inner; } }; } }; } var it = f(), a = it.next(); log(a === inner, show(a)); log(show(it.next('end')));",
            &[
                "true value=\"i\" wec, done=false wec, x=1 wec",
                "value=\"end\" wec, done=true wec",
            ],
            1,
        ),
        (
            "return of a helper: before the start, at a yield, after the end",
            "var h = [1, 2].values().map(function (x) { return x; }); log(show(h.return())); steps(h, 1); h = [1, 2].values().map(function (x) { return x; }); log(show(h.next())); log(show(h.return())); log(show(h.return()));",
            &[
                "value=undefined wec, done=true wec",
                "value=undefined wec, done=true wec",
                "value=1 wec, done=false wec",
                "value=undefined wec, done=true wec",
                "value=undefined wec, done=true wec",
            ],
            5,
        ),
        (
            "return of Iterator.from with no inner return",
            "var w = Iterator.from({ next: function () { return { done: true }; } }); log(show(w.return())); log(show(w.next()).slice(0, 4));",
            &["value=undefined wec, done=true wec", "done"],
            1,
        ),
        (
            "an async generator",
            "async function* f() { yield 'x'; return 'r'; } var it = f(); function p(n) { return function (r) { log(n, show(r)); }; } it.next().then(p(1)); it.next().then(p(2)); it.next().then(p(3)); it.return('v').then(p(4)); f().return('v').then(p(5));",
            &[
                "1 value=\"x\" wec, done=false wec",
                "5 value=\"v\" wec, done=true wec",
                "2 value=\"r\" wec, done=true wec",
                "3 value=undefined wec, done=true wec",
                "4 value=\"v\" wec, done=true wec",
            ],
            5,
        ),
        (
            "an async generator: then of the result objects",
            "Object.defineProperty(P0, 'then', { configurable: true, get: function () { if (Object.hasOwn(this, 'done')) log('get then:', show(this)); } }); async function* f() { yield 'x'; return 'r'; } var it = f(); it.next().then(function (r) { log('got', show(r)); return it.next(); }).then(function (r) { log('got', show(r)); });",
            &[
                "get then: value=\"x\" wec, done=false wec",
                "got value=\"x\" wec, done=false wec",
                "get then: value=\"r\" wec, done=true wec",
                "get then: value=\"r\" wec, done=true wec",
                "got value=\"r\" wec, done=true wec",
            ],
            2,
        ),
        // SYNC-STEP (`ep9_vm` generator.rs `async_from_sync_method`): each of the 3 steps makes the
        // result that the program gets. The built-in `next` of the Array makes none: the step reads
        // the element from the iterator (`step_builtin` of abi/iter.rs), and no JS code can see it.
        (
            "async-from-sync: for await over a sync iterable",
            "Object.defineProperty(P0, 'then', { configurable: true, get: function () { if (Object.hasOwn(this, 'done')) log('get then:', show(this)); } }); (async function () { for await (var v of ['p', Promise.resolve('q')]) log('v', v); log('end'); })();",
            &[
                "get then: value=\"p\" wec, done=false wec",
                "v p",
                "get then: value=\"q\" wec, done=false wec",
                "v q",
                "get then: value=undefined wec, done=true wec",
                "end",
            ],
            3,
        ),
        (
            "async-from-sync: yield * of a sync iterator with no return",
            "Object.defineProperty(P0, 'then', { configurable: true, get: function () { if (Object.hasOwn(this, 'done')) log('get then:', show(this)); } }); async function* f() { yield* { [Symbol.iterator]: function () { return { next: function () { return { value: 'n', done: false }; } }; } }; } var it = f(); it.next().then(function (r) { log('got', show(r)); return it.return('v'); }).then(function (r) { log('got', show(r)); });",
            &[
                "get then: value=\"n\" wec, done=false wec",
                "get then: value=\"n\" wec, done=false wec",
                "got value=\"n\" wec, done=false wec",
                "get then: value=\"v\" wec, done=true wec",
                "get then: value=\"v\" wec, done=true wec",
                "get then: value=\"v\" wec, done=true wec",
                "got value=\"v\" wec, done=true wec",
            ],
            4,
        ),
        (
            "Array.fromAsync of a sync iterable",
            "Object.defineProperty(P0, 'then', { configurable: true, get: function () { if (Object.hasOwn(this, 'done')) log('get then:', show(this)); } }); Array.fromAsync([1, Promise.resolve('two')]).then(function (a) { log('got', txt(a)); });",
            &[
                "get then: value=1 wec, done=false wec",
                "get then: value=\"two\" wec, done=false wec",
                "get then: value=undefined wec, done=true wec",
                "got [1,\"two\"]",
            ],
            6,
        ),
        (
            "Array.fromAsync: the mapper throws, the sync iterator has no return",
            "Object.defineProperty(P0, 'then', { configurable: true, get: function () { if (Object.hasOwn(this, 'done')) log('get then:', show(this)); } }); Array.fromAsync(['d'], function () { throw 'mapper'; }).catch(function (e) { log('got', e); });",
            &[
                "get then: value=\"d\" wec, done=false wec",
                "get then: value=undefined wec, done=true wec",
                "got mapper",
            ],
            3,
        ),
        (
            "for-of, spread, destructuring and Array.from",
            "var A = makers(globalThis); for (var n in A) { var s = []; for (var v of A[n]()) s.push(txt(v)); var [x, y] = A[n](); log(n, s, txt([...A[n]()]), txt(Array.from(A[n]())), txt(x), txt(y)); }",
            &[
                "array \"a\",1.5 [\"a\",1.5] [\"a\",1.5] \"a\" 1.5",
                "keys 0 [0] [0] 0 undefined",
                "entries [0,\"a\"] [[0,\"a\"]] [[0,\"a\"]] [0,\"a\"] undefined",
                "string \"a\",\"\u{1f600}\" [\"a\",\"\u{1f600}\"] [\"a\",\"\u{1f600}\"] \"a\" \"\u{1f600}\"",
                "typed 1.5,2 [1.5,2] [1.5,2] 1.5 2",
                "map [\"k\",1] [[\"k\",1]] [[\"k\",1]] [\"k\",1] undefined",
                "set \"s\" [\"s\"] [\"s\"] \"s\" undefined",
                "matchAll [\"1\"],[\"2\"] [[\"1\"],[\"2\"]] [[\"1\"],[\"2\"]] [\"1\"] [\"2\"]",
                "helperMap 1.5 [1.5] [1.5] 1.5 undefined",
                "helperFilter 2 [2] [2] 2 undefined",
                "helperTake 1 [1] [1] 1 undefined",
                "helperDrop 2 [2] [2] 2 undefined",
                "helperFlatMap 1,\"f\" [1,\"f\"] [1,\"f\"] 1 \"f\"",
                "generator \"y\" [\"y\"] [\"y\"] \"y\" undefined",
            ],
            // Array.from and the spread make none for the Map Iterator and the Set Iterator
            // (`Cx::walk`).
            121,
        ),
    ];
    check(cases);
}

/// User code changes one result (a key less, more keys, an accessor, a freeze, another
/// prototype, a role as a prototype, other values): the next results are as new.
#[test]
fn a_change_of_one_result_does_not_change_the_next_ones() {
    let cases: &[Case] = &[
        (
            "delete value",
            "var A = makers(globalThis); ['array', 'map', 'helperMap', 'generator'].forEach(function (n) { var r = A[n]().next(); delete r.value; log(n, show(r).slice(0, 120)); steps(A[n](), 2); });",
            &[
                "array done=false wec",
                "value=\"a\" wec, done=false wec",
                "value=1.5 wec, done=false wec",
                "map done=false wec",
                "value=[\"k\",1] wec, done=false wec",
                "value=undefined wec, done=true wec",
                "helperMap done=false wec",
                "value=1.5 wec, done=false wec",
                "value=undefined wec, done=true wec",
                "generator done=false wec",
                "value=\"y\" wec, done=false wec",
                "value=\"r\" wec, done=true wec",
            ],
            12,
        ),
        (
            "a third key and an index key",
            "var A = makers(globalThis); ['array', 'map', 'helperMap', 'generator'].forEach(function (n) { var r = A[n]().next(); r.extra = 1; r[0] = 'i'; log(n, show(r).slice(0, 120)); steps(A[n](), 2); });",
            &[
                "array 0=\"i\" wec, value=\"a\" wec, done=false wec, extra=1 wec",
                "value=\"a\" wec, done=false wec",
                "value=1.5 wec, done=false wec",
                "map 0=\"i\" wec, value=[\"k\",1] wec, done=false wec, extra=1 wec",
                "value=[\"k\",1] wec, done=false wec",
                "value=undefined wec, done=true wec",
                "helperMap 0=\"i\" wec, value=1.5 wec, done=false wec, extra=1 wec",
                "value=1.5 wec, done=false wec",
                "value=undefined wec, done=true wec",
                "generator 0=\"i\" wec, value=\"y\" wec, done=false wec, extra=1 wec",
                "value=\"y\" wec, done=false wec",
                "value=\"r\" wec, done=true wec",
            ],
            12,
        ),
        (
            "70 more keys",
            "var A = makers(globalThis); ['array', 'map', 'helperMap', 'generator'].forEach(function (n) { var r = A[n]().next(); for (var i = 0; i < 70; i++) r['k' + i] = i; log(n, show(r).slice(0, 120)); steps(A[n](), 2); });",
            &[
                "array value=\"a\" wec, done=false wec, k0=0 wec, k1=1 wec, k2=2 wec, k3=3 wec, k4=4 wec, k5=5 wec, k6=6 wec, k7=7 wec, k8=8 wec,",
                "value=\"a\" wec, done=false wec",
                "value=1.5 wec, done=false wec",
                "map value=[\"k\",1] wec, done=false wec, k0=0 wec, k1=1 wec, k2=2 wec, k3=3 wec, k4=4 wec, k5=5 wec, k6=6 wec, k7=7 wec, k8=8 ",
                "value=[\"k\",1] wec, done=false wec",
                "value=undefined wec, done=true wec",
                "helperMap value=1.5 wec, done=false wec, k0=0 wec, k1=1 wec, k2=2 wec, k3=3 wec, k4=4 wec, k5=5 wec, k6=6 wec, k7=7 wec, k8=8 wec,",
                "value=1.5 wec, done=false wec",
                "value=undefined wec, done=true wec",
                "generator value=\"y\" wec, done=false wec, k0=0 wec, k1=1 wec, k2=2 wec, k3=3 wec, k4=4 wec, k5=5 wec, k6=6 wec, k7=7 wec, k8=8 wec,",
                "value=\"y\" wec, done=false wec",
                "value=\"r\" wec, done=true wec",
            ],
            12,
        ),
        (
            "done becomes an accessor",
            "var A = makers(globalThis); ['array', 'map', 'helperMap', 'generator'].forEach(function (n) { var r = A[n]().next(); Object.defineProperty(r, 'done', { get: function () { return 'g'; } }); log(n, show(r).slice(0, 120)); steps(A[n](), 2); });",
            &[
                "array value=\"a\" wec, done=accessor -ec",
                "value=\"a\" wec, done=false wec",
                "value=1.5 wec, done=false wec",
                "map value=[\"k\",1] wec, done=accessor -ec",
                "value=[\"k\",1] wec, done=false wec",
                "value=undefined wec, done=true wec",
                "helperMap value=1.5 wec, done=accessor -ec",
                "value=1.5 wec, done=false wec",
                "value=undefined wec, done=true wec",
                "generator value=\"y\" wec, done=accessor -ec",
                "value=\"y\" wec, done=false wec",
                "value=\"r\" wec, done=true wec",
            ],
            12,
        ),
        (
            "freeze",
            "var A = makers(globalThis); ['array', 'map', 'helperMap', 'generator'].forEach(function (n) { var r = A[n]().next(); Object.freeze(r); log(n, show(r).slice(0, 120)); steps(A[n](), 2); });",
            &[
                "array value=\"a\" -e-, done=false -e-, not extensible",
                "value=\"a\" wec, done=false wec",
                "value=1.5 wec, done=false wec",
                "map value=[\"k\",1] -e-, done=false -e-, not extensible",
                "value=[\"k\",1] wec, done=false wec",
                "value=undefined wec, done=true wec",
                "helperMap value=1.5 -e-, done=false -e-, not extensible",
                "value=1.5 wec, done=false wec",
                "value=undefined wec, done=true wec",
                "generator value=\"y\" -e-, done=false -e-, not extensible",
                "value=\"y\" wec, done=false wec",
                "value=\"r\" wec, done=true wec",
            ],
            12,
        ),
        (
            "value becomes read-only",
            "var A = makers(globalThis); ['array', 'map', 'helperMap', 'generator'].forEach(function (n) { var r = A[n]().next(); Object.defineProperty(r, 'value', { writable: false }); log(n, show(r).slice(0, 120)); steps(A[n](), 2); });",
            &[
                "array value=\"a\" -ec, done=false wec",
                "value=\"a\" wec, done=false wec",
                "value=1.5 wec, done=false wec",
                "map value=[\"k\",1] -ec, done=false wec",
                "value=[\"k\",1] wec, done=false wec",
                "value=undefined wec, done=true wec",
                "helperMap value=1.5 -ec, done=false wec",
                "value=1.5 wec, done=false wec",
                "value=undefined wec, done=true wec",
                "generator value=\"y\" -ec, done=false wec",
                "value=\"y\" wec, done=false wec",
                "value=\"r\" wec, done=true wec",
            ],
            12,
        ),
        (
            "the prototype becomes null",
            "var A = makers(globalThis); ['array', 'map', 'helperMap', 'generator'].forEach(function (n) { var r = A[n]().next(); Object.setPrototypeOf(r, null); log(n, show(r).slice(0, 120)); steps(A[n](), 2); });",
            &[
                "array value=\"a\" wec, done=false wec, other proto",
                "value=\"a\" wec, done=false wec",
                "value=1.5 wec, done=false wec",
                "map value=[\"k\",1] wec, done=false wec, other proto",
                "value=[\"k\",1] wec, done=false wec",
                "value=undefined wec, done=true wec",
                "helperMap value=1.5 wec, done=false wec, other proto",
                "value=1.5 wec, done=false wec",
                "value=undefined wec, done=true wec",
                "generator value=\"y\" wec, done=false wec, other proto",
                "value=\"y\" wec, done=false wec",
                "value=\"r\" wec, done=true wec",
            ],
            12,
        ),
        (
            "the result becomes a prototype",
            "var A = makers(globalThis); ['array', 'map', 'helperMap', 'generator'].forEach(function (n) { var r = A[n]().next(); var c = Object.create(r); r.value = 'inherited'; log(c.value, c.done); delete r.done; log(c.value, c.done); log(n, show(r).slice(0, 120)); steps(A[n](), 2); });",
            &[
                "inherited false",
                "inherited undefined",
                "array value=\"inherited\" wec",
                "value=\"a\" wec, done=false wec",
                "value=1.5 wec, done=false wec",
                "inherited false",
                "inherited undefined",
                "map value=\"inherited\" wec",
                "value=[\"k\",1] wec, done=false wec",
                "value=undefined wec, done=true wec",
                "inherited false",
                "inherited undefined",
                "helperMap value=\"inherited\" wec",
                "value=1.5 wec, done=false wec",
                "value=undefined wec, done=true wec",
                "inherited false",
                "inherited undefined",
                "generator value=\"inherited\" wec",
                "value=\"y\" wec, done=false wec",
                "value=\"r\" wec, done=true wec",
            ],
            12,
        ),
        (
            "other types of values",
            "var A = makers(globalThis); ['array', 'map', 'helperMap', 'generator'].forEach(function (n) { var r = A[n]().next(); r.value = 2.5; r.done = { toString: function () { return 'D'; } }; log(n, show(r).slice(0, 120)); steps(A[n](), 2); });",
            &[
                "array value=2.5 wec, done=D wec",
                "value=\"a\" wec, done=false wec",
                "value=1.5 wec, done=false wec",
                "map value=2.5 wec, done=D wec",
                "value=[\"k\",1] wec, done=false wec",
                "value=undefined wec, done=true wec",
                "helperMap value=2.5 wec, done=D wec",
                "value=1.5 wec, done=false wec",
                "value=undefined wec, done=true wec",
                "generator value=2.5 wec, done=D wec",
                "value=\"y\" wec, done=false wec",
                "value=\"r\" wec, done=true wec",
            ],
            12,
        ),
    ];
    check(cases);
}

/// Literals `{ value, done }` with small integers come first, then results with other types of
/// values; %Object.prototype% has setters or read-only properties `value` and `done` (a define
/// calls no setter), is frozen, or changes; the root of the shape tree has no free place
/// (no hit then: the spec steps make the object).
#[test]
fn user_shapes_and_a_changed_object_prototype_do_not_change_a_result() {
    let cases: &[Case] = &[
        (
            "literals { value, done } with small integers first",
            "function get(o) { return txt(o.value) + txt(o.done); } var l = []; for (var i = 0; i < 20; i++) { l.push({ value: i, done: 1 }); get(l[i]); } var it = ['s', 1.5, undefined, {}, 7].values(); for (var i = 0; i < 6; i++) log(get(it.next())); log(get(l[0]), get(l[19])); l[3].value = 'w'; log(get(l[3]), get({ value: 1.5, done: 'x' }));",
            &[
                "\"s\"false",
                "1.5false",
                "undefinedfalse",
                "[object Object]false",
                "7false",
                "undefinedtrue",
                "01 191",
                "\"w\"1 1.5\"x\"",
            ],
            6,
        ),
        (
            "literals { done, value } keep their order",
            "log(show({ done: 1, value: 2 })); steps([1].values(), 1); log(show({ done: 1, value: 2 }));",
            &[
                "done=1 wec, value=2 wec",
                "value=1 wec, done=false wec",
                "done=1 wec, value=2 wec",
            ],
            1,
        ),
        (
            "setters on Object.prototype are not called",
            "['value', 'done'].forEach(function (k) { Object.defineProperty(P0, k, { __proto__: null, configurable: true, set: function () { log('set', k); }, get: function () { return 'get ' + k; } }); }); var A = makers(globalThis); for (var n in A) pair(n, A[n]());",
            &[
                "array value=\"a\" wec, done=false wec | value=1.5 wec, done=false wec",
                "keys value=0 wec, done=false wec | value=undefined wec, done=true wec",
                "entries value=[0,\"a\"] wec, done=false wec | value=undefined wec, done=true wec",
                "string value=\"a\" wec, done=false wec | value=\"\u{1f600}\" wec, done=false wec",
                "typed value=1.5 wec, done=false wec | value=2 wec, done=false wec",
                "map value=[\"k\",1] wec, done=false wec | value=undefined wec, done=true wec",
                "set value=\"s\" wec, done=false wec | value=undefined wec, done=true wec",
                "matchAll value=[\"1\"] wec, done=false wec | value=[\"2\"] wec, done=false wec",
                "helperMap value=1.5 wec, done=false wec | value=undefined wec, done=true wec",
                "helperFilter value=2 wec, done=false wec | value=undefined wec, done=true wec",
                "helperTake value=1 wec, done=false wec | value=undefined wec, done=true wec",
                "helperDrop value=2 wec, done=false wec | value=undefined wec, done=true wec",
                "helperFlatMap value=1 wec, done=false wec | value=\"f\" wec, done=false wec",
                "generator value=\"y\" wec, done=false wec | value=\"r\" wec, done=true wec",
            ],
            29,
        ),
        (
            "read-only data properties on Object.prototype",
            "Object.defineProperty(P0, 'value', { value: 'ro' }); Object.defineProperty(P0, 'done', { __proto__: null, value: 'ro' }); var A = makers(globalThis); for (var n in A) pair(n, A[n]());",
            &[
                "array value=\"a\" wec, done=false wec | value=1.5 wec, done=false wec",
                "keys value=0 wec, done=false wec | value=undefined wec, done=true wec",
                "entries value=[0,\"a\"] wec, done=false wec | value=undefined wec, done=true wec",
                "string value=\"a\" wec, done=false wec | value=\"\u{1f600}\" wec, done=false wec",
                "typed value=1.5 wec, done=false wec | value=2 wec, done=false wec",
                "map value=[\"k\",1] wec, done=false wec | value=undefined wec, done=true wec",
                "set value=\"s\" wec, done=false wec | value=undefined wec, done=true wec",
                "matchAll value=[\"1\"] wec, done=false wec | value=[\"2\"] wec, done=false wec",
                "helperMap value=1.5 wec, done=false wec | value=undefined wec, done=true wec",
                "helperFilter value=2 wec, done=false wec | value=undefined wec, done=true wec",
                "helperTake value=1 wec, done=false wec | value=undefined wec, done=true wec",
                "helperDrop value=2 wec, done=false wec | value=undefined wec, done=true wec",
                "helperFlatMap value=1 wec, done=false wec | value=\"f\" wec, done=false wec",
                "generator value=\"y\" wec, done=false wec | value=\"r\" wec, done=true wec",
            ],
            29,
        ),
        (
            "Object.prototype is frozen",
            "Object.freeze(P0); var A = makers(globalThis); for (var n in A) pair(n, A[n]());",
            &[
                "array value=\"a\" wec, done=false wec | value=1.5 wec, done=false wec",
                "keys value=0 wec, done=false wec | value=undefined wec, done=true wec",
                "entries value=[0,\"a\"] wec, done=false wec | value=undefined wec, done=true wec",
                "string value=\"a\" wec, done=false wec | value=\"\u{1f600}\" wec, done=false wec",
                "typed value=1.5 wec, done=false wec | value=2 wec, done=false wec",
                "map value=[\"k\",1] wec, done=false wec | value=undefined wec, done=true wec",
                "set value=\"s\" wec, done=false wec | value=undefined wec, done=true wec",
                "matchAll value=[\"1\"] wec, done=false wec | value=[\"2\"] wec, done=false wec",
                "helperMap value=1.5 wec, done=false wec | value=undefined wec, done=true wec",
                "helperFilter value=2 wec, done=false wec | value=undefined wec, done=true wec",
                "helperTake value=1 wec, done=false wec | value=undefined wec, done=true wec",
                "helperDrop value=2 wec, done=false wec | value=undefined wec, done=true wec",
                "helperFlatMap value=1 wec, done=false wec | value=\"f\" wec, done=false wec",
                "generator value=\"y\" wec, done=false wec | value=\"r\" wec, done=true wec",
            ],
            29,
        ),
        (
            "Object.prototype changes between 2 results",
            "var it = [1, 2, 3].values(); log(show(it.next())); P0.extra = 5; var r = it.next(); log(show(r), r.extra); delete P0.extra; delete P0.valueOf; r = it.next(); log(show(r), r.extra);",
            &[
                "value=1 wec, done=false wec",
                "value=2 wec, done=false wec 5",
                "value=3 wec, done=false wec undefined",
            ],
            3,
        ),
        (
            "70 live literals with other first keys before the first result",
            "var keep = []; for (var i = 0; i < 70; i++) keep.push(Function('return { a' + i + ': 1, b: 2 }')()); var A = makers(globalThis); for (var n in A) pair(n, A[n]()); log(keep.length, show(keep[69]), show({ value: 1, done: 2 }));",
            &[
                "array value=\"a\" wec, done=false wec | value=1.5 wec, done=false wec",
                "keys value=0 wec, done=false wec | value=undefined wec, done=true wec",
                "entries value=[0,\"a\"] wec, done=false wec | value=undefined wec, done=true wec",
                "string value=\"a\" wec, done=false wec | value=\"\u{1f600}\" wec, done=false wec",
                "typed value=1.5 wec, done=false wec | value=2 wec, done=false wec",
                "map value=[\"k\",1] wec, done=false wec | value=undefined wec, done=true wec",
                "set value=\"s\" wec, done=false wec | value=undefined wec, done=true wec",
                "matchAll value=[\"1\"] wec, done=false wec | value=[\"2\"] wec, done=false wec",
                "helperMap value=1.5 wec, done=false wec | value=undefined wec, done=true wec",
                "helperFilter value=2 wec, done=false wec | value=undefined wec, done=true wec",
                "helperTake value=1 wec, done=false wec | value=undefined wec, done=true wec",
                "helperDrop value=2 wec, done=false wec | value=undefined wec, done=true wec",
                "helperFlatMap value=1 wec, done=false wec | value=\"f\" wec, done=false wec",
                "generator value=\"y\" wec, done=false wec | value=\"r\" wec, done=true wec",
                "70 a69=1 wec, b=2 wec value=1 wec, done=2 wec",
            ],
            0,
        ),
        (
            "70 live literals with other first keys after the first result",
            "steps([1].values(), 1); var keep = []; for (var i = 0; i < 70; i++) keep.push(Function('return { a' + i + ': 1, b: 2 }')()); steps(['x'].values(), 2); log(keep.length, show(keep[69]), show({ value: 1, done: 2 }));",
            &[
                "value=1 wec, done=false wec",
                "value=\"x\" wec, done=false wec",
                "value=undefined wec, done=true wec",
                "70 a69=1 wec, b=2 wec value=1 wec, done=2 wec",
            ],
            3,
        ),
    ];
    check(cases);
}

/// 2 realms: the prototype of a result is %Object.prototype% of the realm of the function that
/// makes it (`next`, or the generator body of a `yield`), also when the 2 realms take turns.
#[test]
fn a_result_belongs_to_the_realm_of_its_maker() {
    let cases: &[Case] = &[
        (
            "made in one realm, called from the other, 3 times in turns: array keys entries string typed map set",
            "var other = createRealm(), P1 = other.Object.prototype, A = makers(globalThis), B = makers(other); function of(r) { return gpo(r) === P0 ? 'A' : gpo(r) === P1 ? 'B' : '?'; } var nextB = other.Function('it', 'return it.next();'), nextA = function (it) { return it.next(); }; ['array','keys','entries','string','typed','map','set'].forEach(function (n) { var s = ''; for (var i = 0; i < 3; i++) { var a = A[n](), b = B[n](); s += ' ' + of(nextB(a)) + of(nextA(b)) + of(nextB(a)) + of(nextA(b)) + of(nextA(a)) + of(nextB(b)); } log(n + s); });",
            &[
                "array ABABAB ABABAB ABABAB",
                "keys ABABAB ABABAB ABABAB",
                "entries ABABAB ABABAB ABABAB",
                "string ABABAB ABABAB ABABAB",
                "typed ABABAB ABABAB ABABAB",
                "map ABABAB ABABAB ABABAB",
                "set ABABAB ABABAB ABABAB",
            ],
            135,
        ),
        (
            "made in one realm, called from the other, 3 times in turns: matchAll helperMap helperFilter helperTake helperDrop helperFlatMap generator",
            "var other = createRealm(), P1 = other.Object.prototype, A = makers(globalThis), B = makers(other); function of(r) { return gpo(r) === P0 ? 'A' : gpo(r) === P1 ? 'B' : '?'; } var nextB = other.Function('it', 'return it.next();'), nextA = function (it) { return it.next(); }; ['matchAll','helperMap','helperFilter','helperTake','helperDrop','helperFlatMap','generator'].forEach(function (n) { var s = ''; for (var i = 0; i < 3; i++) { var a = A[n](), b = B[n](); s += ' ' + of(nextB(a)) + of(nextA(b)) + of(nextB(a)) + of(nextA(b)) + of(nextA(a)) + of(nextB(b)); } log(n + s); });",
            &[
                "matchAll ABABAB ABABAB ABABAB",
                "helperMap ABABAB ABABAB ABABAB",
                "helperFilter ABABAB ABABAB ABABAB",
                "helperTake ABABAB ABABAB ABABAB",
                "helperDrop ABABAB ABABAB ABABAB",
                "helperFlatMap ABABAB ABABAB ABABAB",
                "generator ABABAB ABABAB ABABAB",
            ],
            171,
        ),
        (
            "async generators of 2 realms",
            "var other = createRealm(), P1 = other.Object.prototype, A = makers(globalThis), B = makers(other); function of(r) { return gpo(r) === P0 ? 'A' : gpo(r) === P1 ? 'B' : '?'; } var nextB = other.Function('it', 'return it.next();'), nextA = function (it) { return it.next(); }; var mk = 'return (async function* () { yield 1; return 2; })()'; var a = Function(mk)(), b = other.Function(mk)(); function p(n) { return function (r) { log(n, of(r), r.value, r.done); }; } a.next().then(p('a1')); nextB(a).then(p('a2')); nextB(a).then(p('a3')); b.next().then(p('b1')); nextB(b).then(p('b2')); b.return(3).then(p('b3'));",
            &[
                "a1 A 1 false",
                "b1 B 1 false",
                "a2 A 2 true",
                "a3 A undefined true",
                "b2 B 2 true",
                "b3 B 3 true",
            ],
            6,
        ),
        (
            "Array.fromAsync of 2 realms, then a mapper that throws",
            "var other = createRealm(), P1 = other.Object.prototype, A = makers(globalThis), B = makers(other); function of(r) { return gpo(r) === P0 ? 'A' : gpo(r) === P1 ? 'B' : '?'; } var nextB = other.Function('it', 'return it.next();'), nextA = function (it) { return it.next(); }; [[P0, 'A'], [P1, 'B']].forEach(function (p) { Object.defineProperty(p[0], 'then', { configurable: true, get: function () { if (Object.hasOwn(this, 'done')) log(p[1], of(this), this.value, this.done); } }); }); var thrower = function () { throw 'mapper'; }; Array.fromAsync(['a']).then(function () { return other.Array.fromAsync(['b']); }).then(function () { return Array.fromAsync(other.Array.of('c')); }).then(function () { return other.Array.fromAsync(['d'], thrower); }).catch(function (e) { log(e); return Array.fromAsync(other.Array.of('e'), thrower); }).catch(function (e) { log('end', e); });",
            &[
                "A A a false",
                "A A undefined true",
                "B B b false",
                "B B undefined true",
                "A A c false",
                "A A undefined true",
                "B B d false",
                "B B undefined true",
                "mapper",
                "A A e false",
                "A A undefined true",
                "end mapper",
            ],
            18,
        ),
        // A call makes 4 results that the program gets: the 2 steps over `[1]`, the step over `[2]`, and
        // the `return` of the `break`. `fa` runs 2 times in the first realm: 4 each (SYNC-STEP, above).
        // `fb` runs in the other realm, with the spec steps: the 3 results of the built-in `next` too, 7.
        (
            "for await of 2 realms, to the end and with a break",
            "var other = createRealm(), P1 = other.Object.prototype, A = makers(globalThis), B = makers(other); function of(r) { return gpo(r) === P0 ? 'A' : gpo(r) === P1 ? 'B' : '?'; } var nextB = other.Function('it', 'return it.next();'), nextA = function (it) { return it.next(); }; [[P0, 'A'], [P1, 'B']].forEach(function (p) { Object.defineProperty(p[0], 'then', { configurable: true, get: function () { if (Object.hasOwn(this, 'done')) log(p[1], of(this), this.value, this.done); } }); }); var src = 'return (async function () { for await (var v of [1]) ; for await (var v of [2]) break; })'; var fa = Function(src)(), fb = other.Function(src)(); fa().then(fb).then(fa).then(function () { log('end'); });",
            &[
                "A A 1 false",
                "A A undefined true",
                "A A 2 false",
                "A A undefined true",
                "B B 1 false",
                "B B undefined true",
                "B B 2 false",
                "B B undefined true",
                "A A 1 false",
                "A A undefined true",
                "A A 2 false",
                "A A undefined true",
                "end",
            ],
            15,
        ),
        (
            "Intl segment iterators of 2 realms",
            "var other = createRealm(), P1 = other.Object.prototype, A = makers(globalThis), B = makers(other); function of(r) { return gpo(r) === P0 ? 'A' : gpo(r) === P1 ? 'B' : '?'; } var nextB = other.Function('it', 'return it.next();'), nextA = function (it) { return it.next(); }; function mk(g) { return new g.Intl.Segmenter('en').segment('abcde')[Symbol.iterator](); } var a = mk(globalThis), b = mk(other), na = a.next, nb = b.next; function t(r) { return of(r) + (r.done ? '.' : r.value.segment); } for (var i = 0; i < 3; i++) log(t(a.next()), t(b.next()), t(nb.call(a)), t(na.call(b)), t(a.next()), t(b.next()));",
            &[
                "Aa Ba Bb Ab Ac Bc",
                "Ad Bd Be Ae A. B.",
                "A. B. B. A. A. B.",
            ],
            18,
        ),
        (
            "next of the other realm on an iterator of this realm",
            "var other = createRealm(), P1 = other.Object.prototype, A = makers(globalThis), B = makers(other); function of(r) { return gpo(r) === P0 ? 'A' : gpo(r) === P1 ? 'B' : '?'; } var nextB = other.Function('it', 'return it.next();'), nextA = function (it) { return it.next(); }; ['array', 'string', 'typed', 'map', 'set', 'matchAll', 'helperMap'].forEach(function (n) { var a = A[n](), b = B[n](), na = a.next, nb = b.next; log(n, of(nb.call(a)), of(na.call(b)), of(na.call(a)), of(nb.call(b))); });",
            &[
                "array B A A B",
                "string B A A B",
                "typed B A A B",
                "map B A A B",
                "set B A A B",
                "matchAll B A A B",
                "helperMap B A A B",
            ],
            34,
        ),
        (
            "yield of a generator of the other realm",
            "var other = createRealm(), P1 = other.Object.prototype, A = makers(globalThis), B = makers(other); function of(r) { return gpo(r) === P0 ? 'A' : gpo(r) === P1 ? 'B' : '?'; } var nextB = other.Function('it', 'return it.next();'), nextA = function (it) { return it.next(); }; var a = A.generator(), b = B.generator(); for (var i = 0; i < 3; i++) log(of(b.next.call(a)), of(a.next.call(b)));",
            &["A B", "B A", "B A"],
            6,
        ),
        (
            "a throw in the other realm, then a result of this realm",
            "var other = createRealm(), P1 = other.Object.prototype, A = makers(globalThis), B = makers(other); function of(r) { return gpo(r) === P0 ? 'A' : gpo(r) === P1 ? 'B' : '?'; } var nextB = other.Function('it', 'return it.next();'), nextA = function (it) { return it.next(); }; for (var i = 0; i < 2; i++) { try { B.map().next.call(1); } catch (e) { log(e instanceof other.TypeError); } log(of(A.map().next()), of(B.map().next())); }",
            &["true", "A B", "true", "A B"],
            4,
        ),
        (
            "literals of both realms",
            "var other = createRealm(), P1 = other.Object.prototype, A = makers(globalThis), B = makers(other); function of(r) { return gpo(r) === P0 ? 'A' : gpo(r) === P1 ? 'B' : '?'; } var nextB = other.Function('it', 'return it.next();'), nextA = function (it) { return it.next(); }; var lb = other.Function('return { value: 1, done: 2 };'); for (var i = 0; i < 2; i++) log(of(A.array().next()), of(lb()), of(B.array().next()), of({ value: 1, done: 2 }));",
            &["A B B A", "A B B A"],
            4,
        ),
    ];
    check(cases);
}

/// The bytes that the script `src` allocates, with the human fast paths `on`.
fn allocated(src: &'static str, on: bool) -> u64 {
    guarded(GUARD, move || {
        let mut i = isolate(false);
        let before = i.gc_stats().allocated_bytes;
        i.with_cx(|cx| {
            cx.set_human_fast_paths(on);
            cx.run_script(compile(src), "alloc.js").map(|_| ())
        })
        .expect("runs");
        let bytes = i.gc_stats().allocated_bytes - before;
        finish(i);
        bytes
    })
}

/// The bytes that one `next()` of a finished array iterator may allocate: a result object with
/// 2 slots is 40 bytes.
const MAX_BYTES: f64 = 48.0;

/// The size of a result: one `next()` of a finished array iterator makes one result and nothing
/// else. With the fast paths off, and before ITER-RESULT-SHAPE, it takes 56 bytes (4 slots).
/// Measured as the difference between 200,000 and 100,000 calls of the same loop, so the
/// script's own cells cancel out; the heap counts whole holes, so it prints 57.1 for 56.
#[test]
fn a_result_takes_at_most_48_bytes() {
    let one = "var it = [].values(); it.next(); for (var i = 0; i < 100000; i++) it.next();";
    let two = "var it = [].values(); it.next(); for (var i = 0; i < 200000; i++) it.next();";
    let per_call = |on| (allocated(two, on) - allocated(one, on)) as f64 / 100_000.0;
    let (fast, spec) = (per_call(true), per_call(false));
    println!(
        "bytes per next() of a finished array iterator: {fast} on, {spec} with the fast paths off"
    );
    assert!(
        fast <= MAX_BYTES,
        "{fast} bytes per call, more than {MAX_BYTES}"
    );
}

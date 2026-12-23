//! The short forms of the promise jobs and of the promise makers (`ep9_vm`): JOB-LANE
//! (`Cx::run_jobs`: a reaction, a thenable job and a settle job of plain promises with no call but
//! that of the handler), THEN-DIRECT (`Cx::then_in_place`), NO-THEN (`jobs::NoThen`: an object with
//! no `then`), NEW-PROMISE (`Cx::construct_promise`: no reject function for an executor that
//! cannot see one) and KEPT-SHAPES (`Cx::promise_object`).
//!
//! Each form has conditions. The scripts below leave each of them in each way: another kind of
//! handler, a result that is a thenable, a changed `then`, `constructor` or species between two
//! jobs, another realm, a list of several reactions, an executor that sees its second argument. The
//! lines are node v24.22.1's for the same script (`createRealm` = the global of a node:vm context).
//! Each script runs with the human fast paths on and off, in a generational heap and under GC
//! stress.

use std::cell::RefCell;

use ep9_bytecode::{EvalContext, FunctionCtorKind};
use ep9_frontend::{CodegenError, CompileOptions, SourceOpts, Strictness};
use ep9_heap::HeapConfig;
use ep9_vm::{
    Args, CompileFailure, CompileResult, CompilerHooks, Cx, Isolate, IsolateConfig, JsResult, Local,
};

thread_local! {
    static LOG: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// `log(...args)`: the arguments as strings, joined by a space.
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

/// `createRealm()`: the global object of a new realm.
fn create_realm<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(cx.create_realm()?.into())
}

/// `setFast(on)`: the switch of the human fast paths. Gives the forms since the last call, as a string:
/// `then`, `resolve`, thenable jobs, lookups of `then`.
fn set_fast<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    cx.set_human_fast_paths(args.get(0).as_bool() == Some(true));
    let hits = ep9_vm::internals::take_fastdiff_hits();
    let of = |name| hits.iter().find(|(n, _)| *n == name).expect("a row").1;
    let rows = [
        "promise-then",
        "promise-resolve",
        "promise-thenable-job",
        "promise-then-get",
    ];
    Ok(cx
        .new_string(&rows.map(|n| of(n).to_string()).join(" "))?
        .into())
}

fn failure(e: CodegenError) -> CompileFailure {
    CompileFailure::Internal(format!("{e:?}"))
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

static HOOKS: CompilerHooks = CompilerHooks {
    compile_eval: hook_eval,
    compile_function: hook_function,
    compile_script: hook_script,
};

/// How a run goes.
#[derive(Clone, Copy, Debug)]
struct Mode {
    fast: bool,
    generational: bool,
    /// A GC before each allocation of this count (0: none), with the heap verifier.
    stress: u32,
}

/// Runs `src` in a new isolate, then a microtask checkpoint: the lines, or the uncaught exception.
fn run(src: &'static str, m: Mode) -> Result<Vec<String>, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    // Debug builds have no tail calls, so a run needs a big stack.
    std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || {
            let mut i = Isolate::new(IsolateConfig {
                heap: HeapConfig {
                    gc_stress: m.stress,
                    verify_after_gc: m.stress != 0,
                    generational: m.generational,
                    ..HeapConfig::default()
                },
                builtins: Some(&ep9_builtins::TABLE),
                compiler: Some(&HOOKS),
                ..IsolateConfig::default()
            })
            .expect("an isolate");
            i.register_host_function("log", 1, log);
            i.register_host_function("createRealm", 0, create_realm);
            i.register_host_function("setFast", 1, set_fast);
            let unit = ep9_frontend::compile(
                src,
                SourceOpts::script(Strictness::Sloppy),
                CompileOptions::default(),
            )
            .expect("compiles");
            let r = i.with_cx_checkpoint(|cx| {
                cx.set_human_fast_paths(m.fast);
                cx.run_script(unit, "jobs.js").map(|_| ())
            });
            let unhandled = i.take_unhandled_rejections().len();
            LOG.with(|o| o.borrow_mut().push(format!("unhandled {unhandled}")));
            i.collect_garbage();
            i.verify_heap().expect("a valid heap");
            // The switch is process-wide, by the id of the isolate.
            let _ = i.with_cx(|cx| {
                cx.set_human_fast_paths(true);
                Ok(())
            });
            let out = LOG.with(|o| core::mem::take(&mut *o.borrow_mut()));
            let _ = tx.send(r.map(|_| out).map_err(|e| e.message));
        })
        .expect("a thread");
    // A job loop that never ends fails here, not in a later test with no guard.
    rx.recv_timeout(std::time::Duration::from_secs(300))
        .expect("an answer in 300 s, and no panic")
}

fn check(m: Mode, part: usize, parts: usize) {
    let mut bad = Vec::new();
    for c in CASES.iter().skip(part).step_by(parts) {
        // A GC at each allocation of a script with thousands of them takes minutes.
        let period = if c.long { 61 } else { 1 };
        let got = run(
            c.src,
            Mode {
                stress: m.stress * period,
                ..m
            },
        );
        let want: Vec<String> = c.want.iter().map(|s| s.to_string()).collect();
        if got.as_ref() != Ok(&want) {
            bad.push(format!("{}: {got:#?}\nwant {want:#?}", c.name));
        }
    }
    assert!(
        bad.is_empty(),
        "{m:?}: {} wrong:\n{}",
        bad.len(),
        bad.join("\n")
    );
}

const PLAIN: Mode = Mode {
    fast: true,
    generational: false,
    stress: 0,
};

#[test]
fn the_lines_are_those_of_node_with_the_fast_paths() {
    check(PLAIN, 0, 1);
}

#[test]
fn the_lines_are_those_of_node_with_the_spec_steps() {
    check(
        Mode {
            fast: false,
            ..PLAIN
        },
        0,
        1,
    );
}

#[test]
fn the_lines_are_those_of_node_in_a_generational_heap() {
    check(
        Mode {
            generational: true,
            ..PLAIN
        },
        0,
        1,
    );
}

#[test]
fn the_lines_are_those_of_node_under_gc_stress() {
    check(Mode { stress: 7, ..PLAIN }, 0, 1);
}

/// The switch stops each form at once, also a form that knows the places of its last lookups.
#[test]
fn the_switch_stops_each_form() {
    let src = "function round(next) {
         var o = {}, q = Promise.resolve(1), p = Promise.resolve(o);
         p.then(function () { return q; }).then(function () { return o; })
           .then(function () { return Promise.resolve(o); }).then(next);
       }
       function rounds(n, end) { if (n) round(function () { rounds(n - 1, end); }); else end(); }
       setFast(true);
       rounds(5, function () {
         log('on', setFast(false).split(' ').every(function (n) { return n > 4; }));
         rounds(5, function () { log('off', setFast(true)); rounds(5, between); });
       });
       // The jobs of promises that were made before the switch.
       function between() {
         var q = Promise.resolve(1);
         Promise.resolve(2).then(function () { setFast(false); return q; })
           .then(function () { log('between', setFast(true)); });
       }";
    let want = ["on true", "off 0 0 0 0", "between 0 0 0 0", "unhandled 0"].map(String::from);
    assert_eq!(run(src, PLAIN), Ok(want.to_vec()));
}

/// A GC before each allocation, also while the realm is made: seconds per script, so 3 tests.
fn each_allocation(part: usize) {
    check(
        Mode {
            stress: 1,
            generational: true,
            ..PLAIN
        },
        part,
        3,
    );
}

#[test]
fn a_gc_before_each_allocation_changes_no_line_1() {
    each_allocation(0);
}

#[test]
fn a_gc_before_each_allocation_changes_no_line_2() {
    each_allocation(1);
}

#[test]
fn a_gc_before_each_allocation_changes_no_line_3() {
    each_allocation(2);
}

struct Case {
    name: &'static str,
    /// It makes thousands of cells.
    long: bool,
    src: &'static str,
    want: &'static [&'static str],
}

const CASES: &[Case] = &[
    Case {
        name: "job: each kind of handler, with a value of each kind",
        long: false,
        src: r#"
var S = Symbol('s'), o = { a: 1 }, arr = [1, 2], fn = function () {}, big = 10n;
[1, 1.5, -0, 'text', true, null, undefined, S, big, o, arr, fn].forEach(function (x, i) {
  var want = x;
  Promise.resolve(0).then(function () { return x; }).then(function (v) { log(i, Object.is(v, want)); });
  new Promise(function (r) { r(x); }).then(undefined, undefined).then(function (v) { log(i, 'pass', Object.is(v, want)); });
});
"#,
        want: &[
            "0 true",
            "0 pass true",
            "1 true",
            "1 pass true",
            "2 true",
            "2 pass true",
            "3 true",
            "3 pass true",
            "4 true",
            "4 pass true",
            "5 true",
            "5 pass true",
            "6 true",
            "6 pass true",
            "7 true",
            "7 pass true",
            "8 true",
            "8 pass true",
            "9 true",
            "9 pass true",
            "10 true",
            "10 pass true",
            "11 true",
            "11 pass true",
            "unhandled 0",
        ],
    },
    Case {
        name: "job: a handler that is no bytecode function of this realm",
        long: false,
        src: r#"
var other = createRealm(), out = [];
function add(n, p) { p.then(function (v) { log(n, String(v)); }, function (e) { log(n, 'rejected', e.name, e instanceof TypeError, e instanceof other.TypeError); }); }
var one = Promise.resolve('7.5');
add('host', one.then(Number)); add('bound', one.then(function (a, b) { return a + b; }.bind(null, 'x')));
add('proxy', one.then(new Proxy(function (v) { return v + '!'; }, {})));
add('class', one.then(class { })); add('class ctor kept', one.then(Promise));
add('other realm', one.then(other.eval('(function (v) { return typeof v + (this === globalThis); })')));
add('other realm throws', one.then(other.eval('(function () { null.x; })')));
add('generator', one.then(function* () { yield 1; }).then(function (g) { return typeof g.next; }));
add('async', one.then(async function (v) { return v + 'a'; }));
add('sloppy this', one.then(function () { return this === globalThis; }));
add('strict this', one.then(function () { 'use strict'; return this === undefined; }));
add('no function', one.then(5, 6)); add('nothing', one.then());
add('arguments', one.then(function () { return arguments.length + ':' + arguments[0]; }));
"#,
        want: &[
            "host 7.5",
            "bound x7.5",
            "proxy 7.5!",
            "class rejected TypeError true false",
            "class ctor kept rejected TypeError true false",
            "other realm stringtrue",
            "other realm throws rejected TypeError false true",
            "sloppy this true",
            "strict this true",
            "no function 7.5",
            "nothing 7.5",
            "arguments 1:7.5",
            "generator function",
            "async 7.5a",
            "unhandled 0",
        ],
    },
    Case {
        name: "job: a handler throws, and the reason passes the handlers that are missing",
        long: false,
        src: r#"
var e1 = new RangeError('r');
Promise.resolve(1).then(function () { throw e1; }).then(function () { log('not run'); }).then(null).catch(function (e) { log('caught', e === e1); return 'after'; }).finally(function () { log('finally'); }).then(function (v) { log(v); });
Promise.reject('q').then(function () { log('not run'); }).then(undefined, function (e) { log('second', e); throw 'w'; }).then(undefined, 5).catch(function (e) { log('third', e); });
Promise.resolve().then(function () { log('t1'); }).then(function () { log('t2'); }).then(function () { log('t3'); }).then(function () { log('t4'); });
"#,
        want: &[
            "t1",
            "second q",
            "t2",
            "t3",
            "caught true",
            "third w",
            "t4",
            "finally",
            "after",
            "unhandled 0",
        ],
    },
    Case {
        name: "job: a promise that is resolved with itself",
        long: false,
        src: r#"
var d = Promise.resolve().then(function () { return d; });
d.catch(function (e) { log(e.name, e.message, e instanceof TypeError); });
var P = Promise.prototype, then0 = P.then, d2 = Promise.resolve().then(function () { delete P.then; Promise.resolve().constructor; return d2; });
then0.call(d2, function () { log('fulfilled'); }, function (e) { log('no then:', e.name); P.then = then0; });
"#,
        want: &[
            "TypeError Chaining cycle detected for promise #<Promise> true",
            "no then: TypeError",
            "unhandled 0",
        ],
    },
    Case {
        name: "job: a promise that is resolved with itself, after jobs that gave plain promises",
        long: false,
        src: r#"
function warm(n) { return n ? Promise.resolve(n).then(function () { return Promise.resolve(n); }).then(function () { return warm(n - 1); }) : Promise.resolve(); }
warm(3).then(function () {
  var d = Promise.resolve().then(function () { return d; }); d.then(function () { log('fulfilled'); }, function (e) { log(e.name, e.message); });
  var p = new Promise(function (r) { Promise.resolve().then(function () { r(1); }); }), e = p.then(function () { return e; }); e.catch(function (x) { log('waited', x.name); }); });
"#,
        want: &[
            "TypeError Chaining cycle detected for promise #<Promise>",
            "waited TypeError",
            "unhandled 0",
        ],
    },
    Case {
        name: "job: a promise with no then anywhere is resolved with itself",
        long: false,
        src: r#"
var P = Promise.prototype, then0 = P.then, d, out = [];
function end(n, p) { then0.call(p, function (v) { log(n, v === p ? 'itself' : 'a promise'); }, function (e) { log(n, e.name); }); }
Promise.resolve().then(function () { delete P.then; for (var i = 0; i < 4; i++) end('other ' + i, new Promise(function (r) { r(Promise.resolve(i)); }));
  var d1 = then0.call(Promise.resolve(), function () { return d1; }); end('self', d1); var r; d = new Promise(function (f) { r = f; }); r(d); end('self 2', d);
  then0.call(d, 0, function () { P.then = then0; }); });
"#,
        want: &[
            "other 0 a promise",
            "other 1 a promise",
            "other 2 a promise",
            "other 3 a promise",
            "self 2 TypeError",
            "self TypeError",
            "unhandled 0",
        ],
    },
    Case {
        name: "job: a handler of another realm that is no plain function",
        long: false,
        src: r#"
var g = createRealm(), out = [], K = g.eval('(class K { constructor() {} })'), here = Promise.resolve([3, 4]);
function show(n) { return function (v) { log(n, v instanceof Array, v instanceof g.Array, v instanceof TypeError, v instanceof g.TypeError, String(v && v.message || v)); }; }
for (var i = 0; i < 3; i++) { here.then(K).then(show('class ok ' + i), show('class ' + i)); here.then(g.Array.of).then(show('of ' + i), show('of no ' + i));
  here.then(g.eval('(function (v) { return [v.length, [] instanceof Array]; })')).then(show('function ' + i)); here.then(g.eval('(async v => v)')).then(show('async ' + i));
  here.then(g.eval('(function () { null.x; })')).then(0, show('throws ' + i)); here.then(g.eval('(function () { return typeof this + (this === globalThis); }).bind(1)')).then(show('bound ' + i));
  here.then(g.eval('(function () { return this === globalThis; })')).then(show('this ' + i)); here.then(new g.Proxy(function () { return [9]; }, {})).then(show('proxy ' + i));
  here.then(g.eval('(v => Promise.resolve([1]))')).then(show('its promise ' + i)); here.then(g.eval('(function* () {})')).then(function (v) { log('generator', typeof v.next); }); }
"#,
        want: &[
            "class 0 false false false true Class constructor K cannot be invoked without 'new'",
            "of 0 false true false false 3,4",
            "function 0 false true false false 2,true",
            "throws 0 false false false true Cannot read properties of null (reading 'x')",
            "bound 0 false false false false objectfalse",
            "this 0 false false false false true",
            "proxy 0 true false false false 9",
            "generator function",
            "class 1 false false false true Class constructor K cannot be invoked without 'new'",
            "of 1 false true false false 3,4",
            "function 1 false true false false 2,true",
            "throws 1 false false false true Cannot read properties of null (reading 'x')",
            "bound 1 false false false false objectfalse",
            "this 1 false false false false true",
            "proxy 1 true false false false 9",
            "generator function",
            "class 2 false false false true Class constructor K cannot be invoked without 'new'",
            "of 2 false true false false 3,4",
            "function 2 false true false false 2,true",
            "throws 2 false false false true Cannot read properties of null (reading 'x')",
            "bound 2 false false false false objectfalse",
            "this 2 false false false false true",
            "proxy 2 true false false false 9",
            "generator function",
            "async 0 true false false false 3,4",
            "its promise 0 false true false false 1",
            "async 1 true false false false 3,4",
            "its promise 1 false true false false 1",
            "async 2 true false false false 3,4",
            "its promise 2 false true false false 1",
            "unhandled 0",
        ],
    },
    Case {
        name: "job: results that are thenables",
        long: true,
        src: r#"
function T(n, how) { return { then: function (f, r) { log(n, 'then runs', this.n, typeof f, typeof r); how(f, r); }, n: n }; }
var p0 = Promise.resolve(0);
function show(n, p) { p.then(function (v) { log(n, 'value', typeof v === 'object' ? 'object' : v); }, function (e) { log(n, 'reason', e); }); }
show('ok', p0.then(function () { return T('ok', function (f) { f(1); f(2); }); }));
show('bad', p0.then(function () { return T('bad', function (f, r) { r(3); f(4); }); }));
show('throws', p0.then(function () { return T('throws', function (f) { throw 5; }); }));
show('late', p0.then(function () { return T('late', function (f) { p0.then(function () { f('later'); }); }); }));
show('nested', p0.then(function () { return T('nested', function (f) { f(T('inner', function (g) { g('deep'); })); }); }));
show('getter', p0.then(function () { return { get then() { log('getter reads'); return undefined; } }; }));
show('getter throws', p0.then(function () { return { get then() { throw 'gt'; } }; }));
show('number', p0.then(function () { return { then: 5 }; }));
show('function', p0.then(function () { var f = function () {}; f.then = function (k) { k('from f'); }; return f; }));
show('array', p0.then(function () { var a = [1]; a.then = function (k) { k('from a'); }; return a; }));
show('proxy', p0.then(function () { return new Proxy({}, { get: function (t, k) { log('trap', String(k)); return undefined; } }); }));
show('null proto', p0.then(function () { return Object.create(null); }));
"#,
        want: &[
            "getter reads",
            "trap then",
            "ok then runs ok function function",
            "bad then runs bad function function",
            "throws then runs throws function function",
            "late then runs late function function",
            "nested then runs nested function function",
            "getter value object",
            "getter throws reason gt",
            "number value object",
            "proxy value object",
            "null proto value object",
            "ok value 1",
            "bad reason 3",
            "throws reason 5",
            "inner then runs inner function function",
            "function value from f",
            "array value from a",
            "late value later",
            "nested value deep",
            "unhandled 0",
        ],
    },
    Case {
        name: "job: a value that is a thenable is asked again at each step",
        long: false,
        src: r#"
var reads = 0, v = { get then() { reads++; log('read', reads); if (reads === 2) return function (f) { f('at the second read'); }; } };
Promise.resolve(v).then().then(function (x) { log(x === v, x); });
Promise.resolve(v).then(function (x) { log('kept', x === v, reads); });
"#,
        want: &[
            "read 1",
            "read 2",
            "read 3",
            "true [object Object]",
            "kept false 3",
            "unhandled 0",
        ],
    },
    Case {
        name: "job: a list of one, of several, and of mixed reactions, in order",
        long: false,
        src: r#"
var res, p = new Promise(function (r) { res = r; });
class Sub extends Promise {}
p.then(function (v) { log('a', v); });
(async function () { log('await', await p); })();
Promise.prototype.then.call(p, function (v) { log('b', v); return 'B'; }).then(function (v) { log('b2', v); });
Sub.resolve(p).then(function (v) { log('sub', v); });
Promise.all([p, p]).then(function (v) { log('all', v); });
p.finally(function () { log('fin'); });
new Promise(function (r) { r(p); }).then(function (v) { log('through', v); });
p.then(); p.catch(function () { log('not run'); });
p.then(function (v) { log('last', v); });
res(1); log('sync end');
"#,
        want: &[
            "sync end",
            "a 1",
            "await 1",
            "b 1",
            "fin",
            "last 1",
            "b2 B",
            "all 1,1",
            "sub 1",
            "through 1",
            "unhandled 0",
        ],
    },
    Case {
        name: "job: rejections in a list, each branch in order",
        long: false,
        src: r#"
var rej, p = new Promise(function (r, j) { rej = j; });
p.then(function () { log('not run'); }, function (e) { log('a', e); });
p.catch(function (e) { log('b', e); throw 'B'; }).catch(function (e) { log('b2', e); });
p.then(function () { log('not run'); }).catch(function (e) { log('c', e); });
(async function () { try { await p; } catch (e) { log('await', e); } })();
p.finally(function () { log('fin'); }).catch(function (e) { log('d', e); });
rej('no');
"#,
        want: &[
            "a no",
            "b no",
            "await no",
            "fin",
            "b2 B",
            "c no",
            "d no",
            "unhandled 0",
        ],
    },
    Case {
        name: "job: jobs that add jobs, in chains side by side",
        long: false,
        src: r#"
function chain(n, k) { var p = Promise.resolve(0); for (let i = 0; i < k; i++) p = p.then(function (v) { log(n + i, v); if (i === 1) Promise.resolve(n).then(function (x) { log('added', x); }); return i % 2 ? Promise.resolve(v + 1) : v + 1; }); return p; }
Promise.all([chain('a', 4), chain('b', 5), chain('c', 3)]).then(function (r) { log(r); });
"#,
        want: &[
            "a0 0",
            "b0 0",
            "c0 0",
            "a1 1",
            "b1 1",
            "c1 1",
            "added a",
            "added b",
            "added c",
            "a2 2",
            "b2 2",
            "c2 2",
            "a3 3",
            "b3 3",
            "b4 4",
            "4,5,3",
            "unhandled 0",
        ],
    },
    Case {
        name: "job: a derived promise that is settled from outside by a kept function",
        long: false,
        src: r#"
var keep, d = new Promise(function (r) { keep = r; }), e = d.then(function (v) { log('e', v); return { v: v }; });
e.then(function (o) { log('object', o.v); }); e.then(function (o) { log('again', o.v); keep(9); });
keep(1); keep(2);
"#,
        want: &["e 1", "object 1", "again 1", "unhandled 0"],
    },
    Case {
        name: "thenable: what changes between the resolve and the job",
        long: false,
        src: r#"
var P = Promise.prototype, then0 = P.then;
function to(n, x, f) { var p = new Promise(function (r) { r(x); }); if (f) f(x); then0.call(p, function (v) { log(n, v); }, function (e) { log(n, 'reason', e); }); }
to('plain', Promise.resolve(1)); to('rejected', Promise.reject(2)); to('pending', new Promise(function (r) { Promise.resolve().then(function () { r(3); }); }));
to('own constructor', Promise.resolve(4), function (x) { Object.defineProperty(x, 'constructor', { get: function () { log('constructor read'); return Promise; } }); });
to('own then later', Promise.resolve(5), function (x) { x.then = function () { log('not called'); }; });
to('own then', Object.assign(Promise.resolve(6), { then: function (f) { log('own then runs'); f('mine'); } }));
to('proto', Promise.resolve(7), function (x) { Object.setPrototypeOf(x, { constructor: Promise }); });
"#,
        want: &[
            "constructor read",
            "own then runs",
            "own then mine",
            "plain 1",
            "rejected reason 2",
            "pending 3",
            "own constructor 4",
            "own then later 5",
            "proto 7",
            "unhandled 0",
        ],
    },
    Case {
        name: "thenable: Promise.prototype.constructor changed before the job",
        long: false,
        src: r#"
var p = Promise.resolve('k'), n = 0;
new Promise(function (r) { r(p); }).then(function (v) { log('k', v, n); });
Object.defineProperty(Promise.prototype, 'constructor', { get: function () { n++; return Promise; }, configurable: true });
"#,
        want: &["k k 1", "unhandled 0"],
    },
    Case {
        name: "thenable: the species changed before the job",
        long: false,
        src: r#"
var p = Promise.resolve('k'), n = 0, made = 0;
class Mine extends Promise { constructor(f) { super(f); made++; } }
new Promise(function (r) { r(p); }).then(function (v) { log('k', v, n, made); });
Object.defineProperty(Promise, Symbol.species, { get: function () { n++; return Mine; }, configurable: true });
"#,
        want: &["k k 1 1", "unhandled 0"],
    },
    Case {
        name: "thenable: a job that a then made, and a change by a job before it",
        long: false,
        src: r#"
function warm(n) { return n ? Promise.resolve(n).then(function () { return Promise.resolve(n); }).then(function () { return warm(n - 1); }) : Promise.resolve(); }
var n = 0; class Mine extends Promise { constructor(f) { super(f); n++; } } var q = Promise.resolve('q'), later;
var pend = new Promise(function (r) { later = r; });
function step(name, x, change, undo) { return warm(3).then(function () { n = 0; return Promise.resolve().then(function () { Promise.resolve().then(change); return x; }); })
  .then(function (v) { undo && undo(); log(name, v, n); }, function (e) { undo && undo(); log(name, 'reason', e, n); }); }
var C = Object.getOwnPropertyDescriptor(Promise.prototype, 'constructor'), S = Object.getOwnPropertyDescriptor(Promise, Symbol.species);
step('nothing', q, function () {})
.then(function () { return step('constructor', q, function () { Object.defineProperty(Promise.prototype, 'constructor', { get: function () { log('read'); return Mine; }, configurable: true }); }, function () { Object.defineProperty(Promise.prototype, 'constructor', C); }); })
.then(function () { return step('species', q, function () { Object.defineProperty(Promise, Symbol.species, { get: function () { log('species'); return Mine; }, configurable: true }); }, function () { Object.defineProperty(Promise, Symbol.species, S); }); })
.then(function () { return step('own', q, function () { q.constructor = { get [Symbol.species]() { log('own'); return Mine; } }; }); })
.then(function () { return step('pending', pend, function () { Promise.resolve().then(function () { later('late'); }); }); })
.then(function () { return step('rejected', Promise.reject('no'), function () {}); });
"#,
        want: &[
            "nothing q 0",
            "read",
            "constructor q 1",
            "species",
            "species q 1",
            "own",
            "own q 1",
            "pending late 0",
            "rejected reason no 0",
            "unhandled 0",
        ],
    },
    Case {
        name: "then: a pending promise with a handler is handled when it is rejected",
        long: true,
        src: r#"
var j = [], sum = [0, 0, 0]; function make() { return new Promise(function (_, r) { j.push(r); }); }
function one() { make().catch(function (e) { sum[0] += e; }); }
function two() { make().then(null, function (e) { sum[1] += e; }); }
function three() { make().then(function () {}).catch(function (e) { sum[2] += e; }); }
for (var k = 0; k < 400; k++) { one(); two(); three(); }
for (k = 0; k < 3; k++) make().then(function () {}); make(); make().finally(function () { log('finally'); });
Promise.resolve().then(function () { j.forEach(function (r, i) { r(i); }); }).then(function () {}).then(function () {}).then(function () { log(sum); });
"#,
        want: &["finally", "239400,239800,240200", "unhandled 5"],
    },
    Case {
        name: "thenable: a promise of another realm",
        long: false,
        src: r#"
var other = createRealm();
var a = other.Promise.resolve(1), b = other.eval('Promise.resolve(2)');
new Promise(function (r) { r(a); }).then(function (v) { log('a', v); });
Promise.resolve().then(function () { return b; }).then(function (v) { log('b', v); });
new other.Promise(function (r) { r(Promise.resolve(3)); }).then(function (v) { log('c', v); });
other.Promise.resolve(4).then(function (v) { log('d', v); return Promise.resolve(5); }).then(function (v) { log('d', v); });
Promise.resolve().then(function () { log('t1'); }).then(function () { log('t2'); }).then(function () { log('t3'); }).then(function () { log('t4'); });
"#,
        want: &[
            "d 4",
            "t1",
            "t2",
            "a 1",
            "c 3",
            "t3",
            "b 2",
            "d 5",
            "t4",
            "unhandled 0",
        ],
    },
    Case {
        name: "then: a receiver of each kind",
        long: true,
        src: r#"
var then0 = Promise.prototype.then, C = Promise.prototype.catch;
function tries(n, f) { try { var r = f(); log(n, r instanceof Promise, r && r.constructor === Promise); } catch (e) { log(n, e.name); } }
class Sub extends Promise {}
function each() {
  tries('object', function () { return then0.call({}, 1); }); tries('null', function () { return then0.call(null, 1); });
  tries('proto', function () { return then0.call(Promise.prototype, 1); }); tries('plain', function () { return Promise.resolve(1).then(1); });
  tries('sub', function () { return Sub.resolve(1).then(1); }); tries('sub is Sub', function () { return Sub.resolve(1).then(1) instanceof Sub; });
  tries('catch object', function () { return C.call({ then: function (a, b) { return Promise.resolve(a === undefined && b); } }, 3); });
  tries('catch', function () { return Promise.resolve(1).catch(1); }); tries('catch null', function () { return C.call(null); });
  tries('own', function () { var p = Promise.resolve(1); p.x = 1; return p.then(1); });
  tries('own constructor', function () { var p = Promise.resolve(1); p.constructor = Sub; return p.then(1); });
  tries('bad constructor', function () { var p = Promise.resolve(1); p.constructor = 5; return p.then(1); });
  tries('no constructor', function () { var p = Promise.resolve(1); p.constructor = undefined; return p.then(1); });
}
each(); each(); each();
"#,
        want: &[
            "object TypeError",
            "null TypeError",
            "proto TypeError",
            "plain true true",
            "sub true false",
            "sub is Sub false false",
            "catch object true true",
            "catch true true",
            "catch null TypeError",
            "own true true",
            "own constructor true false",
            "bad constructor TypeError",
            "no constructor true true",
            "object TypeError",
            "null TypeError",
            "proto TypeError",
            "plain true true",
            "sub true false",
            "sub is Sub false false",
            "catch object true true",
            "catch true true",
            "catch null TypeError",
            "own true true",
            "own constructor true false",
            "bad constructor TypeError",
            "no constructor true true",
            "object TypeError",
            "null TypeError",
            "proto TypeError",
            "plain true true",
            "sub true false",
            "sub is Sub false false",
            "catch object true true",
            "catch true true",
            "catch null TypeError",
            "own true true",
            "own constructor true false",
            "bad constructor TypeError",
            "no constructor true true",
            "unhandled 0",
        ],
    },
    Case {
        name: "then: the prototype changes under a warm call",
        long: false,
        src: r#"
var P = Promise.prototype, then0 = P.then, one = Promise.resolve(1);
function call(n) { var r; for (var i = 0; i < 3; i++) r = one.then(function (v) { return v; }); log(n, r === undefined ? 'nothing' : r.constructor === undefined ? 'none' : r.constructor.name); }
function c2(n) { var r = one.catch(function () { }); log(n, typeof r); }
call('warm'); c2('warm');
P.then = function () { return { constructor: { name: 'patched' } }; }; call('then'); c2('then'); P.then = then0; call('back'); c2('back');
class Sub extends Promise {}
P.constructor = Sub; call('constructor'); P.constructor = Promise; call('back');
Object.defineProperty(Promise, Symbol.species, { value: Sub, configurable: true }); call('species');
"#,
        want: &[
            "warm Promise",
            "warm object",
            "then patched",
            "then object",
            "back Promise",
            "back object",
            "constructor Sub",
            "back Promise",
            "species Sub",
            "unhandled 0",
        ],
    },
    Case {
        name: "then: a promise with many reactions, then settled",
        long: true,
        src: r#"
var res, p = new Promise(function (r) { res = r; }), n = 0, last;
for (let i = 0; i < 300; i++) p.then(function (v) { n += v; last = i; if (i % 100 === 0) log(i, n); });
res(2); Promise.resolve().then(function () { log(n, last); });
"#,
        want: &["0 2", "100 202", "200 402", "600 299", "unhandled 0"],
    },
    Case {
        name: "no then: a then that comes later",
        long: false,
        src: r#"
class Q {} var q = new Q(), R = Q.prototype;
function run(n, x) { return Promise.resolve(x).then(function (v) { log(n, v === x ? 'itself' : v); }); }
function thenable(n) { return function (f) { log(n, 'runs'); f(n); }; }
(async function () {
  for (var i = 0; i < 4; i++) await run('none' + i, q);
  q.then = thenable('own'); await run('own', q); delete q.then; await run('deleted', q); q = new Q(); await run('new', q); await run('new', q);
  R.then = thenable('proto'); await run('proto', q); delete R.then; await run('proto deleted', q); await run('again', q); await run('again', q);
  Object.prototype.then = thenable('root'); await run('root', q).then(function () { }, function () { }); delete Object.prototype.then; await run('root deleted', q); await run('again', q);
  Object.setPrototypeOf(R, { then: thenable('above') }); await run('above', q); Object.setPrototypeOf(R, null); await run('null above', q); await run('null above', q);
  Object.setPrototypeOf(q, { then: thenable('swapped') }); await run('swapped', q);
  var g = new Q(); await run('g', g); await run('g', g); Object.defineProperty(R, 'then', { get: function () { log('getter'); return undefined; }, configurable: true }); await run('accessor', g); await run('accessor', g);
})().catch(function (e) { log('ERROR', e); });
"#,
        want: &[
            "none0 itself",
            "none1 itself",
            "none2 itself",
            "none3 itself",
            "own runs",
            "own own",
            "deleted itself",
            "new itself",
            "new itself",
            "proto runs",
            "proto proto",
            "proto deleted itself",
            "again itself",
            "again itself",
            "root runs",
            "root root",
            "root deleted itself",
            "again itself",
            "above runs",
            "above above",
            "null above itself",
            "null above itself",
            "swapped runs",
            "swapped swapped",
            "g itself",
            "g itself",
            "getter",
            "accessor itself",
            "getter",
            "accessor itself",
            "unhandled 0",
        ],
    },
    Case {
        name: "no then: a prototype object and an object of a proxy chain get one later",
        long: true,
        src: r#"
class Q {} var R = Q.prototype, dict = {}; for (var i = 0; i < 2000; i++) dict['k' + i] = i; delete dict.k5; var target = {}, above = Object.create(new Proxy(target, {}));
function thenable(n) { return function (f) { f(n); }; }
(async function () { for (var o of [R, dict, above]) { for (var i = 0; i < 3; i++) if (await o !== o) log('WRONG'); if (o === above) target.then = thenable('target'); else o.then = thenable('own'); log(await o); } })();
"#,
        want: &["own", "own", "target", "unhandled 0"],
    },
    Case {
        name: "no then: kinds of objects, each three times",
        long: true,
        src: r#"
var other = createRealm();
class Q {} var px = new Proxy({}, { get: function (t, k) { if (k === 'then') log('trap'); return t[k]; } });
var above = Object.create(px), dict = {}; for (var i = 0; i < 2000; i++) dict['k' + i] = i; delete dict.k5;
var list = { arr: [1], fn: function () { }, arrow: () => 1, map: new Map(), date: new Date(0), re: /a/, view: new Uint8Array(2), args: (function () { return arguments; })(1), str: new String('x'), dict: dict, 'null': Object.create(null), other: other.eval('({})'), err: new Error('m'), px: px, above: above, g: globalThis, sym: Object(Symbol()), frozen: Object.freeze({}), proto: Q.prototype };
(async function () {
  for (var k in list) for (var i = 0; i < 3; i++) { var v = await Promise.resolve(list[k]); if (v !== list[k]) log('WRONG', k); var w = await Promise.resolve().then(function () { return list[k]; }); log(k, w === list[k], (await (async function () { return list[k]; })()) === list[k]); }
  dict.then = function (f) { f('dict then'); }; log(await dict); globalThis.then = function (f) { delete globalThis.then; f('global then'); }; log(await globalThis === globalThis, typeof then);
  list.arr.then = function (f) { f('array then'); }; log(await list.arr);
})().catch(function (e) { log('ERROR', String(e)); });
"#,
        want: &[
            "arr true true",
            "arr true true",
            "arr true true",
            "fn true true",
            "fn true true",
            "fn true true",
            "arrow true true",
            "arrow true true",
            "arrow true true",
            "map true true",
            "map true true",
            "map true true",
            "date true true",
            "date true true",
            "date true true",
            "re true true",
            "re true true",
            "re true true",
            "view true true",
            "view true true",
            "view true true",
            "args true true",
            "args true true",
            "args true true",
            "str true true",
            "str true true",
            "str true true",
            "dict true true",
            "dict true true",
            "dict true true",
            "null true true",
            "null true true",
            "null true true",
            "other true true",
            "other true true",
            "other true true",
            "err true true",
            "err true true",
            "err true true",
            "trap",
            "trap",
            "trap",
            "px true true",
            "trap",
            "trap",
            "trap",
            "px true true",
            "trap",
            "trap",
            "trap",
            "px true true",
            "trap",
            "trap",
            "trap",
            "above true true",
            "trap",
            "trap",
            "trap",
            "above true true",
            "trap",
            "trap",
            "trap",
            "above true true",
            "g true true",
            "g true true",
            "g true true",
            "sym true true",
            "sym true true",
            "sym true true",
            "frozen true true",
            "frozen true true",
            "frozen true true",
            "proto true true",
            "proto true true",
            "proto true true",
            "dict then",
            "false undefined",
            "array then",
            "unhandled 0",
        ],
    },
    Case {
        name: "no then: objects of one shape, with a fixed then that is undefined or a function",
        long: true,
        src: r#"
function mark(o, then) { return Object.defineProperty(o, 'then', { value: then }); }
function yes(f) { f('called'); }
var makers = { plain: function (t) { return mark({}, t); }, keys: function (t) { return mark({ a: 1, b: 2 }, t); }, fn: function (t) { return mark(function () { }, t); }, 'null': function (t) { return mark(Object.create(null), t); }, arr: function (t) { return mark([], t); } };
var ways = {
  resolve: function (o) { return Promise.resolve(o); },
  await: async function (o) { return [await o]; },
  then: function (o) { return Promise.resolve().then(function () { return o; }); },
  ctor: function (o) { return new Promise(function (r) { r(o); }); },
  async: function (o) { return (async function () { return o; })(); },
  all: function (o) { return Promise.all([o]); },
  capability: function (o) { var c = Promise.withResolvers(); c.resolve(o); return c.promise; }
};
class Fixed {} mark(Fixed.prototype, undefined);
(async function () {
  for (var w in ways) for (var m in makers) {
    for (var i = 0; i < 4; i++) { var o = makers[m](undefined), v = await ways[w](o); if (v !== o && v[0] !== o) log('WRONG', w, m); }
    var u = await ways[w](makers[m](yes)); if (u != 'called') log('WRONG', w, m, typeof u);
    log(w, m);
  }
  for (var i = 0; i < 4; i++) { var o = new Fixed; if (await Promise.resolve(o) !== o) log('WRONG'); }
  log(await mark(new Fixed, yes));
})();
"#,
        want: &[
            "resolve plain",
            "resolve keys",
            "resolve fn",
            "resolve null",
            "resolve arr",
            "await plain",
            "await keys",
            "await fn",
            "await null",
            "await arr",
            "then plain",
            "then keys",
            "then fn",
            "then null",
            "then arr",
            "ctor plain",
            "ctor keys",
            "ctor fn",
            "ctor null",
            "ctor arr",
            "async plain",
            "async keys",
            "async fn",
            "async null",
            "async arr",
            "all plain",
            "all keys",
            "all fn",
            "all null",
            "all arr",
            "capability plain",
            "capability keys",
            "capability fn",
            "capability null",
            "capability arr",
            "called",
            "unhandled 0",
        ],
    },
    Case {
        name: "no then: shapes that the table refuses, and a then that is a function later",
        long: true,
        src: r#"
function yes(f) { f('called'); }
class G { constructor() { this.t = undefined; } get then() { return this.t; } }
var px = {}, list = { data: { then: undefined }, getter: new G, args: (function () { return arguments; })(1), view: new Uint8Array(1), proxy: new Proxy(px, {}) };
(async function () {
  for (var k in list) { for (var i = 0; i < 5; i++) if (await Promise.resolve(list[k]) !== list[k]) log('WRONG', k); }
  list.data.then = yes; list.getter.t = yes; list.args.then = yes; list.view.then = yes; px.then = yes;
  for (var k in list) log(k, await Promise.resolve(list[k]), await list[k]);
  log(await { then: yes });
})();
"#,
        want: &[
            "data called called",
            "getter called called",
            "args called called",
            "view called called",
            "proxy called called",
            "called",
            "unhandled 0",
        ],
    },
    Case {
        name: "no then: many shapes in turn",
        long: true,
        src: r#"
var made = []; for (var i = 0; i < 40; i++) { var o = {}; o['p' + i] = i; made.push(o); }
(async function () { var n = 0; for (var k = 0; k < 6; k++) for (var i = 0; i < 40; i++) if (await Promise.resolve(made[i]) === made[i]) n++; log(n);
  made[7].then = function (f) { f('7'); }; var o = {}; o.p7 = 1; o.then = function (f) { f('new 7'); }; log(await made[7], await o, (await made[8]) === made[8]); })();
"#,
        want: &["240", "7 new 7 true", "unhandled 0"],
    },
    Case {
        name: "new Promise: what an executor sees",
        long: false,
        src: r#"
function type(x) { return typeof x + (x ? x.length + '|' + x.name + '|' + ('prototype' in x) : ''); }
new Promise(r => log('arrow 1', type(r))); new Promise(() => log('arrow 0')); new Promise((r, j) => log('arrow 2', type(r), type(j), r === j));
new Promise((...a) => log('rest', a.length, type(a[1]))); new Promise((r, ...a) => log('one and rest', a.length, type(a[0])));
new Promise((r = 5) => log('default', type(r))); new Promise(([]= []) => log('not reached')).catch(e => log('pattern', e.name));
new Promise(function () { log('function 0', arguments.length, type(arguments[1])); }); new Promise(function (r) { log('function 1', arguments.length, type(arguments[1]), this === globalThis); });
new Promise(function (r) { 'use strict'; log('strict', arguments.length, this); });
(function () { new Promise(r => log('outer arguments', arguments.length, arguments[1])); new Promise(r => log('eval', eval('arguments.length'), eval('typeof r'))); })(1, 'x');
new Promise({ m(r) { log('method', arguments.length); } }.m); new Promise(async r => { log('async arrow', type(r)); r('v'); }).then(v => log(v));
new Promise(function (r, j) { log('bound', arguments.length, r, typeof j); }.bind(null, 'b')); new Promise(new Proxy(function () { log('proxy', arguments.length, type(arguments[1])); }, {}));
new Promise(new Proxy(r => log('proxy arrow', type(r)), { apply: function (t, th, a) { log('apply', a.length); return Reflect.apply(t, th, a); } }));
"#,
        want: &[
            "arrow 1 function1||false",
            "arrow 0",
            "arrow 2 function1||false function1||false false",
            "rest 2 function1||false",
            "one and rest 1 function1||false",
            "default function1||false",
            "function 0 2 function1||false",
            "function 1 2 function1||false true",
            "strict 2 undefined",
            "outer arguments 2 x",
            "eval 2 function",
            "method 2",
            "async arrow function1||false",
            "bound 3 b function",
            "proxy 2 function1||false",
            "apply 2",
            "proxy arrow function1||false",
            "pattern TypeError",
            "v",
            "unhandled 0",
        ],
    },
    Case {
        name: "new Promise: an executor with one parameter that throws",
        long: false,
        src: r#"
new Promise(r => { throw 1; }).then(null, e => log('a', e)); new Promise(r => { r('kept'); throw 2; }).then(v => log('b', v));
new Promise(r => { r(new Promise(() => { })); throw 3; }).then(() => log('not run'), () => log('not run')); new Promise(r => { null.x; }).catch(e => log(e.name, e instanceof TypeError));
var k; new Promise(r => { k = r; throw 4; }).then(null, e => { log('c', e); }); k('late'); new Promise((r, j) => { throw 5; }).catch(e => log('d', e)); new Promise(function (r) { throw 6; }).catch(e => log('e', e));
var p = new Promise(r => { r({ then(f, j) { log('job'); j('from then'); } }); throw 7; }); p.catch(e => log('f', e));
"#,
        want: &[
            "a 1",
            "b kept",
            "TypeError true",
            "c 4",
            "d 5",
            "e 6",
            "job",
            "f from then",
            "unhandled 0",
        ],
    },
    Case {
        name: "new Promise: resolve and reject share their state",
        long: false,
        src: r#"
var r1, j1, p = new Promise((r, j) => { r1 = r; j1 = j; }); log(r1(1), j1(2), r1(3)); p.then(v => log(v)); var q = new Promise((r, j) => { r1 = r; j1 = j; }); log(j1(1), r1(2)); q.catch(e => log('q', e));
log(Object.getOwnPropertyNames(r1).join(), r1.length, JSON.stringify(r1.name), r1 instanceof Function, Object.getPrototypeOf(j1) === Function.prototype); try { new r1(); } catch (e) { log(e.name); }
"#,
        want: &[
            "undefined undefined undefined",
            "undefined undefined",
            "length,name 1 \"\" true true",
            "TypeError",
            "1",
            "q 1",
            "unhandled 0",
        ],
    },
    Case {
        name: "new Promise: the new target",
        long: false,
        src: r#"
class Sub extends Promise { constructor(f) { super(f); this.mark = 1; } } var other = createRealm();
var s = new Sub(r => r(1)); log(s instanceof Sub, s.mark); s.then(v => log('sub', v));
function F() { } F.prototype = { x: 'fp' }; var f = Reflect.construct(Promise, [r => r(2)], F); log(f.x, f instanceof Promise); Promise.prototype.then.call(f, v => log('F', v));
F.prototype = 5; f = Reflect.construct(Promise, [r => r(3)], F); log(Object.getPrototypeOf(f) === Promise.prototype);
var g = other.eval('(function () {})'); g.prototype = null; f = Reflect.construct(Promise, [r => r(4)], g); log(Object.getPrototypeOf(f) === other.Promise.prototype);
var np = new Proxy(Promise, { get(t, k) { log('get', String(k)); return t[k]; } }); f = new np(r => r(5)); log(f instanceof Promise); f.then(v => log('proxy', v));
f = new other.Promise(r => r(6)); log(f instanceof Promise, f instanceof other.Promise); f.then(v => log('other', v));
try { Promise(r => r(1)); } catch (e) { log(e.name, e.message); } try { new Promise(5); } catch (e) { log(e.name); } try { new Promise(); } catch (e) { log(e.name); }
"#,
        want: &[
            "true 1",
            "fp false",
            "true",
            "true",
            "get prototype",
            "true",
            "false true",
            "TypeError Promise constructor cannot be invoked without 'new'",
            "TypeError",
            "TypeError",
            "sub 1",
            "F 2",
            "proxy 5",
            "other 6",
            "unhandled 0",
        ],
    },
    Case {
        name: "objects: withResolvers and allSettled",
        long: false,
        src: r#"
Object.defineProperty(Object.prototype, 'promise', { set: function () { log('NOT CALLED'); }, configurable: true }); Object.defineProperty(Object.prototype, 'status', { set: function () { log('NOT CALLED'); }, configurable: true });
function shape(o) { return Object.keys(o).map(k => { var d = Object.getOwnPropertyDescriptor(o, k); return k + (d.writable && d.enumerable && d.configurable) + typeof d.value; }).join() + (Object.getPrototypeOf(o) === Object.prototype); }
for (let i = 0; i < 3; i++) { let w = Promise.withResolvers(); log(shape(w)); w.promise.then(v => log('w', i, v)); w.resolve(i); w.reject('no'); w.extra = i; w.promise = i; log(w.extra, w.promise, delete w.resolve, Object.keys(w).join()); }
class Sub extends Promise { } log(Sub.withResolvers().promise instanceof Sub); try { Promise.withResolvers.call(5); } catch (e) { log(e.name); }
Promise.allSettled([1, Promise.reject('r'), { then(f, j) { j({ a: 1 }); } }, 'x', 1.5]).then(l => { for (var o of l) log(shape(o), JSON.stringify(o)); l[0].value = 'changed'; l[1].reason = undefined; log(JSON.stringify(l)); });
var other = createRealm(); other.Promise.allSettled([1]).then(l => log(Object.getPrototypeOf(l[0]) === other.Object.prototype, Object.getPrototypeOf(other.Promise.withResolvers()) === other.Object.prototype)); log(Object.getPrototypeOf(Promise.withResolvers()) === Object.prototype);
"#,
        want: &[
            "promisetrueobject,resolvetruefunction,rejecttruefunctiontrue",
            "0 0 true promise,reject,extra",
            "promisetrueobject,resolvetruefunction,rejecttruefunctiontrue",
            "1 1 true promise,reject,extra",
            "promisetrueobject,resolvetruefunction,rejecttruefunctiontrue",
            "2 2 true promise,reject,extra",
            "true",
            "TypeError",
            "true",
            "w 0 0",
            "w 1 1",
            "w 2 2",
            "true true",
            "statustruestring,valuetruenumbertrue {\"status\":\"fulfilled\",\"value\":1}",
            "statustruestring,reasontruestringtrue {\"status\":\"rejected\",\"reason\":\"r\"}",
            "statustruestring,reasontrueobjecttrue {\"status\":\"rejected\",\"reason\":{\"a\":1}}",
            "statustruestring,valuetruestringtrue {\"status\":\"fulfilled\",\"value\":\"x\"}",
            "statustruestring,valuetruenumbertrue {\"status\":\"fulfilled\",\"value\":1.5}",
            "[{\"status\":\"fulfilled\",\"value\":\"changed\"},{\"status\":\"rejected\"},{\"status\":\"rejected\",\"reason\":{\"a\":1}},{\"status\":\"fulfilled\",\"value\":\"x\"},{\"status\":\"fulfilled\",\"value\":1.5}]",
            "unhandled 0",
        ],
    },
    Case {
        name: "all: elements of each kind",
        long: false,
        src: r#"
Promise.all([1, Promise.resolve(2), new Promise(r => Promise.resolve().then(() => r(3))), { then(f) { f(4); f(5); } }, {}, [6]]).then(v => log(JSON.stringify(v)));
Promise.all([1, Promise.reject('x'), Promise.reject('y')]).catch(e => log(e)); Promise.all([]).then(v => log('empty', v.length)); Promise.all(5).catch(e => log(e.name));
Promise.all([{ get then() { throw 'g'; } }]).catch(e => log(e)); Promise.any([Promise.reject(1), 2]).then(v => log('any', v)); Promise.any([Promise.reject(1)]).catch(e => log(e.name, e.errors)); Promise.race([new Promise(() => { }), 7]).then(v => log('race', v));
"#,
        want: &[
            "empty 0",
            "TypeError",
            "x",
            "g",
            "any 2",
            "AggregateError 1",
            "race 7",
            "[1,2,3,4,{},[6]]",
            "unhandled 0",
        ],
    },
];

//! ASYNC-NO-AWAIT (`ep9_vm` `interp/slow/async_fn.rs`): the calls of async functions that have no
//! await point.
//!
//! A call of an async function with no await point makes only its promise: `AsyncFunctionEnter`
//! gives the promise in place of the async function object when the first opcode of the function
//! is `LdaCurrentFunction`.
//!
//! | Test | What it holds |
//! |---|---|
//! | [`the_first_opcode_tells_that_a_body_never_suspends`] | the claim that the VM builds on, over every form of `await` |
//! | [`a_call_with_no_await_point_makes_its_promise_only`] | the bytes of a call |
//! | the tests with node's lines | the same values, the same order of the jobs, the same errors |
//! | [`a_wrong_operand_is_an_error`] | hand-made bytecode that breaks the claim cannot break the heap |
//!
//! The lines of each script are node v24.22.1's. Each runs with the human fast paths on and off
//! and under GC stress, under its time guard (`common/promises.rs`). The runs of T1 and of the
//! whole CLI are in `crates/ep9_cli/tests/e2e/async/no_await.js`.

#[path = "common/promises.rs"]
mod promises;

use ep9_bytecode::{
    CompiledUnit, Function, FunctionFlags, FunctionKind, Instructions, Opcode, RuntimeId,
};
use ep9_frontend::{CompileOptions, SourceOpts, Strictness};
use promises::{
    PRELUDE, SLACK, bytes_per, check_hook, check_terminations, check_tracker, compile, finish,
    guarded, isolate, run, take_log,
};

// ---- the claim -------------------------------------------------------------------------------

/// How an async function starts, and if it can suspend.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Start {
    /// `LdaCurrentFunction`, no suspend: the VM makes no async function object.
    Direct,
    /// `LdaNewTarget`, with a suspend.
    Await,
    /// `LdaCurrentContext` (the function keeps its entry context), no suspend.
    Context,
    /// `LdaCurrentContext`, with a suspend: the first opcode alone cannot tell.
    ContextAwait,
}

/// The start of `f`, or `None` if it is not an async function with a body of its own (a module
/// is no function that JS can call). Panics if the claim does not hold for `f`.
fn start_of(f: &Function) -> Option<Start> {
    let is_async =
        f.flags.contains(FunctionFlags::ASYNC) && !f.flags.contains(FunctionFlags::GENERATOR);
    if !is_async || f.kind == FunctionKind::Module {
        return None;
    }
    let ops: Vec<_> = Instructions::new(&f.bytecode)
        .map(|i| i.expect("verified bytecode"))
        .collect();
    let calls = |id: RuntimeId| {
        ops.iter()
            .filter(|i| i.opcode == Opcode::CallRuntime && i.operand(0) == i64::from(id as u16))
            .count()
    };
    let suspends = ops
        .iter()
        .filter(|i| i.opcode == Opcode::SuspendGenerator)
        .count();
    assert_eq!(calls(RuntimeId::AsyncFunctionEnter), 1);
    assert_eq!(calls(RuntimeId::AsyncFunctionAwait), suspends);
    Some(match (Opcode::from_u8(f.bytecode[0]), suspends > 0) {
        (Some(Opcode::LdaCurrentFunction), false) => Start::Direct,
        (Some(Opcode::LdaNewTarget), true) => Start::Await,
        (Some(Opcode::LdaCurrentContext), false) => Start::Context,
        (Some(Opcode::LdaCurrentContext), true) => Start::ContextAwait,
        other => panic!("an async function starts with {other:?}"),
    })
}

/// The starts of the async functions of `u`, sorted.
fn starts(u: &CompiledUnit) -> Vec<Start> {
    let mut all: Vec<Start> = u.functions.iter().filter_map(start_of).collect();
    all.sort();
    all
}

/// Every form of an await point, and bodies with none. The starts are those of all async
/// functions of the text, sorted.
const BODIES: &[(&str, &[Start])] = {
    use Start::{Await, Context, ContextAwait, Direct};
    &[
        // No await point.
        ("async function f() {}", &[Direct]),
        ("async function f() { return 1; }", &[Direct]),
        (
            "async function f(a, b = a, { c }, ...d) { return arguments; }",
            &[Direct],
        ),
        (
            "async function f() { 'use strict'; return new.target; }",
            &[Direct],
        ),
        (
            "(async () => 1); (async a => { return a; });",
            &[Direct, Direct],
        ),
        (
            "({ async m() {}, async ['k']() {}, async *g() { await 1; } });",
            &[Direct, Direct],
        ),
        (
            "class A { async m() { return super.m(); } static async s() {} async #p() {} }",
            &[Direct, Direct, Direct],
        ),
        ("async function f() { return eval('1'); }", &[Direct]),
        (
            "async function f() { var x = 1; return () => x; }",
            &[Direct],
        ),
        (
            "async function f() { try { throw 1; } catch (e) { return e; } finally { g(); } }",
            &[Direct],
        ),
        (
            "async function f() { for (var x of y) ; for (let i = 0; i < 9; i++) ; }",
            &[Direct],
        ),
        ("async function f() { using x = null; }", &[Direct]),
        ("(async function named() { return named; });", &[Direct]),
        // An await point only in a nested function.
        (
            "async function f() { return async () => { await 1; }; }",
            &[Direct, Await],
        ),
        (
            "async function f(a = async () => await 1) { return a; }",
            &[Direct, Await],
        ),
        (
            "async function f({ a = async function () { await 1; } }) {}",
            &[Direct, Await],
        ),
        (
            "async function f() { return class { x = async () => await 1; async m() { await 2; } }; }",
            &[Direct, Await, Await],
        ),
        (
            "async function f() { return class { static { (async () => await 1)(); } }; }",
            &[Direct, Await],
        ),
        (
            "async function f() { return { async *g() { await 1; yield 2; } }; }",
            &[Direct],
        ),
        // An `await` expression, in each kind of place.
        ("async function f() { await 1; }", &[Await]),
        ("(async () => await 1);", &[Await]),
        ("(async () => { await 1; });", &[Await]),
        (
            "class A { async m() { await 1; } static async s() { await 1; } async #p() { await 1; } }",
            &[Await, Await, Await],
        ),
        ("async function f() { return `${await 1}`; }", &[Await]),
        (
            "async function f(a) { return a?.[await 1]?.(await 2); }",
            &[Await],
        ),
        (
            "async function f() { var { [await 1]: a, b = await 2 } = {}; }",
            &[Await],
        ),
        (
            "async function f(a) { a[await 1] = await 2; a.b ??= await 3; }",
            &[Await],
        ),
        (
            "async function f() { return { [await 1]: 2, get [await 3]() {}, async [await 4]() {} }; }",
            &[Direct, Await],
        ),
        (
            "async function f() { switch (await 1) { case await 2: } }",
            &[Await],
        ),
        (
            "async function f() { for (var i = await 1; await 2; await 3) ; }",
            &[Await],
        ),
        (
            "async function f() { for (var i in await 1) ; for (var j of await 2) ; }",
            &[Await],
        ),
        (
            "async function f() { try {} catch { await 1; } finally { await 2; } }",
            &[Await],
        ),
        (
            "async function f() { a: { if (0) { await 1; } } }",
            &[Await],
        ),
        ("async function f() { return 1; await 2; }", &[Await]),
        (
            "async function f() { { function g() {} } with ({}) { await 1; } }",
            &[Await],
        ),
        (
            "async function f() { return eval('1') + await 1; }",
            &[Await],
        ),
        // Code of a class that runs in the function around it.
        (
            "async function f() { return class extends (await 1) {}; }",
            &[Await],
        ),
        (
            "async function f() { return class { [await 1]() {} static [await 2] = 3; }; }",
            &[Await],
        ),
        (
            "async function f() { return class { get [await 1]() {} set [await 2](v) {} }; }",
            &[Await],
        ),
        // The other await points.
        ("async function f() { for await (var x of y) ; }", &[Await]),
        ("async function f() { { await using x = null; } }", &[Await]),
        (
            "async function f() { for (await using x of y) ; }",
            &[Await],
        ),
        (
            "async function f() { for (await using x = null; ;) break; }",
            &[Await],
        ),
        (
            "async function f() { switch (1) { case 1: { using a = null; await using b = null; } } }",
            &[Await],
        ),
        // A function that reaches 2 contexts out keeps its entry context.
        (
            "function o(x) { return function (y) { g(() => y); return class { async m() { return x + y; } }; }; }",
            &[Context],
        ),
        (
            "function o(x) { return function (y) { g(() => y); return class { async m() { await 1; return x + y; } }; }; }",
            &[ContextAwait],
        ),
    ]
};

/// The claim of ASYNC-NO-AWAIT: an async function whose first opcode is `LdaCurrentFunction` has
/// no `SuspendGenerator`. It holds for each function of [`BODIES`] in a script and in a module.
/// (A function of a lazy eval unit has the bytecode of one of these compiles: `ep9_vm`
/// `lazy_eval.rs` Z2.)
#[test]
fn the_first_opcode_tells_that_a_body_never_suspends() {
    let mut modules = 0;
    for &(src, want) in BODIES {
        assert_eq!(starts(compile(src).unit()), want, "{src}");
        // `with` does not compile in a module.
        if let Ok(u) = ep9_frontend::compile(src, SourceOpts::module(), CompileOptions::default()) {
            assert_eq!(starts(u.unit()), want, "module: {src}");
            modules += 1;
        }
    }
    assert_eq!(modules, BODIES.len() - 1);
}

/// An `await` that would run outside the body of the async function around it is an early error,
/// so no function has one: in the parameters, in a field, in a static block, in a nested
/// function.
#[test]
fn an_await_outside_the_body_does_not_compile() {
    for src in [
        "async function f(a = await 1) {}",
        "async function f({ [await 1]: a }) {}",
        "(async (a = await 1) => a);",
        "async function f() { return async (a = await 1) => a; }",
        "async function f() { return (a = await 1) => a; }",
        "async function f() { return class { x = await 1; }; }",
        "async function f() { return class { static x = await 1; }; }",
        "async function f() { return class { static { await 1; } }; }",
        "async function f() { return () => await 1; }",
        "async function f() { return function () { await 1; }; }",
        "await 1;",
    ] {
        let opts = SourceOpts::script(Strictness::Sloppy);
        let r = ep9_frontend::compile(src, opts, CompileOptions::default());
        assert!(r.is_err(), "{src}");
    }
}

// ---- the cost -------------------------------------------------------------------------------

/// A call with no await point makes the 2 cells of its promise (96 bytes) and nothing else: no
/// generator (88) and no list of registers (56 or more). A body with an await point that does
/// not run makes them.
#[test]
fn a_call_with_no_await_point_makes_its_promise_only() {
    let calls = "for (var i = 0; i < N; i++) f(i);";
    for body in [
        "async function f() {}",
        "async function f(a) { return a; }",
        "var f = async (a, b = 1) => a + b;",
        "async function f(a) { if (a < 0) (async () => await 1)(); }",
    ] {
        let (on, off) = bytes_per(body, &format!("{body} {calls}"));
        assert!(on <= 96 + SLACK && off <= 96 + SLACK, "{body}: {on}, {off}");
    }
    let body = "async function f(a) { if (a < 0) await 1; }";
    let (on, off) = bytes_per(body, &format!("{body} {calls}"));
    assert!(on >= 200 && off >= 200, "{body}: {on}, {off}");
}

// ---- node's lines ---------------------------------------------------------------------------

/// A name, a script and node's lines.
type Case = (&'static str, &'static str, &'static [&'static str]);

/// Runs each case with the fast paths on and off and under GC stress. It reports every wrong
/// case, then fails.
fn check(cases: &[Case]) {
    let mut bad = Vec::new();
    for &(name, src, want) in cases {
        for (on, stress) in [(true, false), (false, false), (true, true)] {
            let out = run(src, on, stress).0;
            if !matches!(&out, Ok(lines) if lines == want) {
                bad.push(format!("{name}: on {on} stress {stress}: {out:?}"));
            }
        }
    }
    assert!(!cases.is_empty());
    assert!(bad.is_empty(), "{} wrong:\n{}", bad.len(), bad.join("\n"));
}

/// The promise of a call with no await point, its settle steps and the order of the jobs.
#[test]
fn a_body_with_no_await_point_settles_as_in_node() {
    check(NO_AWAIT);
}

const NO_AWAIT: &[Case] = &[
    (
        "the kinds of function",
        r##"async function f() { return 1; } var a = async () => 2, b = async () => { return 3; };
var o = { async m() { return 4; }, async ['k' + 1]() { return 5; } };
class C { #q = 8; async m() { return 6; } static async s() { return 7; } async #p() { return this.#q; } p() { return this.#p(); } }
[f(), a(), b(), o.m(), o.k1(), new C().m(), C.s(), new C().p(), (async function () { return 9; })(), f.constructor('a', 'return a')(10), (async function () {})()].forEach(function (p) { log(p.constructor === Promise, Object.keys(p).length); show(p); });"##,
        &[
            "true 0",
            "true 0",
            "true 0",
            "true 0",
            "true 0",
            "true 0",
            "true 0",
            "true 0",
            "true 0",
            "true 0",
            "true 0",
            "ok 1",
            "ok 2",
            "ok 3",
            "ok 4",
            "ok 5",
            "ok 6",
            "ok 7",
            "ok 8",
            "ok 9",
            "ok 10",
            "ok undefined",
        ],
    ),
    (
        "this, arguments and the parameters",
        r##"var o = { x: 1, async m(a, b) { arguments[0] = 9; return [this.x, a, b, arguments.length].join(); } };
show(o.m(1, 2, 3)); show(o.m.call({ x: 5 }));
async function strict() { 'use strict'; return typeof this; } show(strict()); show(strict.call(1));
async function sloppy() { return typeof this + (this === globalThis); } show(sloppy()); show(sloppy.call('s'));
async function d(a, b = a + 1, { c, e = c } = { c: b }, ...r) { return [a, b, c, e, r.length].join(); } show(d(1)); show(d(1, 5, { c: 7 }, 0, 0));
async function nt() { return new.target; } show(nt());
function outer() { return (async () => [this.t, arguments[0]].join())(); } show(outer.call({ t: 'T' }, 'A'));"##,
        &[
            "ok 1,9,2,3",
            "ok 5,,,0",
            "ok undefined",
            "ok number",
            "ok objecttrue",
            "ok objectfalse",
            "ok 1,2,2,2,0",
            "ok 1,5,7,7,2",
            "ok undefined",
            "ok T,A",
        ],
    ),
    (
        "a throw rejects, it never leaves the call",
        r##"var n = 0;
[async function () { throw 'body'; }, async function (a = (function () { throw 'default'; })()) { n++; }, async function ({ a }) { n++; }, async function (a = b, b) { n++; }, async () => { x; let x; }, async () => null.y, async function ([a]) { n++; }].forEach(function (f) { var p = f(); log(p instanceof Promise); then0.call(p, null, function (e) { log('no', e.name || e); }); });
log('sync', n);"##,
        &[
            "true",
            "true",
            "true",
            "true",
            "true",
            "true",
            "true",
            "sync 0",
            "no body",
            "no default",
            "no TypeError",
            "no ReferenceError",
            "no ReferenceError",
            "no TypeError",
            "no TypeError",
        ],
    ),
    (
        "a plain value settles at once",
        r##"ticks(3); show((async function () { return 1; })()); show((async function () { throw 'e'; })());"##,
        &["t0", "ok 1", "no e", "t1", "t2"],
    ),
    (
        "a returned promise takes 3 jobs",
        r##"ticks(6); show((async function () { return Promise.resolve(1); })()); show((async function () { return Promise.reject('r'); })());"##,
        &["t0", "t1", "t2", "ok 1", "no r", "t3", "t4", "t5"],
    ),
    (
        "a returned pending promise",
        r##"ticks(6); var d = defer(); show((async function () { return d.p; })()); micro(function () { log('settle'); d.res(1); });"##,
        &["t0", "settle", "t1", "t2", "ok 1", "t3", "t4", "t5"],
    ),
    (
        "a returned thenable takes a job",
        r##"ticks(4); show((async function () { return { then: function (r) { log('then'); r(1); } }; })()); show((async function () { return { then: function (r, j) { j('j'); throw 'late'; } }; })());"##,
        &["t0", "then", "t1", "ok 1", "no j", "t2", "t3"],
    ),
    (
        "the then getter of a returned object",
        r##"ticks(3); var g = async function () { return 'inner'; };
show((async function () { return { get then() { log('get'); show(g()); return 5; }, toString() { return 'obj'; } }; })());
show((async function () { return { get then() { throw 'getter'; } }; })()); log('sync');"##,
        &[
            "get",
            "sync",
            "t0",
            "ok inner",
            "ok obj",
            "no getter",
            "t1",
            "t2",
        ],
    ),
    (
        "a returned promise of a subclass and with a patched then",
        r##"ticks(8); class S extends Promise {} show((async function () { return S.resolve(1); })());
var p = Promise.resolve(2); p.then = function (a, b) { log('patched'); return then0.call(this, a, b); }; show((async function () { return p; })());"##,
        &[
            "t0", "patched", "t1", "t2", "ok 1", "ok 2", "t3", "t4", "t5", "t6", "t7",
        ],
    ),
    (
        "calls inside calls",
        r##"ticks(9); async function a() { return 'a'; } async function b() { return a(); } async function c() { await null; return 'c'; } async function d() { return c(); }
show(a()); show(b()); show(d()); async function rec(n) { return n ? rec(n - 1) : 'end'; } show(rec(5));"##,
        &[
            "t0", "ok a", "t1", "t2", "ok a", "ok c", "t3", "t4", "t5", "t6", "ok end", "t7", "t8",
        ],
    ),
    (
        "finally and catch in the body",
        r##"show((async function () { try { return 1; } finally { log('f1'); } })()); show((async function () { try { return 1; } finally { throw 'over'; } })());
show((async function () { try { throw 1; } catch (e) { return e + 1; } finally { log('f2'); } })()); show((async function () { for (;;) { try { return 'in'; } finally { break; } } return 'out'; })());"##,
        &["f1", "f2", "ok 1", "no over", "ok 2", "ok out"],
    ),
    (
        "an await only in a nested function",
        r##"ticks(6); async function f() { var g = async () => { log('g'); await null; log('g2'); return 1; }; return g(); } show(f());
async function k(g = async () => { await null; return 'default'; }) { return g(); } show(k());
class C { x = async () => { await null; return 'field'; }; async m() { return this.x(); } } show(new C().m());
async function gen() { async function* it() { yield await 1; } return (await0(it())); } function await0(i) { return i.next().then(function (r) { return 'it' + r.value; }); } show(gen());"##,
        &[
            "g",
            "t0",
            "g2",
            "t1",
            "t2",
            "ok 1",
            "ok default",
            "ok field",
            "t3",
            "t4",
            "ok it1",
            "t5",
        ],
    ),
    (
        "an await that does not run",
        r##"ticks(3); async function f(a) { if (a) await 1; return 'skip'; } show(f(0)); show(f(1)); async function g() { return 'dead'; await 1; } show(g());"##,
        &["t0", "ok skip", "ok dead", "t1", "ok skip", "t2"],
    ),
    (
        "a function that keeps its entry context",
        r##"ticks(4); var C = (function (x) { return (function (y) { return class { async m() { return x + y; } async n() { await null; y++; await null; return x + y; } async t() { throw x; } }; })(2); })(1);
show(new C().m()); show(new C().n()); show(new C().t()); (function (x) { (function (y) { { let z = 1; show((async function () { return [x, y, z].join(); })()); show((async function () { await 0; return [x, y, z].join('-'); })()); } })(4); })(3);"##,
        &[
            "t0", "ok 3", "no 1", "ok 3,4,1", "t1", "ok 3-4-1", "t2", "ok 4", "t3",
        ],
    ),
    (
        "a call in a job and in a handler",
        r##"ticks(7); show(Promise.resolve(1).then(async function (v) { log('h', v); return v + 1; })); micro(async function () { log('m'); throw 'lost'; }); show(Promise.resolve(1).finally(async function () { log('fin'); }));"##,
        &[
            "t0", "h 1", "m", "fin", "t1", "t2", "t3", "ok 2", "ok 1", "t4", "t5", "t6",
        ],
    ),
    (
        "changes of the Promise lookups",
        r##"ticks(5); var P = Promise; proto.constructor = undefined; Promise = function () { log('never'); }; proto.then = function (a, b) { log('then'); return then0.call(this, a, b); };
var p = (async function () { return 1; })(); log(p instanceof P, Object.getPrototypeOf(p) === proto); show(p); show((async function () { return p; })());"##,
        &[
            "true true",
            "t0",
            "ok 1",
            "then",
            "t1",
            "t2",
            "ok 1",
            "t3",
            "t4",
        ],
    ),
    (
        "the stack names the function",
        r##"async function named() { throw new Error('m'); } then0.call(named(), null, function (e) { var l = e.stack.split('\n'); log(l[0], /named/.test(l[1])); });"##,
        &["Error: m true"],
    ),
    (
        "the promises of another realm",
        r##"var o = createRealm(); var f = o.Function('return async function (x) { return x; }')(), t = o.Function('return async function () { null.x; }')(); ticks(5);
var p = f(1); log(p instanceof Promise, p instanceof o.Promise); show(p); show(f(Promise.resolve(2))); then0.call(t(), null, function (e) { log(e instanceof TypeError, e instanceof o.TypeError); });
show((async function () { return f(3); })());"##,
        &[
            "false true",
            "t0",
            "ok 1",
            "false true",
            "t1",
            "t2",
            "ok 2",
            "ok 3",
            "t3",
            "t4",
        ],
    ),
    (
        "many calls",
        r##"async function f(i) { return i; } async function g(i) { if (i % 3 === 0) throw i; return Promise.resolve(i); } var all = [], n = 0; for (var i = 0; i < 300; i++) { all.push(f(i)); g(i).then(function () { n++; }, function () { n += 1000; }); }
Promise.all(all).then(function (v) { log(v.length, v.reduce(function (a, b) { return a + b; }), n); });"##,
        &["300 44850 100000"],
    ),
];

/// The tracker hears a rejection of a call with no await point once, at the throw, and "handle"
/// where a handler or an `await` takes the promise.
#[test]
fn the_tracker_hears_a_rejection_once() {
    check_tracker(&[
        (
            "a throw in the body",
            "(async function () { log('in'); throw 'b'; })(); log('sync');",
            &["in", "<reject b>", "sync"],
        ),
        (
            "a throw in a default parameter",
            "(async function (a = (function () { throw 'd'; })()) {})(); log('sync');",
            &["<reject d>", "sync"],
        ),
        (
            "a handler added later",
            "var p = (async () => { throw 'l'; })(); p.catch(function (e) { log('c', e); }); log('sync');",
            &["<reject l>", "<handle l>", "sync", "c l"],
        ),
        (
            "a returned rejected promise",
            "var q = Promise.reject('q'); (async function () { return q; })(); log('sync');",
            &["<reject q>", "sync", "<handle q>", "<reject q>"],
        ),
        (
            "an await of the promise of a call with no await point",
            "async function f() { throw 'f'; } (async function () { try { await f(); } catch (e) { log('c', e); } })(); log('sync');",
            &["<reject f>", "<handle f>", "sync", "c f"],
        ),
    ]);
}

/// A hook that runs a checkpoint inside the call gets the Error of a checkpoint with JS on the
/// stack, as before: the frame of the async function runs.
#[test]
fn a_hook_in_a_call_cannot_run_a_checkpoint() {
    check_hook(&[
        (
            "(async function () { throw 't'; })(); log('sync');",
            &[("reject", "t")],
            &["module body", "sync"],
            &["t"],
        ),
        (
            "Promise.resolve(1).then(async function () { log('job'); throw 'j'; });",
            &[("reject", "j"), ("handle", "j"), ("reject", "j")],
            &["job", "module body"],
            &["j"],
        ),
    ]);
}

/// A termination in a body with no await point, and in a `then` getter that its resolve steps
/// read: no promise settles, and the jobs behind it are dropped.
#[test]
fn a_termination_in_a_body_drops_the_queue() {
    let never = "Promise.resolve(2).then(function () { log('never'); });";
    let end = "stop(); for (;;) {}";
    check_terminations(&[
        (
            &format!(
                "Promise.resolve(1).then(async function () {{ try {{ log('in'); {end} }} catch (e) {{ log('no'); }} finally {{ log('no'); }} }}); {never}"
            ),
            &["in"],
        ),
        (
            &format!(
                "Promise.resolve(1).then(async function () {{ return {{ get then() {{ log('get'); {end} }} }}; }}); {never}"
            ),
            &["get"],
        ),
    ]);
}

/// A module with top-level `await` has its own async function object (`ep9_vm` `module.rs`): it
/// runs beside calls that have none. The line is node's.
#[test]
fn a_module_with_top_level_await_calls_both_kinds() {
    const SRC: &str = "async function f(v) { return v; } async function g(v) { await null; return v; } \
         const a = await f(1), b = await g(2), c = await (async () => { throw 3; })().catch((e) => e); \
         export const d = await f(await g(4)); log([a, b, c, d].join());";
    for stress in [false, true] {
        let (r, out) = guarded(300, move || {
            let mut i = isolate(stress, None);
            let unit = ep9_frontend::compile(SRC, SourceOpts::module(), CompileOptions::default())
                .expect("compiles");
            let r = i.with_cx_checkpoint(|cx| {
                cx.run_module(
                    unit,
                    "m.js",
                    &mut |_, _| Err("no import".into()),
                    &mut |_| unreachable!("no import"),
                )
                .map(|_| ())
            });
            let out = take_log();
            finish(i);
            (r.map_err(|e| e.message), out)
        });
        assert_eq!(
            (r, out),
            (Ok(()), vec!["1,2,3,4".to_string()]),
            "stress {stress}"
        );
    }
}

/// Bytecode that the front end never makes. A function that awaits after `LdaCurrentFunction`
/// has a promise in place of its object, and a settled promise must not settle again: each is
/// the internal error, and the heap verifies after the run.
#[test]
fn a_wrong_operand_is_an_error() {
    /// Runs `src` with the changed bytecode of its first async function.
    fn broken(src: &str, change: fn(&mut Function)) -> Vec<String> {
        let mut unit = compile(&[PRELUDE, src].concat()).into_inner();
        let f = unit.functions.iter_mut().find(|f| start_of(f).is_some());
        change(f.expect("an async function"));
        let unit = ep9_bytecode::verify(unit).expect("verifies");
        guarded(120, move || {
            let mut i = isolate(true, None);
            i.with_cx_checkpoint(|cx| cx.run_script(unit, "broken.js").map(|_| ()))
                .expect("runs");
            let out = take_log();
            finish(i);
            out
        })
    }
    /// The offset of the first `CallRuntime` of `id` in `f`.
    fn call_of(f: &Function, id: RuntimeId) -> usize {
        let at = Instructions::new(&f.bytecode)
            .map(|i| i.expect("verified bytecode"))
            .find(|i| i.opcode == Opcode::CallRuntime && i.operand(0) == i64::from(id as u16));
        at.expect("a call").offset as usize
    }
    // With no switch, and with `LdaCurrentFunction` first: Enter gives the promise.
    let out = broken("async function f() { await 1; } show(f());", |f| {
        let enter = call_of(f, RuntimeId::AsyncFunctionEnter);
        let args = Instructions::new(&f.bytecode)
            .map(|i| i.expect("verified bytecode"))
            .take_while(|i| (i.offset as usize) < enter)
            .find(|i| i.opcode == Opcode::LdaCurrentFunction);
        // `LdaNewTarget; Star; SwitchOnGeneratorState` goes: the code starts at the call of
        // Enter, behind a jump that nothing takes.
        let start = args.expect("the callee").offset as usize;
        let head = &mut f.bytecode[..start];
        head.fill(Opcode::LdaCurrentFunction as u8);
    });
    assert_eq!(
        out,
        ["no ep9 internal error: AsyncFunctionAwait of a non-async-function object"]
    );
    // The first `Return` goes, so the code runs on to the second Resolve, with the settled
    // promise. Its error goes to the handler, whose Reject gets the settled promise too.
    let out = broken(
        "async function f(a) { if (a) return 1; return 2; } try { f(1); } catch (e) { log(e.message); }",
        |f| {
            let at = Instructions::new(&f.bytecode)
                .map(|i| i.expect("verified bytecode"))
                .find(|i| i.opcode == Opcode::Return);
            let at = at.expect("a return").offset as usize;
            f.bytecode[at] = Opcode::LdaUndefined as u8;
        },
    );
    assert_eq!(
        out,
        ["ep9 internal error: AsyncFunctionReject of a non-async-function object"]
    );
}

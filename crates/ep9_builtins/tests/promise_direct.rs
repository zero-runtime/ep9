//! The steps of promises and async functions that run with no call and no closure of their own: an
//! `await` in place, the first resolving functions, the combinators, async generators, `for await`
//! over a sync iterator, and the species lookup of `then`. Each case of `golden/promise-direct.txt`
//! goes into such a step, or leaves it at one of its ways out: a user thenable, a changed lookup, a
//! throw, another realm. The lines are node v24.22.1's for the same script (`createRealm` = a node:vm
//! context's global); each runs with the human fast paths on and off and under GC stress
//! (`common/promises.rs`; each run has its time guard).

#[path = "common/promises.rs"]
mod promises;

use ep9_vm::IntrinsicId;
use promises::{
    PRELUDE, check_hook, check_in, check_terminations, check_tracker, compile, finish, guarded,
    isolate, take_log,
};

const CASES: &str = include_str!("golden/promise-direct.txt");

/// `await` of values, promises in each state, and thenables of each kind
/// (`Cx::await_in_place`, `Entry::Await` of `ep9_vm`).
#[test]
fn an_await_in_place_runs_in_node_order() {
    check_in(CASES, "await");
}

/// The resolving functions that a constructor or a capability gives (`promise::RESOLVED` of
/// `ep9_vm`): second calls, thenables between them, the functions as objects, other constructors.
#[test]
fn the_first_resolving_functions_do_the_steps_of_the_spec() {
    check_in(CASES, "resolvers");
}

/// `Promise.all`, `allSettled`, `any` and `race` with their direct loop
/// (`Cx::promise_combinator` of `ep9_vm`) and at each place where it hands over to the spec steps.
#[test]
fn the_combinators_run_in_node_order() {
    check_in(CASES, "combinators");
}

/// Async generators: the queue, `return` and `throw`, `yield*`, wrong receivers, 2 realms.
#[test]
fn async_generators_run_in_node_order() {
    check_in(CASES, "generators");
}

/// `for await` and `yield*` over sync iterators (`JobKind::SyncStep` of `ep9_vm`).
#[test]
fn for_await_over_a_sync_iterator_runs_in_node_order() {
    check_in(CASES, "for await");
}

/// `then`, `catch` and `finally` of promises whose species is not the built-in one.
#[test]
fn the_species_of_a_promise_is_looked_up_as_node_does() {
    check_in(CASES, "species");
}

/// The hook hears "reject" and "handle" at the same place between the jobs (§27.2.1.9).
#[test]
fn the_tracker_hears_each_rejection_of_a_direct_step() {
    check_tracker(&[
        (
            "Promise.all with 2 elements that reject",
            "Promise.all([Promise.reject('a'), Promise.reject('b')]).then(null, function (e) { log('c', e); }); log('sync');",
            &[
                "<reject a>",
                "<reject b>",
                "<handle a>",
                "<handle b>",
                "sync",
                "c a",
            ],
        ),
        (
            "Promise.all that nobody handles",
            "var d = defer(); Promise.all([1, d.p]); d.rej('late'); log('sync');",
            &["sync", "<reject late>"],
        ),
        (
            "Promise.any that nobody handles",
            "Promise.any([Promise.reject('a')]); log('sync');",
            &[
                "<reject a>",
                "<handle a>",
                "sync",
                "<reject AggregateError: All promises were rejected>",
            ],
        ),
        (
            "Promise.race of a rejected promise",
            "var p = Promise.reject('r'); log('made'); Promise.race([p, 1]).catch(function (e) { log('c', e); }); log('sync');",
            &["<reject r>", "made", "<handle r>", "sync", "c r"],
        ),
        (
            "Promise.allSettled handles its elements",
            "Promise.allSettled([Promise.reject('x'), Promise.resolve(1)]).then(function (l) { log(l.length); }); log('sync');",
            &["<reject x>", "<handle x>", "sync", "2"],
        ),
        (
            "a throw in the iterator of Promise.all",
            "Promise.all((function* () { yield 1; throw 'it'; })()); log('sync');",
            &["<reject it>", "sync"],
        ),
        (
            "an executor that throws",
            "new Promise(function () { log('in'); throw 'ex'; }); log('sync');",
            &["in", "<reject ex>", "sync"],
        ),
        (
            "a reject function that is called late",
            "var d = defer(); micro(function () { log('job'); d.rej('r'); log('after'); }); log('sync');",
            &["sync", "job", "<reject r>", "after"],
        ),
        (
            "a resolve with the promise itself, handled later",
            "var d = defer(); d.res(d.p); log('sync'); micro(function () { d.p.catch(function (e) { log(e.name); }); });",
            &[
                "<reject TypeError: Chaining cycle detected for promise #<Promise>>",
                "sync",
                "<handle TypeError: Chaining cycle detected for promise #<Promise>>",
                "TypeError",
            ],
        ),
        (
            "3 waiters on a promise that rejects",
            "var d = defer(); async function w(n) { try { await d.p; } catch (e) { log(n, e); throw n; } } w(1); w(2); w(3).catch(function (e) { log('h', e); }); d.rej('r'); log('sync');",
            &[
                "sync",
                "1 r",
                "<reject 1>",
                "2 r",
                "<reject 2>",
                "3 r",
                "h 3",
            ],
        ),
        (
            "an async function that throws before its first await",
            "(async function () { throw 'first'; })(); log('sync'); (async function () { await 0; throw 'second'; })().catch(function (e) { log(e); });",
            &["<reject first>", "sync", "second"],
        ),
        (
            "an await of a thenable that rejects",
            "(async function () { await { then: function (a, b) { log('then'); b('t'); } }; })(); log('sync');",
            &["sync", "then", "<reject t>"],
        ),
        (
            "an async generator that throws",
            "var it = (async function* () { throw 'g'; })(); it.next(); it.next().then(function (r) { log(r.done); }); log('sync');",
            &["<reject g>", "sync", "true"],
        ),
        (
            "a yield of a rejected promise",
            "var it = (async function* () { yield Promise.reject('y'); })(); it.next(); log('sync');",
            &["<reject y>", "<handle y>", "sync", "<reject y>"],
        ),
        (
            "for await over a promise that rejects",
            "(async function () { for await (var v of [Promise.reject('f')]) log('never'); })().catch(function (e) { log('c', e); }); log('sync');",
            &["<reject f>", "<handle f>", "sync", "c f"],
        ),
        (
            "for await that nobody handles",
            "var d = defer(); (async function () { for await (var v of [1, d.p]) log(v); })(); d.rej('f'); log('sync');",
            &["<reject f>", "sync", "1", "<handle f>", "<reject f>"],
        ),
        (
            "a subclass that rejects",
            "class S extends Promise {} S.reject('s'); S.reject('t').then(function () {}).catch(function (e) { log('c', e); }); log('sync');",
            &["<reject s>", "<reject t>", "<handle t>", "sync", "c t"],
        ),
    ]);
}

/// A hook that runs a checkpoint gets the Error of a checkpoint with JS on the stack: the mark that
/// stands for the host frame is on in each direct step that rejects.
#[test]
fn a_hook_in_a_direct_step_cannot_run_a_checkpoint() {
    check_hook(&[
        (
            "Promise.all([Promise.reject('a')]).then(null, function (e) { log('c', e); });",
            &[("reject", "a"), ("handle", "a")],
            &["module body", "c a"],
            &[],
        ),
        (
            "Promise.any([Promise.reject('a')]);",
            &[
                ("reject", "a"),
                ("handle", "a"),
                ("reject", "AggregateError: All promises were rejected"),
            ],
            &["module body"],
            &["AggregateError: All promises were rejected"],
        ),
        (
            "(async function () { log('in'); throw 'f'; })();",
            &[("reject", "f")],
            &["in", "module body"],
            &["f"],
        ),
        (
            "new Promise(function () { log('in'); throw 'x'; });",
            &[("reject", "x")],
            &["in", "module body"],
            &["x"],
        ),
        (
            "(async function () { await { then: function (a, b) { b('t'); } }; })();",
            &[("reject", "t")],
            &["module body"],
            &["t"],
        ),
        (
            "(async function* () { throw 'g'; })().next();",
            &[("reject", "g")],
            &["module body"],
            &["g"],
        ),
        (
            "(async function () { for await (var v of [Promise.reject('f')]) log(v); })();",
            &[("reject", "f"), ("handle", "f"), ("reject", "f")],
            &["module body"],
            &["f"],
        ),
        (
            "var j; new Promise(function (a, b) { j = b; }); Promise.resolve().then(function () { j('late'); log('job'); });",
            &[("reject", "late")],
            &["module body", "job"],
            &["late"],
        ),
        (
            "class S extends Promise {} S.reject('s').then(function () {});",
            &[("reject", "s"), ("handle", "s"), ("reject", "s")],
            &["module body"],
            &["s"],
        ),
    ]);
}

/// A termination in a direct step ends the run and drops the queue; the marks come back.
#[test]
fn a_termination_in_a_direct_step_drops_the_queue() {
    check_terminations(&[
        (
            "Promise.resolve(1).then(function () { log('job'); Promise.all((function* () { try { yield 1; log('it'); stop(); for (;;) {} } finally { log('never'); } })()); }).then(function () { log('never'); }); Promise.resolve(2).then(function () {}).then(function () { log('never'); });",
            &["job", "it"],
        ),
        (
            "Promise.resolve(1).then(function () { log('job'); var p = Promise.resolve(1); Object.defineProperty(p, 'then', { get: function () { log('get'); stop(); for (;;) {} } }); Promise.allSettled([1, p]); }).then(function () { log('never'); }); Promise.resolve(2).then(function () {}).then(function () { log('never'); });",
            &["job", "get"],
        ),
        (
            "Promise.resolve(1).then(function () { log('job'); Promise.any([{ then: function () { log('th'); stop(); for (;;) {} } }]); }).then(function () { log('never'); }); Promise.resolve(2).then(function () {}).then(function () { log('never'); });",
            &["job", "th"],
        ),
        (
            "(async function () { await { then: function () { log('then'); stop(); for (;;) {} } }; })(); Promise.resolve().then(function () { log('never'); });",
            &["then"],
        ),
        (
            "(async function () { try { await { get then() { log('get'); return function () { log('then'); stop(); for (;;) {} }; } }; } finally { log('never'); } })();",
            &["get", "then"],
        ),
        (
            "var it = (async function* () { try { yield 1; log('body'); stop(); for (;;) {} } finally { log('never'); } })(); it.next().then(function () { it.next().then(function () { log('never'); }); it.next(); });",
            &["body"],
        ),
        (
            "(async function () { var i = 0, l = { [Symbol.iterator]: function () { return l; }, next: function () { log('next', i); if (i === 1) { stop(); for (;;) {} } return { done: false, value: i++ }; }, return: function () { log('never'); } }; for await (var v of l) log(v); })();",
            &["next 0", "0", "next 1"],
        ),
        (
            "Promise.resolve(1).then(function () { log('job'); var p = Promise.resolve(1); Object.defineProperty(p, 'constructor', { get: function () { log('get'); stop(); for (;;) {} } }); p.then(function () { log('never'); }); }).then(function () { log('never'); }); Promise.resolve(2).then(function () {}).then(function () { log('never'); });",
            &["job", "get"],
        ),
        (
            "Promise.resolve(1).then(function () { log('job'); new Promise(function (r) { r({ then: function (a) { a(1); log('then'); stop(); for (;;) {} } }); }).then(function () { log('never'); }); }).then(function () { log('never'); }); Promise.resolve(2).then(function () {}).then(function () { log('never'); });",
            &["job", "then"],
        ),
    ]);
}

/// Runs `src` (it sets `var other = createRealm()`), then the checkpoint with the other realm current,
/// as an embedder may. Gives the log, whether the checkpoint terminated, and whether the other realm
/// was still current after it.
fn run_with_other_realm_current(
    src: &'static str,
    on: bool,
    stress: bool,
) -> (Vec<String>, bool, bool) {
    guarded(if stress { 300 } else { 120 }, move || {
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

/// The checkpoint runs while another realm is current: what a direct step makes (the objects of
/// `allSettled`, the AggregateError, an iterator result, a TypeError) is still of the realm of the
/// call, and the other realm is current again after each job, also after a termination.
#[test]
fn a_checkpoint_in_another_realm_makes_the_objects_of_the_call() {
    let cases: &[(&'static str, &[&str], bool)] = &[
        (
            "var other = createRealm(); Promise.allSettled([Promise.resolve(1), Promise.reject('r'), 3]).then(function (v) { log(v instanceof Array, v.map(function (o) { return o instanceof Object; }).join(), v[1].reason); });",
            &["true true,true,true r"],
            false,
        ),
        (
            "var other = createRealm(); Promise.any([Promise.reject(1), Promise.reject(2)]).then(null, function (e) { log(e instanceof AggregateError, e instanceof other.AggregateError, e.errors instanceof Array, e.errors.join()); });",
            &["true false true 1,2"],
            false,
        ),
        (
            "var other = createRealm(); ticks(4); Promise.all([1, Promise.resolve(2)]).then(function (v) { log(v instanceof Array, v.join()); }); show(Promise.race([Promise.resolve('first'), 2])); show(Promise.all([1, Promise.reject('no')]));",
            &["t0", "t1", "true 1,2", "ok first", "no no", "t2", "t3"],
            false,
        ),
        (
            "var other = createRealm(); var g = (async function* () { yield* [Promise.resolve(1)]; })(); g.next().then(function (r) { log(r instanceof Object, r.value, r.done); }); (async function () { for await (var v of ['a', Promise.resolve('b')]) log(v); })();",
            &["a", "true 1 false", "b"],
            false,
        ),
        (
            "var other = createRealm(); (async function () { log(await Promise.resolve('p')); try { await { get then() { return null.x; } }; } catch (e) { log(e instanceof TypeError, e instanceof other.TypeError); } null.x; })().then(null, function (e) { log(e instanceof TypeError, e instanceof other.TypeError); });",
            &["p", "true false", "true false"],
            false,
        ),
        (
            "var other = createRealm(); var f = other.Function('log', 'return async function (p) { log(await p, [] instanceof Array); return 1; }')(log); f(Promise.resolve('in')).then(function (v) { log(v); }); other.Promise.allSettled([Promise.resolve(1)]).then(function (v) { log(v[0] instanceof other.Object); });",
            &["in true", "1", "true"],
            false,
        ),
        (
            "var other = createRealm(); (async function () { await 1; log('in'); stop(); for (;;) {} })(); Promise.resolve().then(function () {}).then(function () { log('never'); });",
            &["in"],
            true,
        ),
        (
            "var other = createRealm(); var o = {}; Promise.all([Promise.resolve(o)]).then(function () { log('never'); }); Object.defineProperty(Array.prototype, 'then', { get: function () { log('get'); stop(); for (;;) {} } });",
            &["get"],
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
                "fast paths {on}, stress {stress}: {src}"
            );
        }
    }
}

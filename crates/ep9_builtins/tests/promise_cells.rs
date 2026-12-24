//! The promise set (route L1-B, R40 W1-12): the jobs of `then`, `await` and the resolving
//! functions on settled and pending promises run in node's order, with the tracker calls at
//! the same places, whatever form the VM gives a promise, a reaction and a job in the heap.
//! The lines of each script of `golden/promise-set.txt` are node v24.22.1's and v26.15.0's for
//! the same script (`createRealm` = a node:vm context's global); each runs with the human fast
//! paths on and off and under GC stress (`common/promises.rs`; each run has its time guard).

#[path = "common/promises.rs"]
mod promises;

use promises::{
    SLACK, bytes_per, check, check_hook, check_terminations, check_tracker, compile, finish,
    guarded, isolate, run, take_log,
};

/// `then`, `await` and the resolving functions on settled and pending promises: one reaction, 2
/// and more reactions of one promise, values, thenables and errors of the handlers.
#[test]
fn the_jobs_of_promises_run_in_node_order() {
    check("order");
}

/// A queue of more than 2,048 jobs of each kind: on Apple CPUs each job that is taken asks for the
/// cells of the jobs behind it (LOOK-AHEAD, `jobs::JobQueue` of `ep9_vm`). The order is node's
/// (v24.22.1, the same script): `h` depends on the place of each of the 10,100 calls.
#[test]
fn a_long_queue_of_each_job_kind_runs_in_node_order() {
    let src = r"
        let h = 0, n = 0;
        const at = (k) => (v) => { h = (h * 31 + k * 7 + n) % 1000003; n++; return v; };
        const wait = async (p, k) => { at(k)(await p); at(k + 1)(await 0); };
        for (let i = 0; i < 900; i++) {
          const p = Promise.resolve(i);
          p.then(at(1)).then(at(2));
          wait(p, 3);
          new Promise((r) => r(p)).then(at(5));
          new Promise((r) => r({ then(f) { at(6)(); f(i); } })).then(at(7));
          p.finally(at(8)).then(at(9));
          p.then(() => Promise.resolve(i)).then(at(10));
          Promise.reject(i).catch(at(11));
          if (i % 9 === 0) Promise.all([p, i, p.then(at(12))]).then(at(13));
        }
        const end = (k) => { k ? Promise.resolve().then(() => end(k - 1)) : log(n + ' jobs, order ' + h); };
        end(60);
    ";
    for on in [true, false] {
        let out = run(src, on, false).0;
        assert_eq!(
            out,
            Ok(vec!["10100 jobs, order 323593".to_string()]),
            "on {on}"
        );
    }
}

/// Chains of promises that `then` made (SELF-REACTION, `jobs::Derived` of `ep9_vm`: such a promise is
/// its own reaction): handlers that give promises and thenables in each state,
/// later handlers on the same promise, lookups that change between the jobs, 2 realms.
#[test]
fn the_jobs_of_derived_promises_run_in_node_order() {
    check("derived");
}

/// User code changes `then`, `constructor` or `@@species`, on the prototypes, on %Promise% or on
/// the promise, after the fast paths ran many times: each changed lookup is seen at once.
#[test]
fn a_changed_lookup_is_seen_after_the_fast_paths_ran() {
    check("guards");
}

/// 2 realms, after the fast paths ran many times in the first one.
#[test]
fn promises_of_2_realms_keep_their_realm() {
    check("realms");
}

/// The switch turns each fast path of promises off at once, also when the cache of the lookups is
/// full (`jobs::PromiseCache` of `ep9_vm`). `fastpath_diff.rs` cannot show that: it turns the switch
/// off before the first promise, so no lookup fills the cache. The first resolve with a promise
/// finds it empty: 19 hits of 20.
#[test]
fn the_switch_turns_the_fast_paths_off_with_a_full_cache() {
    const SRC: &str = "(async function () { for (var i = 0, n = 0; i < 20; i++) n += await Promise.resolve(1).then(function (v) { return Promise.resolve(v); }); log(n); })();";
    let hits = guarded(120, || {
        let mut i = isolate(false, None);
        let hits = [true, false, true].map(|on| {
            let _ = ep9_vm::internals::take_fastdiff_hits();
            i.with_cx_checkpoint(|cx| {
                cx.set_human_fast_paths(on);
                cx.run_script(compile(SRC), "switch.js").map(|_| ())
            })
            .expect("runs");
            assert_eq!(take_log(), ["20"], "on {on}");
            let mut hits = ep9_vm::internals::take_fastdiff_hits();
            hits.retain(|(name, n)| name.starts_with("promise-") && *n > 0);
            hits
        });
        finish(i);
        hits
    });
    let [first, off, on] = hits;
    assert_eq!(off, []);
    let then_get = [first, on].map(|h| h.into_iter().find(|(name, _)| *name == "promise-then-get"));
    assert_eq!(then_get.map(|h| h.map(|(_, n)| n)), [Some(19), Some(20)]);
}

/// The hook hears "reject" and "handle" at the same place between the jobs (§27.2.1.9).
#[test]
fn the_tracker_hears_each_rejection_at_its_place() {
    check_tracker(&[
        (
            "a rejected promise",
            "Promise.reject('a'); log('sync');",
            &["<reject a>", "sync"],
        ),
        (
            "a handler added later",
            "var p = Promise.reject('a'); p.then(null, function (e) { log('h', e); }); log('sync');",
            &["<reject a>", "<handle a>", "sync", "h a"],
        ),
        (
            "a pending promise with a fulfill handler only",
            "var d = defer(); d.p.then(function () {}); d.rej('r'); log('sync');",
            &["sync", "<reject r>"],
        ),
        (
            "2 reactions of 1 promise",
            "var d = defer(); d.p.then(function () {}); d.p.then(function () {}); d.rej('r'); log('sync');",
            &["sync", "<reject r>", "<reject r>"],
        ),
        (
            "an await of a rejected promise",
            "var q = Promise.reject('q'); (async function () { try { await q; } catch (e) { log('c', e); } })(); log('sync');",
            &["<reject q>", "<handle q>", "sync", "c q"],
        ),
        (
            "an await of a promise that rejects later",
            "var d = defer(); (async function () { await d.p; })(); d.rej('r'); log('sync');",
            &["sync", "<reject r>"],
        ),
        (
            "a handler that throws",
            "Promise.resolve(1).then(function () { log('cb'); throw 't'; }); log('sync');",
            &["sync", "cb", "<reject t>"],
        ),
        (
            "a throw that the next handler gets",
            "Promise.resolve(1).then(function () { throw 't'; }).then(null, function (e) { log('c', e); });",
            &["c t"],
        ),
        (
            "a handler that gives a rejected promise",
            "var q = Promise.reject('q'); show(Promise.resolve(1).then(function () { log('cb'); return q; }));",
            &["<reject q>", "cb", "<handle q>", "no q"],
        ),
        (
            "a rejection that goes through a derived promise, which gets its handler later",
            "var q = Promise.reject('q'), d = q.then(function () {}); log('sync'); micro(function () { micro(function () { log('late'); d.catch(function (e) { log('c', e); }); }); });",
            &[
                "<reject q>",
                "<handle q>",
                "sync",
                "<reject q>",
                "late",
                "<handle q>",
                "c q",
            ],
        ),
        (
            "2 derived promises that wait for a promise that rejects",
            "var x = defer(); var s = Promise.resolve(); s.then(function () { return x.p; }); show(s.then(function () { return x.p; })); micro(function () { micro(function () { log('rej'); x.rej('x'); log('sync'); }); });",
            &["rej", "sync", "<reject x>", "no x"],
        ),
        (
            "a derived promise that gives itself",
            "var d = Promise.resolve().then(function () { log('cb'); return d; }); micro(function () { micro(function () { d.then(null, function (e) { log('c', e.name); }); }); });",
            &[
                "cb",
                "<reject TypeError: Chaining cycle detected for promise #<Promise>>",
                "<handle TypeError: Chaining cycle detected for promise #<Promise>>",
                "c TypeError",
            ],
        ),
    ]);
}

/// A hook that runs a checkpoint gets the Error of a checkpoint with JS on the stack at every
/// rejection of a job: a host frame, or the mark that stands for it, is on.
#[test]
fn a_hook_in_a_reaction_job_cannot_run_a_checkpoint() {
    check_hook(&[
        (
            "Promise.resolve(1).then(function () { log('cb'); throw 't'; });",
            &[("reject", "t")],
            &["cb", "module body"],
            &["t"],
        ),
        (
            "var rej; var p = new Promise(function (r, j) { rej = j; }); p.then(function () {}); rej('r'); log('sync');",
            &[("reject", "r")],
            &["sync", "module body"],
            &["r"],
        ),
        (
            "var p = Promise.reject('h'); p.then(null, function (e) { log('c', e); });",
            &[("reject", "h"), ("handle", "h")],
            &["module body", "c h"],
            &[],
        ),
        (
            "var rej; var p = new Promise(function (r, j) { rej = j; }); (async function () { await p; })(); rej('f');",
            &[("reject", "f")],
            &["module body"],
            &["f"],
        ),
    ]);
}

/// A termination in a handler, in a resumed async function and in a `then` getter that a job
/// reads: the jobs behind it are dropped and the marks come back.
#[test]
fn a_termination_in_a_job_drops_the_queue() {
    let never = "then(function () { log('never'); });";
    let pending = "var res; var p = new Promise(function (r) { res = r; });";
    let end = "stop(); for (;;) {}";
    check_terminations(&[
        (
            &format!(
                "log('sync'); Promise.resolve(1).then(function () {{ log('cb'); {end} }}); Promise.resolve(2).{never}"
            ),
            &["sync", "cb"],
        ),
        (
            &format!("{pending} p.then(function () {{ log('cb'); {end} }}); p.{never} res(1);"),
            &["cb"],
        ),
        (
            &format!(
                "(async function () {{ await 0; log('in'); {end} }})(); Promise.resolve(2).{never}"
            ),
            &["in"],
        ),
        (
            &format!(
                "{pending} (async function () {{ await p; log('in'); {end} }})(); p.{never} res(1);"
            ),
            &["in"],
        ),
        (
            &format!(
                "Promise.resolve(1).then(function () {{ return {{ get then() {{ log('get'); {end} }} }}; }}).{never}"
            ),
            &["get"],
        ),
    ]);
}

/// A chain of `then` on a settled and on a pending promise, many reactions of one pending
/// promise, and many awaits of pending promises (10,000; 500 under GC stress): each handler runs
/// once and the heap verifies after the run.
#[test]
fn long_chains_run_and_the_heap_verifies() {
    let cases = [
        "var n = 0, p = Promise.resolve(0); for (var i = 0; i < N; i++) p = p.then(function (v) { n++; return v; }); show(p.then(function (v) { return v + n; }));",
        "var n = 0, d = defer(), p = d.p; for (var i = 0; i < N; i++) p = p.then(function (v) { n++; return v; }); show(p.then(function (v) { return v + n; })); d.res(0);",
        "var n = 0, d = defer(); for (var i = 0; i < N; i++) d.p.then(function (v) { n += v; }); show(d.p.then(function () { return n; })); d.res(1);",
        "var n = 0; async function f(i) { await null; return i; } show((async function () { for (var i = 0; i < N; i++) n += (await f(1)); return n; })());",
    ];
    for src in cases {
        for (on, stress, n) in [
            (true, false, "10000"),
            (false, false, "10000"),
            (true, true, "500"),
        ] {
            let out = run(&src.replace('N', n), on, stress).0;
            assert_eq!(
                out,
                Ok(vec![format!("ok {n}")]),
                "on {on} stress {stress}: {src}"
            );
        }
    }
}

/// The bytes of the cells of one step of each kind. A promise is 80 bytes (2 cells), one that `then`
/// made 104 (2 cells): it is its own reaction, and its own reaction on a promise that its handler
/// gives. Any other reaction is 72 (1 cell). A job is no cell (`jobs::Job` of `ep9_vm`). A new
/// promise also has its 2 functions (144). An async call also makes its generator (88) and the list
/// of its registers (56): so an `await` of a settled promise makes no cell, and one of a pending
/// promise neither (the generator is its reaction, `jobs::Entry::Await` of `ep9_vm`).
#[test]
fn the_bytes_of_each_step() {
    let pending = "var res, p = new Promise(function (r) { res = r; });";
    for (name, most, src) in [
        (
            "a new promise",
            224,
            "var f = function () {}; for (var i = 0; i < N; i++) new Promise(f);",
        ),
        (
            "a then on a settled promise",
            104,
            "var p = Promise.resolve(1), f = function () {}; for (var i = 0; i < N; i++) p.then(f);",
        ),
        (
            "a then whose handler gives a promise",
            104,
            "var p = Promise.resolve(1), f = function () { return p; }; for (var i = 0; i < N; i++) p.then(f);",
        ),
        (
            "a then on a pending promise",
            104,
            &format!(
                "{pending} var f = function () {{}}; for (var i = 0; i < N; i++) p.then(f); res(1);"
            ),
        ),
        (
            "an async call that awaits a settled promise",
            224,
            "var p = Promise.resolve(1); async function f() { await p; } for (var i = 0; i < N; i++) f();",
        ),
        (
            "an async call that awaits a pending promise",
            224,
            &format!(
                "{pending} async function f() {{ await p; }} for (var i = 0; i < N; i++) f(); res(1);"
            ),
        ),
    ] {
        let (on, off) = bytes_per(name, src);
        assert!(
            on <= most + SLACK && on <= off,
            "{name}: {on}, {most} wanted"
        );
    }
}

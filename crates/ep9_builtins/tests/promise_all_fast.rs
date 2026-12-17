//! `Promise.all` (§27.2.4.1) of plain promises, of promises whose lookups user code changes, and
//! with 2 realms: the jobs, the element functions and the tracker calls are at node's places.
//! The lines of each script of `golden/promise-set.txt` are node v24.22.1's and v26.15.0's for
//! the same script (`createRealm` = a node:vm context's global); each runs with the human fast
//! paths on and off and under GC stress (`common/promises.rs`; each run has its time guard).

#[path = "common/promises.rs"]
mod promises;

use promises::{bytes_per, check, check_hook, check_terminations, check_tracker, run};

/// Settled, pending, rejected and other elements, and the inputs.
#[test]
fn promise_all_of_each_element_runs_its_jobs_in_node_order() {
    check("all");
}

/// User code changes `Promise.resolve`, `then`, `constructor` or `@@species` before the call or
/// inside the iterator, and calls `Promise.all` on another constructor.
#[test]
fn promise_all_reads_each_changed_lookup_as_node() {
    check("all: lookups");
}

/// Elements, `Promise.all` and its this value of 2 realms.
#[test]
fn promise_all_of_2_realms() {
    check("all: realms");
}

/// The hook hears "handle" of a rejected element when its reaction is added, and "reject" of the
/// result when the element's job runs.
#[test]
fn the_tracker_hears_the_elements_and_the_result() {
    check_tracker(&[
        (
            "a rejected element, no handler of the result",
            "Promise.all([Promise.reject('a'), 1]); log('sync');",
            &["<reject a>", "<handle a>", "sync", "<reject a>"],
        ),
        (
            "a rejected element, a handler of the result",
            "show(Promise.all([Promise.reject('a')]));",
            &["<reject a>", "<handle a>", "no a"],
        ),
        (
            "2 rejected elements",
            "show(Promise.all([Promise.reject('a'), Promise.reject('b')]));",
            &[
                "<reject a>",
                "<reject b>",
                "<handle a>",
                "<handle b>",
                "no a",
            ],
        ),
        (
            "an element that rejects later",
            "var d = defer(); show(Promise.all([Promise.resolve(1), d.p])); micro(function () { log('rej'); d.rej('r'); });",
            &["rej", "no r"],
        ),
    ]);
}

/// A hook that runs a checkpoint gets its Error at the call and in the element's job.
#[test]
fn a_hook_of_promise_all_cannot_run_a_checkpoint() {
    check_hook(&[(
        "Promise.all([Promise.reject('a'), 1]);",
        &[("reject", "a"), ("handle", "a"), ("reject", "a")],
        &["module body"],
        &["a"],
    )]);
}

/// A termination in the job of the last element: the resolve of the result reads `then` of the
/// list, and that getter stops the run.
#[test]
fn a_termination_in_an_element_job_drops_the_queue() {
    check_terminations(&[(
        "var p = [Promise.resolve(1), Promise.resolve(2)]; Object.defineProperty(Array.prototype, 'then', { get: function () { log('get'); stop(); for (;;) {} }, configurable: true }); Promise.resolve(3).then(function () { log('first'); }); Promise.all(p).then(function () { log('never'); }); Promise.resolve(4).then(function () { log('never'); });",
        &["first", "get"],
    )]);
}

/// Many elements, settled and pending (10,000; 300 under GC stress): each value is at its index
/// and the heap verifies.
#[test]
fn many_elements_keep_their_index() {
    let count = "then(function (v) { var n = 0; for (var i = 0; i < v.length; i++) n += v[i] === i; log(v.length, n); });";
    let cases = [
        format!(
            "var a = []; for (var i = 0; i < N; i++) a.push(Promise.resolve(i)); Promise.all(a).{count}"
        ),
        format!(
            "var a = [], d = []; for (var i = 0; i < N; i++) {{ d[i] = defer(); a.push(d[i].p); }} Promise.all(a).{count} for (var i = N - 1; i >= 0; i--) d[i].res(i);"
        ),
    ];
    for src in cases {
        for (on, stress, n) in [
            (true, false, "10000"),
            (false, false, "10000"),
            (true, true, "300"),
        ] {
            let out = run(&src.replace('N', n), on, stress).0;
            assert_eq!(
                out,
                Ok(vec![format!("{n} {n}")]),
                "on {on} stress {stress}: {src}"
            );
        }
    }
}

/// The bytes of one settled element: at most 100 more than a step of the input's iterator and a
/// store into a list (its one reaction is 72 bytes).
#[test]
fn the_bytes_of_an_element() {
    let input = "var p = Promise.resolve(1), a = []; for (var i = 0; i < N; i++) a.push(p);";
    let (on, off) = bytes_per(
        "an element of Promise.all",
        &format!("{input} Promise.all(a);"),
    );
    let (step, _) = bytes_per(
        "a step of an array iterator and a store",
        &format!(
            "{input} var it = a.values(); Array.from({{ [Symbol.iterator]: function () {{ return it; }} }});"
        ),
    );
    assert!(on <= off, "on {on}, off {off}");
    assert!(on <= step + 100, "on {on}, a step {step}");
}

//! `Promise.all` (§27.2.4.1) of plain promises, of promises whose lookups user code changes, and
//! with 2 realms: the jobs, the element functions and the tracker calls are at node's places.
//! The lines of each script of `golden/promise-set.txt` are node v24.22.1's and v26.15.0's for
//! the same script (`createRealm` = a node:vm context's global); each runs with the human fast
//! paths on and off and under GC stress (`common/promises.rs`; each run has its time guard).

#[path = "common/promises.rs"]
mod promises;

use ep9_vm::Local;
use promises::{
    SLACK, bytes_per, check, check_hook, check_terminations, check_tracker, compile, guarded,
    isolate, run,
};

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

/// The bytes of one settled element: no more than a step of the input's iterator and a store into a
/// list. Its reaction is a job, which is no cell.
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
    assert!(on <= step + 2 * SLACK, "on {on}, a step {step}");
}

/// ITER-DIRECT (`ep9_vm` abi/iter.rs) with 2 realms: an array iterates with the `values` and the
/// `next` of its own realm, whichever realm's `Set` reads it. The lines are node v24.22.1's
/// (`createRealm` = a node:vm context's global).
#[test]
fn an_array_iterates_in_its_own_realm() {
    let src = "var g = createRealm(), I = Object.getPrototypeOf([][Symbol.iterator]()), J = Object.getPrototypeOf(new g.Array()[Symbol.iterator]()), n = I.next, m = J.next, c;\
               function sizes(name) { c = ''; var s = [new Set([1, 2]), new g.Set([1, 2]), new Set(g.Array.of(1, 2)), new g.Set(g.Array.of(1, 2))].map(function (s) { return s.size; }).join(); log(name + ' ' + s + ' ' + c); }\
               sizes('plain'); I.next = function () { c += 'i'; return n.call(this); }; sizes('own next'); I.next = n;\
               J.next = function () { c += 'j'; return m.call(this); }; sizes('other next'); J.next = m; I.next = m; sizes('swapped');";
    let want = [
        "plain 2,2,2,2 ",
        "own next 2,2,2,2 iiiiii",
        "other next 2,2,2,2 jjjjjj",
        "swapped 2,2,2,2 ",
    ]
    .map(String::from)
    .to_vec();
    for (on, stress) in [(true, false), (false, false), (true, true)] {
        let out = run(src, on, stress).0;
        assert_eq!(out.as_ref(), Ok(&want), "on {on} stress {stress}");
    }
}

/// `Cx::promise_then_element` takes the record of `Cx::new_promise_list`. For any other value, as
/// the element function that a caller made itself, it does nothing and answers false: the caller
/// runs the spec steps.
#[test]
fn an_element_function_takes_the_spec_steps() {
    let done = guarded(120, || {
        let mut i = isolate(false, None);
        i.with_cx_checkpoint(|cx| {
            let src = "var p = Promise.resolve(1), list = [p, p]; function f() {}";
            cx.run_script(compile(src), "element.js")?;
            let p = cx.global_binding("p")?.expect("p");
            let f = cx.global_binding("f")?.expect("f");
            let list = cx.global_binding("list")?.expect("list");
            for other in [f, p, list, Local::undefined(), Local::int32(1)] {
                assert!(!cx.promise_then_element(p, other, 0, f));
            }
            let rec = cx.get_iterator(list)?;
            let (values, filled, record) = cx.new_promise_list(&rec, f);
            assert_eq!((filled, cx.array_length(values)), (2, Some(2)));
            assert!(cx.promise_then_element(p, record, 0, f));
            Ok(())
        })
        .expect("runs");
        true
    });
    assert!(done);
}

/// H23: an endless loop of `Promise.all` queues jobs faster than it fills the heap, and never runs
/// one. The queue counts as heap memory, so the near-limit callback of the embedder hears of it
/// once. It raises the limit and stops the script, and the isolate runs the next one.
#[test]
fn a_promise_all_loop_ends_at_the_near_limit_callback() {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    static STOP: Mutex<Option<ep9_vm::TerminateHandle>> = Mutex::new(None);
    fn raise_and_stop(committed: usize, limit: usize) -> usize {
        CALLS.fetch_add(1, SeqCst);
        assert!(committed <= limit);
        STOP.lock().unwrap().as_ref().expect("a handle").terminate();
        limit + (64 << 20)
    }
    let done = guarded(300, || {
        let mut i = ep9_vm::Isolate::new(ep9_vm::IsolateConfig {
            heap: ep9_heap::HeapConfig {
                max_heap_bytes: 48 << 20,
                near_limit: Some(raise_and_stop),
                ..Default::default()
            },
            builtins: Some(&ep9_builtins::TABLE),
            ..Default::default()
        })
        .expect("an isolate");
        *STOP.lock().unwrap() = Some(i.terminate_handle());
        let mut run = |src: &str| {
            i.with_cx_checkpoint(|cx| cx.run_script(compile(src), "loop.js").map(|_| ()))
        };
        let src = "var a = []; for (var i = 0; i < 1000; i++) a.push(Promise.resolve(1)); for (;;) Promise.all(a);";
        assert!(run(src).is_err(), "the loop was stopped");
        assert_eq!(CALLS.load(SeqCst), 1, "called once");
        run("var sum = 0; Promise.all(a).then(function (v) { v.forEach(function (x) { sum += x; }); });")
            .expect("the isolate goes on");
        let sum = i.with_cx(|cx| Ok(cx.global_binding("sum")?.and_then(|v| v.as_int32())));
        assert_eq!(sum.ok(), Some(Some(1000)));
        i.collect_garbage();
        i.verify_heap().unwrap();
        true
    });
    assert!(done);
}

//! Tests of `flow.rs` and of the hooks HH-18 and HH-19 behind it (`ep9_vm` `abi/host_flow.rs`).
//!
//! `tests_program.js` has five `async` functions and many cases with iterators, thenables, getters and
//! throws; its lines show in which job each step runs. The program runs three times: in node
//! (`tests_program.txt`), here with its functions in JS, and here with the same functions as flows
//! ([`Flow`]). The lines are equal.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::sync::{Arc, Mutex, PoisonError};

use ep9_vm::{Args, Cx, HostFn, HostTable, JsResult, Local, PropertyDescriptor};

use super::{Flow, FlowState, Got, Next, done, promise_of, start, step_value, wait};
use crate::options::{ClockKind, Entry, EntryKind, RuntimeOptions, Stdio};
use crate::runtime::Runtime;

const PROGRAM: &str = include_str!("tests_program.js");
const LINES: &str = include_str!("tests_program.txt");

/// `for await (const x of list) { if (await f(x)) return x; }`
struct First;

impl Flow for First {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at: u32, got: Got<'s>) -> JsResult<Next<'s>> {
        // Items: the iterator and its `next`, f, x, the error of the body.
        match at {
            0 => {
                let list = s.get(cx, 0);
                s.iterate(cx, 0, list)?;
                s.next(cx, 0, 1)
            }
            1 => {
                let Some(x) = step_value(cx, got)? else {
                    return Ok(done(Local::undefined()));
                };
                s.set(cx, 3, x);
                let f = s.get(cx, 2);
                match cx.call(f, Local::undefined(), &[x]) {
                    Ok(v) => Ok(wait(v, 2)),
                    Err(t) => {
                        let e = cx.catch_exception(t)?;
                        s.set(cx, 4, e);
                        s.close(cx, 0, 4)
                    }
                }
            }
            2 => match got {
                Got::Fulfilled(v) if cx.to_boolean(v) => s.close(cx, 0, 3),
                Got::Fulfilled(_) => s.next(cx, 0, 1),
                Got::Rejected(e) => {
                    s.set(cx, 4, e);
                    s.close(cx, 0, 4)
                }
            },
            3 => {
                got.value(cx)?;
                Ok(done(s.get(cx, 3)))
            }
            _ => {
                let e = s.get(cx, 4);
                Err(cx.throw(e))
            }
        }
    }
}

/// A `try` with an `await` in it, in a loop.
struct Gather;

impl Flow for Gather {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at: u32, got: Got<'s>) -> JsResult<Next<'s>> {
        // Items: the list, the result, i.
        let (list, out) = (s.get(cx, 0), s.get(cx, 1));
        let (Some(list), Some(out)) = (list.as_object(), out.as_object()) else {
            return Err(cx.throw_type_error("no list"));
        };
        let mut i = s.get(cx, 2).as_int32().expect("i") as u32;
        if at == 1 {
            let (mark, v) = match got {
                Got::Fulfilled(v) => ("ok", v),
                Got::Rejected(e) => ("no", e),
            };
            let text = format!("{mark} {}", cx.to_rust_string(v)?);
            let text = cx.new_string(&text)?;
            cx.set_index(out, u64::from(i), text, true)?;
            i += 1;
            s.set(cx, 2, Local::int32(i as i32));
        }
        if u64::from(i) == cx.array_length(list).expect("an array") {
            return Ok(done(out));
        }
        Ok(wait(cx.get_index(list, u64::from(i))?, 1))
    }
}

/// A flow that waits for flows of its own kind, with a `finally` that waits.
struct Walk;

impl Walk {
    fn visit<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, start: bool, next: u32) -> JsResult<Next<'s>> {
        let tree = s.get(cx, 0).as_object().expect("a tree");
        let name = cx.get(tree, "name")?;
        let name = cx.to_rust_string(name)?;
        let text = if start {
            format!("{name}>")
        } else {
            format!("<{name}")
        };
        let (f, text) = (s.get(cx, 1), cx.new_string(&text)?);
        Ok(wait(cx.call(f, Local::undefined(), &[text.into()])?, next))
    }

    /// The next turn of the loop of the `try`.
    fn kid<'s>(cx: &mut Cx<'s>, s: FlowState<'s>) -> JsResult<Next<'s>> {
        let tree = s.get(cx, 0).as_object().expect("a tree");
        let kids = cx.get(tree, "kids")?.as_object().expect("kids");
        let i = s.get(cx, 2).as_int32().expect("i");
        if i as u64 == cx.array_length(kids).expect("an array") {
            return Walk::visit(cx, s, false, 3);
        }
        s.set(cx, 2, Local::int32(i + 1));
        let items = [
            cx.get_index(kids, i as u64)?,
            s.get(cx, 1),
            Local::int32(0),
            Local::undefined(),
        ];
        let none = Local::undefined();
        Ok(wait(start::<Walk>(cx, (none, none), &items)?, 2))
    }
}

impl Flow for Walk {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at: u32, got: Got<'s>) -> JsResult<Next<'s>> {
        // Items: the tree, visit, i, the error of the `try` in a list.
        match (at, got) {
            (0, _) => Walk::visit(cx, s, true, 1),
            (1, got) => {
                got.value(cx)?;
                Walk::kid(cx, s)
            }
            (2, Got::Fulfilled(_)) => Walk::kid(cx, s),
            (2, Got::Rejected(e)) => {
                let e = cx.new_record(&[e]);
                s.set(cx, 3, e);
                Walk::visit(cx, s, false, 3)
            }
            (_, got) => {
                got.value(cx)?;
                if let Some(e) = s.get(cx, 3).as_array() {
                    let e = cx.get_index(e, 0)?;
                    return Err(cx.throw(e));
                }
                let tree = s.get(cx, 0).as_object().expect("a tree");
                Ok(done(cx.get(tree, "name")?))
            }
        }
    }
}

/// A loop over loops that each end with a close.
struct Heads;

impl Flow for Heads {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at: u32, got: Got<'s>) -> JsResult<Next<'s>> {
        // Items: the iterator and its `next`, the lists, i, the sum.
        let i = s.get(cx, 3).as_int32().expect("i");
        if at == 1
            && let Some(x) = step_value(cx, got)?
        {
            let (sum, x) = (s.get(cx, 4).as_number(), x.as_number());
            s.set(cx, 4, Local::number(sum.unwrap() + x.unwrap()));
            return s.close(cx, 0, 2);
        }
        if at == 2 {
            got.value(cx)?;
        }
        let lists = s.get(cx, 2).as_object().expect("the lists");
        if i as u64 == cx.array_length(lists).expect("an array") {
            return Ok(done(s.get(cx, 4)));
        }
        s.set(cx, 3, Local::int32(i + 1));
        let list = cx.get_index(lists, i as u64)?;
        s.iterate(cx, 0, list)?;
        s.next(cx, 0, 1)
    }
}

/// Fails in its second step.
struct Late;

impl Flow for Late {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at: u32, got: Got<'s>) -> JsResult<Next<'s>> {
        let _ = got.value(cx)?;
        if at == 0 {
            return Ok(wait(Local::null(), 1));
        }
        let (f, this) = (s.get(cx, 0), s.this(cx));
        if f.is_callable() {
            return Ok(done(cx.call(f, this, &[])?));
        }
        Err(cx.throw_type_error("late"))
    }
}

macro_rules! host {
    ($name:ident($cx:ident, $this:ident, $args:ident) $body:expr) => {
        fn $name<'s>(
            $cx: &mut Cx<'s>,
            $this: Local<'s>,
            $args: Args<'s>,
            _nt: Local<'s>,
        ) -> JsResult<Local<'s>> {
            $body
        }
    };
}

host!(first(cx, this, a) {
    let none = Local::undefined();
    let items = [a.get(0), none, a.get(1), none, none];
    Ok(start::<First>(cx, (a.callee(), this), &items)?.into())
});
host!(gather(cx, this, a) {
    let out = cx.new_array();
    let items = [a.get(0), out.into(), Local::int32(0)];
    Ok(start::<Gather>(cx, (a.callee(), this), &items)?.into())
});
host!(walk(cx, this, a) {
    let items = [a.get(0), a.get(1), Local::int32(0), Local::undefined()];
    Ok(start::<Walk>(cx, (a.callee(), this), &items)?.into())
});
host!(heads(cx, this, a) {
    let (none, zero) = (Local::undefined(), Local::int32(0));
    let items = [none, none, a.get(0), zero, zero];
    Ok(start::<Heads>(cx, (a.callee(), this), &items)?.into())
});
host!(now(cx, _this, a) {
    Ok(promise_of(cx, |cx| cx.call(a.get(0), Local::undefined(), &[]))?.into())
});
host!(late(cx, this, a) {
    Ok(start::<Late>(cx, (a.callee(), this), &[a.get(0)])?.into())
});

/// Gives the program the flows as `hostFlows`.
fn install(rt: &mut Runtime) {
    let all: [(&str, u32, HostFn); 6] = [
        ("first", 2, first),
        ("gather", 1, gather),
        ("walk", 2, walk),
        ("heads", 1, heads),
        ("now", 1, now),
        ("late", 1, late),
    ];
    rt.isolate()
        .with_cx(|cx| {
            let o = crate::node::object_of(cx, &all, Local::undefined())?;
            let g = cx.global();
            cx.set(g, "hostFlows", o, true).map(|_| ())
        })
        .unwrap_or_else(|e| panic!("uncaught: {}", e.message));
}

/// What `code` prints, on a thread with a large stack. `stress` n: a collection before every n-th
/// allocation, with the heap verifier.
fn run(code: &str, with_flows: bool, stress: u32) -> String {
    run_with(code, with_flows, stress, true)
}

/// [`run`], with the fast paths of the engine on or off (`Cx::set_human_fast_paths`).
fn run_with(code: &str, with_flows: bool, stress: u32, fast: bool) -> String {
    let out: Arc<Mutex<Vec<u8>>> = Arc::default();
    let mut opts = RuntimeOptions {
        entry: Entry::Eval {
            code: code.to_owned(),
            kind: EntryKind::Auto,
        },
        stdio: Stdio::Capture(Arc::clone(&out)),
        clock: ClockKind::Test,
        ..RuntimeOptions::default()
    };
    opts.heap.gc_stress = stress;
    opts.heap.verify_after_gc = stress != 0;
    let status = std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            let mut rt = Runtime::new(opts).expect("a runtime");
            if with_flows {
                install(&mut rt);
            }
            rt.isolate()
                .with_cx(|cx| {
                    cx.set_human_fast_paths(fast);
                    Ok(())
                })
                .unwrap_or_else(|e| panic!("uncaught: {}", e.message));
            rt.run_main()
        })
        .unwrap()
        .join()
        .expect("no panic");
    let text = String::from_utf8_lossy(&out.lock().unwrap_or_else(PoisonError::into_inner)).into();
    assert_eq!(status, 0, "{text}");
    text
}

/// Texts of errors that ep9 gives in another form than node (`node`, `ep9`), older than this file: V8 names
/// the variable of the loop, which a flow has not; the others are those of the bytecode.
const VALUE_FOR_NAME: (&str, &str) = ("list is not async", "7 is not async");
const IN_JS: [(&str, &str); 3] = [
    VALUE_FOR_NAME,
    (
        "Cannot read properties of undefined (reading 'Symbol(Symbol.asyncIterator)')",
        "undefined is not async iterable",
    ),
    ("result abc", "result \"abc\""),
];

/// The first line that differs, with the ones before it.
fn assert_lines(got: &str, want: &str, older: &[(&str, &str)], what: &str) {
    let want = older.iter().fold(want.to_owned(), |all, (node, ep9)| {
        assert!(all.contains(node), "{node}");
        all.replace(node, ep9)
    });
    let (got, want): (Vec<_>, Vec<_>) = (got.lines().collect(), want.lines().collect());
    let n = got.iter().zip(&want).take_while(|(a, b)| a == b).count();
    if n < got.len().max(want.len()) {
        let from = got[..n].iter().rposition(|l| l.starts_with("---"));
        let from = from.unwrap_or(0);
        panic!(
            "{what}, line {}:\n{}\n  here: {:?}\n  node: {:?}",
            n + 1,
            got[from..n].join("\n"),
            got.get(n),
            want.get(n)
        );
    }
}

#[test]
fn the_flows_run_in_the_jobs_of_an_async_function() {
    assert_lines(&run(PROGRAM, false, 0), LINES, &IN_JS, "in JS");
    assert_lines(&run(PROGRAM, true, 0), LINES, &[VALUE_FOR_NAME], "as flows");
}

/// The steps of the spec behind each fast path (`Cx::awaited_now`, `Cx::iterator_result_value`) give the
/// same lines.
#[test]
fn the_flows_run_the_same_with_no_fast_path() {
    let text = run_with(PROGRAM, true, 0, false);
    assert_lines(&text, LINES, &[VALUE_FOR_NAME], "as flows");
}

/// H40 rule 12: a build with debug assertions finds a borrow that lives across a call into JS, also of a getter
/// that ran before (`call::run_accessor` of the VM is its short way). (T1 code: `ep9_tier` `tests/t1_direct.rs`.)
#[test]
#[cfg(debug_assertions)]
fn a_borrow_across_a_call_into_js_panics() {
    host!(hold(cx, _this, a) {
        let shared = crate::state::current().expect("a runtime");
        let _held = shared.late_main.borrow();
        if a.get(1).is_undefined() {
            return cx.call(a.get(0), Local::undefined(), &[]);
        }
        let o = a.get(1).as_object().expect("an object");
        cx.get(o, "x")
    });
    let find = |code: &str| {
        let opts = RuntimeOptions {
            entry: Entry::Eval {
                code: code.to_owned(),
                kind: EntryKind::Auto,
            },
            ..RuntimeOptions::default()
        };
        std::panic::catch_unwind(|| {
            let mut rt = Runtime::new(opts).expect("a runtime");
            rt.isolate().register_host_function("hold", 1, hold);
            rt.run_main()
        })
    };
    let found = std::thread::spawn(move || {
        assert_eq!(find("hold(Math.abs)").expect("no bytecode, no panic"), 0);
        let data =
            "let n = 0; const o = { get x() { return n++; } }; for (let i = 0; i < 100; i++) o.x;";
        assert_eq!(find("hold(0, { x: 1 })").expect("a data property"), 0);
        [
            find("hold(() => 1)").expect_err("a call"),
            find("hold(0, { get x() { return 1; } })").expect_err("a getter"),
            find(&format!("{data} hold(0, o)")).expect_err("a warm getter"),
        ]
    });
    for found in found.join().unwrap() {
        let text = found.downcast_ref::<String>().expect("a text");
        assert!(text.contains("H40 rule 12"), "{text}");
        assert!(text.contains("late_main"), "{text}");
    }
}

#[test]
fn the_flows_hold_under_gc_stress() {
    // (the one case with thousands of iterators needs no collection for each of them)
    let program = PROGRAM.replace("Array(3000)", "Array(30)");
    let lines = LINES.replace("many 3000", "many 30");
    assert_lines(
        &run(&program, true, 23),
        &lines,
        &[VALUE_FOR_NAME],
        "as flows",
    );
    // A few flows of each kind with a collection before each allocation.
    let program = "
        const { first, gather, walk, heads } = globalThis.hostFlows;
        const iter = async function* () { yield 1; yield { a: 2 }; };
        const tree = { name: 'a', kids: [{ name: 'b', kids: [] }] };
        const seen = [];
        first(iter(), async (x) => x.a).then((v) => console.log(v.a));
        first([1], () => { throw new Error('f'); }).catch((e) => console.log(e.message));
        gather([Promise.reject(1), iter().next().then((r) => r.value)]).then((a) => console.log(a.join()));
        walk(tree, (s) => { seen.push(s); if (s === 'b>') throw s; }).catch((e) => console.log(e, seen.join('')));
        heads([[1], iter()]).then((n) => console.log(n));
    ";
    let want = "f\n2\nno 1,ok 1\n2\nb> a>b><a\n";
    let mut got: Vec<_> = Vec::new();
    let text = run(program, true, 1);
    got.extend(text.lines());
    got.sort_unstable();
    let mut want: Vec<_> = want.lines().collect();
    want.sort_unstable();
    assert_eq!(got, want);
}

/// 200,000 loops that each close an iterator with no `return`, so with no wait between two of them, and
/// 200,000 waits, on the small stack of a thread: a flow never runs a step inside of a step.
#[test]
fn a_long_flow_needs_no_more_stack() {
    let program = "
        const { heads, gather } = globalThis.hostFlows;
        const once = { [Symbol.asyncIterator]: () => ({ next: () => ({ value: 1, done: false }) }) };
        heads(Array(200000).fill(once)).then(console.log);
        gather(Array(200000).fill(1)).then((a) => console.log(a.length));
    ";
    let text = run(program, true, 0);
    assert_eq!(text, "200000\n200000\n");
}

/// `n` steps with no job between two of them: each closes an iterator with no `return`, or waits for a promise
/// whose `constructor` throws.
struct Spin;

impl Flow for Spin {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, _at: u32, _got: Got<'s>) -> JsResult<Next<'s>> {
        // Items: the iterator and its `next`, the promise or undefined, n.
        let n = s.get(cx, 3).as_int32().expect("n");
        if n == 0 {
            return Ok(done(Local::int32(7)));
        }
        s.set(cx, 3, Local::int32(n - 1));
        let p = s.get(cx, 2);
        if p.is_undefined() {
            return s.close(cx, 0, 1);
        }
        Ok(wait(p, 1))
    }
}

/// Steps with no job between them take the interrupt budget, so a termination ends such a flow.
#[test]
fn a_termination_ends_a_flow_that_never_waits() {
    host!(refuse(cx, _this, _a) {
        Err(cx.throw_type_error("no constructor"))
    });
    /// More than the interrupt budget has units.
    const STEPS: i32 = 100_000;
    for throws in [false, true] {
        for stop in [false, true] {
            let opts = RuntimeOptions {
                entry: Entry::Eval {
                    code: String::new(),
                    kind: EntryKind::Auto,
                },
                ..RuntimeOptions::default()
            };
            let ended = std::thread::spawn(move || {
                let mut rt = Runtime::new(opts).expect("a runtime");
                let iso = rt.isolate();
                if stop {
                    let t = iso.terminate_handle();
                    iso.interrupt_handle()
                        .request(Box::new(move || t.terminate()));
                }
                iso.with_cx(|cx| {
                    let none = Local::undefined();
                    let it = cx.new_object();
                    let mut p = none;
                    if throws {
                        let all = crate::node::object_of(cx, &[("refuse", 0, refuse)], none)?;
                        let get = cx.get(all, "refuse")?;
                        let own = super::new_promise(cx);
                        let desc = PropertyDescriptor {
                            get: Some(get),
                            ..PropertyDescriptor::default()
                        };
                        cx.define_property_or_throw(own, "constructor", desc)?;
                        p = own.into();
                    }
                    let items = [it.into(), none, p, Local::int32(STEPS)];
                    let ended = start::<Spin>(cx, (none, none), &items)?;
                    Ok(cx.promise_result(ended)?.as_int32())
                })
            });
            match ended.join().expect("no panic") {
                Ok(v) => assert!(!stop && v == Some(7), "throws={throws} stop={stop}: {v:?}"),
                Err(e) => assert!(stop && e.terminated, "throws={throws} stop={stop}: {e:?}"),
            }
        }
    }
}

/// The lines of `error.stack` after a wait: the function of the flow, then the async functions that wait for
/// it, as V8 prints them for an `async` function. A flow that waits has a line with `async`.
#[test]
fn a_stack_trace_goes_through_a_flow() {
    let program = "
        const flows = globalThis.hostFlows;
        const frames = (e) => e.stack.split('\\n').slice(1, -1).map((l) => l.trim().replace(/ \\(.*\\)$/, '')).join(' | ');
        async function outer(f) { await f(); }
        async function fails() { await 0; throw new Error('x'); }
        const tell = (f) => outer(f).catch((e) => console.log(frames(e)));
        (async () => {
          await tell(() => flows.late());
          const { late } = flows;
          await tell(() => late());
          await tell(() => late(function inner() { throw new Error('x'); }));
          await tell(() => flows.first([1], fails));
          // (node's `assert.rejects` leaves its own line out in this way)
          const upTo = (f) => { const o = {}; Error.captureStackTrace(o, f); return o; };
          const { first } = flows;
          await tell(() => late(() => { throw upTo(late); }));
          await tell(() => first([1], async () => { await 0; throw upTo(first); }));
          await tell(() => first([1], async function f() { await 0; throw upTo(f); }));
          await tell(() => Promise.all([first([1], async () => { await 0; throw upTo(first); })]));
          const waits = async (f) => { await f(); };
          await tell(() => waits(async () => { await 0; throw upTo(waits); }));
          await tell(() => late(() => { throw upTo(() => 1); }));
        })();
    ";
    let text = run(program, true, 0);
    let want = [
        "at Object.late | at async outer",
        "at late | at async outer",
        "at inner | at late | at async outer",
        "at fails | at async Object.first | at async outer",
        "at async outer",
        "at async outer",
        "at async first | at async outer",
        "at async Promise.all | at async outer",
        "at async outer",
        "",
    ];
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines.len(), want.len(), "{text}");
    for (line, want) in lines.iter().zip(want) {
        assert_eq!(*line, want, "{text}");
    }
}

/// The functions of a class table with a file (`HostTable::file`): their lines name it, also for a flow that
/// waits.
fn table(t: &mut HostTable) {
    t.file("node:internal/flows");
    t.method("late", 1, late);
    t.method("first", 2, first);
}

#[test]
fn a_stack_trace_names_the_file_of_a_flow() {
    let program = "
        const { late, first } = globalThis.hostTable;
        const tell = (e) => console.log(e.stack.split('\\n').slice(1, 3).map((l) => l.trim()).join(' | '));
        async function outer(f) { await f(); }
        async function fails() { await 0; throw new Error('x'); }
        (async () => {
          await outer(() => late()).catch(tell);
          await outer(() => first([1], fails)).catch((e) => tell({ stack: e.stack.replace(/ \\(\\[eval.*\\)/, '') }));
          await outer(() => first([1], 7)).catch(tell);
        })();
    ";
    let out: Arc<Mutex<Vec<u8>>> = Arc::default();
    let opts = RuntimeOptions {
        entry: Entry::Eval {
            code: program.to_owned(),
            kind: EntryKind::Auto,
        },
        stdio: Stdio::Capture(Arc::clone(&out)),
        ..RuntimeOptions::default()
    };
    let mut rt = Runtime::new(opts).expect("a runtime");
    rt.isolate()
        .with_cx(|cx| {
            let o = cx.new_object();
            cx.define_host_members(o, table, Local::undefined())?;
            let g = cx.global();
            cx.set(g, "hostTable", o, true).map(|_| ())
        })
        .unwrap_or_else(|e| panic!("uncaught: {}", e.message));
    assert_eq!(rt.run_main(), 0);
    let text = String::from_utf8(out.lock().unwrap().clone()).unwrap();
    assert_eq!(
        text,
        "at late (node:internal/flows) | at async outer ([eval]:4:35)\n\
         at fails | at async first (node:internal/flows)\n\
         at first (node:internal/flows) | at async outer ([eval]:4:35)\n"
    );
}

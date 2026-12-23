//! The job queue, the microtask checkpoint and the Promise operations of `abi/jobs.rs`, with
//! Rust-made jobs only (ep9_vm has no front end; the JS-level job order is tested in
//! `ep9_builtins` `tests/promise.rs` and the CLI e2e programs `tests/e2e/jobs/`). Every test
//! runs under GC stress with the heap verifier too (a collection before every allocation).

use core::cell::{Cell, RefCell};

use ep9_bytecode::VerifiedUnit;

use super::{Asm, config, isolate, on_big_stack, take_output, unit};
use crate::abi::{PromiseRejectionOperation, PromiseState};
use crate::frame::UNDEFINED;
use crate::jobs::{Job, JobKind};
use crate::{
    Args, Atom, BuiltinDef, BuiltinModule, BuiltinTable, Cx, Dispatch, IntrinsicDef, IntrinsicId,
    IntrinsicValue, Isolate, IsolateConfig, JsObject, JsResult, Local, ObjectProps, PropAttrs,
    PropDef, PropKey, PropertyDescriptor, WellKnownSymbol,
};

/// Runs `f` with a fresh isolate (with `print`, `queue` and `nested`) under every dispatch,
/// with and without GC stress; the heap must verify after each.
fn each(f: fn(&mut Isolate, &str)) {
    for &d in Dispatch::ALL {
        for stress in [false, true] {
            on_big_stack(move || {
                let mut iso = isolate(config(d, stress));
                iso.register_host_function("queue", 1, queue);
                iso.register_host_function("nested", 1, nested);
                take_output();
                f(&mut iso, &format!("{} stress={stress}", d.name()));
                iso.collect_garbage();
                iso.verify_heap().unwrap();
            });
        }
    }
}

/// `queue(x)`: a job that prints `x`.
fn queue<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let print = cx.global_binding("print")?.expect("print");
    cx.enqueue_job(print, args.get(0))?;
    Ok(Local::undefined())
}

/// `nested(x)`: prints `x`, then queues a job that prints `x + "+"`.
fn nested<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let text = cx.to_rust_string(args.get(0))?;
    let print = cx.global_binding("print")?.expect("print");
    cx.call(print, Local::undefined(), &[args.get(0)])?;
    let next = cx.new_string(&format!("{text}+"))?;
    cx.enqueue_job(print, next)?;
    Ok(Local::undefined())
}

/// Queues `print(name)` for each name: fresh strings, so only the queue keeps them alive.
fn queue_prints(cx: &mut Cx<'_>, names: &[&str]) -> JsResult<()> {
    let print = cx.global_binding("print")?.expect("print");
    for n in names {
        let s = cx.new_string(n)?;
        cx.enqueue_job(print, s)?;
    }
    Ok(())
}

/// Jobs run in the order they were queued, after the jobs queued before them; a job that
/// queues a job puts it at the end. The queued strings are only reachable through the queue
/// while the collections run.
#[test]
fn jobs_run_in_fifo_order_and_survive_collections() {
    each(|iso, label| {
        iso.with_cx(|cx| {
            queue_prints(cx, &["a", "b"])?;
            let nested = cx.global_binding("nested")?.expect("nested");
            let c = cx.new_string("c")?;
            cx.enqueue_job(nested, c)?;
            queue_prints(cx, &["d"])?;
            cx.collect_garbage();
            Ok(())
        })
        .unwrap();
        assert!(
            take_output().is_empty(),
            "{label}: nothing runs before the checkpoint"
        );
        iso.perform_microtask_checkpoint().unwrap();
        assert_eq!(take_output(), ["a", "b", "c", "d", "c+"], "{label}");
        // An empty queue: nothing to do.
        iso.perform_microtask_checkpoint().unwrap();
        assert!(take_output().is_empty(), "{label}");
    });
}

/// `queue("job"); print("script")` as a script.
fn queue_then_print() -> VerifiedUnit {
    let mut s = Asm::script(0);
    let (f, a0) = (s.f, s.a.get(0));
    s.lda_str("job");
    s.b.star(a0);
    s.lda_global("queue");
    s.b.star(f);
    s.b.call_undefined_receiver1(f, a0, s.call);
    s.lda_str("script");
    s.print_acc();
    s.b.lda_smi(7).return_();
    unit("", vec![s.finish()])
}

/// `Isolate::with_cx_checkpoint` runs a checkpoint after its scope, for a run and for a
/// call: the job runs after the script's own output and before the call returns; the
/// result that the scope copied out comes back. `with_cx` runs no checkpoint.
#[test]
fn with_cx_checkpoint_drains_the_queue_after_a_run_and_a_call() {
    each(|iso, label| {
        let v = iso
            .with_cx_checkpoint(|cx| {
                cx.run_script(queue_then_print(), "q.js")
                    .map(|v| cx.display(v))
            })
            .unwrap();
        assert_eq!(v, "7", "{label}");
        assert_eq!(take_output(), ["script", "job"], "{label}");
        let s = iso
            .with_cx(|cx| Ok(cx.display(Local::undefined())))
            .unwrap();
        assert_eq!(s, "undefined");
        let call = |cx: &mut Cx<'_>| {
            let q = cx.global_binding("queue")?.expect("queue");
            cx.call(q, Local::undefined(), &[Local::number(5.0)])
                .map(|_| ())
        };
        iso.with_cx(call).unwrap();
        assert!(take_output().is_empty(), "{label}: with_cx runs no job");
        iso.perform_microtask_checkpoint().unwrap();
        assert_eq!(take_output(), ["5"], "{label}");
        iso.with_cx_checkpoint(call).unwrap();
        assert_eq!(take_output(), ["5"], "{label}");
    });
}

/// A script that throws still drains (the error wins); a job that throws stops the
/// checkpoint with its error, and the jobs behind it stay queued for the next one.
#[test]
fn a_throwing_job_stops_the_checkpoint_and_the_rest_stays_queued() {
    each(|iso, label| {
        iso.with_cx(|cx| {
            queue_prints(cx, &["a"])?;
            // `enqueue_job` of a non-callable is a TypeError; a callable that throws:
            let bad = cx.new_object();
            assert!(cx.enqueue_job(bad, Local::undefined()).is_err());
            let _ = cx.catch_exception(crate::Throw)?;
            let thrower = cx.global_binding("queue")?.expect("queue");
            // `queue` with `this` undefined works; make a job that calls a non-function by
            // queueing `nested` with an argument whose ToString throws: a symbol.
            let nested = cx.global_binding("nested")?.expect("nested");
            let sym = cx.new_symbol(Local::undefined())?;
            cx.enqueue_job(nested, sym)?;
            let _ = thrower;
            queue_prints(cx, &["after"])?;
            Ok(())
        })
        .unwrap();
        let e = iso.perform_microtask_checkpoint().unwrap_err();
        assert!(e.message.starts_with("TypeError"), "{label}: {}", e.message);
        assert_eq!(take_output(), ["a"], "{label}");
        iso.perform_microtask_checkpoint().unwrap();
        assert_eq!(take_output(), ["after"], "{label}");
    });
}

/// A checkpoint from a host function (JS on the stack) throws and runs nothing.
#[test]
fn a_checkpoint_inside_a_host_call_throws() {
    fn inner<'s>(
        cx: &mut Cx<'s>,
        _this: Local<'s>,
        _args: Args<'s>,
        _nt: Local<'s>,
    ) -> JsResult<Local<'s>> {
        cx.perform_microtask_checkpoint()?;
        Ok(Local::undefined())
    }
    let mut iso = isolate(IsolateConfig::default());
    iso.register_host_function("inner", 0, inner);
    let e = iso
        .with_cx_checkpoint(|cx| {
            let f = cx.global_binding("inner")?.expect("inner");
            cx.call(f, Local::undefined(), &[]).map(|_| ())
        })
        .unwrap_err();
    assert!(e.message.contains("empty JS stack"), "{}", e.message);
}

/// `again()`: queues itself again: a job loop with no end.
fn again<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    cx.enqueue_job(args.callee(), Local::undefined())?;
    Ok(Local::undefined())
}

/// Each job takes one interrupt budget unit and polls: a TerminateHandle stops a job loop
/// (which runs no bytecode, so no other poll would see it) and the queue is dropped; an
/// interrupt callback runs during a drain.
#[test]
fn termination_stops_a_job_loop_and_clears_the_queue() {
    let mut iso = isolate(IsolateConfig::default());
    iso.register_host_function("again", 0, again);
    let ran = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let r2 = std::sync::Arc::clone(&ran);
    iso.interrupt_handle().request(Box::new(move || {
        r2.store(true, std::sync::atomic::Ordering::SeqCst)
    }));
    let t = iso.terminate_handle();
    // Terminate from the interrupt callback, so the loop must reach a poll to stop.
    iso.interrupt_handle()
        .request(Box::new(move || t.terminate()));
    iso.with_cx(|cx| {
        let f = cx.global_binding("again")?.expect("again");
        cx.enqueue_job(f, Local::undefined())
    })
    .unwrap();
    let e = iso.perform_microtask_checkpoint().unwrap_err();
    assert!(e.terminated);
    assert!(ran.load(std::sync::atomic::Ordering::SeqCst));
    assert_eq!(iso.rt.jobs.queue_head(), UNDEFINED, "the queue is dropped");
    // The isolate works on.
    iso.perform_microtask_checkpoint().unwrap();
}

thread_local! {
    static TRACKED: RefCell<Vec<(String, PromiseRejectionOperation)>> =
        const { RefCell::new(Vec::new()) };
    static HANDLED: Cell<u32> = const { Cell::new(0) };
}

fn tracker<'s>(cx: &mut Cx<'s>, p: Local<'s, JsObject>, op: PromiseRejectionOperation) {
    let r = cx.promise_result(p).unwrap();
    let text = cx.to_rust_string(r).unwrap();
    TRACKED.with(|t| t.borrow_mut().push((text, op)));
}

fn count_handled<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let text = cx.to_rust_string(args.get(0))?;
    crate::tests::print(cx, Local::undefined(), args, Local::undefined())?;
    let _ = text;
    HANDLED.with(|h| h.set(h.get() + 1));
    Ok(Local::undefined())
}

/// The Promise operations without a builtin table (a null-prototype promise): resolve with a
/// value runs the fulfill handler in a job; the resolving functions are "already resolved"
/// after the first call; a reject with no handler reaches the tracker hook ("reject") and the
/// unhandled list; a later handler gives "handle" and leaves the list.
#[test]
fn promise_operations_fulfil_reject_and_track() {
    for stress in [false, true] {
        on_big_stack(move || {
            TRACKED.with(|t| t.borrow_mut().clear());
            let mut iso = isolate(IsolateConfig {
                promise_rejection_tracker: Some(tracker),
                ..config(Dispatch::DEFAULT, stress)
            });
            iso.register_host_function("handled", 1, count_handled);
            take_output();
            iso.with_cx(|cx| {
                let print = cx.global_binding("print")?.expect("print");
                let p = cx.new_promise(Local::null());
                let (res, rej) = cx.create_resolving_functions(p);
                assert_eq!(cx.promise_state(p)?, PromiseState::Pending);
                cx.perform_promise_then(p, print, Local::undefined(), None);
                let v = cx.new_string("one")?;
                cx.call(res, Local::undefined(), &[v.into()])?;
                let w = cx.new_string("two")?;
                cx.call(res, Local::undefined(), &[w.into()])?;
                cx.call(rej, Local::undefined(), &[w.into()])?;
                assert_eq!(cx.promise_state(p)?, PromiseState::Fulfilled);
                // A rejected promise with no handler.
                let q = cx.new_promise(Local::null());
                let why = cx.new_string("why")?;
                cx.reject_promise(q, why);
                assert!(!cx.promise_is_handled(q)?);
                let g = cx.global();
                let key = cx.key("q");
                cx.set(g, key, q, true)?;
                cx.collect_garbage();
                Ok(())
            })
            .unwrap();
            iso.perform_microtask_checkpoint().unwrap();
            assert_eq!(take_output(), ["one"]);
            let tracked = TRACKED.with(|t| t.borrow().clone());
            assert_eq!(
                tracked,
                [("why".to_string(), PromiseRejectionOperation::Reject)]
            );
            let unhandled = iso.take_unhandled_rejections();
            assert_eq!(unhandled.len(), 1);
            assert_eq!(unhandled[0].message, "why");
            assert!(iso.take_unhandled_rejections().is_empty(), "taken");
            // A handler on the rejected promise: "handle", and the reject handler runs.
            iso.with_cx(|cx| {
                let q = cx.global_binding("q")?.expect("q").as_object().expect("q");
                let h = cx.global_binding("handled")?.expect("handled");
                cx.perform_promise_then(q, Local::undefined(), h, None);
                Ok(())
            })
            .unwrap();
            iso.perform_microtask_checkpoint().unwrap();
            assert_eq!(take_output(), ["why"]);
            let tracked = TRACKED.with(|t| t.borrow().clone());
            assert_eq!(tracked.len(), 2);
            assert_eq!(tracked[1].1, PromiseRejectionOperation::Handle);
            iso.collect_garbage();
            iso.verify_heap().unwrap();
        });
    }
}

/// A rejected promise that gets a handler in a later job of the same checkpoint is not
/// unhandled when the checkpoint ends (the list drops it), as node reports none.
#[test]
fn a_rejection_handled_in_the_same_checkpoint_is_not_reported() {
    fn late<'s>(
        cx: &mut Cx<'s>,
        _this: Local<'s>,
        args: Args<'s>,
        _nt: Local<'s>,
    ) -> JsResult<Local<'s>> {
        let q = args.get(0).as_object().expect("a promise");
        let print = cx.global_binding("print")?.expect("print");
        cx.perform_promise_then(q, Local::undefined(), print, None);
        Ok(Local::undefined())
    }
    let mut iso = isolate(config(Dispatch::DEFAULT, true));
    iso.register_host_function("late", 1, late);
    take_output();
    iso.with_cx(|cx| {
        let q = cx.new_promise(Local::null());
        let r = cx.new_string("r")?;
        cx.reject_promise(q, r);
        let late = cx.global_binding("late")?.expect("late");
        cx.enqueue_job(late, q)
    })
    .unwrap();
    iso.perform_microtask_checkpoint().unwrap();
    assert_eq!(take_output(), ["r"]);
    assert!(iso.take_unhandled_rejections().is_empty());
}

/// `thenable(resolve, reject)`: a `then` that resolves with "via-then".
fn thenable_then<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let v = cx.new_string("via-then")?;
    cx.call(args.get(0), Local::undefined(), &[v.into()])?;
    Ok(Local::undefined())
}

/// Resolving with a thenable queues NewPromiseResolveThenableJob: the `then` runs in a job,
/// not during the resolve, and the handler of the promise runs in a later job. Resolving a
/// promise with itself rejects it with a TypeError. A built-in closure has name "" and no
/// `prototype`, and is not a constructor.
#[test]
fn thenables_resolve_in_a_job_and_closures_look_like_builtins() {
    for stress in [false, true] {
        on_big_stack(move || {
            let mut iso = isolate(config(Dispatch::DEFAULT, stress));
            iso.register_host_function("then_impl", 2, thenable_then);
            take_output();
            iso.with_cx(|cx| {
                let print = cx.global_binding("print")?.expect("print");
                let then = cx.global_binding("then_impl")?.expect("then_impl");
                let t = cx.new_object();
                cx.set(t, "then", then, true)?;
                let p = cx.new_promise(Local::null());
                let (res, _) = cx.create_resolving_functions(p);
                cx.call(res, Local::undefined(), &[t.into()])?;
                assert_eq!(
                    cx.promise_state(p)?,
                    PromiseState::Pending,
                    "then runs in a job"
                );
                cx.perform_promise_then(p, print, Local::undefined(), None);
                // Self-resolution.
                let s = cx.new_promise(Local::null());
                let (sres, _) = cx.create_resolving_functions(s);
                cx.call(sres, Local::undefined(), &[s.into()])?;
                assert_eq!(cx.promise_state(s)?, PromiseState::Rejected);
                let e = cx.promise_result(s)?;
                let text = cx.to_rust_string(e)?;
                assert!(text.starts_with("TypeError"), "{text}");
                cx.perform_promise_then(s, Local::undefined(), print, None);
                // The closures.
                assert!(!cx.is_constructor(res));
                assert!(!cx.has_own_property(res, "prototype")?);
                let name = cx.get(res, "name")?;
                assert_eq!(cx.display(name), "");
                let len = cx.get(res, "length")?;
                assert_eq!(cx.display(len), "1");
                assert!(cx.closure_data(print).is_undefined());
                Ok(())
            })
            .unwrap();
            iso.perform_microtask_checkpoint().unwrap();
            let out = take_output();
            assert_eq!(out.len(), 2);
            assert!(out[0].starts_with("TypeError"), "{out:?}");
            assert_eq!(out[1], "via-then");
        });
    }
}

// ---- the negative control of the job roots (plan rule 8; M7-P3 JOBS-NEGCTL) ---------------

/// Bytes of zeros between the test's frame and the frames that make the job records.
const DEEP: usize = 64 << 10;

/// Overwrites 256 KiB of stack below the caller.
#[inline(never)]
fn scrub_stack() {
    let mut words = [0usize; 1 << 15];
    std::hint::black_box(&mut words);
}

/// Runs `made` with [`DEEP`] bytes of zeros between its frames and the caller's.
#[inline(never)]
pub(super) fn below_a_pad<R>(made: impl FnOnce() -> R) -> R {
    let mut pad = [0u8; DEEP];
    std::hint::black_box(&mut pad);
    let r = made();
    std::hint::black_box(&mut pad);
    r
}

/// Queues 3 calls of `print`, each with a new text that only the job holds, below a pad: a weak
/// handle on the text of each job, in queue order.
#[inline(never)]
fn queued_job_arguments(iso: &mut Isolate) -> [ep9_heap::WeakHandle; 3] {
    below_a_pad(|| {
        iso.with_cx(|cx| {
            let print = cx.global_binding("print")?.expect("print");
            ["a", "b", "c"].iter().try_for_each(|n| {
                // No atom: only the queue holds the text.
                let text = cx.new_string(&format!("{n}{}", "-".repeat(40)))?;
                cx.enqueue_job(print, text)
            })
        })
        .unwrap();
        let jobs = iso.rt.jobs.queued();
        assert_eq!(jobs.len(), 3, "the queue holds the 3 jobs");
        [0, 1, 2].map(|i| {
            assert_eq!(jobs[i].kind, JobKind::Callback);
            iso.rt.heap.new_weak(crate::runtime::val(jobs[i].b))
        })
    })
}

/// True for each cell of `cells` that is alive. Read below a pad. A weak handle reads the
/// handle table only (the GC clears an entry whose cell died), never a freed cell.
#[inline(never)]
fn all_alive(iso: &Isolate, cells: [ep9_heap::WeakHandle; 3]) -> [bool; 3] {
    below_a_pad(|| cells.map(|h| std::hint::black_box(iso.rt.heap.weak(h)).is_some()))
}

/// A full collection after a stack scrub (rule 35: the scrub runs in the test's own frame,
/// before and after). Inlined, so the zeros of the first scrub also lie under the frame of
/// [`gc_now`]: an out-of-line helper's own frame is not under its own scrub, and a slot that
/// it never writes (on Win64 the home space it gives its callees) keeps what the last call at
/// that depth left there (`tests/weakref.rs` `collect`: CI run 40733504045).
#[inline(always)]
pub(super) fn collect(iso: &Isolate) {
    scrub_stack();
    gc_now(iso);
    scrub_stack();
}

/// A full collection, out of line, so that its frames lie on the zeros of the caller's scrub.
#[inline(never)]
fn gc_now(iso: &Isolate) {
    iso.rt.heap.collect();
}

/// Sets `NEGATIVE_CONTROL_UNTRACED_QUEUE` while it lives. Its drop (on a panic too) first
/// empties the queue, whose jobs may then name freed cells, and then turns the flag
/// off, so no later collection or job reads those cells.
struct UntracedQueue<'a>(&'a Isolate);

impl<'a> UntracedQueue<'a> {
    fn on(iso: &'a Isolate) -> Self {
        crate::jobs::NEGATIVE_CONTROL_UNTRACED_QUEUE.with(|f| f.set(true));
        UntracedQueue(iso)
    }
}

impl Drop for UntracedQueue<'_> {
    fn drop(&mut self) {
        self.0.rt.jobs.clear_queue();
        crate::jobs::NEGATIVE_CONTROL_UNTRACED_QUEUE.with(|f| f.set(false));
    }
}

/// Negative control for the GC rule (plan rule 8): with the job roots untraced, a full
/// collection frees what only the queued jobs hold; with them traced, the same cells live and
/// the jobs run in order under GC stress. Weak handles on the cells show which (the
/// pattern of `tests/weakref.rs`): the untraced half never runs a job or reads a freed cell.
/// It reads both states in one isolate: the cells live after a collection with the flag
/// off, and die at the next collection with the flag on, so the flag is the only difference.
/// The untraced half empties the queue before the flag goes off (`UntracedQueue`).
///
/// The old form ran the checkpoint on freed job records (M7-P3 JOBS-NEGCTL, probe run
/// 42503259470, windows-x64 release): `print` ran without end, and the output buffer's 24 GiB
/// allocation aborted the test binary. It runs in S0 and in S1.
#[test]
fn untraced_job_roots_die_at_a_full_collection() {
    for generational in [false, true] {
        on_big_stack(move || {
            let mut c = config(Dispatch::DEFAULT, true);
            c.heap.generational = generational;
            let mut iso = isolate(c);
            take_output();
            let jobs = queued_job_arguments(&mut iso);
            collect(&iso);
            assert_eq!(
                all_alive(&iso, jobs),
                [true; 3],
                "traced: the queue keeps its jobs (generational={generational})"
            );
            iso.perform_microtask_checkpoint().unwrap();
            let texts = ["a", "b", "c"].map(|n| format!("{n}{}", "-".repeat(40)));
            assert_eq!(take_output(), texts, "generational={generational}");
            iso.collect_garbage();
            iso.verify_heap().unwrap();
        });
        on_big_stack(move || {
            let mut c = config(Dispatch::DEFAULT, true);
            c.heap.generational = generational;
            let mut iso = isolate(c);
            take_output();
            let jobs = queued_job_arguments(&mut iso);
            collect(&iso);
            assert_eq!(
                all_alive(&iso, jobs),
                [true; 3],
                "traced first: the cells live (generational={generational})"
            );
            let live = {
                let _untraced = UntracedQueue::on(&iso);
                collect(&iso);
                all_alive(&iso, jobs)
            };
            assert_eq!(
                live, [false; 3],
                "untraced: the cells must die (generational={generational})"
            );
            assert!(take_output().is_empty(), "no job ran");
            iso.collect_garbage();
            iso.verify_heap().unwrap();
        });
    }
}

/// Resolves a promise with a plain object below a pad: the Get of its `then` fills the key cell
/// (`JobState::then_key`). Gives a weak handle on that atom.
#[inline(never)]
fn then_atom_of_a_resolve(iso: &mut Isolate) -> ep9_heap::WeakHandle {
    below_a_pad(|| {
        assert_eq!(iso.rt.jobs.then_key(), UNDEFINED, "empty before its use");
        iso.with_cx(|cx| {
            let p = cx.new_promise(Local::null());
            let (res, _) = cx.create_resolving_functions(p);
            let o = cx.new_object();
            cx.call(res, Local::undefined(), &[o.into()])?;
            assert_eq!(cx.promise_state(p)?, PromiseState::Fulfilled);
            Ok(())
        })
        .unwrap();
        let key = iso.rt.jobs.then_key();
        assert_ne!(key, UNDEFINED, "the resolve filled the cell");
        iso.rt.heap.new_weak(crate::runtime::val(key))
    })
}

/// True if the cell of `h` is alive. Read below a pad, from the handle table only.
#[inline(never)]
pub(super) fn cell_alive(iso: &Isolate, h: ep9_heap::WeakHandle) -> bool {
    below_a_pad(|| std::hint::black_box(iso.rt.heap.weak(h)).is_some())
}

/// The cached atom `then` (`JobState::then_key`) is a root: the atom table is weak, and in this
/// isolate (no Promise table) nothing else holds the atom after the resolve that interned it.
/// It lives over a full collection, and a later resolve with a thenable finds the `then` of
/// that object and calls it. Negative control (plan rule 8): with the cell emptied, the next
/// collection frees the atom, so the trace of the cell is all that keeps it. No freed cell is
/// read. It runs in S0 and in S1.
#[test]
fn the_cached_then_atom_is_a_root_of_the_job_state() {
    fn new_isolate(generational: bool, stress: bool) -> Isolate {
        let mut c = config(Dispatch::DEFAULT, stress);
        c.heap.generational = generational;
        let mut iso = isolate(c);
        iso.register_host_function("then_impl", 2, thenable_then);
        take_output();
        iso
    }
    for (generational, stress) in [(false, false), (false, true), (true, false), (true, true)] {
        let label = format!("generational={generational} stress={stress}");
        let traced = label.clone();
        on_big_stack(move || {
            let mut iso = new_isolate(generational, stress);
            let atom = then_atom_of_a_resolve(&mut iso);
            collect(&iso);
            assert!(cell_alive(&iso, atom), "the cell keeps its atom ({traced})");
            iso.with_cx(|cx| {
                let print = cx.global_binding("print")?.expect("print");
                let then = cx.global_binding("then_impl")?.expect("then_impl");
                let t = cx.new_object();
                cx.set(t, "then", then, true)?;
                let p = cx.new_promise(Local::null());
                let (res, _) = cx.create_resolving_functions(p);
                cx.call(res, Local::undefined(), &[t.into()])?;
                assert_eq!(
                    cx.promise_state(p)?,
                    PromiseState::Pending,
                    "the then of the object runs in a job ({traced})"
                );
                cx.perform_promise_then(p, print, Local::undefined(), None);
                Ok(())
            })
            .unwrap();
            iso.perform_microtask_checkpoint().unwrap();
            assert_eq!(take_output(), ["via-then"], "{traced}");
            iso.collect_garbage();
            iso.verify_heap().unwrap();
        });
        on_big_stack(move || {
            let mut iso = new_isolate(generational, stress);
            let atom = then_atom_of_a_resolve(&mut iso);
            collect(&iso);
            assert!(cell_alive(&iso, atom), "in the cell: alive ({label})");
            iso.rt.jobs.set_then_key(UNDEFINED);
            collect(&iso);
            assert!(
                !cell_alive(&iso, atom),
                "out of the cell: the atom must die ({label})"
            );
            iso.collect_garbage();
            iso.verify_heap().unwrap();
        });
    }
}

// ---- M2-P4-RF1: termination drops the queue (Q1, Q2); "handle" unlinks (Q3) -------------

thread_local! {
    /// The handle that `doomed` and `spin` use (each test sets it).
    static TERM: RefCell<Option<crate::TerminateHandle>> = const { RefCell::new(None) };
}

/// Terminates the isolate from inside a host call: sets the TERMINATE bit, then polls until
/// a poll sees it (within one interrupt budget). Gives the terminated `Err`.
fn terminate_here<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
    TERM.with(|t| t.borrow().as_ref().expect("TERM set").terminate());
    loop {
        cx.poll_interrupt()?;
    }
}

/// `doomed(x)`: queues a job that prints `x`, then terminates the run.
fn doomed<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let print = cx.global_binding("print")?.expect("print");
    cx.enqueue_job(print, args.get(0))?;
    terminate_here(cx)
}

/// `spin()`: terminates the run (a job that never ends).
fn spin<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    terminate_here(cx)
}

/// `name(arg); print("not reached")` as a script.
fn call_global_then_print(name: &str, arg: &str) -> VerifiedUnit {
    let mut s = Asm::script(0);
    let (f, a0) = (s.f, s.a.get(0));
    s.lda_str(arg);
    s.b.star(a0);
    s.lda_global(name);
    s.b.star(f);
    s.b.call_undefined_receiver1(f, a0, s.call);
    s.lda_str("not reached");
    s.print_acc();
    s.b.return_();
    unit("", vec![s.finish()])
}

/// `print("next"); return 1` as a script.
fn print_next() -> VerifiedUnit {
    let mut s = Asm::script(0);
    s.lda_str("next");
    s.print_acc();
    s.b.lda_smi(1).return_();
    unit("", vec![s.finish()])
}

/// A fresh isolate with `doomed`, `spin`, `queue_call` and `fail`, and `TERM` set to its
/// handle.
fn doomed_isolate(stress: bool) -> Isolate {
    let mut iso = isolate(config(Dispatch::DEFAULT, stress));
    iso.register_host_function("doomed", 1, doomed);
    iso.register_host_function("spin", 0, spin);
    iso.register_host_function("queue_call", 1, queue_call);
    iso.register_host_function("fail", 0, fail);
    TERM.with(|t| *t.borrow_mut() = Some(iso.terminate_handle()));
    take_output();
    iso
}

/// Q1: a run that is itself terminated (`Cx::run_script`, then `Cx::call`, each in
/// `Isolate::with_cx_checkpoint`) drops the jobs it queued: the queue is empty right after
/// the terminated return, and the next run of the same isolate does not run them.
#[test]
fn a_terminated_run_or_call_drops_its_queued_jobs() {
    for stress in [false, true] {
        on_big_stack(move || {
            let mut iso = doomed_isolate(stress);
            let e = iso
                .with_cx_checkpoint(|cx| {
                    let u = call_global_then_print("doomed", "abandoned");
                    cx.run_script(u, "a.js").map(|_| ())
                })
                .unwrap_err();
            assert!(e.terminated, "{e:?}");
            assert_eq!(
                iso.rt.jobs.queue_head(),
                UNDEFINED,
                "run_script: queue dropped"
            );
            assert_eq!(iso.rt.jobs.queue_len(), 0);
            let v = iso
                .with_cx_checkpoint(|cx| cx.run_script(print_next(), "b.js").map(|v| cx.display(v)))
                .unwrap();
            assert_eq!(v, "1");
            assert_eq!(take_output(), ["next"], "the abandoned job never runs");

            let e = iso
                .with_cx_checkpoint(|cx| {
                    let f = cx.global_binding("doomed")?.expect("doomed");
                    cx.call(f, Local::undefined(), &[Local::number(5.0)])
                        .map(|_| ())
                })
                .unwrap_err();

            assert!(e.terminated, "{e:?}");
            assert_eq!(iso.rt.jobs.queue_head(), UNDEFINED, "call: queue dropped");
            iso.perform_microtask_checkpoint().unwrap();
            iso.with_cx_checkpoint(|cx| cx.run_script(print_next(), "c.js").map(|_| ()))
                .unwrap();
            assert_eq!(take_output(), ["next"], "the abandoned job never runs");
            iso.collect_garbage();
            iso.verify_heap().unwrap();
        });
    }
}

/// A job that is terminated drops the rest of the queue before the checkpoint returns.
#[test]
fn a_terminated_job_drops_the_queue_at_once() {
    for stress in [false, true] {
        on_big_stack(move || {
            let mut iso = doomed_isolate(stress);
            let e = iso
                .with_cx(|cx| {
                    let f = cx.global_binding("doomed")?.expect("doomed");
                    for x in 0..3 {
                        cx.enqueue_job(f, Local::int32(x))?;
                    }
                    let r = cx.perform_microtask_checkpoint();
                    assert_eq!(cx.inner().rt().jobs.queue_len(), 0, "stress={stress}");
                    r
                })
                .unwrap_err();
            assert!(e.terminated, "{e:?}");
            assert!(take_output().is_empty(), "no job ran after it");
        });
    }
}

/// `queue_call(f)`: queues a job that calls `f` with no argument.
fn queue_call<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    cx.enqueue_job(args.get(0), Local::undefined())?;
    Ok(Local::undefined())
}

/// `fail()`: throws a TypeError (an ordinary job error).
fn fail<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Err(cx.throw_type_error("job error"))
}

/// `queue_call(name); throw "script error"` as a script.
fn queue_then_throw(name: &str) -> VerifiedUnit {
    let mut s = Asm::script(0);
    let (f, a0) = (s.f, s.a.get(0));
    s.lda_global(name);
    s.b.star(a0);
    s.lda_global("queue_call");
    s.b.star(f);
    s.b.call_undefined_receiver1(f, a0, s.call);
    s.lda_str("script error");
    s.b.throw();
    unit("", vec![s.finish()])
}

/// Q2: after a script error the checkpoint still runs; a termination in one of its jobs is
/// the result (`terminated`), while an ordinary job error leaves the script's error.
#[test]
fn a_termination_in_a_job_after_a_script_error_is_reported() {
    for stress in [false, true] {
        on_big_stack(move || {
            let mut iso = doomed_isolate(stress);
            let e = iso
                .with_cx_checkpoint(|cx| {
                    cx.run_script(queue_then_throw("spin"), "a.js").map(|_| ())
                })
                .unwrap_err();
            assert!(e.terminated, "the termination wins: {e:?}");
            assert_eq!(iso.rt.jobs.queue_head(), UNDEFINED);
            // An ordinary job error: the script's error wins.
            let e = iso.with_cx_checkpoint(|cx| {
                cx.run_script(queue_then_throw("fail"), "b.js").map(|_| ())
            });
            let e = e.unwrap_err();
            assert!(!e.terminated);
            assert_eq!(e.message, "script error");
            iso.with_cx_checkpoint(|cx| cx.run_script(print_next(), "c.js").map(|_| ()))
                .unwrap();
            assert_eq!(take_output(), ["next"]);
        });
    }
}

/// After a scope that returns `Ok`, a job that throws makes the result of
/// `Isolate::with_cx_checkpoint` its error, and the jobs behind it stay queued.
#[test]
fn a_job_error_after_an_ok_scope_is_the_result() {
    for stress in [false, true] {
        on_big_stack(move || {
            let mut iso = doomed_isolate(stress);
            let e = iso
                .with_cx_checkpoint(|cx| {
                    let fail = cx.global_binding("fail")?.expect("fail");
                    cx.enqueue_job(fail, Local::undefined())?;
                    queue_prints(cx, &["behind"])?;
                    Ok(7)
                })
                .unwrap_err();
            assert!(!e.terminated);
            assert_eq!(e.message, "TypeError: job error");
            assert!(take_output().is_empty());
            iso.perform_microtask_checkpoint().unwrap();
            assert_eq!(take_output(), ["behind"]);
            iso.collect_garbage();
            iso.verify_heap().unwrap();
        });
    }
}

/// The number of entries in the rejected list.
fn rejected_len(rt: &crate::runtime::Runtime) -> usize {
    let mut n = 0;
    let mut e = rt.jobs.rejected_head();
    while e != UNDEFINED {
        n += 1;
        e = crate::object::slot_get(e, crate::jobs::rejected::NEXT);
    }
    n
}

/// Q3: "handle" unlinks the promise's entry at once (before any checkpoint), from the head,
/// the middle and the tail; the rest keep their order. A handler after
/// `take_unhandled_rejections` took the entry finds none.
#[test]
fn a_handler_unlinks_the_rejection_at_once() {
    for stress in [false, true] {
        on_big_stack(move || {
            let mut iso = isolate(config(Dispatch::DEFAULT, stress));
            take_output();
            iso.with_cx(|cx| {
                let g = cx.global();
                for name in ["a", "b", "c", "d"] {
                    let p = cx.new_promise(Local::null());
                    let why = cx.new_string(name)?;
                    cx.reject_promise(p, why);
                    let key = cx.key(name);
                    cx.set(g, key, p, true)?;
                }
                Ok(())
            })
            .unwrap();
            assert_eq!(rejected_len(&iso.rt), 4);
            let handle = |iso: &mut Isolate, name: &'static str| {
                iso.with_cx(move |cx| {
                    let p = cx.global_binding(name)?.expect("p").as_object().expect("p");
                    let print = cx.global_binding("print")?.expect("print");
                    cx.perform_promise_then(p, Local::undefined(), print, None);
                    Ok(())
                })
                .unwrap();
            };
            handle(&mut iso, "b");
            assert_eq!(
                rejected_len(&iso.rt),
                3,
                "middle unlinked before a checkpoint"
            );
            handle(&mut iso, "a");
            handle(&mut iso, "d");
            assert_eq!(rejected_len(&iso.rt), 1, "head and tail unlinked");
            handle(&mut iso, "c");
            assert_eq!(
                iso.rt.jobs.rejected_head(),
                UNDEFINED,
                "empty before a checkpoint"
            );
            assert_eq!(iso.rt.jobs.rejected_tail(), UNDEFINED);
            // A new rejection after the list emptied, taken, then handled.
            iso.with_cx(|cx| {
                let p = cx.new_promise(Local::null());
                let why = cx.new_string("e")?;
                cx.reject_promise(p, why);
                let g = cx.global();
                let key = cx.key("e");
                cx.set(g, key, p, true)
            })
            .unwrap();
            let un: Vec<String> = iso
                .take_unhandled_rejections()
                .into_iter()
                .map(|e| e.message)
                .collect();
            assert_eq!(un, ["e"]);
            handle(&mut iso, "e");
            assert_eq!(iso.rt.jobs.rejected_head(), UNDEFINED);
            iso.perform_microtask_checkpoint().unwrap();
            assert_eq!(take_output(), ["b", "a", "d", "c", "e"]);
            assert!(iso.take_unhandled_rejections().is_empty());
            iso.collect_garbage();
            iso.verify_heap().unwrap();
        });
    }
}

thread_local! {
    /// The longest rejected list that `chain` saw.
    static MAX_REJECTED: Cell<usize> = const { Cell::new(0) };
}

/// `ignore()`: a reject handler that does nothing.
fn ignore<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::undefined())
}

/// `chain(n)`, a job: records the rejected list's length, then (n > 0) rejects a new promise
/// with no handler, gives it a handler and queues `chain(n - 1)`: one long drain of
/// reject + catch, as `Promise.reject(x).catch(...)` in a loop of jobs.
fn chain<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let len = rejected_len(cx.inner().rt());
    MAX_REJECTED.with(|m| m.set(m.get().max(len)));
    let n = cx.to_number(args.get(0))?;
    if n <= 0.0 {
        return Ok(Local::undefined());
    }
    let p = cx.new_promise(Local::null());
    let why = cx.new_string("why")?;
    cx.reject_promise(p, why);
    let ignore = cx.global_binding("ignore")?.expect("ignore");
    cx.perform_promise_then(p, Local::undefined(), ignore, None);
    cx.enqueue_job(args.callee(), Local::number(n - 1.0))?;
    Ok(Local::undefined())
}

/// Q3: a long drain of handled rejections keeps none of them in the rejected list (it held
/// one entry, and its promise and reason, per rejection until the drain ended).
#[test]
fn a_long_reject_and_catch_drain_keeps_the_list_empty() {
    for stress in [false, true] {
        on_big_stack(move || {
            MAX_REJECTED.with(|m| m.set(0));
            let mut iso = isolate(config(Dispatch::DEFAULT, stress));
            iso.register_host_function("chain", 1, chain);
            iso.register_host_function("ignore", 0, ignore);
            iso.with_cx(|cx| {
                let chain = cx.global_binding("chain")?.expect("chain");
                cx.enqueue_job(chain, Local::number(300.0))
            })
            .unwrap();
            iso.perform_microtask_checkpoint().unwrap();
            assert_eq!(MAX_REJECTED.with(Cell::get), 0, "stress={stress}");
            assert!(iso.take_unhandled_rejections().is_empty());
            iso.collect_garbage();
            iso.verify_heap().unwrap();
        });
    }
}

/// ASYNC-AWAIT-FAST: `JobState::closure_info` finds the FunctionInfo of a built-in closure in
/// its closure slot (picked by the behaviour's address and the length; the name is compared
/// at a hit), and fills the slot from the map on a miss. 3 behaviours with 160 lengths and 2
/// names each give 960 keys for 64 slots, so keys share slots and push each other out: each
/// key gives its own FunctionInfo, with its name and length, and the same one at every
/// lookup, in every round and order.
#[test]
fn closure_slots_give_each_behaviour_name_and_length_its_own_function_info() {
    let iso = isolate(config(Dispatch::DEFAULT, false));
    let behaviours: [crate::HostFn; 3] = [queue, nested, again];
    let mut first = std::collections::HashMap::new();
    for round in 0..3 {
        for (b, &f) in behaviours.iter().enumerate() {
            for length in 0..160u32 {
                // Round 1 asks the names in the other order.
                let names = if round == 1 { ["x", ""] } else { ["", "x"] };
                for name in names {
                    let info = iso.rt.jobs.closure_info(f, name, length);
                    // SAFETY: the box lives as long as the isolate.
                    let fi = unsafe { &*info };
                    assert_eq!((fi.name.as_str(), fi.length), (name, length));
                    assert!(fi.host.is_some_and(|h| h as usize == f as usize));
                    let made = *first.entry((b, length, name)).or_insert(info);
                    assert!(
                        core::ptr::eq(made, info),
                        "round {round}: {b} {length} {name:?}"
                    );
                }
            }
        }
    }
    assert_eq!(first.len(), 960);
}

/// The values that [`a_forged_reaction_slot_panics`] stores into a list slot of a promise.
const FORGED: [&str; 7] = [
    "an int32",
    "null",
    "an object",
    "a shorter list",
    "a list of another length",
    "a list with no tag",
    "a reaction that left its list",
];

/// The value `what` of [`FORGED`].
fn forged<'s>(cx: &mut Cx<'s>, what: &str) -> Local<'s> {
    use crate::jobs::reaction;
    let rt = cx.inner().rt();
    let list = |n| Local::from_bits(crate::object::new_list(rt, n, UNDEFINED));
    match what {
        "an int32" => Local::int32(7),
        "null" => Local::null(),
        "an object" => Local::from_bits(crate::object::new_object(rt, crate::frame::NULL)),
        "a shorter list" => list(reaction::COUNT - 2),
        "a list of another length" => {
            let l = crate::object::new_list(rt, reaction::COUNT + 1, UNDEFINED);
            let tag = crate::frame::int32_bits(reaction::PENDING);
            crate::object::list_set(rt, l, reaction::KIND, tag);
            Local::from_bits(l)
        }
        "a list with no tag" => list(reaction::COUNT),
        "a reaction that left its list" => {
            let p = cx.new_promise(Local::null());
            cx.perform_promise_then(p, Local::undefined(), Local::undefined(), None);
            let first = crate::jobs::promise::REACTIONS;
            let r = cx.slot(p, crate::ObjectClass::Promise, first);
            cx.fulfill_promise(p, Local::int32(1));
            r.expect("a promise")
        }
        _ => unreachable!("{what}"),
    }
}

/// REACTION-ONE-CELL: an embedder can store any value into the list slot of a pending promise
/// (`Cx::set_slot`). Every value that is not undefined and not a reaction panics in every build at
/// the first use of the slot: `settle` and a `then` read the newest reaction. So no word of
/// another cell is taken for a field of a reaction, and no reaction gives 2 jobs (it loses its tag
/// when it leaves its list). The slots of a derived
/// promise: `tests::promise_cells`.
#[test]
fn a_forged_reaction_slot_panics() {
    let slot = crate::jobs::promise::REACTIONS;
    for what in FORGED {
        for step in ["settle", "then"] {
            let text = on_big_stack(move || {
                let mut iso = isolate(config(Dispatch::DEFAULT, false));
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let _ = iso.with_cx(|cx| {
                        let p = cx.new_promise(Local::null());
                        let v = forged(cx, what);
                        cx.set_slot(p, crate::ObjectClass::Promise, slot, v)?;
                        if step == "settle" {
                            cx.fulfill_promise(p, Local::int32(1));
                        } else {
                            cx.perform_promise_then(p, Local::undefined(), Local::null(), None);
                        }
                        Ok(())
                    });
                }))
                .err()
                .and_then(|p| p.downcast_ref::<&str>().map(|s| (*s).to_owned()))
            });
            assert!(
                text.as_deref()
                    .is_some_and(|t| t.contains("a forged promise reaction")),
                "{step}, {what}: {text:?}"
            );
        }
    }
}

/// PROMISE-DIRECT: an embedder can make an object of class Promise with fewer slots than a
/// promise has. Each step on it goes through the checked slot functions, so the first slot that
/// is not there panics in every build, and no load or store goes past the slots cell.
#[test]
fn a_promise_with_too_few_slots_panics() {
    type Step = for<'s> fn(&mut Cx<'s>, Local<'s, JsObject>);
    let then: Step = |cx, p| {
        cx.perform_promise_then(p, Local::undefined(), Local::null(), None);
    };
    let fulfill: Step = |cx, p| cx.fulfill_promise(p, Local::int32(1));
    for (slots, what, step) in [
        (1, "then", then),
        (2, "then", then),
        (1, "fulfill", fulfill),
        (2, "fulfill", fulfill),
    ] {
        let text = on_big_stack(move || {
            let mut iso = isolate(config(Dispatch::DEFAULT, false));
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _ = iso.with_cx(|cx| {
                    let class = crate::ObjectClass::Promise;
                    let p = cx.new_object_with_slots(Local::null(), class, slots);
                    let pending = Local::int32(crate::jobs::promise::PENDING);
                    cx.set_slot(p, class, crate::jobs::promise::FLAGS, pending)?;
                    step(cx, p);
                    Ok(())
                });
            }))
            .err()
            .and_then(|p| p.downcast_ref::<String>().cloned())
        });
        // REACTIONS, the last of the 3 slots, is the first one that a step reads after FLAGS.
        let want = format!("internal slot 2 out of range (the object has {slots})");
        assert_eq!(text, Some(want), "{what} with {slots} slots");
    }
}

/// The host function of each definition of [`PROMISE_TABLE`]. No test calls one.
fn not_called<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    unreachable!("a guard runs no JS")
}

/// What the guards of the promise fast paths read: %Promise% with its `@@species` getter, and
/// %Promise.prototype% with `constructor` and `then`.
pub(super) static PROMISE_TABLE: BuiltinTable = BuiltinTable::new(
    "promise",
    &[BuiltinModule {
        name: "promise",
        block: 109,
        defs: &[
            BuiltinDef::constructor("Promise", 1, not_called),
            BuiltinDef::getter("[Symbol.species]", not_called),
            BuiltinDef::method("then", 2, not_called),
        ],
        intrinsics: &[
            IntrinsicDef {
                id: IntrinsicId::PromisePrototype,
                value: IntrinsicValue::Object {
                    proto: Some(IntrinsicId::ObjectPrototype),
                },
            },
            IntrinsicDef {
                id: IntrinsicId::Promise,
                value: IntrinsicValue::Builtin(0),
            },
        ],
        props: &[
            ObjectProps {
                target: IntrinsicId::Promise,
                props: &[
                    PropDef::intrinsic(
                        PropKey::Atom(Atom::Prototype),
                        IntrinsicId::PromisePrototype,
                        PropAttrs::NONE,
                    ),
                    PropDef::accessor(PropKey::Symbol(WellKnownSymbol::SPECIES), Some(1), None),
                ],
            },
            ObjectProps {
                target: IntrinsicId::PromisePrototype,
                props: &[
                    PropDef::intrinsic(
                        PropKey::Atom(Atom::Constructor),
                        IntrinsicId::Promise,
                        PropAttrs::METHOD,
                    ),
                    PropDef::method(PropKey::Str("then"), 2),
                ],
            },
        ],
    }],
);

/// GUARD-CACHE: each guard whose lookups held fills the cache, so the next call of it hits. The
/// promise is older than the cache's content each time (a realm switch empties it), so no new
/// promise gives its shape to the cache: a loop that only awaits makes none.
#[test]
fn each_promise_guard_fills_the_cache() {
    for stress in [false, true] {
        on_big_stack(move || {
            let mut iso = isolate(IsolateConfig {
                builtins: Some(&PROMISE_TABLE),
                ..config(Dispatch::DEFAULT, stress)
            });
            iso.with_cx(|cx| {
                let rt = cx.inner().rt();
                let cache = rt.jobs.promise_cache();
                let (species, _) = crate::builtins::promise_ids(rt).expect("both keys");
                let ctor = cx.intrinsic(IntrinsicId::Promise);
                let proto = cx.intrinsic(IntrinsicId::PromisePrototype);
                let print = cx.global_binding("print")?.expect("print");
                let p = cx.new_promise(proto);
                let empty = || {
                    crate::jobs::clear_realm_caches(rt);
                    assert!(!cache.is_plain(p.bits()), "stress {stress}");
                    assert!(!cache.constructor_holds() && !cache.then_holds());
                    assert!(!cache.species_holds(species), "stress {stress}");
                };
                // The guard of `then` (first: the atom `then` is not made yet, and its first use
                // empties the cache again after the species guard filled it).
                empty();
                assert!(cx.promise_finally_fast(p, print).is_some());
                assert!(cache.then_holds(), "stress {stress}: then");
                // PromiseResolve (an `await`).
                empty();
                assert!(cx.promise_resolve(ctor, p)?.is_same_bits(&p));
                assert!(cache.is_plain(p.bits()), "stress {stress}: PromiseResolve");
                assert!(cache.constructor_holds(), "stress {stress}: constructor");
                // SpeciesConstructor (a `then`).
                empty();
                assert!(cx.promise_species_is_intrinsic(p, species));
                assert!(cache.is_plain(p.bits()), "stress {stress}: species guard");
                assert!(cache.constructor_holds() && cache.species_holds(species));
                Ok(())
            })
            .unwrap();
            iso.collect_garbage();
            iso.verify_heap().unwrap();
        });
    }
}

/// GUARD-CACHE: the species guard compares the accessor pair of `@@species`, which never changes. A
/// pair with another getter makes the guard false. A new pair with the first getter is looked up
/// once, and the cache has it then. ([`the_cached_species_pair_is_a_root`]: why the bits suffice.)
#[test]
fn a_new_species_pair_is_looked_up() {
    for stress in [false, true] {
        on_big_stack(move || {
            let mut iso = isolate(IsolateConfig {
                builtins: Some(&PROMISE_TABLE),
                ..config(Dispatch::DEFAULT, stress)
            });
            iso.with_cx(|cx| {
                let rt = cx.inner().rt();
                let cache = rt.jobs.promise_cache();
                let (species, _) = crate::builtins::promise_ids(rt).expect("both keys");
                let ctor = cx.intrinsic(IntrinsicId::Promise).as_object();
                let ctor = ctor.expect("a function");
                let proto = cx.intrinsic(IntrinsicId::PromisePrototype);
                let print = cx.global_binding("print")?.expect("print");
                let p = cx.new_promise(proto);
                let key = cx.well_known_symbol(WellKnownSymbol::SPECIES);
                let first = cx.get_own_property(ctor, key)?.expect("the accessor");
                let getter = first.get.expect("a getter");
                assert!(cx.promise_species_is_intrinsic(p, species));
                assert!(cache.species_holds(species), "stress {stress}");
                for i in 0..20 {
                    let pair = |get, set| PropertyDescriptor {
                        get: Some(get),
                        set: Some(set),
                        ..Default::default()
                    };
                    cx.define_property_or_throw(ctor, key, pair(print, Local::undefined()))?;
                    assert!(!cache.species_holds(species), "stress {stress}: {i}");
                    assert!(!cx.promise_species_is_intrinsic(p, species), "{i}");
                    let set = if i % 2 == 0 {
                        print
                    } else {
                        Local::undefined()
                    };
                    cx.define_property_or_throw(ctor, key, pair(getter, set))?;
                    assert!(!cache.species_holds(species), "stress {stress}: {i}");
                    assert!(cx.promise_species_is_intrinsic(p, species), "{i}");
                    assert!(cache.species_holds(species), "stress {stress}: {i}");
                }
                Ok(())
            })
            .unwrap();
            iso.collect_garbage();
            iso.verify_heap().unwrap();
        });
    }
}

/// GUARD-CACHE: the cached pair is a root. After user code puts another pair in its place, only the
/// cache holds it: it lives over a full collection, so no new pair takes its address and passes for
/// it. The emptied cache does not keep it.
#[test]
fn the_cached_species_pair_is_a_root() {
    for stress in [false, true] {
        on_big_stack(move || {
            let mut iso = isolate(IsolateConfig {
                builtins: Some(&PROMISE_TABLE),
                ..config(Dispatch::DEFAULT, stress)
            });
            let pair = below_a_pad(|| {
                iso.with_cx(|cx| {
                    let rt = cx.inner().rt();
                    let cache = rt.jobs.promise_cache();
                    let (species, _) = crate::builtins::promise_ids(rt).expect("both keys");
                    let ctor = cx.intrinsic(IntrinsicId::Promise).as_object();
                    let ctor = ctor.expect("a function");
                    let proto = cx.intrinsic(IntrinsicId::PromisePrototype);
                    let print = cx.global_binding("print")?.expect("print");
                    let p = cx.new_promise(proto);
                    assert!(cx.promise_species_is_intrinsic(p, species));
                    let first = cache.species_pair();
                    assert_ne!(first, UNDEFINED);
                    let key = cx.well_known_symbol(WellKnownSymbol::SPECIES);
                    let other = PropertyDescriptor {
                        get: Some(print),
                        ..Default::default()
                    };
                    cx.define_property_or_throw(ctor, key, other)?;
                    assert_eq!(
                        cache.species_pair(),
                        first,
                        "the cache was not filled again"
                    );
                    assert!(!cache.species_holds(species));
                    Ok(rt.heap.new_weak(crate::runtime::val(first)))
                })
                .unwrap()
            });
            collect(&iso);
            assert!(
                cell_alive(&iso, pair),
                "stress {stress}: the cache keeps it"
            );
            crate::jobs::clear_realm_caches(&iso.rt);
            collect(&iso);
            assert!(!cell_alive(&iso, pair), "stress {stress}: nothing keeps it");
            iso.collect_garbage();
            iso.verify_heap().unwrap();
        });
    }
}

/// GUARD-CACHE: what the promise cache holds (`jobs::PromiseCache`) is a root, so no new cell
/// takes the address of a shape or an object that a hit compares with. Nothing else holds the
/// prototype here: it lives over a full collection, and after the realm switch's step
/// (`jobs::clear_realm_caches`) it dies. A promise that is the prototype of an object has a
/// shape of its own, which holds the promise: the cache does not take that shape, so the promise
/// dies at the first collection.
#[test]
fn the_promise_cache_is_a_root_until_it_is_emptied() {
    use crate::builtins::load_intrinsic;
    for stress in [false, true] {
        on_big_stack(move || {
            let mut iso = isolate(config(Dispatch::DEFAULT, stress));
            let (proto, used) = below_a_pad(|| {
                iso.with_cx(|cx| {
                    // This isolate has no Promise table: an object stands in.
                    let proto = cx.new_object();
                    let rt = cx.inner().rt();
                    load_intrinsic(rt, IntrinsicId::PromisePrototype, proto.bits());
                    let (p, named) = (cx.new_promise(proto), cx.new_promise(proto));
                    cx.set(named, "x", Local::undefined(), true)?;
                    let cache = rt.jobs.promise_cache();
                    let plain = |of: Local<'_, JsObject>| {
                        cache.note_plain(crate::shape::shape_of(of.bits()));
                        (cache.is_plain(p.bits()), cache.is_plain(named.bits()))
                    };
                    assert!(cache.is_plain(p.bits()), "from the new promise");
                    // A promise made before the cache was emptied.
                    crate::jobs::clear_realm_caches(rt);
                    assert_eq!(plain(named), (false, false));
                    assert_eq!(plain(p), (true, false));
                    cx.new_promise(proto);
                    let used = cx.new_promise(proto);
                    crate::object::new_object(rt, used.bits());
                    let shape = crate::shape::shape_of(used.bits());
                    assert_eq!(crate::shape::count(shape), 0);
                    cache.note_plain(shape);
                    load_intrinsic(rt, IntrinsicId::PromisePrototype, UNDEFINED);
                    let weak = |v: u64| rt.heap.new_weak(crate::runtime::val(v));
                    Ok((weak(proto.bits()), weak(used.bits())))
                })
                .unwrap()
            });
            collect(&iso);
            assert!(
                cell_alive(&iso, proto),
                "stress {stress}: the cache keeps it"
            );
            assert!(
                !cell_alive(&iso, used),
                "stress {stress}: the cache keeps a promise that is a prototype"
            );
            crate::jobs::clear_realm_caches(&iso.rt);
            collect(&iso);
            assert!(
                !cell_alive(&iso, proto),
                "stress {stress}: the emptied cache does not"
            );
            iso.collect_garbage();
            iso.verify_heap().unwrap();
        });
    }
}

/// The jobs of a list with several entries stand in the queue in the order of the `then` calls, and
/// each entry gives its neighbour away when it leaves the list: it can be an old dead cell soon, and
/// a minor GC keeps what an old cell that it remembers holds. A job that ran is in the queue no
/// more, so nothing keeps its operands. A wrong queue can be an endless loop, so the runs have a
/// time guard.
#[test]
fn the_entries_of_a_list_become_jobs_in_order() {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        each(the_jobs_of_a_list);
        let _ = tx.send(());
    });
    rx.recv_timeout(std::time::Duration::from_secs(300))
        .expect("an answer in 300 s (if a run panicked, its message is above)");
}

/// The body of [`the_entries_of_a_list_become_jobs_in_order`].
fn the_jobs_of_a_list(iso: &mut Isolate, label: &str) {
    use crate::jobs::{promise, reaction};
    iso.with_cx(|cx| {
        let print = cx.global_binding("print")?.expect("print");
        let proto = cx.new_object();
        for n in 1..6usize {
            let p = cx.new_promise(proto);
            let mut cells = Vec::new();
            for i in 0..n {
                // A handler that is not callable is empty: its job calls nothing.
                let f = if i == 1 { Local::null() } else { print };
                cx.perform_promise_then(p, f, Local::undefined(), None);
                cells.push(
                    cx.slot(p, crate::ObjectClass::Promise, promise::REACTIONS)?
                        .bits(),
                );
            }
            queue_prints(cx, &["before"])?;
            cx.fulfill_promise(p, Local::int32(n as i32));
            queue_prints(cx, &["behind"])?;
            let jobs = cx.inner().rt().jobs.queued();
            assert_eq!(jobs.len(), n + 2, "{label}");
            for (j, cell) in jobs[1..=n].iter().zip(&cells) {
                assert_eq!((j.kind, j.a, j.reject), (JobKind::Cell, *cell, false));
                assert_eq!(j.c, crate::frame::int32_bits(n as i32), "{label}");
                let next = crate::object::list_get(*cell, reaction::NEXT);
                assert_eq!(next, UNDEFINED, "{label}: no neighbour");
            }
            cx.perform_microtask_checkpoint()?;
            assert_eq!(cx.inner().rt().jobs.queue_len(), 0, "{label}");
            let mut want = vec![n.to_string(); if n > 1 { n - 1 } else { 1 }];
            want.insert(0, "before".into());
            want.push("behind".into());
            assert_eq!(take_output(), want, "{label}");
        }
        Ok(())
    })
    .unwrap();
}

/// The queue grows with its jobs, keeps their order over the end of its ring, and gives a long
/// ring back at the end of the checkpoint.
#[test]
fn a_long_queue_keeps_the_order_and_gives_its_memory_back() {
    let heap = ep9_heap::Heap::new(ep9_heap::HeapConfig::default()).unwrap();
    let jobs = crate::jobs::JobState::new(&heap);
    let cell = |i: u64| i << 4 | 1 << 32;
    let job = |i: u64| Job::new(JobKind::Callback, cell(i), UNDEFINED, UNDEFINED);
    let (mut put, mut got) = (0, 0);
    for round in 0..40_000u64 {
        for _ in 0..=round % 3 {
            jobs.push(&heap, job(put));
            put += 1;
        }
        assert_eq!(jobs.queue_head(), cell(got));
        assert_eq!(jobs.pop().expect("a job").a, cell(got));
        got += 1;
    }
    assert_eq!(jobs.queue_len() as u64, put - got);
    jobs.trim_queue(&heap);
    assert!(jobs.queue_capacity() as u64 >= put - got, "it is in use");
    while let Some(j) = jobs.pop() {
        assert_eq!(j.a, cell(got));
        got += 1;
    }
    assert_eq!((got, jobs.queue_head()), (put, UNDEFINED));
    jobs.trim_queue(&heap);
    assert!(jobs.queue_capacity() < 40_000, "{}", jobs.queue_capacity());
    // The heap counts the bytes of the ring, no more and no less.
    assert_eq!(jobs.queue_counted(), jobs.queue_capacity() * 32);
    assert_eq!(heap.stats().committed_bytes, jobs.queue_counted());
    jobs.push(&heap, job(1));
    jobs.clear_queue();
    assert!(jobs.pop().is_none());
}

/// `fork()`: a job that queues itself twice: a job loop whose queue grows without end.
fn fork<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let f = cx.global_binding("fork")?.expect("fork");
    cx.enqueue_job(f, Local::undefined())?;
    cx.enqueue_job(f, Local::undefined())?;
    Ok(Local::undefined())
}

const MIB: usize = 1 << 20;

/// Runs `fork()` in an isolate with the heap limit 48 MiB.
fn fork_until_the_limit(iso: &mut Isolate) -> Result<(), crate::Exception> {
    iso.register_host_function("fork", 0, fork);
    iso.with_cx_checkpoint(|cx| {
        let f = cx.global_binding("fork")?.expect("fork");
        cx.enqueue_job(f, Local::undefined())
    })
}

fn limited_isolate(near_limit: Option<fn(usize, usize) -> usize>) -> Isolate {
    isolate(IsolateConfig {
        heap: ep9_heap::HeapConfig {
            max_heap_bytes: 48 * MIB,
            near_limit,
            ..Default::default()
        },
        ..config(Dispatch::DEFAULT, false)
    })
}

/// H23: a job loop that makes no cell fills the ring, and the ring counts as heap memory: at the
/// limit the near-limit callback runs once, hears the bytes of both, and may raise the limit and
/// stop the script. The terminated run gives the memory back, and the isolate goes on.
#[test]
fn a_full_ring_asks_the_near_limit_callback() {
    use std::sync::Mutex;
    static CALLS: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());
    static STOP: Mutex<Option<crate::TerminateHandle>> = Mutex::new(None);
    fn raise_and_stop(committed: usize, limit: usize) -> usize {
        CALLS.lock().unwrap().push((committed, limit));
        STOP.lock().unwrap().as_ref().expect("a handle").terminate();
        limit + 64 * MIB
    }
    on_big_stack(|| {
        let mut iso = limited_isolate(Some(raise_and_stop));
        *STOP.lock().unwrap() = Some(iso.terminate_handle());
        let before = iso.heap().stats().committed_bytes;
        assert!(fork_until_the_limit(&mut iso).is_err(), "terminated");
        let calls = CALLS.lock().unwrap().clone();
        assert_eq!(calls.len(), 1, "{calls:?}");
        let (committed, limit) = calls[0];
        assert_eq!(limit, 48 * MIB);
        assert!((40 * MIB..=limit).contains(&committed), "{committed}");
        // Nothing stays: no job, and no more memory than a short queue keeps.
        let jobs = &iso.rt.jobs;
        assert_eq!((jobs.queue_len(), jobs.queue_capacity()), (0, 1 << 14));
        assert_eq!(jobs.queue_counted(), 32 << 14);
        let after = iso.heap().stats().committed_bytes;
        assert!(after < before + 8 * MIB, "{before} -> {after}");
        take_output();
        iso.with_cx_checkpoint(|cx| queue_prints(cx, &["next"]))
            .unwrap();
        assert_eq!(take_output(), ["next"]);
        iso.collect_garbage();
        iso.verify_heap().unwrap();
    });
}

/// With no callback the same loop is the fatal heap limit panic, as a full heap is.
#[test]
fn a_ring_past_the_heap_limit_is_the_fatal_heap_limit_panic() {
    on_big_stack(|| {
        let mut iso = limited_isolate(None);
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = fork_until_the_limit(&mut iso);
        }));
        let e = r.expect_err("the limit must stop the loop");
        let text = e.downcast_ref::<&str>().copied();
        assert_eq!(text, Some("ep9: heap limit reached"));
        let counted = iso.rt.jobs.queue_counted();
        assert!((32 * MIB..=48 * MIB).contains(&counted), "{counted}");
        // The panic left the isolate in the middle of a job: do not use or drop it.
        std::mem::forget(iso);
    });
}

/// Queues `print(text)` with a new text that only the job holds; gives a weak handle on the text
/// and the text.
#[inline(never)]
fn queue_one(iso: &mut Isolate, n: usize) -> (ep9_heap::WeakHandle, String) {
    let text = format!("{n}{}", "-".repeat(40));
    let handle = below_a_pad(|| {
        iso.with_cx(|cx| {
            let print = cx.global_binding("print")?.expect("print");
            let s = cx.new_string(&text)?;
            cx.enqueue_job(print, s)?;
            Ok(cx.inner().rt().heap.new_weak(crate::runtime::val(s.bits())))
        })
        .unwrap()
    });
    (handle, text)
}

/// Runs the queued jobs of [`queue_one`]: each text lived, and the jobs run in order.
fn all_run_in_order(iso: &mut Isolate, queued: &[(ep9_heap::WeakHandle, String)], label: &str) {
    for (i, (h, _)) in queued.iter().enumerate() {
        assert!(cell_alive(iso, *h), "{label}: the text of job {i}");
    }
    take_output();
    iso.with_cx_checkpoint(|_| Ok(())).unwrap();
    let want: Vec<String> = queued.iter().map(|(_, t)| t.clone()).collect();
    assert_eq!(take_output(), want, "{label}");
}

/// The `seen` marks of the queue: the jobs that a GC visited, then the new ones.
fn seen(iso: &Isolate) -> (usize, usize) {
    let jobs = iso.rt.jobs.queued();
    let old = jobs.iter().take_while(|j| j.seen).count();
    assert!(
        jobs[old..].iter().all(|j| !j.seen),
        "a new job before a seen one"
    );
    (old, jobs.len() - old)
}

/// JOB-RING: a store into the ring has no write barrier, so a minor GC visits the jobs that came
/// since the last GC, and only them: what the older ones hold is old. A text with no job dies in
/// the same minor GCs. With `checked` the mark also proves that the jobs it leaves out are old.
#[test]
fn a_minor_gc_keeps_what_the_queued_jobs_hold() {
    for checked in [false, true] {
        on_big_stack(move || {
            let mut iso = isolate(IsolateConfig {
                heap: ep9_heap::HeapConfig {
                    verify_after_gc: checked,
                    ..Default::default()
                },
                ..config(Dispatch::DEFAULT, false)
            });
            let label = format!("checked {checked}");
            #[inline(always)]
            fn minor(iso: &Isolate) {
                scrub_stack();
                iso.rt.heap.collect_minor();
                scrub_stack();
                assert!(iso.rt.heap.stats().last_minor);
            }
            // The first GC: later minor GCs find an old heap.
            iso.collect_garbage();
            let mut queued: Vec<_> = (0..3).map(|n| queue_one(&mut iso, n)).collect();
            assert_eq!(seen(&iso), (0, 3), "{label}");
            // A verify marks nothing, so the jobs stay new.
            iso.verify_heap().unwrap();
            assert_eq!(seen(&iso), (0, 3), "{label}");
            let free = below_a_pad(|| {
                iso.with_cx(|cx| {
                    let s = cx.new_string(&"free".repeat(10))?;
                    Ok(cx.inner().rt().heap.new_weak(crate::runtime::val(s.bits())))
                })
                .unwrap()
            });
            minor(&iso);
            assert_eq!(seen(&iso), (3, 0), "{label}");
            assert!(!cell_alive(&iso, free), "{label}: no job holds it");
            queued.push(queue_one(&mut iso, 3));
            assert_eq!(seen(&iso), (3, 1), "{label}");
            minor(&iso);
            minor(&iso);
            assert_eq!(seen(&iso), (4, 0), "{label}");
            iso.verify_heap().unwrap();
            iso.collect_garbage();
            queued.push(queue_one(&mut iso, 4));
            minor(&iso);
            all_run_in_order(&mut iso, &queued, &label);
            iso.collect_garbage();
            iso.verify_heap().unwrap();
        });
    }
}

/// A push that needs a longer ring can run a GC: at the heap limit, where the garbage makes room
/// for the ring, and under GC-stress. The GC sees each queued job, and the one that is pushed.
#[test]
fn a_gc_in_a_push_sees_every_job() {
    for stress in [false, true] {
        on_big_stack(move || {
            let mut iso = isolate(IsolateConfig {
                heap: ep9_heap::HeapConfig {
                    max_heap_bytes: 48 * MIB,
                    ..config(Dispatch::DEFAULT, stress).heap
                },
                ..config(Dispatch::DEFAULT, stress)
            });
            let label = format!("stress {stress}");
            let mut queued: Vec<_> = (0..64).map(|n| queue_one(&mut iso, n)).collect();
            assert_eq!(iso.rt.jobs.queue_capacity(), 64, "{label}: full");
            let mut taken = 0;
            if !stress {
                // The limit has no byte left, and 2 MiB of the heap are garbage.
                iso.with_cx(|cx| {
                    (0..64).try_for_each(|_| cx.new_string(&"x".repeat(32 << 10)).map(|_| ()))
                })
                .unwrap();
                let heap = &iso.rt.heap;
                while heap.stats().committed_bytes < 48 * MIB {
                    let rest = 48 * MIB - heap.stats().committed_bytes;
                    taken += heap.commit_outside(rest, rest);
                }
            }
            let gcs = iso.with_cx(|cx| {
                let print = cx.global_binding("print")?.expect("print");
                let text = format!("64{}", "-".repeat(40));
                let s = cx.new_string(&text)?;
                let heap = &cx.inner().rt().heap;
                let before = heap.stats().collections;
                cx.enqueue_job(print, s)?;
                let heap = &cx.inner().rt().heap;
                let h = heap.new_weak(crate::runtime::val(s.bits()));
                queued.push((h, text));
                Ok(heap.stats().collections - before)
            });
            assert_eq!(gcs.unwrap(), 1, "{label}: the push ran a GC");
            assert!(iso.rt.jobs.queue_capacity() >= 128, "{label}");
            assert_eq!(seen(&iso), (64, 1), "{label}");
            iso.rt.heap.release_outside(taken);
            collect(&iso);
            all_run_in_order(&mut iso, &queued, &label);
            iso.verify_heap().unwrap();
        });
    }
}

/// A GC between the pushes of the jobs of one list: it has seen the first jobs only, and the list is
/// turned round after it. All of them are new again, so the next minor GC visits each one.
#[test]
fn a_gc_between_the_jobs_of_a_list_sees_all_of_them() {
    on_big_stack(|| {
        let mut iso = isolate(config(Dispatch::DEFAULT, true));
        let queued: Vec<_> = (0..62).map(|n| queue_one(&mut iso, n)).collect();
        let want: Vec<String> = below_a_pad(|| {
            iso.with_cx(|cx| {
                let print = cx.global_binding("print")?.expect("print");
                let proto = cx.new_object();
                let p = cx.new_promise(proto);
                for _ in 0..5 {
                    cx.perform_promise_then(p, print, Local::undefined(), None);
                }
                let value = cx.new_string(&"v".repeat(40))?;
                let before = cx.inner().rt().heap.stats().collections;
                cx.fulfill_promise(p, value);
                let after = cx.inner().rt().heap.stats().collections;
                assert_eq!(after - before, 1, "the third push made the ring longer");
                Ok(())
            })
            .unwrap();
            let texts = queued.iter().map(|(_, t)| t.clone());
            texts.chain((0..5).map(|_| "v".repeat(40))).collect()
        });
        assert_eq!(seen(&iso), (62, 5));
        scrub_stack();
        iso.rt.heap.collect_minor();
        assert_eq!(seen(&iso), (67, 0));
        take_output();
        iso.with_cx_checkpoint(|_| Ok(())).unwrap();
        assert_eq!(take_output(), want);
        iso.collect_garbage();
        iso.verify_heap().unwrap();
    });
}

/// An isolate that goes away with queued jobs frees the ring: nothing else holds the job roots.
#[test]
fn a_dropped_isolate_frees_its_queue() {
    on_big_stack(|| {
        let mut iso = isolate(config(Dispatch::DEFAULT, false));
        for n in 0..100 {
            queue_one(&mut iso, n);
        }
        let roots = iso.rt.jobs.weak_roots();
        assert!(roots.upgrade().is_some());
        drop(iso);
        assert!(roots.upgrade().is_none());
    });
}

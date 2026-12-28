//! HOST-AWAIT (`abi/host_flow.rs`): the cells, the jobs and the realms of the waits of a host flow, with
//! no JS. What a program sees (the order of the jobs against `await`, thenables, iterators, stack traces) is
//! tested in `ep9_rt` `flow/tests.rs`.

use core::cell::{Cell, RefCell};

use super::jobs::{PROMISE_TABLE, below_a_pad, cell_alive, collect};
use super::{config, isolate, on_big_stack, take_output};
use crate::abi::{JsArray, PromiseRejectionOperation};
use crate::frame::{UNDEFINED, int32_bits};
use crate::jobs::{JobKind, host_wait, promise, reaction};
use crate::kinds::{self, cell_kind};
use crate::object::list_get;
use crate::{
    Cx, Dispatch, HostStep, IntrinsicId, Isolate, IsolateConfig, JsObject, JsResult, Local,
    ObjectClass,
};

thread_local! {
    static LOG: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static TRACKED: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
    /// The lowest and the highest address of a local of [`count_down`].
    static STACK: Cell<(usize, usize)> = const { Cell::new((usize::MAX, 0)) };
}

fn tracker<'s>(_: &mut Cx<'s>, _: Local<'s, JsObject>, op: PromiseRejectionOperation) {
    TRACKED.with_borrow_mut(|t| {
        t.push(match op {
            PromiseRejectionOperation::Reject => "reject",
            PromiseRejectionOperation::Handle => "handle",
        });
    });
}

fn new_isolate(stress: bool) -> Isolate {
    let iso = isolate(IsolateConfig {
        builtins: Some(&PROMISE_TABLE),
        promise_rejection_tracker: Some(tracker),
        ..config(Dispatch::DEFAULT, stress)
    });
    take_output();
    LOG.take();
    TRACKED.take();
    iso
}

/// Runs `f` in a fresh isolate, plain and under GC stress; the heap must verify after each.
fn each(f: fn(&mut Isolate, &str)) {
    for stress in [false, true] {
        on_big_stack(move || {
            let mut iso = new_isolate(stress);
            f(&mut iso, &format!("stress={stress}"));
            iso.collect_garbage();
            iso.verify_heap().unwrap();
        });
    }
}

fn pending<'s>(cx: &mut Cx<'s>) -> Local<'s, JsObject> {
    let proto = cx.intrinsic(IntrinsicId::PromisePrototype);
    cx.new_promise(proto)
}

fn list_of<'s>(cx: &mut Cx<'s>, p: Local<'s, JsObject>) -> u64 {
    let v = cx.slot(p, ObjectClass::Promise, promise::REACTIONS);
    v.expect("a promise").bits()
}

/// A state with `name` as item 3.
fn state<'s>(cx: &mut Cx<'s>, name: &str) -> JsResult<Local<'s, JsArray>> {
    let none = Local::undefined();
    let name = cx.new_string(name)?;
    Ok(cx.new_record(&[none, none, none, name.into()]))
}

/// Logs `<item 3>: <value>`, with `!` for a rejection.
fn note<'s>(
    cx: &mut Cx<'s>,
    state: Local<'s, JsArray>,
    value: Local<'s>,
    rejected: bool,
) -> JsResult<()> {
    let name = cx.get_index(state, 3)?;
    let (name, value) = (cx.to_rust_string(name)?, cx.to_rust_string(value)?);
    let mark = if rejected { "!" } else { "" };
    LOG.with_borrow_mut(|l| l.push(format!("{name}: {mark}{value}")));
    Ok(())
}

fn queued(cx: &mut Cx<'_>) -> Vec<(JobKind, u64, bool)> {
    let jobs = cx.inner().rt().jobs.queued();
    jobs.iter().map(|j| (j.kind, j.a, j.reject)).collect()
}

/// A settled promise and a value that is no promise give a job with the state itself: no cell. A pending
/// one gets one cell of 4 words in its list, which leaves it when the promise settles.
#[test]
fn a_wait_is_a_job_or_one_cell() {
    each(|iso, label| {
        iso.with_cx(|cx| {
            let (a, b, c) = (state(cx, "a")?, state(cx, "b")?, state(cx, "c")?);
            cx.await_host(Local::int32(1), note, a)?;
            let ok = pending(cx);
            cx.fulfill_promise(ok, Local::int32(2));
            cx.await_host(ok, note, b)?;
            assert_eq!(list_of(cx, ok), UNDEFINED, "{label}");
            let p = pending(cx);
            cx.await_host(p, note, c)?;
            let jobs = [
                (JobKind::Host, a.bits(), false),
                (JobKind::Host, b.bits(), false),
            ];
            assert_eq!(queued(cx), jobs, "{label}");
            let w = list_of(cx, p);
            assert_eq!(cell_kind(w), kinds::ELEMENTS.get(), "{label}");
            assert_eq!(crate::object::list_len(w), host_wait::COUNT, "{label}");
            assert_eq!(list_get(w, host_wait::STATE), c.bits(), "{label}");
            assert_eq!(list_get(w, host_wait::NEXT), UNDEFINED, "{label}");
            assert!(cx.promise_is_handled(p)? && cx.promise_is_handled(ok)?);
            cx.perform_microtask_checkpoint()?;
            assert_eq!(LOG.take(), ["a: 1", "b: 2"], "{label}");
            cx.fulfill_promise(p, Local::int32(3));
            assert_eq!(list_of(cx, p), UNDEFINED, "{label}");
            let left = list_get(w, host_wait::NEXT);
            assert_eq!(left, int32_bits(reaction::LEFT), "{label}");
            assert_eq!(queued(cx), [(JobKind::Host, c.bits(), false)], "{label}");
            cx.perform_microtask_checkpoint()?;
            assert_eq!(LOG.take(), ["c: 3"], "{label}");
            Ok(())
        })
        .unwrap();
    });
}

/// The waits of one promise and its other reactions give their jobs in the order of the calls.
#[test]
fn the_waits_of_a_list_run_in_order() {
    each(|iso, label| {
        iso.with_cx(|cx| {
            let print = cx.global_binding("print")?.expect("print");
            let p = pending(cx);
            for i in 0..3 {
                let s = state(cx, &format!("w{i}"))?;
                cx.await_host(p, note, s)?;
                cx.perform_promise_then(p, Local::undefined(), print, None);
            }
            let reason = cx.new_string("no")?;
            cx.reject_promise(p, reason);
            let kinds: Vec<_> = queued(cx).iter().map(|&(k, _, r)| (k, r)).collect();
            let pair = [(JobKind::Host, true), (JobKind::Cell, true)];
            assert_eq!(kinds, [pair, pair, pair].concat(), "{label}");
            cx.perform_microtask_checkpoint()?;
            assert_eq!(LOG.take(), ["w0: !no", "w1: !no", "w2: !no"], "{label}");
            assert_eq!(take_output(), ["no", "no", "no"], "{label}");
            assert_eq!(TRACKED.take(), [""; 0], "{label}: a wait handles it");
            Ok(())
        })
        .unwrap();
    });
}

/// A rejected promise that nobody handled counts as handled from the wait on.
#[test]
fn a_wait_handles_a_rejection() {
    each(|iso, label| {
        iso.with_cx(|cx| {
            let p = pending(cx);
            cx.reject_promise(p, Local::int32(4));
            assert_eq!(TRACKED.take(), ["reject"], "{label}");
            let s = state(cx, "r")?;
            cx.await_host(p, note, s)?;
            assert_eq!(TRACKED.take(), ["handle"], "{label}");
            cx.perform_microtask_checkpoint()?;
            assert_eq!(LOG.take(), ["r: !4"], "{label}");
            Ok(())
        })
        .unwrap();
        assert!(iso.take_unhandled_rejections().is_empty(), "{label}");
    });
}

/// Waits again until item 3 is 0; notes the place of its frame.
fn count_down<'s>(
    cx: &mut Cx<'s>,
    state: Local<'s, JsArray>,
    value: Local<'s>,
    _rejected: bool,
) -> JsResult<()> {
    let here = 0u8;
    let at = std::hint::black_box(&raw const here).addr();
    STACK.set((STACK.get().0.min(at), STACK.get().1.max(at)));
    let left = cx.get_index(state, 3)?.as_int32().expect("a count");
    if left > 0 {
        assert!(cx.set_dense_item(state, 3, Local::int32(left - 1)));
        cx.await_host(value, count_down, state)?;
    }
    Ok(())
}

/// A flow of a million waits uses the native stack of one step and leaves nothing in the heap: a wait for a
/// settled promise allocates nothing at all.
#[test]
fn a_million_waits_need_one_step_of_stack_and_no_memory() {
    on_big_stack(|| {
        let mut iso = new_isolate(false);
        let run = |iso: &mut Isolate, n: i32| {
            let before = iso.gc_stats().allocated_bytes;
            iso.with_cx(|cx| {
                let p = pending(cx);
                cx.fulfill_promise(p, Local::int32(1));
                let none = Local::undefined();
                let s = cx.new_record(&[none, none, none, Local::int32(n)]);
                cx.await_host(p, count_down, s)?;
                cx.perform_microtask_checkpoint()?;
                assert_eq!(cx.get_index(s, 3)?.as_int32(), Some(0));
                Ok(())
            })
            .unwrap();
            iso.gc_stats().allocated_bytes - before
        };
        let few = run(&mut iso, 10);
        STACK.set((usize::MAX, 0));
        let many = run(&mut iso, 1_000_000);
        let (low, high) = STACK.get();
        assert_eq!(high - low, 0, "each step has its frame at one place");
        assert!(many <= few + 4096, "{few} bytes, then {many}");
    });
}

/// A flow of a million waits, each for a new promise that settles later: when it ends, the heap is as small as
/// before.
#[test]
fn a_million_pending_waits_leave_nothing() {
    /// Item 3: the waits that are left.
    fn again<'s>(
        cx: &mut Cx<'s>,
        state: Local<'s, JsArray>,
        _value: Local<'s>,
        _rejected: bool,
    ) -> JsResult<()> {
        let left = cx.get_index(state, 3)?.as_int32().expect("a count");
        if left == 0 {
            return Ok(());
        }
        assert!(cx.set_dense_item(state, 3, Local::int32(left - 1)));
        let p = pending(cx);
        cx.await_host(p, again, state)?;
        assert_ne!(list_of(cx, p), UNDEFINED);
        cx.fulfill_promise(p, state);
        Ok(())
    }
    on_big_stack(|| {
        let mut iso = new_isolate(false);
        let run = |iso: &mut Isolate, n: i32| {
            below_a_pad(|| {
                iso.with_cx(|cx| {
                    let none = Local::undefined();
                    let s = cx.new_record(&[none, none, none, Local::int32(n)]);
                    cx.await_host(none, again, s)?;
                    cx.perform_microtask_checkpoint()?;
                    assert_eq!(cx.get_index(s, 3)?.as_int32(), Some(0));
                    Ok(())
                })
                .unwrap();
            });
            collect(iso);
            let s = iso.gc_stats();
            (s.last_marked_bytes, s.committed_bytes)
        };
        let (live, _) = run(&mut iso, 1);
        let (_, room) = run(&mut iso, 100_000);
        let (after, room_after) = run(&mut iso, 1_000_000);
        // (a stale word of the stack can keep one flow: a state, a promise and a wait)
        assert!(after <= live + 1024, "{live} bytes, then {after}");
        assert!(
            room_after <= room,
            "{room} bytes of pages, then {room_after}"
        );
    });
}

/// A wait for a pending promise is one cell of 48 bytes.
#[test]
fn a_pending_wait_allocates_48_bytes() {
    on_big_stack(|| {
        let mut iso = new_isolate(false);
        let mut run = |n: u64| {
            let before = iso.gc_stats().allocated_bytes;
            iso.with_cx(|cx| {
                let (p, s) = (pending(cx), state(cx, "x")?);
                for _ in 0..n {
                    cx.await_host(p, note, s)?;
                }
                Ok(())
            })
            .unwrap();
            iso.gc_stats().allocated_bytes - before
        };
        let per = (run(100_000) - run(50_000)) / 50_000;
        // (the heap counts whole holes: `promise_cells`)
        assert!((48..=56).contains(&per), "{per} bytes");
    });
}

/// Logs whether the current realm is the one of the global object in item 3.
fn realm_note<'s>(
    cx: &mut Cx<'s>,
    state: Local<'s, JsArray>,
    value: Local<'s>,
    _rejected: bool,
) -> JsResult<()> {
    let want = cx.get_index(state, 3)?;
    let same = cx.global().is_same_bits(&want);
    let value = cx.to_rust_string(value)?;
    LOG.with_borrow_mut(|l| l.push(format!("{value} {same}")));
    Ok(())
}

/// A step runs in the realm that was current at its wait, and the realm of the checkpoint is back after it.
#[test]
fn a_step_runs_in_the_realm_of_its_wait() {
    each(|iso, label| {
        iso.with_cx(|cx| {
            let main = cx.global();
            let other = cx.create_realm()?;
            let p = pending(cx);
            for global in [other, main, other] {
                cx.with_realm(global, |cx| {
                    let none = Local::undefined();
                    let s = cx.new_record(&[none, none, none, global.into()]);
                    cx.await_host(Local::int32(1), realm_note, s)?;
                    cx.await_host(p, realm_note, s)
                })?;
            }
            cx.fulfill_promise(p, Local::int32(2));
            cx.perform_microtask_checkpoint()?;
            let want = [["1 true"; 3], ["2 true"; 3]].concat();
            assert_eq!(LOG.take(), want, "{label}");
            assert!(cx.global().is_same_bits(&main), "{label}");
            Ok(())
        })
        .unwrap();
    });
}

fn checkpoint<'s>(
    cx: &mut Cx<'s>,
    _state: Local<'s, JsArray>,
    _value: Local<'s>,
    _rejected: bool,
) -> JsResult<()> {
    let t = cx.perform_microtask_checkpoint().expect_err("a step runs");
    let e = cx.catch_exception(t)?;
    let text = cx.to_rust_string(e)?;
    LOG.with_borrow_mut(|l| l.push(text));
    Ok(())
}

fn fail<'s>(
    cx: &mut Cx<'s>,
    _state: Local<'s, JsArray>,
    value: Local<'s>,
    _rejected: bool,
) -> JsResult<()> {
    Err(cx.throw(value))
}

/// H40 rules 1 and 2: a step cannot start a checkpoint, and its throw is the throw of a job: it stops the
/// checkpoint, the jobs behind it stay, and the next checkpoint works.
#[test]
fn a_step_is_a_job() {
    each(|iso, label| {
        iso.with_cx(|cx| {
            let s = state(cx, "after")?;
            cx.await_host(Local::int32(0), checkpoint, s)?;
            cx.await_host(Local::int32(5), fail, s)?;
            cx.await_host(Local::int32(6), note, s)?;
            let t = cx.perform_microtask_checkpoint().expect_err("a throw");
            assert_eq!(cx.catch_exception(t)?.as_int32(), Some(5), "{label}");
            let want = ["Error: a microtask checkpoint needs an empty JS stack"];
            assert_eq!(LOG.take(), want, "{label}");
            assert_eq!(cx.inner().rt().jobs.running_flow(), None, "{label}");
            cx.perform_microtask_checkpoint()?;
            assert_eq!(LOG.take(), ["after: 6"], "{label}");
            Ok(())
        })
        .unwrap();
    });
}

/// `resolve_pending` does nothing for a promise that is settled.
#[test]
fn a_settled_promise_stays_as_it_is() {
    each(|iso, label| {
        iso.with_cx(|cx| {
            let p = pending(cx);
            cx.resolve_pending(p, Local::int32(1))?;
            cx.resolve_pending(p, Local::int32(2))?;
            assert_eq!(cx.promise_result(p)?.as_int32(), Some(1), "{label}");
            Ok(())
        })
        .unwrap();
    });
}

/// An isolate with no table of builtins has no `%Promise%`: a wait that needs it throws, and makes no job.
#[test]
fn a_wait_with_no_promise_constructor_throws() {
    on_big_stack(|| {
        let mut iso = isolate(config(Dispatch::DEFAULT, false));
        LOG.take();
        iso.with_cx(|cx| {
            assert!(!cx.has_intrinsic(IntrinsicId::Promise));
            let s = state(cx, "a")?;
            cx.await_host(Local::int32(1), note, s)?;
            let p = cx.new_promise(Local::null());
            for (v, fast) in [
                (p.into(), true),
                (p.into(), false),
                (Local::int32(2), false),
            ] {
                cx.set_human_fast_paths(fast);
                let t = cx.await_host(v, note, s).expect_err("no %Promise%");
                let e = cx.catch_exception(t)?;
                assert_eq!(
                    cx.to_rust_string(e)?,
                    "TypeError: ep9: a wait of the host needs %Promise%"
                );
            }
            cx.set_human_fast_paths(true);
            assert_eq!(queued(cx).len(), 1);
            cx.perform_microtask_checkpoint()
        })
        .unwrap();
        assert_eq!(LOG.take(), ["a: 1"]);
    });
}

/// The state of a wait lives as long as the promise: a GC keeps it while the promise can settle, and frees
/// both when nothing reaches the promise.
#[test]
fn a_wait_lives_as_long_as_its_promise() {
    on_big_stack(|| {
        let mut iso = new_isolate(false);
        #[inline(never)]
        fn wait_for(iso: &mut Isolate, keep: bool) -> ep9_heap::WeakHandle {
            below_a_pad(|| {
                iso.with_cx(|cx| {
                    let p = pending(cx);
                    if keep {
                        let g = cx.global();
                        cx.set(g, "kept", p, true)?;
                    }
                    let s = state(cx, &"-".repeat(40))?;
                    cx.await_host(p, note, s)?;
                    let heap = &cx.inner().rt().heap;
                    Ok(heap.new_weak(crate::runtime::val(s.bits())))
                })
                .unwrap()
            })
        }
        let (kept, lost) = (wait_for(&mut iso, true), wait_for(&mut iso, false));
        collect(&iso);
        assert!(cell_alive(&iso, kept), "the promise is a global");
        assert!(!cell_alive(&iso, lost), "nothing reaches the promise");
        iso.with_cx(|cx| {
            let g = cx.global();
            let p = cx.get(g, "kept")?.as_object().expect("the promise");
            cx.fulfill_promise(p, Local::int32(9));
            cx.perform_microtask_checkpoint()
        })
        .unwrap();
        assert_eq!(LOG.take(), [format!("{}: 9", "-".repeat(40))]);
        iso.verify_heap().unwrap();
    });
}

/// An embedder can store a list into the slot of a promise. One that is no wait panics in every build: the
/// first word of a wait names a step. So does a wait that gave its job.
#[test]
fn a_forged_wait_panics() {
    for what in [
        "no step",
        "a step past the end",
        "no state",
        "no realm",
        "left",
    ] {
        let text = on_big_stack(move || {
            let mut iso = new_isolate(false);
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _ = iso.with_cx(|cx| {
                    let (p, q, s) = (pending(cx), pending(cx), state(cx, "s")?);
                    cx.await_host(p, note, s)?;
                    let w = list_of(cx, p);
                    let rt = cx.inner().rt();
                    match what {
                        "left" => cx.fulfill_promise(p, Local::int32(1)),
                        "no step" => crate::object::list_set(rt, w, host_wait::STEP, UNDEFINED),
                        "a step past the end" => {
                            crate::object::list_set(rt, w, host_wait::STEP, int32_bits(1));
                        }
                        "no state" => crate::object::list_set(rt, w, host_wait::STATE, q.bits()),
                        _ => crate::object::list_set(rt, w, host_wait::REALM, UNDEFINED),
                    }
                    let w = Local::<crate::JsValue>::from_bits(w);
                    cx.set_slot(q, ObjectClass::Promise, promise::REACTIONS, w)?;
                    cx.fulfill_promise(q, Local::int32(2));
                    cx.perform_microtask_checkpoint()
                });
            }))
            .err()
            .and_then(|p| p.downcast_ref::<&str>().map(|s| (*s).to_owned()))
        });
        let forged = text
            .as_deref()
            .is_some_and(|t| t.contains("a forged promise reaction"));
        assert!(forged, "{what}: {text:?}");
    }
}

/// Flows with different steps: each cell and each job finds its own step again.
#[test]
fn each_wait_has_its_own_step() {
    fn numbered<'s, const N: u32>(
        cx: &mut Cx<'s>,
        _state: Local<'s, JsArray>,
        _value: Local<'s>,
        _rejected: bool,
    ) -> JsResult<()> {
        // (a text of its own: the linker may join equal functions)
        LOG.with_borrow_mut(|l| l.push(format!("step {N}")));
        cx.poll_interrupt()
    }
    each(|iso, label| {
        iso.with_cx(|cx| {
            let steps: [HostStep; 4] = [numbered::<0>, numbered::<1>, numbered::<2>, numbered::<3>];
            let (p, s) = (pending(cx), state(cx, "s")?);
            for _ in 0..2 {
                for step in steps {
                    cx.await_host(p, step, s)?;
                    cx.await_host(Local::null(), step, s)?;
                }
            }
            cx.fulfill_promise(p, Local::null());
            cx.perform_microtask_checkpoint()?;
            let want: Vec<_> = (0..16).map(|i| format!("step {}", i % 4)).collect();
            assert_eq!(LOG.take(), want, "{label}");
            Ok(())
        })
        .unwrap();
    });
}

/// A flow that waits for ever polls at each job, so a termination ends it and drops the queue.
#[test]
fn a_termination_ends_a_flow() {
    fn for_ever<'s>(
        cx: &mut Cx<'s>,
        state: Local<'s, JsArray>,
        value: Local<'s>,
        _rejected: bool,
    ) -> JsResult<()> {
        cx.await_host(value, for_ever, state)
    }
    each(|iso, label| {
        let t = iso.terminate_handle();
        iso.interrupt_handle()
            .request(Box::new(move || t.terminate()));
        iso.with_cx(|cx| {
            let s = state(cx, "x")?;
            cx.await_host(Local::int32(1), for_ever, s)
        })
        .unwrap();
        assert!(iso.with_cx_checkpoint(|_| Ok(())).is_err(), "{label}");
        assert_eq!(iso.rt.jobs.queue_len(), 0, "{label}");
    });
}

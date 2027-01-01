//! SELF-REACTION (`jobs::Derived`): a promise that `then` made is its own reaction
//! and its own reaction on a thenable. These tests look at the cells: which entry stands in a list
//! or in the queue, what an embedder's write of a slot can do, and what a promise keeps alive. The
//! order of the jobs, against node, is tested in `ep9_builtins` (`tests/promise_cells.rs`, group
//! `derived`). The isolates have the table `jobs::PROMISE_TABLE`, whose functions no step here may
//! call.

use super::jobs::{PROMISE_TABLE, below_a_pad, cell_alive, collect};
use super::{config, isolate, on_big_stack, take_output};
use crate::abi::PromiseState;
use crate::frame::{NULL, UNDEFINED, int32_bits};
use crate::jobs::{IN_CONTEXT, JobKind, PromiseObject, promise, reaction};
use crate::kinds::{self, cell_kind};
use crate::object::genf;
use crate::{
    Args, Cx, Dispatch, IntrinsicId, Isolate, IsolateConfig, JsObject, JsResult, Local,
    ObjectClass, PropertyDescriptor,
};

/// A fresh isolate with the Promise table, `print` and `give`.
fn new_isolate(stress: bool, generational: bool) -> Isolate {
    let mut c = IsolateConfig {
        builtins: Some(&PROMISE_TABLE),
        ..config(Dispatch::DEFAULT, stress)
    };
    c.heap.generational = generational;
    let mut iso = isolate(c);
    iso.register_host_function("give", 1, give);
    iso.register_host_function("look", 0, look);
    take_output();
    iso
}

/// Runs `f` in a fresh isolate, plain and under GC stress; the heap must verify after each.
fn each(f: fn(&mut Isolate, &str)) {
    for stress in [false, true] {
        on_big_stack(move || {
            let mut iso = new_isolate(stress, true);
            f(&mut iso, &format!("stress={stress}"));
            iso.collect_garbage();
            iso.verify_heap().unwrap();
        });
    }
}

/// `give(x)`: the global `gift` (a handler that returns a promise).
fn give<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    global(cx, "gift")
}

fn global<'s>(cx: &mut Cx<'s>, name: &str) -> JsResult<Local<'s>> {
    let g = cx.global();
    cx.get(g, name)
}

fn set_global<'s>(cx: &mut Cx<'s>, name: &str, v: impl Into<Local<'s>>) -> JsResult<()> {
    let g = cx.global();
    cx.set(g, name, v, true).map(|_| ())
}

/// A new pending promise of the current realm's %Promise%.
fn pending<'s>(cx: &mut Cx<'s>) -> Local<'s, JsObject> {
    let proto = cx.intrinsic(IntrinsicId::PromisePrototype);
    cx.new_promise(proto)
}

/// Slot `i` of a promise.
fn slot<'s>(cx: &mut Cx<'s>, p: impl Into<Local<'s, JsObject>>, i: usize) -> u64 {
    let v = cx.slot(p.into(), ObjectClass::Promise, i);
    v.expect("a promise").bits()
}

/// The role of a derived promise.
fn role<'s>(cx: &mut Cx<'s>, d: Local<'s, JsObject>) -> i32 {
    let flags = Local::<crate::JsValue>::from_bits(slot(cx, d, promise::FLAGS)).as_int32();
    flags.expect("flags") & promise::ROLE_MASK
}

/// The kind, the first operand and the marks (reject, own) of each queued job.
fn queued(cx: &mut Cx<'_>) -> Vec<(JobKind, u64, bool, bool)> {
    let jobs = cx.inner().rt().jobs.queued();
    jobs.iter()
        .map(|j| (j.kind, j.a, j.reject, j.own))
        .collect()
}

/// Asserts that `d` is in no list, and holds no handler and no neighbour.
fn assert_free<'s>(cx: &mut Cx<'s>, d: Local<'s, JsObject>, label: &str) {
    assert_eq!(role(cx, d), promise::NONE, "{label}");
    for i in [promise::NEXT, promise::HANDLER, promise::ARGUMENT] {
        assert_eq!(slot(cx, d, i), UNDEFINED, "{label}: slot {i}");
    }
}

/// `look()`: a job that stands behind the job of the global `d`, 2 times. The handler of `d` gave
/// the pending promise `gift`. At the first call the thenable job of `d` is the only one in the
/// queue; at the second `d` is its own reaction on `gift`, which `look` fulfills: then the queue has
/// the job that settles `d`.
fn look<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = global(cx, "d")?.as_object().expect("d");
    let gift = global(cx, "gift")?.as_object().expect("gift");
    if args.get(0).as_int32() == Some(1) {
        assert_eq!(queued(cx), [(JobKind::Thenable, d.bits(), false, true)]);
        assert_free(cx, d, "a thenable job");
        assert_eq!(cx.inner().rt().jobs.queued()[0].b, gift.bits());
        assert_eq!(slot(cx, gift, promise::REACTIONS), UNDEFINED);
        cx.enqueue_job(args.callee(), Local::int32(2))?;
    } else {
        assert_eq!(queued(cx), []);
        assert_eq!(role(cx, d), promise::WAIT);
        assert_eq!(slot(cx, gift, promise::REACTIONS), d.bits());
        cx.fulfill_promise(gift, Local::int32(42));
        assert_eq!(queued(cx), [(JobKind::Settle, d.bits(), false, true)]);
        assert_eq!(cx.inner().rt().jobs.queued()[0].b, int32_bits(42));
        assert_free(cx, d, "a settle job");
    }
    Ok(Local::undefined())
}

/// The life of `d = p.then(give)`: `d` stands in the list of p, then its reaction job and its thenable
/// job are queued, it stands in the list of the gift, and its last job settles it. Then it
/// holds nothing. The list of p runs from the newest entry to the oldest, a cell between 2 derived
/// promises, and the jobs run in the order of the calls.
#[test]
fn a_derived_promise_stands_in_each_list_itself() {
    each(|iso, label| {
        iso.with_cx(|cx| {
            let (print, give) = (global(cx, "print")?, global(cx, "give")?);
            let (p, gift) = (pending(cx), pending(cx));
            set_global(cx, "gift", gift)?;
            let d = cx.perform_promise_then_derived(p, give, Local::int32(5));
            set_global(cx, "d", d)?;
            assert_eq!(role(cx, d), promise::WAIT, "{label}");
            assert_eq!(slot(cx, d, promise::HANDLER), give.bits());
            assert_eq!(slot(cx, d, promise::ARGUMENT), UNDEFINED, "not callable");
            cx.perform_promise_then(p, print, Local::undefined(), None);
            let cell = slot(cx, p, promise::REACTIONS);
            assert_eq!(cell_kind(cell), kinds::ELEMENTS.get(), "{label}: a cell");
            let e = cx.perform_promise_then_derived(p, print, print);
            assert_eq!(slot(cx, p, promise::REACTIONS), e.bits(), "{label}");
            assert_eq!(slot(cx, e, promise::NEXT), cell, "{label}: newest first");
            let last = crate::object::list_get(cell, reaction::NEXT);
            assert_eq!(last, d.bits(), "{label}: then the oldest");
            cx.fulfill_promise(p, Local::int32(7));
            assert_eq!(slot(cx, p, promise::REACTIONS), UNDEFINED, "{label}");
            let jobs = [
                (JobKind::Reaction, d.bits(), false, true),
                (JobKind::Cell, cell, false, false),
                (JobKind::Reaction, e.bits(), false, true),
            ];
            assert_eq!(queued(cx), jobs, "{label}: oldest first");
            let next = crate::object::list_get(cell, reaction::NEXT);
            assert_eq!(next, UNDEFINED, "{label}: no neighbour");
            assert_free(cx, d, label);
            assert_free(cx, e, label);
            // The handler of d is called with 7 and gives `gift`; `look` runs behind e.
            let look = global(cx, "look")?;
            cx.enqueue_job(look, Local::int32(1))?;
            cx.perform_microtask_checkpoint()?;
            assert_eq!(take_output(), ["7", "7"], "{label}");
            assert_eq!(cx.promise_state(d)?, PromiseState::Fulfilled, "{label}");
            assert_eq!(cx.promise_result(d)?.as_int32(), Some(42), "{label}");
            assert_free(cx, d, label);
            assert_free(cx, e, label);
            Ok(())
        })
        .unwrap();
    });
}

/// In a context c (`jobs::IN_CONTEXT`): the first entry of a list holds c itself, with the mark behind it, and the ones after
/// it are cells with one field more. Each job has c in front of it. The result of a pending promise stays undefined.
#[test]
fn an_entry_holds_its_context() {
    each(|iso, label| {
        iso.with_cx(|cx| {
            let print = global(cx, "print")?;
            let (p, a, b) = (pending(cx), cx.new_object(), cx.new_object());
            cx.swap_async_context(a);
            let d = cx.perform_promise_then_derived(p, print, Local::undefined());
            assert_eq!(slot(cx, p, promise::REACTIONS), d.bits(), "{label}");
            assert_eq!(slot(cx, d, promise::NEXT), IN_CONTEXT, "{label}");
            assert_eq!(slot(cx, d, promise::RESULT), a.bits(), "{label}");
            assert!(cx.promise_result(d)?.is_undefined(), "{label}: pending");
            cx.swap_async_context(b);
            let e = cx.perform_promise_then_derived(p, print, Local::undefined());
            let cell = slot(cx, p, promise::REACTIONS);
            assert_eq!(cell_kind(cell), kinds::ELEMENTS.get(), "{label}: a cell");
            assert_eq!(crate::object::list_len(cell), reaction::COUNT_IN_CONTEXT);
            assert_eq!(crate::object::list_get(cell, reaction::CONTEXT), b.bits());
            assert_eq!(slot(cx, e, promise::RESULT), UNDEFINED, "{label}");
            cx.swap_async_context(Local::undefined());
            let f = cx.perform_promise_then_derived(p, print, Local::undefined());
            assert_eq!(slot(cx, p, promise::REACTIONS), f.bits(), "{label}: none");
            cx.fulfill_promise(p, Local::int32(3));
            let jobs = [
                (JobKind::Context, a.bits(), false, false),
                (JobKind::Reaction, d.bits(), false, true),
                (JobKind::Context, b.bits(), false, false),
                (JobKind::Cell, cell, false, false),
                (JobKind::Reaction, f.bits(), false, true),
            ];
            assert_eq!(queued(cx), jobs, "{label}");
            assert_free(cx, d, label);
            assert_eq!(slot(cx, d, promise::RESULT), UNDEFINED, "{label}");
            cx.perform_microtask_checkpoint()?;
            assert!(cx.async_context().is_undefined(), "{label}");
            assert_eq!(take_output(), ["3", "3", "3"], "{label}");
            Ok(())
        })
        .unwrap();
    });
}

/// In a context an object that waits in an `await` stands in the list with the link that it has without one: null, or the
/// entry before it (H14, "Generators"). The context is in the place of the resume mode until the job is made. An object
/// that a program can hold gets a cell behind another entry, as without a context.
#[test]
fn an_object_that_waits_holds_its_context() {
    each(|iso, label| {
        for reject in [false, true] {
            iso.with_cx(|cx| {
                let waiting = |cx: &mut Cx<'_>, mode| {
                    let proto = cx.intrinsic(IntrinsicId::ObjectPrototype).bits();
                    let none = UNDEFINED;
                    let rt = cx.inner().rt();
                    crate::object::new_generator(rt, proto, none, none, none, mode, 1)
                };
                let link = |g| crate::object::gen_regs(g).unwrap().get(genf::REGS_INPUT);
                let mode = |g| crate::object::gen_get(g, genf::RESUME_MODE);
                let (p, a, b) = (pending(cx), cx.new_object(), cx.new_object());
                let [f, h, i] = [(); 3].map(|()| waiting(cx, genf::MODE_ASYNC_FUNCTION));
                let g = waiting(cx, genf::MODE_ASYNC_GENERATOR);
                cx.swap_async_context(a);
                cx.perform_await(p, f);
                assert_eq!(slot(cx, p, promise::REACTIONS), f, "{label}");
                assert_eq!([link(f), mode(f)], [NULL, a.bits()], "{label}: alone");
                cx.swap_async_context(b);
                cx.perform_await(p, h);
                assert_eq!(slot(cx, p, promise::REACTIONS), h, "{label}");
                assert_eq!([link(h), mode(h)], [f, b.bits()], "{label}: behind");
                cx.perform_await(p, g);
                let cell = slot(cx, p, promise::REACTIONS);
                assert_eq!(cell_kind(cell), kinds::ELEMENTS.get(), "{label}: a cell");
                assert_eq!(crate::object::list_get(cell, reaction::NEXT), h, "{label}");
                assert_eq!(crate::object::list_get(cell, reaction::CONTEXT), b.bits());
                cx.swap_async_context(Local::undefined());
                cx.perform_await(p, i);
                let next = int32_bits(genf::RESUME_NEXT);
                assert_eq!([link(i), mode(i)], [cell, next], "{label}: no context");
                let q = pending(cx);
                cx.swap_async_context(a);
                let k = waiting(cx, genf::MODE_ASYNC_GENERATOR);
                cx.perform_await(q, k);
                assert_eq!([link(k), mode(k)], [NULL, a.bits()], "{label}: the first");
                cx.swap_async_context(Local::undefined());
                for p in [p, q] {
                    match reject {
                        false => cx.fulfill_promise(p, Local::int32(3)),
                        true => cx.reject_promise(p, Local::int32(3)),
                    }
                }
                let jobs = [
                    (JobKind::Context, a.bits(), false, false),
                    (JobKind::Await, f, reject, false),
                    (JobKind::Context, b.bits(), false, false),
                    (JobKind::Await, h, reject, false),
                    (JobKind::Context, b.bits(), false, false),
                    (JobKind::Await, g, reject, false),
                    (JobKind::Await, i, reject, false),
                    (JobKind::Context, a.bits(), false, false),
                    (JobKind::Await, k, reject, false),
                ];
                assert_eq!(queued(cx), jobs, "{label} {reject}");
                for g in [f, h, i, g, k] {
                    assert_eq!([link(g), mode(g)], [UNDEFINED, next], "{label}: free");
                }
                // (the objects have no code to run)
                let rt = cx.inner().rt();
                while rt.jobs.pop().is_some() {}
                Ok(())
            })
            .unwrap();
        }
    });
}

/// The mark in a list with no context in front of it: a value that the VM did not store.
#[test]
#[should_panic(expected = "the VM did not store")]
fn a_forged_mark_panics() {
    let mut iso = new_isolate(false, true);
    let _ = iso.with_cx(|cx| {
        let p = pending(cx);
        cx.set_slot(
            p,
            ObjectClass::Promise,
            promise::REACTIONS,
            Local::boolean(false),
        )?;
        cx.fulfill_promise(p, Local::int32(1));
        Ok(())
    });
}

/// `p.then(f)` where f gives a native promise allocates the 2 cells of its promise, 104 bytes: no
/// reaction, no job and no second reaction. A plain promise is 80 bytes. The difference of 2 runs
/// takes the cells of the run itself out; the heap counts whole holes, so a step may look 8 bytes
/// larger.
#[test]
fn a_then_allocates_only_its_promise() {
    fn allocated(n: i32, then: bool) -> u64 {
        on_big_stack(move || {
            let mut iso = new_isolate(false, true);
            let before = iso.gc_stats().allocated_bytes;
            iso.with_cx(|cx| {
                let give = global(cx, "give")?;
                let (p, gift) = (pending(cx), pending(cx));
                set_global(cx, "gift", gift)?;
                cx.fulfill_promise(p, Local::int32(1));
                for _ in 0..n {
                    if then {
                        cx.perform_promise_then_derived(p, give, Local::undefined());
                    } else {
                        pending(cx);
                    }
                }
                cx.perform_microtask_checkpoint()?;
                cx.fulfill_promise(gift, Local::int32(2));
                cx.perform_microtask_checkpoint()
            })
            .unwrap();
            iso.gc_stats().allocated_bytes - before
        })
    }
    for (then, want) in [(true, 104), (false, 80)] {
        let per = (allocated(100_000, then) - allocated(50_000, then)) / 50_000;
        assert!((want..=want + 8).contains(&per), "then={then}: {per} bytes");
    }
}

/// The message of the panic of `f`, or `None`. `f` runs in a fresh isolate.
fn panic_of(f: impl FnOnce(&mut Cx<'_>) -> JsResult<()> + Send + 'static) -> Option<String> {
    on_big_stack(move || {
        let mut iso = new_isolate(false, true);
        let run = std::panic::AssertUnwindSafe(|| iso.with_cx(f).map_err(|e| e.message).unwrap());
        let p = std::panic::catch_unwind(run).err()?;
        let text = p.downcast_ref::<String>().cloned();
        text.or_else(|| p.downcast_ref::<&str>().map(|s| (*s).to_owned()))
    })
}

/// An embedder can write each slot of a derived promise (`Cx::set_slot`). A value that would lead
/// the VM to a cell of another form panics in every build, at the first use of the slot, in the
/// list of a pending promise ("wait"). While a job for the promise is queued ("queue") nothing
/// reads its NEXT, HANDLER and ARGUMENT, so the write changes no job.
#[test]
fn a_forged_slot_of_a_derived_promise_panics() {
    const LIST: &str = "a forged promise reaction";
    let cases = [
        ("wait", promise::FLAGS, "0", LIST),
        ("wait", promise::FLAGS, "null", LIST),
        ("wait", promise::NEXT, "7", LIST),
        ("wait", promise::NEXT, "null", LIST),
        ("wait", promise::NEXT, "an object", LIST),
        ("wait", promise::NEXT, "a plain promise", LIST),
        ("wait", promise::NEXT, "itself", LIST),
        ("queue", promise::NEXT, "7", ""),
        ("queue", promise::NEXT, "an object", ""),
        ("queue", promise::NEXT, "itself", ""),
        ("queue", promise::HANDLER, "a pending reaction", ""),
        ("queue", promise::ARGUMENT, "a plain promise", ""),
        ("queue", promise::FLAGS, "0", ""),
        ("wait", promise::FLAGS, "3", "a forged promise state"),
    ];
    for (place, i, what, want) in cases {
        let text = panic_of(move |cx| {
            let print = global(cx, "print")?;
            let p = pending(cx);
            let d = cx.perform_promise_then_derived(p, print, Local::undefined());
            if place == "queue" {
                cx.fulfill_promise(p, Local::int32(1));
            }
            let v = match what {
                "0" => Local::int32(0),
                "3" => Local::int32(3),
                "7" => Local::int32(7),
                "null" => Local::null(),
                "an object" => cx.new_object().into(),
                "a plain promise" => pending(cx).into(),
                "itself" => d.into(),
                "a pending reaction" => {
                    let q = pending(cx);
                    cx.perform_promise_then(q, print, Local::undefined(), None);
                    cx.slot(q, ObjectClass::Promise, promise::REACTIONS)?
                }
                _ => unreachable!("{what}"),
            };
            cx.set_slot(d, ObjectClass::Promise, i, v)?;
            if what == "3" {
                cx.promise_state(d)?;
            } else if place == "wait" {
                cx.fulfill_promise(p, Local::int32(1));
            }
            cx.perform_microtask_checkpoint()
        });
        let ok = match want {
            "" => text.is_none(),
            _ => text.as_deref().is_some_and(|t| t.contains(want)),
        };
        assert!(ok, "{place}, slot {i}, {what}: {text:?}");
    }
    // The list slot of a promise takes a derived promise only while that one waits.
    for settled in [false, true] {
        let text = panic_of(move |cx| {
            let (p, q) = (pending(cx), pending(cx));
            let d = cx.perform_promise_then_derived(p, Local::undefined(), Local::undefined());
            cx.fulfill_promise(p, Local::int32(1));
            if settled {
                cx.perform_microtask_checkpoint()?;
            }
            cx.set_slot(q, ObjectClass::Promise, promise::REACTIONS, d)?;
            cx.fulfill_promise(q, Local::int32(2));
            Ok(())
        });
        let forged = text.as_deref().is_some_and(|t| t.contains(LIST));
        assert!(forged, "settled={settled}: {text:?}");
    }
}

/// A handler slot that holds a value that is not callable gives the TypeError of its call, which
/// rejects the promise: also a cell of the VM. (An async generator object, which a reaction cell
/// holds for an `await`, is not tried here: this crate has no front end to make one.)
#[test]
fn a_forged_handler_of_a_derived_promise_is_a_type_error() {
    each(|iso, label| {
        for what in ["an int32", "an object", "a list of the VM"] {
            iso.with_cx(|cx| {
                let print = global(cx, "print")?;
                let p = pending(cx);
                let d = cx.perform_promise_then_derived(p, print, print);
                let v = match what {
                    "an int32" => Local::int32(5),
                    "an object" => cx.new_object().into(),
                    _ => {
                        let q = pending(cx);
                        cx.perform_promise_then(q, print, Local::undefined(), None);
                        cx.slot(q, ObjectClass::Promise, promise::REACTIONS)?
                    }
                };
                cx.set_slot(d, ObjectClass::Promise, promise::HANDLER, v)?;
                cx.fulfill_promise(p, Local::int32(1));
                cx.perform_microtask_checkpoint()?;
                assert_eq!(cx.promise_state(d)?, PromiseState::Rejected, "{what}");
                let e = cx.promise_result(d)?;
                let text = cx.to_rust_string(e)?;
                assert!(text.contains("is not a function"), "{what}: {text}");
                assert_free(cx, d, label);
                Ok(())
            })
            .unwrap();
            iso.take_unhandled_rejections();
        }
    });
}

/// An embedder can make the resolving functions of a derived promise that still waits. Their
/// thenable job does not own the promise: it stays in the list where it is, and the reaction on the
/// thenable is a cell.
#[test]
fn an_embedder_resolves_a_derived_promise_that_waits() {
    each(|iso, label| {
        iso.with_cx(|cx| {
            let (p, t) = (pending(cx), pending(cx));
            let d = cx.perform_promise_then_derived(p, Local::undefined(), Local::undefined());
            let (resolve, _) = cx.create_resolving_functions(d);
            cx.call(resolve, Local::undefined(), &[t.into()])?;
            assert_eq!(queued(cx), [(JobKind::Thenable, d.bits(), false, false)]);
            assert_eq!(role(cx, d), promise::WAIT, "{label}");
            cx.perform_microtask_checkpoint()?;
            let r = slot(cx, t, promise::REACTIONS);
            assert_eq!(cell_kind(r), kinds::ELEMENTS.get(), "{label}: a cell");
            assert_eq!(slot(cx, p, promise::REACTIONS), d.bits(), "{label}");
            cx.fulfill_promise(t, Local::int32(9));
            cx.perform_microtask_checkpoint()?;
            assert_eq!(cx.promise_result(d)?.as_int32(), Some(9), "{label}");
            assert_eq!(slot(cx, p, promise::REACTIONS), d.bits(), "{label}");
            assert_eq!(role(cx, d), promise::WAIT, "{label}");
            Ok(())
        })
        .unwrap();
    });
}

/// Derived promises are of one realm, the first of the isolate. In another realm the new promise
/// has 3 slots and its reaction is a cell, also when no realm made a derived promise before: the
/// root of the home realm must not keep a realm that can be collected.
#[test]
fn another_realm_takes_a_reaction_cell() {
    each(|iso, label| {
        iso.with_cx(|cx| {
            let g = cx.create_realm()?;
            let print = global(cx, "print")?;
            let p = pending(cx);
            cx.perform_promise_then_derived(p, print, Local::undefined());
            let d = cx.with_realm(g, |cx| {
                Ok(cx.perform_promise_then_derived(p, print, Local::undefined()))
            })?;
            let r = slot(cx, p, promise::REACTIONS);
            assert_eq!(cell_kind(r), kinds::ELEMENTS.get(), "{label}: a cell");
            let past = crate::object::slot_count(d.bits());
            assert_eq!(past, promise::COUNT, "{label}: 3 slots");
            cx.fulfill_promise(p, Local::int32(3));
            cx.perform_microtask_checkpoint()?;
            assert_eq!(take_output(), ["3", "3"], "{label}");
            assert_eq!(cx.promise_state(d)?, PromiseState::Fulfilled, "{label}");
            Ok(())
        })
        .unwrap();
    });
    each(|iso, label| {
        iso.with_cx(|cx| {
            let g = cx.create_realm()?;
            let give = global(cx, "give")?;
            let (p, gift) = (pending(cx), pending(cx));
            set_global(cx, "gift", gift)?;
            let d = cx.with_realm(g, |cx| {
                Ok(cx.perform_promise_then_derived(p, give, Local::undefined()))
            })?;
            let r = slot(cx, p, promise::REACTIONS);
            assert_eq!(cell_kind(r), kinds::ELEMENTS.get(), "{label}: a cell");
            let home = |cx: &mut Cx<'_>| cx.inner().rt().jobs.home_realm();
            assert_eq!(home(cx), UNDEFINED, "{label}: no home realm yet");
            let e = cx.perform_promise_then_derived(p, Local::undefined(), Local::undefined());
            assert_eq!(slot(cx, p, promise::REACTIONS), e.bits(), "{label}: home");
            assert_eq!(home(cx), cx.inner().realm, "{label}: the first realm");
            cx.fulfill_promise(p, Local::int32(3));
            cx.perform_microtask_checkpoint()?;
            let r = slot(cx, gift, promise::REACTIONS);
            assert_eq!(cell_kind(r), kinds::ELEMENTS.get(), "{label}: a cell");
            assert_free(cx, e, label);
            cx.fulfill_promise(gift, Local::int32(4));
            cx.perform_microtask_checkpoint()?;
            assert_eq!(cx.promise_result(d)?.as_int32(), Some(4), "{label}");
            Ok(())
        })
        .unwrap();
    });
}

/// `d = p.then(f)` in the global `d`, with a new closure f and `p` in the global `p`; a weak handle
/// on f. The frames lie below a pad, so no later scan finds f in an old frame.
#[inline(never)]
fn a_waiting_promise(iso: &mut Isolate) -> ep9_heap::WeakHandle {
    below_a_pad(|| {
        iso.with_cx(|cx| {
            let p = pending(cx);
            let f = cx.new_builtin_closure(give, "f", 1, Local::undefined());
            let d = cx.perform_promise_then_derived(p, f, Local::undefined());
            set_global(cx, "p", p)?;
            set_global(cx, "d", d)?;
            let rt = cx.inner().rt();
            Ok(rt.heap.new_weak(crate::runtime::val(f.bits())))
        })
        .unwrap()
    })
}

/// A derived promise keeps its handlers while it waits, and not after its job ran.
#[test]
fn a_settled_derived_promise_lets_go_of_its_handler() {
    for generational in [false, true] {
        on_big_stack(move || {
            let mut iso = new_isolate(false, generational);
            let f = a_waiting_promise(&mut iso);
            collect(&iso);
            assert!(cell_alive(&iso, f), "it waits");
            below_a_pad(|| {
                iso.with_cx(|cx| {
                    let p = global(cx, "p")?.as_object().expect("p");
                    cx.fulfill_promise(p, Local::int32(1));
                    cx.perform_microtask_checkpoint()?;
                    let d = global(cx, "d")?.as_object().expect("d");
                    assert_eq!(cx.promise_state(d)?, PromiseState::Fulfilled);
                    Ok(())
                })
                .unwrap();
            });
            collect(&iso);
            assert!(!cell_alive(&iso, f), "generational={generational}: settled");
            iso.verify_heap().unwrap();
        });
    }
}

/// A termination drops the queue. A derived promise that JS holds and that had a job in it does not
/// keep the jobs behind it alive.
#[test]
fn a_dropped_queue_keeps_no_job_alive() {
    on_big_stack(|| {
        let mut iso = new_isolate(false, true);
        let behind = below_a_pad(|| {
            iso.with_cx(|cx| {
                let p = pending(cx);
                let d = cx.perform_promise_then_derived(p, Local::undefined(), Local::undefined());
                let e = cx.perform_promise_then_derived(p, Local::undefined(), Local::undefined());
                set_global(cx, "d", d)?;
                cx.fulfill_promise(p, Local::int32(1));
                let rt = cx.inner().rt();
                assert_eq!(rt.jobs.queue_head(), d.bits());
                Ok(rt.heap.new_weak(crate::runtime::val(e.bits())))
            })
            .unwrap()
        });
        collect(&iso);
        assert!(cell_alive(&iso, behind), "the queue keeps it");
        iso.rt.jobs.clear_queue();
        collect(&iso);
        assert!(!cell_alive(&iso, behind), "nothing keeps it");
        iso.verify_heap().unwrap();
    });
}

/// Minor collections between the steps: `d` and the promise that it waits for are old, the values,
/// the later entries and the queue are young. Each store of a young cell into an old entry has its
/// barrier (the verifier checks the remembered cells), and each job runs once, in order.
#[test]
fn old_derived_promises_hold_young_cells() {
    on_big_stack(|| {
        let mut iso = new_isolate(false, true);
        let minor = |iso: &Isolate| {
            iso.rt.heap.collect_minor();
            iso.verify_heap().unwrap();
        };
        iso.with_cx(|cx| {
            let (p, gift) = (pending(cx), pending(cx));
            let (give, print) = (global(cx, "give")?, global(cx, "print")?);
            let d = cx.perform_promise_then_derived(p, give, Local::undefined());
            let e = cx.perform_promise_then_derived(d, print, Local::undefined());
            for (name, v) in [("p", p), ("gift", gift), ("d", d), ("e", e)] {
                set_global(cx, name, v)?;
            }
            Ok(())
        })
        .unwrap();
        minor(&iso);
        minor(&iso);
        // p gets a young entry in front of the old d, then a young value.
        iso.with_cx(|cx| {
            let p = global(cx, "p")?.as_object().expect("p");
            let print = global(cx, "print")?;
            cx.perform_promise_then_derived(p, print, Local::undefined());
            Ok(())
        })
        .unwrap();
        minor(&iso);
        iso.with_cx(|cx| {
            let p = global(cx, "p")?.as_object().expect("p");
            let young = cx.new_string("a young value")?;
            cx.fulfill_promise(p, young);
            Ok(())
        })
        .unwrap();
        // The young value and the young job hang on old entries now.
        minor(&iso);
        iso.perform_microtask_checkpoint().unwrap();
        assert_eq!(take_output(), ["a young value"]);
        minor(&iso);
        iso.with_cx(|cx| {
            let gift = global(cx, "gift")?.as_object().expect("gift");
            let d = global(cx, "d")?.as_object().expect("d");
            assert_eq!(slot(cx, gift, promise::REACTIONS), d.bits());
            let young = cx.new_string("a second one")?;
            cx.fulfill_promise(gift, young);
            Ok(())
        })
        .unwrap();
        minor(&iso);
        iso.perform_microtask_checkpoint().unwrap();
        assert_eq!(take_output(), ["a second one"]);
        iso.collect_garbage();
        iso.verify_heap().unwrap();
    });
}

/// NO-THEN (`jobs::NoThen`): the second resolve with an object of one shape fills an entry, a new
/// `then` on the prototype chain makes the answer false at once, and a GC empties the table (it is
/// no root, so an entry may not outlive its shape).
#[test]
fn an_object_without_then_is_known_until_a_gc_or_a_change() {
    on_big_stack(|| {
        let mut iso = new_isolate(false, true);
        iso.with_cx(|cx| {
            let ctor = cx.intrinsic(IntrinsicId::Promise);
            let o = cx.new_object();
            cx.set(o, "x", Local::int32(1), true)?;
            let known = |cx: &Cx<'_>| cx.has_no_then(o.bits());
            for _ in 0..2 {
                assert!(!known(cx), "a new or an empty table");
                cx.promise_resolve(ctor, o)?;
                assert!(!known(cx), "the first resolve fills nothing");
                cx.promise_resolve(ctor, o)?;
                assert!(known(cx), "the second one does");
                cx.collect_garbage();
            }
            assert!(!known(cx), "a GC empties the table");
            for _ in 0..2 {
                cx.promise_resolve(ctor, o)?;
            }
            assert!(known(cx));
            cx.set_human_fast_paths(false);
            assert!(!known(cx), "the switch");
            cx.set_human_fast_paths(true);
            assert!(known(cx));
            let proto = cx.intrinsic(IntrinsicId::ObjectPrototype);
            cx.set(proto, "then", Local::int32(1), true)?;
            assert!(!known(cx), "a new property on the chain");
            Ok(())
        })
        .unwrap();
    });
}

/// NO-THEN: an own `then` that is undefined and fixed says nothing for the next object of the shape,
/// so the table refuses the shape. It walks once for a refused shape, and again after a GC.
#[test]
fn a_shape_with_a_then_of_its_own_is_refused_once() {
    on_big_stack(|| {
        let mut iso = new_isolate(false, true);
        iso.with_cx(|cx| {
            let ctor = cx.intrinsic(IntrinsicId::Promise);
            // Fixed; and one that can change with no change of the shape.
            for free in [false, true] {
                let o = cx.new_object();
                let then = PropertyDescriptor::data(Local::undefined(), free, free, free);
                assert!(cx.define_own_property(o, "then", then)?);
                let refused = |cx: &mut Cx<'_>| cx.inner().rt().jobs.refuses(o.bits());
                for _ in 0..2 {
                    cx.promise_resolve(ctor, o)?;
                    assert!(!refused(cx), "{free}: the first resolve asks nothing");
                    for _ in 0..3 {
                        cx.promise_resolve(ctor, o)?;
                        assert!(refused(cx) && !cx.has_no_then(o.bits()), "{free}");
                    }
                    cx.collect_garbage();
                    assert!(!refused(cx), "{free}: a GC empties the table");
                }
            }
            Ok(())
        })
        .unwrap();
    });
}

/// The thenable job in the job loop does what PerformPromiseThen does on the thenable: a fulfilled
/// one and a pending one are handled then, and nothing else of them changes.
#[test]
fn a_thenable_job_marks_the_thenable_as_handled() {
    each(|iso, label| {
        iso.with_cx(|cx| {
            let give = global(cx, "give")?;
            let (p, a, b) = (pending(cx), pending(cx), pending(cx));
            cx.fulfill_promise(p, Local::int32(1));
            cx.fulfill_promise(a, Local::int32(2));
            for gift in [a, b] {
                // The first one fills the places of the guards, the second one takes the lane.
                for _ in 0..2 {
                    let gift = if cx.promise_state(gift)? == PromiseState::Pending {
                        pending(cx)
                    } else {
                        let g = pending(cx);
                        cx.fulfill_promise(g, Local::int32(2));
                        g
                    };
                    set_global(cx, "gift", gift)?;
                    assert!(!cx.promise_is_handled(gift)?, "{label}");
                    let state = cx.promise_state(gift)?;
                    let d = cx.perform_promise_then_derived(p, give, Local::undefined());
                    cx.perform_microtask_checkpoint()?;
                    assert!(cx.promise_is_handled(gift)?, "{label}: {state:?}");
                    assert_eq!(cx.promise_state(gift)?, state, "{label}");
                    assert_eq!(cx.promise_state(d)?, state, "{label}: it follows");
                }
            }
            Ok(())
        })
        .unwrap();
    });
}

/// `Derived::fulfill` of `d` with 5, after a write of its flags.
fn forced<'s>(cx: &mut Cx<'s>, d: Local<'s, JsObject>, flags: Local<'s>) -> Option<u64> {
    cx.set_slot(d, ObjectClass::Promise, promise::FLAGS, flags)
        .expect("a slot");
    let derived = crate::jobs::Derived::of(d.bits()).expect("a derived promise");
    derived.fulfill(cx.inner().rt(), int32_bits(5))
}

/// `Derived::fulfill` takes a pending promise in no list, handled or not, and touches no other one:
/// not one that stands in a list, not a settled one, not one whose flags an embedder wrote.
#[test]
fn only_a_pending_promise_in_no_list_is_fulfilled_in_place() {
    each(|iso, label| {
        iso.with_cx(|cx| {
            let p = pending(cx);
            let d = cx.perform_promise_then_derived(p, Local::undefined(), Local::undefined());
            let free = promise::PENDING | promise::NONE;
            for flags in [
                promise::PENDING | promise::WAIT,
                promise::PENDING | promise::WAIT | promise::HANDLED,
                promise::FULFILLED | promise::NONE,
                promise::REJECTED | promise::NONE | promise::HANDLED,
                free | (1 << 30),
                -1,
            ] {
                assert_eq!(forced(cx, d, Local::int32(flags)), None, "{label}: {flags}");
                assert_eq!(slot(cx, d, promise::RESULT), UNDEFINED, "{label}: {flags}");
                assert_eq!(slot(cx, d, promise::FLAGS), int32_bits(flags), "{label}");
            }
            assert_eq!(forced(cx, d, Local::undefined()), None, "{label}: no int32");
            for (flags, after) in [
                (free, promise::FULFILLED),
                (
                    free | promise::HANDLED,
                    promise::FULFILLED | promise::HANDLED,
                ),
            ] {
                assert_eq!(
                    forced(cx, d, Local::int32(flags)),
                    Some(UNDEFINED),
                    "{label}"
                );
                assert_eq!(slot(cx, d, promise::RESULT), int32_bits(5), "{label}");
                assert_eq!(
                    slot(cx, d, promise::FLAGS),
                    int32_bits(after | promise::NONE)
                );
            }
            // The list of `p` must not name a promise in no list.
            cx.set_slot(
                p,
                ObjectClass::Promise,
                promise::REACTIONS,
                Local::undefined(),
            )
            .expect("a slot");
            Ok(())
        })
        .unwrap();
    });
}

/// A promise that a job fulfills in place keeps nothing of its list, with one entry or several.
#[test]
fn a_promise_fulfilled_in_place_lets_go_of_its_list() {
    each(|iso, label| {
        iso.with_cx(|cx| {
            let print = global(cx, "print")?;
            for count in [1, 3] {
                let p = pending(cx);
                let d = cx.perform_promise_then_derived(p, Local::undefined(), Local::undefined());
                let mut last = d;
                for _ in 0..count {
                    last = cx.perform_promise_then_derived(d, print, Local::undefined());
                }
                assert_eq!(slot(cx, d, promise::REACTIONS), last.bits(), "{label}");
                cx.fulfill_promise(p, Local::int32(count));
                cx.perform_microtask_checkpoint()?;
                assert_eq!(slot(cx, d, promise::REACTIONS), UNDEFINED, "{label}");
                assert_eq!(cx.promise_result(d)?.as_int32(), Some(count), "{label}");
                assert_free(cx, last, label);
            }
            assert_eq!(take_output(), ["1", "3", "3", "3"], "{label}");
            Ok(())
        })
        .unwrap();
    });
}

/// The kept strings of `Promise.allSettled` and the kept shape of the records are roots: nothing
/// else holds them between two uses.
#[test]
fn the_kept_strings_and_shapes_of_the_promise_functions_are_roots() {
    #[inline(never)]
    fn kept(iso: &mut Isolate) -> Vec<ep9_heap::WeakHandle> {
        below_a_pad(|| {
            iso.with_cx(|cx| {
                for on in [true, false] {
                    cx.settled_result(on, Local::int32(1))?;
                }
                let ctor = cx.intrinsic(IntrinsicId::Promise);
                cx.promise_with_resolvers(ctor)?;
                Ok(())
            })
            .unwrap();
            let rt = iso.cx.rt();
            let mut all = vec![
                rt.jobs.status(rt, true),
                rt.jobs.status(rt, false),
                crate::jobs::record_shape(rt),
            ];
            for o in [
                PromiseObject::Resolvers,
                PromiseObject::Fulfilled,
                PromiseObject::Rejected,
            ] {
                all.push(crate::jobs::kept_shape(rt, o).expect("a shape"));
            }
            all.iter()
                .map(|v| rt.heap.new_weak(crate::runtime::val(*v)))
                .collect()
        })
    }
    for generational in [false, true] {
        on_big_stack(move || {
            let mut iso = new_isolate(false, generational);
            let all = kept(&mut iso);
            collect(&iso);
            for (i, h) in all.into_iter().enumerate() {
                assert!(cell_alive(&iso, h), "{i}, generational={generational}");
            }
            iso.verify_heap().unwrap();
        });
    }
}

//! Tests of the RuntimeTable entry 30 `construct_site`, the construct of a site of T1 text (`t1_call.rs`,
//! `construct_site`), and of its text (`layout::construct_text`). Every test name starts with
//! `t1_site_construct_`. Each construct runs through the assembly ([`super::t1_site::construct`]) and through
//! entry 22, which is the way of T0, and [`Built`] is the same.
//!
//! | Test | It shows |
//! |---|---|
//! | `t1_site_construct_is_the_2_frames_of_the_t0_push` | base and derived constructors with form T code and in T0, 0 to 3 arguments, 0 to 3 formals, new.target the callee and another function, a site with a handler, a megamorphic one and one that counts: the 2 frames, the budget, the count of the site; the text makes each of them; the new object is a cell that the heap finds, and it lives over a GC |
//! | `t1_site_construct_leaves_the_rest_to_t0` | each way out of the text: budgets at the edges, no record, the record of another callee, a count at its end, no function, a host function, a function that is no constructor, a new.target that is none, a callee of another realm; with 2 realms the text makes each other one too, also with a new.target of another realm |
//! | `t1_site_construct_has_a_last_frame_that_fits` | the frame at the end of the stack, and 1 slot too few |
//! | `t1_site_construct_takes_the_first_shape` | a `prototype` that changes, one that is no object, a function in dictionary mode; more constructors than the table has places |
//! | `t1_site_construct_asks_the_heap_for_a_block` | an allocation buffer with no room: the object comes from the heap |

use super::t1_frame::{
    CALLEES, MARK, QUIET, Site, State, call_push, construct_sites, global, prepare_construct,
    program, set_record, setup_in, state, top,
};
use super::t1_lean::guarded_for;
use super::t1_site::{code, construct, each_way, set_limit, with_texts};

use crate::dispatch::DispatchKind;
use crate::error::FrameRef;
use crate::frame::{HEADER, HOLE, UNDEFINED, int32_bits, slot};
use crate::layout;
use crate::native::install_code_form;
use crate::object::{function_info, is_object};
use crate::tier::CodeForm;
use crate::{Dispatch, Isolate};

/// What a construct leaves.
#[derive(Debug, PartialEq)]
struct Built {
    result: u64,
    state: State,
    acc: u64,
    thrown: Option<String>,
    /// The Call slot.
    record: (u64, u64),
}

/// A construct of `callee` with `new_target` at a site.
#[derive(Clone, Copy)]
struct Case<'a> {
    site: &'a (Site, u32),
    callee: u64,
    new_target: u64,
    /// The Call slot before it.
    record: (u64, u64),
    budget: i64,
    /// The slots of the stack above the caller, or the whole stack.
    room: Option<usize>,
}

/// The construct `c` through entry 22, or through the site with whether the text made it.
fn one(iso: &mut Isolate, fp: *mut u64, c: Case<'_>, t0: bool) -> (Built, bool) {
    let (s, i) = c.site;
    set_record(iso, fp, *i, c.record.0, c.record.1);
    let cx = &mut iso.cx;
    prepare_construct(cx, fp, s, c.callee, c.new_target, c.budget);
    let limit = cx.stack_limit;
    if let Some(n) = c.room {
        set_limit(cx, top(fp).wrapping_add(n));
    }
    let (result, fast) = if t0 {
        (call_push(cx, fp, s), false)
    } else {
        construct(cx, fp, s, *i)
    };
    set_limit(cx, limit);
    let thrown = cx.rt().take_pending();
    let mut state = state(cx, fp);
    if result != 0 || thrown != 0 {
        (state.out_fp, state.out_pc) = (0, 0);
        state.words.clear();
    }
    if c.budget <= 0 {
        // Each poll gives another budget (`profile::budget_after_poll`).
        state.budget = 0;
    }
    let acc = if result == 0 && thrown == 0 {
        cx.tier.out_acc
    } else {
        0
    };
    let thrown =
        (thrown != 0).then(|| format!("{:?}", crate::error::describe_exception(cx, thrown)));
    let v = crate::feedback::vector(FrameRef(fp).info()).expect("a vector");
    let record = (crate::feedback::key(v, *i), crate::feedback::value(v, *i));
    (
        Built {
            result,
            state,
            acc,
            thrown,
            record,
        },
        fast,
    )
}

/// The object of the 2 frames of `out`, whose words become undefined, with the slots past the frame.
fn take_this(fp: *mut u64, out: &mut Built, what: &str) -> u64 {
    let nfp = core::ptr::with_exposed_provenance_mut::<u64>(out.state.out_fp);
    let at = (nfp.addr() - top(fp).addr()) / 8;
    let end = at + FrameRef(nfp).info().register_count as usize;
    // A GC reads each slot up to the end of the new frame, so the construct writes each one.
    let written = !out.state.words[..end].contains(&MARK);
    assert!(written, "{what}: a slot that nobody wrote");
    for g in &mut out.state.words[end..] {
        assert!([MARK, UNDEFINED].contains(g), "{what}: past the frame");
        *g = MARK;
    }
    let words = [layout::CONSTRUCT_FRAME_STUB, at].map(|f| {
        core::mem::replace(
            &mut out.state.words[f.strict_add_signed(slot::RECEIVER)],
            UNDEFINED,
        )
    });
    assert_eq!(words[0], words[1], "{what}: the receivers");
    words[0]
}

/// The construct `c` is the one of T0. True: the text made it.
fn equal(iso: &mut Isolate, fp: *mut u64, c: Case<'_>, what: &str) -> bool {
    let what = format!(
        "{what}, {} arguments, texts {}",
        c.site.0.args.len(),
        with_texts()
    );
    let (mut want, _) = one(iso, fp, c, true);
    let (mut got, fast) = one(iso, fp, c, false);
    if want.state.out_fp > fp.addr() && got.state.out_fp > fp.addr() {
        let [a, b] = [&mut want, &mut got].map(|o| take_this(fp, o, &what));
        if a != b {
            assert!(is_object(a) && is_object(b), "{what}: {a:#x} {b:#x}");
            let [x, y] = [a, b].map(crate::shape::shape_of);
            assert_eq!(x, y, "{what}: the shape");
        }
        if is_object(b) {
            let found = iso.rt.heap.find_cell(b as usize);
            assert_eq!(
                found.map(|c| c.addr() as u64),
                Some(b),
                "{what}: a cell of the heap"
            );
        }
    } else if want.result != got.result {
        // Each host construct made an object of its own.
        assert!(is_object(want.result) && is_object(got.result), "{what}");
        got.result = want.result;
    }
    let cell = crate::kinds::is_cell_bits;
    if cell(want.record.1) && cell(got.record.1) {
        // A handler that this construct made.
        got.record.1 = want.record.1;
    }
    assert_eq!(got.record, want.record, "{what}: the site");
    assert_eq!(got, want, "{what}");
    fast
}

/// The construct `c` is the one of T0, and the text makes it if `direct`: at the second try, when a block of the
/// allocation buffer ends at the first one.
fn check(iso: &mut Isolate, fp: *mut u64, c: Case<'_>, what: &str, direct: bool) {
    let direct = direct && with_texts();
    let fast = equal(iso, fp, c, what) || (direct && equal(iso, fp, c, what));
    assert_eq!(fast, direct, "{what}: the text");
}

/// [`setup_in`] with form T code for the classes too.
fn start(code_too: bool) -> (Isolate, *mut u64, Vec<(Site, u32)>) {
    let (mut iso, fp) = setup_in(Dispatch::Match, false, code_too, None);
    iso.cx.feedback_threshold = u32::MAX;
    for (i, name) in ["C", "D"].into_iter().enumerate() {
        let f = global(&iso, name);
        if code_too {
            install(&iso, f, CALLEES.len() + i);
        } else {
            crate::feedback::ensure(&iso.rt, 0, function_info(f));
        }
    }
    let sites = construct_sites(fp);
    assert_eq!(sites.len(), 4);
    (iso, fp, sites)
}

/// Gives `f` its vector and the form T code [`code`]`(i)`.
fn install(iso: &Isolate, f: u64, i: usize) {
    let (fi, at) = (function_info(f), code(i));
    crate::feedback::ensure(&iso.rt, 0, fi);
    let (kind, form) = (DispatchKind::Baseline, CodeForm::Threaded);
    // SAFETY: nothing calls the function while it has the fake range.
    unsafe { install_code_form(&iso.rt, fi, kind, form, at..at + 1) }.unwrap();
}

/// The record of a site after T0 made some constructs of `f` there: with a handler for a base class.
fn learned(iso: &mut Isolate, fp: *mut u64, site: &(Site, u32), f: u64) -> (u64, u64) {
    let mut record = (UNDEFINED, int32_bits(0));
    for _ in 0..8 {
        let c = Case {
            site,
            callee: f,
            new_target: f,
            record,
            budget: QUIET,
            room: None,
        };
        record = one(iso, fp, c, true).0.record;
    }
    record
}

#[test]
fn t1_site_construct_is_the_2_frames_of_the_t0_push() {
    guarded_for(120, || {
        each_way(|| {
            for code_too in [true, false] {
                frames_equal(code_too);
            }
        });
    });
}

fn frames_equal(code_too: bool) {
    let (mut iso, fp, sites) = start(code_too);
    let names = CALLEES.map(|c| c.0).into_iter().chain(["C", "D"]);
    let others = ["s2", "t3"].map(|n| global(&iso, n));
    for f in others {
        crate::call::construct_receiver(&mut iso.cx, f, f).unwrap();
    }
    let mut handlers = 0;
    for name in names {
        let f = global(&iso, name);
        let other = others[usize::from(name == "s2")];
        for site in &sites {
            let seen = learned(&mut iso, fp, site, f);
            assert_eq!(seen.0, f, "{name}");
            let handler = crate::kinds::is_cell_bits(seen.1);
            assert_eq!(handler, name != "D", "{name}: a handler");
            handlers += u32::from(handler);
            let count = int32_bits(5);
            for (new_target, record, kind) in [
                (f, seen, "seen"),
                (f, (HOLE, count), "megamorphic"),
                (other, (f, count), "super"),
                (other, (HOLE, int32_bits(0)), "megamorphic super"),
            ] {
                let c = Case {
                    site,
                    callee: f,
                    new_target,
                    record,
                    budget: QUIET,
                    room: None,
                };
                let what = format!("{name}, {kind}, code {code_too}");
                check(&mut iso, fp, c, &what, true);
                let v = crate::feedback::vector(FrameRef(fp).info()).unwrap();
                let now = crate::feedback::value(v, site.1);
                let up = if crate::kinds::is_cell_bits(record.1) {
                    0
                } else {
                    1
                };
                assert_eq!(now, record.1 + up, "{what}: the count");
            }
        }
    }
    assert_eq!(handlers, 9 * 4);
    // The frames of the last construct are there: a GC keeps the object that only they have.
    let (f, site) = (global(&iso, "s3"), &sites[1]);
    let record = learned(&mut iso, fp, site, f);
    let c = Case {
        site,
        callee: f,
        new_target: f,
        record,
        budget: QUIET,
        room: None,
    };
    let (mut out, _) = one(&mut iso, fp, c, false);
    let nfp = core::ptr::with_exposed_provenance_mut::<u64>(out.state.out_fp);
    let this = take_this(fp, &mut out, "a GC");
    let shape = crate::shape::shape_of(this);
    iso.cx.rt().stack().set_fp(nfp);
    iso.collect_garbage();
    let found = iso.rt.heap.find_cell(this as usize);
    assert_eq!(found.map(|c| c.addr() as u64), Some(this));
    assert_eq!(crate::shape::shape_of(this), shape);
    iso.cx.rt().stack().set_fp(fp);
}

#[test]
fn t1_site_construct_leaves_the_rest_to_t0() {
    guarded_for(120, || {
        each_way(|| {
            the_rest(false);
            the_rest(true);
        });
    });
}

fn the_rest(realms: bool) {
    let (mut iso, fp, sites) = start(true);
    let site = &sites[1];
    let [f, g, d, host, cold] = ["s1", "t2", "D", "host", "cold"].map(|n| global(&iso, n));
    let seen = learned(&mut iso, fp, site, f);
    learned(&mut iso, fp, site, g);
    let mega = (HOLE, int32_bits(5));
    let count = (f, int32_bits(5));
    let top_count = int32_bits(i32::MAX);
    // (what, the constructor, new.target, the record, the budget, the text makes it)
    let mut cases = vec![
        ("the usual one", f, f, seen, QUIET, true),
        ("the last unit but 1", f, f, seen, 2, true),
        ("the last unit", f, f, seen, 1, false),
        ("a poll", f, f, seen, 0, false),
        ("a negative budget", f, f, seen, -3, false),
        ("the last unit, derived", d, d, mega, 1, false),
        ("no record", f, f, (UNDEFINED, int32_bits(0)), QUIET, false),
        ("a site with no handler yet", f, f, count, QUIET, false),
        (
            "the record of another one",
            f,
            f,
            (g, int32_bits(5)),
            QUIET,
            false,
        ),
        (
            "a derived class at the site of another one",
            d,
            d,
            (g, int32_bits(5)),
            QUIET,
            false,
        ),
        ("a count at its end", f, g, (f, top_count), QUIET, false),
        (
            "a megamorphic count at its end",
            d,
            d,
            (HOLE, top_count),
            QUIET,
            false,
        ),
        ("a host function", host, host, mega, QUIET, false),
        ("no vector", cold, cold, mega, QUIET, false),
        ("undefined", UNDEFINED, UNDEFINED, mega, QUIET, false),
        ("a number", int32_bits(5), int32_bits(5), mega, QUIET, false),
        (
            "an object",
            global(&iso, "O"),
            global(&iso, "O"),
            mega,
            QUIET,
            false,
        ),
        (
            "derived, new.target another one",
            d,
            f,
            (d, int32_bits(5)),
            QUIET,
            true,
        ),
    ];
    if realms {
        let other = iso.with_cx(|cx| {
            let b = cx.create_realm()?;
            cx.with_realm(b, |cx| {
                cx.run_script(program(), "t1sc-other.js").map(|_| ())
            })?;
            cx.get(b, "s1").map(|v| v.bits())
        });
        let other = other.unwrap();
        install(&iso, other, CALLEES.len() + 2);
        crate::call::construct_receiver(&mut iso.cx, other, other).unwrap();
        cases.push(("another realm", other, other, mega, QUIET, false));
        // The function is the one that runs, so its realm counts (as in `native::construct_frame`).
        cases.push(("another realm as new.target", f, other, mega, QUIET, true));
    }
    for (what, callee, new_target, record, budget, direct) in cases {
        let c = Case {
            site,
            callee,
            new_target,
            record,
            budget,
            room: None,
        };
        let what = format!("{what}, realms {realms}");
        check(&mut iso, fp, c, &what, direct);
    }
}

#[test]
fn t1_site_construct_has_a_last_frame_that_fits() {
    guarded_for(120, || {
        each_way(|| {
            for code_too in [true, false] {
                let (mut iso, fp, sites) = start(code_too);
                for (name, formals) in [("s0", 0), ("t3", 3), ("C", 0), ("D", 2)] {
                    let f = global(&iso, name);
                    let registers = function_info(f).register_count as usize;
                    for site in &sites {
                        let record = learned(&mut iso, fp, site, f);
                        let frame = site.0.args.len().max(formals) + 1 + HEADER + registers;
                        let size = layout::CONSTRUCT_FRAME_STUB + frame;
                        for (room, fits) in [(size, true), (size - 1, false)] {
                            let room = Some(room);
                            let c = Case {
                                site,
                                callee: f,
                                new_target: f,
                                record,
                                budget: QUIET,
                                room,
                            };
                            let what = format!("{name}, fits {fits}, code {code_too}");
                            check(&mut iso, fp, c, &what, fits);
                        }
                    }
                }
            }
        });
    });
}

#[test]
fn t1_site_construct_takes_the_first_shape() {
    guarded_for(120, || {
        each_way(|| {
            let (mut iso, fp, sites) = start(true);
            let [f, object, d] = ["s2", "O", "D"].map(|n| global(&iso, n));
            let site = &sites[2];
            let mega = (HOLE, int32_bits(5));
            let run = |iso: &mut Isolate, callee: u64, new_target: u64, what: &str| {
                let c = Case {
                    site,
                    callee,
                    new_target,
                    record: mega,
                    budget: QUIET,
                    room: None,
                };
                equal(iso, fp, c, what)
            };
            let proto = |iso: &Isolate| {
                let words = state(&iso.cx, fp).words;
                let this = words[(layout::CONSTRUCT_FRAME_STUB as isize + slot::RECEIVER) as usize];
                crate::object::proto_of(this)
            };
            learned(&mut iso, fp, site, f);
            assert_eq!(run(&mut iso, f, f, "the first shape"), with_texts());
            let key = iso.rt.atom(crate::runtime::Atom::Prototype);
            // T0 takes the new shape in `equal` first, so the site finds it, but for a value that is no object.
            assert!(crate::props::own_replace(&iso.rt, f, key, object));
            run(&mut iso, f, f, "another prototype");
            assert_eq!(proto(&iso), object);
            // The entry has the shape of the old one.
            let old = crate::object::new_array(&iso.rt, 0);
            assert!(crate::props::own_replace(&iso.rt, f, key, old));
            let c = Case {
                site,
                callee: f,
                new_target: f,
                record: mega,
                budget: QUIET,
                room: None,
            };
            let (out, fast) = one(&mut iso, fp, c, false);
            assert!(out.result == 0 && !fast, "the old prototype");
            assert_eq!(proto(&iso), old);
            assert!(crate::props::own_replace(&iso.rt, f, key, int32_bits(3)));
            assert!(!run(&mut iso, f, f, "a prototype that is no object"));
            assert!(crate::props::own_replace(&iso.rt, f, key, object));
            crate::props::to_dictionary(&iso.rt, f);
            run(&mut iso, f, f, "dictionary mode");
            assert_eq!(proto(&iso), object);
            run(&mut iso, d, f, "derived, dictionary mode");
            // Many constructors: each has 1 of 2 places.
            let many: Vec<u64> = iso
                .with_cx(|cx| {
                    cx.run_script(program(), "t1sc-1.js")?;
                    let g = cx.global();
                    let mut all = Vec::new();
                    for i in 0..600 {
                        if i % 60 == 0 {
                            cx.run_script(program(), "t1sc-2.js")?;
                        }
                        let name = ["s0", "s1", "s3", "C"][i % 4];
                        let v = cx.get(g, name)?;
                        cx.create_data_property(g, format!("k{i}").as_str(), v)?;
                        all.push(v.bits());
                    }
                    Ok(all)
                })
                .unwrap();
            for (i, &g) in many.iter().enumerate() {
                crate::feedback::ensure(&iso.rt, 0, function_info(g));
                run(&mut iso, g, g, &format!("constructor {i}"));
            }
        });
    });
}

#[test]
fn t1_site_construct_asks_the_heap_for_a_block() {
    guarded_for(120, || {
        each_way(|| {
            let (mut iso, fp, sites) = start(true);
            let (f, site) = (global(&iso, "s1"), &sites[1]);
            let record = learned(&mut iso, fp, site, f);
            let c = Case {
                site,
                callee: f,
                new_target: f,
                record,
                budget: QUIET,
                room: None,
            };
            let (mut made, mut last, mut left) = (0u32, 0u64, 0u32);
            // Some blocks of the allocation buffer.
            while left < 8 {
                let (mut out, fast) = one(&mut iso, fp, c, false);
                assert_eq!((out.result, out.state.budget), (0, QUIET - 1));
                let this = take_this(fp, &mut out, "a block");
                assert!(is_object(this) && this != last);
                last = this;
                made += 1;
                left += u32::from(!fast);
                assert!(made < 1 << 20, "no block ends");
                if !with_texts() && made > 5000 {
                    break;
                }
            }
            assert!(!with_texts() || made > 100, "{made}");
        });
    });
}

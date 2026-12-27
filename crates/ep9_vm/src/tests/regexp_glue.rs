//! Tests of the RegExp glue (RX-GLUE-FAST; `regexp.rs` section "the glue caches",
//! `abi/regexp.rs` part 2). ep9_vm tests have no RegExp builtins (no `%RegExp.prototype%`),
//! so the exec and method guards are tested in `ep9_builtins/tests/regexp_glue.rs` with JS
//! and node's lines; these tests drive the rest from Rust.
//!
//! | Test | Shows |
//! |---|---|
//! | `a_new_regexp_takes_the_cached_shape_and_flags_text` | a new RegExp object has the cached shape (`lastIndex` in its one in-object field, {w}), its slots and its `lastIndex`; a null prototype too; with the fast paths off, the layout of b4224644 (no in-object field) with the same slots and property |
//! | `the_glue_caches_are_empty_after_each_collection` | a minor and a major collection each empty every glue cache (no cached Value outlives a GC point) |
//! | `the_program_index_finds_a_pattern_by_its_string` | the second use of one pattern string with one flag set is an index hit; another string of the same text, other flags, a collection, the fast paths off: no hit; two patterns in one index entry keep their own programs; no compile in any of these |
//! | `last_index_is_read_and_written_in_place` | `Cx::regexp_last_index` and `Cx::regexp_set_last_index` on a fast shape and in dictionary mode, read-only (no store), on an object that is not a RegExp and with the fast paths off (the caller's spec steps) |
//! | `a_match_result_has_the_spec_properties` | `Cx::regexp_match_array`: elements, `length`, the key order, `index`, `input`, `groups`, `indices`, the attributes, one shape for two results; a pattern with a named group and the fast paths off give `None` |
//! | `spans_up_to_four_stay_in_place` | the spans of 0 to 5 groups (in place up to 4, then a `Vec`), the same record either way |
//! | `the_last_match_agrees_with_the_record` | `Cx::regexp_exec_last`, `regexp_last_span` and `regexp_last_array` against `Cx::regexp_exec` on patterns with 0 to 12 groups, names, names twice; a miss keeps the last match |
//! | `a_string_for_the_pattern_leaves_no_note` | the forms of `match` and `search` give a String back with no note: the builtin asks for the RegExp that it makes; for a RegExp they leave the note |
//! | `the_forms_know_no_receiver_when_the_shape_is_dead` | after a collection that found no RegExp object, `Plain::object` is 0, the shape id of a string: no form takes a string, a symbol or a BigInt for a RegExp object |
//! | `the_copy_of_a_rope_is_work_for_the_next_poll` | an exec that makes a rope flat takes units of the interrupt budget by its length, so that a collection that waits for a poll does not wait long; the next exec of the string takes none |
//! | `a_batch_is_the_global_loop` | `Cx::regexp_exec_batch` against a loop of `Cx::regexp_exec`: empty matches, surrogate pairs with `u`, sticky, more than 64 matches |

use super::{config, isolate};
use crate::abi::{MatchRecord, ObjectClass};
use crate::abi::{RegExpIds, RegExpUse};
use crate::regexp::ready;
use crate::regexp::{Spans, slot};
use crate::runtime::Runtime;
use crate::{
    BatchEnd, BuiltinId, Cx, Dispatch, IntrinsicId, Isolate, JsObject, Local, MatchBatch, builtins,
    leaf, shape,
};

/// Runs `f` with a builtin-ABI context of a fresh isolate, then collects and verifies the
/// heap. `stress`: a collection before every allocation, then the heap verifier.
fn with_cx<R>(stress: bool, f: impl FnOnce(&mut Cx<'_>, &Runtime) -> R) -> R {
    let mut iso = isolate(config(Dispatch::DEFAULT, stress));
    let out = {
        let iso: &mut Isolate = &mut iso;
        let mut cx = Cx::new(&mut iso.cx);
        f(&mut cx, &iso.rt)
    };
    iso.collect_garbage();
    iso.verify_heap().unwrap();
    out
}

/// A RegExp with pattern `p`, flags `f` and prototype `proto`.
fn re<'s>(cx: &mut Cx<'s>, proto: Local<'s>, p: &str, f: &str) -> Local<'s, JsObject> {
    let (p, f) = (cx.new_string(p).unwrap(), cx.new_string(f).unwrap());
    cx.regexp_create(proto, p, f).unwrap()
}

/// Internal slot `i` of the RegExp `r` as Rust text.
fn slot_text<'s>(cx: &mut Cx<'s>, r: Local<'s, JsObject>, i: usize) -> String {
    let v = cx.slot(r, ObjectClass::RegExp, i).unwrap();
    cx.to_rust_string(v).unwrap()
}

/// `v` as Rust text.
fn text<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> String {
    cx.to_rust_string(v).unwrap()
}

/// The own `lastIndex` of `r`: its value as text and its attributes (w, e, c).
fn last_index_prop<'s>(cx: &mut Cx<'s>, r: Local<'s, JsObject>) -> (String, [bool; 3]) {
    let d = cx.get_own_property(r, "lastIndex").unwrap().unwrap();
    let v = d.value.unwrap();
    let a = [d.writable, d.enumerable, d.configurable].map(|b| b.unwrap());
    (text(cx, v), a)
}

#[test]
fn a_new_regexp_takes_the_cached_shape_and_flags_text() {
    for stress in [false, true] {
        with_cx(stress, |cx, _rt| {
            let proto = cx.new_object().value();
            let a = re(cx, proto, "a(b)", "gi");
            let b = re(cx, proto, "a(b)", "gi");
            let s = shape::shape_of(a.bits());
            assert_eq!(s, shape::shape_of(b.bits()), "one shape (stress={stress})");
            assert!(!shape::is_dictionary(s));
            assert_eq!((shape::count(s), shape::capacity(s)), (1, 1));
            assert_eq!(shape::proto(s), proto.bits());
            for r in [a, b] {
                assert_eq!(slot_text(cx, r, slot::SOURCE), "a(b)");
                assert_eq!(slot_text(cx, r, slot::FLAGS), "gi");
                // 6 = g + i, plus 256 = [[LegacyFeaturesEnabled]].
                assert_eq!(slot_text(cx, r, slot::RECORD), "262");
                assert_eq!(last_index_prop(cx, r), ("0".into(), [true, false, false]));
            }
            if !stress {
                // One flags string per flag set in a GC epoch.
                let fa = cx.slot(a, ObjectClass::RegExp, slot::FLAGS).unwrap();
                let fb = cx.slot(b, ObjectClass::RegExp, slot::FLAGS).unwrap();
                assert_eq!(fa.bits(), fb.bits());
            }
            // A null prototype.
            let n = re(cx, Local::null(), "x", "y");
            let ns = shape::shape_of(n.bits());
            assert_eq!((shape::count(ns), shape::capacity(ns)), (1, 1));
            assert_eq!(shape::proto(ns), Local::null().bits());
            assert_eq!(last_index_prop(cx, n), ("0".into(), [true, false, false]));
            // The fast paths off: the layout of b4224644, the same slots and property.
            cx.set_human_fast_paths(false);
            let c = re(cx, proto, "a(b)", "gi");
            cx.set_human_fast_paths(true);
            let cs = shape::shape_of(c.bits());
            assert_eq!((shape::count(cs), shape::capacity(cs)), (1, 0));
            assert_eq!(slot_text(cx, c, slot::FLAGS), "gi");
            assert_eq!(slot_text(cx, c, slot::RECORD), "262");
            assert_eq!(last_index_prop(cx, c), ("0".into(), [true, false, false]));
            let s = cx.new_string("xAB").unwrap();
            for r in [a, b, c] {
                let m = cx.regexp_exec(r, s, 0).unwrap().unwrap();
                assert_eq!((m.start(), m.end(), m.get(1)), (1, 3, Some((2, 3))));
            }
        });
    }
}

/// Overwrites 256 KiB of stack below the caller (for dead-cell GC sweep tests).
#[inline(never)]
fn scrub_stack() {
    let mut words = [0usize; 1 << 15];
    core::hint::black_box(&mut words);
}

/// Runs `f` with 64 KiB of zeros between its frames and the caller's.
#[inline(never)]
fn below_a_pad<R>(f: impl FnOnce() -> R) -> R {
    let mut pad = [0u8; 64 << 10];
    core::hint::black_box(&mut pad);
    let r = f();
    core::hint::black_box(&mut pad);
    r
}

#[test]
fn the_glue_caches_retain_live_entries_and_sweep_dead_ones() {
    let mut iso = isolate(config(Dispatch::DEFAULT, false));
    // Live entries survive both minor and major collections (RX-GLUE-EPOCH).
    iso.with_cx(|cx| {
        let proto = cx.new_object().value();
        let pat = cx.new_string("(a)").unwrap();
        let flags = cx.new_string("g").unwrap();
        let r = cx.regexp_create(proto, pat, flags).unwrap();
        let s = cx.new_string("xa").unwrap();
        let m = cx.regexp_exec(r, s, 0)?.unwrap();
        let li = cx.regexp_last_index(r).unwrap();
        assert!(cx.regexp_set_last_index(r, li));
        let a = cx.regexp_match_array(s, &m, None)?.unwrap();
        core::hint::black_box((proto, pat, r, a));
        Ok(())
    })
    .unwrap();
    // Hold `p` alive across minor and major GCs and verify its program index entry survives.
    let p = crate::object::new_string(&iso.rt, "live_pat(x)");
    let make = |iso: &mut Isolate, p: u64, f: &str| {
        iso.with_cx(|cx| {
            let p: Local<'_> = Local::from_bits(p);
            let (proto, f) = (cx.new_object(), cx.new_string(f)?);
            cx.regexp_create(proto, p.as_string().unwrap(), f)?;
            Ok(())
        })
        .unwrap();
    };
    make(&mut iso, p, "g");
    let h0 = iso.rt.regexp_programs.fast_hits();
    for minor in [true, false] {
        if minor {
            iso.rt.heap.collect_minor();
        } else {
            iso.collect_garbage();
        }
        assert!(
            !iso.rt.regexp_programs.glue_is_empty(),
            "live entries survive collection (minor={minor})"
        );
        assert!(
            iso.rt.regexp_programs.glue_all_live(&iso.rt),
            "no dead cell stays in glue (minor={minor})"
        );
        make(&mut iso, p, "g");
    }
    assert_eq!(
        iso.rt.regexp_programs.fast_hits(),
        h0 + 2,
        "live pattern hits the program index across minor and major GC"
    );
    core::hint::black_box(p);
    // Dead pattern strings are swept from the glue on major GC (never left dangling).
    // Insert 32 ephemeral patterns into the direct-mapped glue table while keeping all
    // 32 rooted on the stack inside `below_a_pad` so no mid-loop minor GC sweeps them early, and
    // assert >= 16 distinct slots (P(< 16) < 10^-18 under SipHash) before scrubbing & collecting.
    below_a_pad(|| {
        iso.with_cx(|cx| {
            let proto = cx.new_object().value();
            let mut held = [0u64; 32];
            for (i, slot) in held.iter_mut().enumerate() {
                let pat = cx.new_string(&format!("ephemeral_{i}+")).unwrap();
                *slot = pat.bits();
                let flags = cx.new_string("i").unwrap();
                let _ = cx.regexp_create(proto, pat, flags)?;
            }
            core::hint::black_box(&held);
            Ok(())
        })
        .unwrap();
    });
    let populated = iso.rt.regexp_programs.glue_program_count();
    assert!(
        populated >= 16,
        "expected >= 16 distinct glue entries for 32 ephemeral patterns, got {populated}"
    );
    scrub_stack();
    iso.collect_garbage();
    assert!(iso.rt.regexp_programs.glue_all_live(&iso.rt));
    assert!(
        iso.rt.regexp_programs.glue_program_count() <= 2,
        "ephemeral dead pattern entries were swept"
    );
    iso.verify_heap().unwrap();
}

#[test]
fn the_program_index_finds_a_pattern_by_its_string() {
    let mut iso = isolate(config(Dispatch::DEFAULT, false));
    let t = |iso: &Isolate| {
        let p = &iso.rt.regexp_programs;
        (p.compiles(), p.fast_hits())
    };
    // `make(p, f)`: a RegExp of the pattern string `p` (bits) and flags `f`.
    fn make(iso: &mut Isolate, p: u64, f: &str) {
        iso.with_cx(|cx| {
            let p: Local<'_> = Local::from_bits(p);
            let (proto, f) = (cx.new_object(), cx.new_string(f)?);
            cx.regexp_create(proto, p.as_string().unwrap(), f)?;
            Ok(())
        })
        .unwrap();
    }
    let p = crate::object::new_string(&iso.rt, "a+(b)");
    let (c0, h0) = t(&iso);
    make(&mut iso, p, "g");
    assert_eq!(t(&iso), (c0 + 1, h0), "a new pattern compiles");
    make(&mut iso, p, "g");
    assert_eq!(t(&iso), (c0 + 1, h0 + 1), "the same string: an index hit");
    let q = crate::object::new_string(&iso.rt, "a+(b)");
    make(&mut iso, q, "g");
    assert_eq!(
        t(&iso),
        (c0 + 1, h0 + 1),
        "another string of the text: the LRU"
    );
    make(&mut iso, p, "gi");
    assert_eq!(t(&iso), (c0 + 2, h0 + 1), "other flags compile");
    make(&mut iso, p, "gi");
    assert_eq!(t(&iso), (c0 + 2, h0 + 2));
    // A live pattern survives minor GC in the program index (RX-GLUE-EPOCH): `p` with "gi"
    // stays cached across the minor collection; `p` with "g" was displaced by `q` above.
    iso.rt.heap.collect_minor();
    assert!(iso.rt.regexp_programs.glue_all_live(&iso.rt));
    make(&mut iso, p, "gi");
    assert_eq!(
        t(&iso),
        (c0 + 2, h0 + 3),
        "live (p, gi) still hits after minor GC"
    );
    make(&mut iso, p, "g");
    assert_eq!(t(&iso), (c0 + 2, h0 + 3), "displaced by q");
    make(&mut iso, p, "g");
    assert_eq!(t(&iso), (c0 + 2, h0 + 4));
    // The fast paths off: no index.
    iso.with_cx(|cx| {
        cx.set_human_fast_paths(false);
        Ok(())
    })
    .unwrap();
    make(&mut iso, p, "g");
    assert_eq!(t(&iso), (c0 + 2, h0 + 4), "the fast paths off");
    iso.with_cx(|cx| {
        cx.set_human_fast_paths(true);
        Ok(())
    })
    .unwrap();
    // Two patterns in one index entry (one cache hash, one flag set): each keeps its program.
    use crate::string::testing;
    let a = crate::object::new_string(&iso.rt, "x+");
    let b = crate::object::new_string(&iso.rt, "y+");
    let field = testing::raw_hash_field(a);
    testing::set_raw_hash_field(b, field);
    let (c1, _) = t(&iso);
    for &(pat, want) in &[(a, "1-3"), (b, "3-6"), (a, "1-3"), (b, "3-6")] {
        let got = iso
            .with_cx(|cx| {
                let pat: Local<'_> = Local::from_bits(pat);
                let (proto, f) = (cx.new_object(), cx.new_string("")?);
                let r = cx.regexp_create(proto, pat.as_string().unwrap(), f)?;
                let s = cx.new_string("_xxyyy")?;
                let m = cx.regexp_exec(r, s, 0)?.unwrap();
                Ok(format!("{}-{}", m.start(), m.end()))
            })
            .unwrap();
        assert_eq!(got, want);
    }
    assert_eq!(t(&iso).0, c1 + 2, "one compile per pattern");
    iso.collect_garbage();
    iso.verify_heap().unwrap();
}

#[test]
fn last_index_is_read_and_written_in_place() {
    for stress in [false, true] {
        with_cx(stress, |cx, rt| {
            let proto = cx.new_object().value();
            let r = re(cx, proto, "a", "g");
            let v = cx.regexp_last_index(r).unwrap();
            assert_eq!(text(cx, v), "0");
            for (n, want) in [(Local::int32(5), "5"), (Local::number(1.5), "1.5")] {
                assert!(cx.regexp_set_last_index(r, n));
                let v = cx.regexp_last_index(r).unwrap();
                assert_eq!(text(cx, v), want);
                let g = cx.get(r, "lastIndex").unwrap();
                assert_eq!(text(cx, g), want, "the Get reads the same field");
            }
            let o = cx.new_object();
            assert!(cx.regexp_set_last_index(r, o));
            assert_eq!(cx.regexp_last_index(r).unwrap().bits(), o.bits());
            // Dictionary mode.
            for i in 0..12 {
                cx.set(r, format!("p{i}").as_str(), Local::int32(i), true)
                    .unwrap();
            }
            cx.delete(r, "p3").unwrap();
            crate::props::to_dictionary(rt, r.bits());
            assert!(shape::is_dictionary(shape::shape_of(r.bits())));
            assert!(cx.regexp_set_last_index(r, Local::int32(7)));
            let v = cx.regexp_last_index(r).unwrap();
            assert_eq!(text(cx, v), "7");
            // Read-only: no store; the caller's Set throws.
            let k = cx.key("lastIndex").bits();
            crate::props::own_define(rt, r.bits(), k, Local::int32(2).bits(), 0);
            assert!(!cx.regexp_set_last_index(r, Local::int32(9)));
            let v = cx.regexp_last_index(r).unwrap();
            assert_eq!(text(cx, v), "2");
            assert!(cx.set(r, "lastIndex", Local::int32(9), true).is_err());
            rt.take_pending();
            let q = re(cx, proto, "b", "");
            crate::props::own_define(rt, q.bits(), k, Local::int32(3).bits(), 0);
            assert!(!cx.regexp_set_last_index(q, Local::int32(9)));
            let v = cx.regexp_last_index(q).unwrap();
            assert_eq!(text(cx, v), "3");
            // Not a RegExp object, and the fast paths off: `None` and false.
            let plain = cx.new_object();
            cx.set(plain, "lastIndex", Local::int32(1), true).unwrap();
            assert!(cx.regexp_last_index(plain).is_none());
            assert!(!cx.regexp_set_last_index(plain, Local::int32(4)));
            let fresh = re(cx, proto, "c", "y");
            cx.set_human_fast_paths(false);
            assert!(cx.regexp_last_index(fresh).is_none());
            assert!(!cx.regexp_set_last_index(fresh, Local::int32(4)));
            cx.set_human_fast_paths(true);
            assert_eq!(
                last_index_prop(cx, fresh),
                ("0".into(), [true, false, false])
            );
        });
    }
}

/// The own keys of `o`, joined by commas.
fn keys<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> String {
    let k = cx.own_property_keys(o).unwrap();
    let n = cx.get(k, "length").unwrap().as_int32().unwrap();
    (0..n)
        .map(|i| {
            let v = cx.get_index(k, i as u64).unwrap();
            text(cx, v)
        })
        .collect::<Vec<_>>()
        .join(",")
}

#[test]
fn a_match_result_has_the_spec_properties() {
    for stress in [false, true] {
        with_cx(stress, |cx, _rt| {
            let proto = cx.new_object().value();
            let r = re(cx, proto, "(a)(b)?(c)?", "");
            let s = cx.new_string("xac").unwrap();
            let m = cx.regexp_exec(r, s, 0).unwrap().unwrap();
            let a = cx.regexp_match_array(s, &m, None).unwrap().unwrap();
            // RX-RESULT-INLINE: index/input/groups live in 3 in-object slots (no SLOTS cell).
            let sa = shape::shape_of(a.bits());
            assert_eq!((shape::count(sa), shape::capacity(sa)), (3, 3));
            assert_eq!(
                crate::object::inobject_count(crate::object::cell(a.bits())),
                3
            );
            assert_eq!(
                crate::object::rd(crate::object::cell(a.bits()), crate::object::obj::SLOTS),
                crate::frame::UNDEFINED,
                "no out-of-line SLOTS cell for 3-field match array"
            );
            assert_eq!(keys(cx, a.into()), "0,1,2,3,length,index,input,groups");
            let mut got = Vec::new();
            for k in ["0", "1", "2", "3", "length", "index", "input", "groups"] {
                let v = cx.get(a, k).unwrap();
                got.push(text(cx, v));
            }
            assert_eq!(
                got,
                ["ac", "a", "undefined", "c", "4", "1", "xac", "undefined"]
            );
            assert_eq!(cx.get(a, "input").unwrap().bits(), s.bits());
            for k in ["0", "2", "index", "input", "groups"] {
                let d = cx.get_own_property(a, k).unwrap().unwrap();
                let w = [d.writable, d.enumerable, d.configurable].map(|b| b.unwrap());
                assert_eq!(w, [true; 3], "{k}");
            }
            // The d flag: the indices value as the 4th in-object field (still no SLOTS cell).
            let ix = cx.new_object();
            let b = cx
                .regexp_match_array(s, &m, Some(ix.value()))
                .unwrap()
                .unwrap();
            let sb = shape::shape_of(b.bits());
            assert_eq!((shape::count(sb), shape::capacity(sb)), (4, 4));
            assert_eq!(
                crate::object::inobject_count(crate::object::cell(b.bits())),
                4
            );
            assert_eq!(
                crate::object::rd(crate::object::cell(b.bits()), crate::object::obj::SLOTS),
                crate::frame::UNDEFINED,
                "no out-of-line SLOTS cell for 4-field (d flag) match array"
            );
            assert_eq!(
                keys(cx, b.into()),
                "0,1,2,3,length,index,input,groups,indices"
            );
            assert_eq!(cx.get(b, "indices").unwrap().bits(), ix.bits());
            // Adding a 4th property on `a` spills cleanly to SLOTS; deleting transitions cleanly.
            cx.set(a, "extra", Local::int32(42), true).unwrap();
            let v = cx.get(a, "extra").unwrap();
            assert_eq!(text(cx, v), "42");
            let v = cx.get(a, "index").unwrap();
            assert_eq!(text(cx, v), "1");
            cx.delete(b, "input").unwrap();
            assert!(!shape::is_dictionary(shape::shape_of(b.bits())));
            let v = cx.get(b, "index").unwrap();
            assert_eq!(text(cx, v), "1");
            assert_eq!(cx.get(b, "indices").unwrap().bits(), ix.bits());
            if !stress {
                let c = cx.regexp_match_array(s, &m, None).unwrap().unwrap();
                assert_eq!(sa, shape::shape_of(c.bits()));
            }
            // A named group, and the fast paths off: the caller's spec steps.
            let n = re(cx, proto, "(?<k>a)", "");
            let mn = cx.regexp_exec(n, s, 0).unwrap().unwrap();
            assert!(cx.regexp_match_array(s, &mn, None).unwrap().is_none());
            cx.set_human_fast_paths(false);
            assert!(cx.regexp_match_array(s, &m, None).unwrap().is_none());
            cx.set_human_fast_paths(true);
        });
    }
}

#[test]
fn spans_up_to_four_stay_in_place() {
    with_cx(false, |cx, _rt| {
        let proto = cx.new_object().value();
        let s = cx.new_string("abcde").unwrap();
        for (p, want) in [
            ("a", "0-1"),
            ("(a)", "0-1 0-1"),
            ("(a)(b)", "0-2 0-1 1-2"),
            ("(a)(b)(c)", "0-3 0-1 1-2 2-3"),
            ("(a)(b)(c)(d)(x)?", "0-4 0-1 1-2 2-3 3-4 -"),
        ] {
            let r = re(cx, proto, p, "");
            let m: MatchRecord = cx.regexp_exec(r, s, 0).unwrap().unwrap();
            let got = (0..=m.group_count())
                .map(|i| m.get(i).map_or("-".into(), |(a, b)| format!("{a}-{b}")))
                .collect::<Vec<String>>()
                .join(" ");
            assert_eq!(got, want, "{p}");
            assert_eq!(m.clone(), m, "{p}");
        }
    });
    // The words of the engine: one negative word is enough for "took no part".
    let four = [0, 1, -1, 7, 1, 2, 2, 3];
    let five = [0, 1, 5, -1, 1, 2, 2, 3, 3, 4];
    assert!(matches!(Spans::of(&four), Spans::Inline(8, _)));
    assert!(matches!(Spans::of(&five), Spans::Heap(_)));
    assert_eq!(Spans::of(&four).words(), [0, 1, -1, -1, 1, 2, 2, 3]);
    assert_eq!(Spans::of(&five).words(), [0, 1, -1, -1, 1, 2, 2, 3, 3, 4]);
    assert_eq!((Spans::of(&five).len(), Spans::of(&five).get(5)), (5, None));
    assert_eq!(Spans::default().words(), [0i32; 0]);
}

#[test]
fn the_last_match_agrees_with_the_record() {
    for stress in [false, true] {
        with_cx(stress, |cx, _rt| {
            let proto = cx.new_object().value();
            for (p, f, subject) in [
                ("b", "", "abc"),
                ("(b)(x)?(c)", "", "abcd"),
                ("(a)(b)(c)(d)(e)(f)(g)(h)(i)(j)(k)(z)?", "i", "xABCDEFGHIJK"),
                ("(?<y>\\d+)-(?<m>\\d+)(?<none>x)?", "", "on 2026-12"),
                ("(?<a>x)|(?<a>y)", "", "-y"),
                ("(?<a>x)|(?<a>y)", "", "-x"),
                ("(?<__proto__>\u{e9})", "u", "\u{1f600}\u{e9}"),
            ] {
                let r = re(cx, proto, p, f);
                let s = cx.new_string(subject).unwrap();
                let m = cx.regexp_exec(r, s, 0).unwrap().unwrap();
                let l = cx.regexp_exec_last(r, s, 0).unwrap().unwrap();
                let whole = (l.start as usize, l.end as usize);
                assert_eq!(whole, (m.start(), m.end()), "{p}");
                assert_eq!(l.groups as usize, m.group_count(), "{p}");
                assert_eq!(l.named, m.has_group_names(), "{p}");
                // A miss changes nothing.
                let miss = cx.new_string("").unwrap();
                assert!(cx.regexp_exec_last(r, miss, 0).unwrap().is_none());
                for i in 0..=m.group_count() + 2 {
                    assert_eq!(cx.regexp_last_span(i), m.get(i), "{p} group {i}");
                }
                let a = cx.regexp_last_array(s).unwrap().unwrap();
                assert_eq!(cx.get(a, "input").unwrap().bits(), s.bits());
                let g = cx.get(a, "groups").unwrap();
                assert_eq!(g.is_undefined(), !l.named, "{p}");
                for i in 0..=m.group_count() {
                    let v = cx.get_index(a, i as u64).unwrap();
                    let want = m.get(i).map(|(a, b)| {
                        let u: Vec<u16> = subject.encode_utf16().collect();
                        String::from_utf16_lossy(&u[a..b])
                    });
                    let got = (!v.is_undefined()).then(|| text(cx, v));
                    assert_eq!(got, want, "{p} group {i}");
                    if let Some(name) = m.group_name(i) {
                        let name = cx.new_string_utf16(name).unwrap();
                        let o = g.as_object().unwrap();
                        let d = cx.get_own_property(o, name).unwrap().unwrap();
                        assert_eq!(d.enumerable, Some(true));
                        // A name twice: the group that took part gives the value.
                        if want.is_some() {
                            let v = d.value.unwrap();
                            assert_eq!(Some(text(cx, v)), want, "{p} group {i}");
                        }
                    }
                }
            }
            // The d flag and the fast paths off: the caller's spec steps.
            let s = cx.new_string("ab").unwrap();
            let d = re(cx, proto, "b", "d");
            assert!(cx.regexp_exec_last(d, s, 0).unwrap().is_some());
            assert!(cx.regexp_last_array(s).unwrap().is_none());
            let r = re(cx, proto, "b", "");
            assert!(cx.regexp_exec_last(r, s, 0).unwrap().is_some());
            cx.set_human_fast_paths(false);
            assert!(cx.regexp_last_array(s).unwrap().is_none());
            cx.set_human_fast_paths(true);
            assert!(cx.regexp_last_array(s).unwrap().is_some());
        });
    }
}

#[test]
fn a_batch_is_the_global_loop() {
    with_cx(false, |cx, _rt| {
        let proto = cx.new_object().value();
        let long = "ab ".repeat(150);
        for (p, f, subject) in [
            ("a", "g", "banana"),
            ("x", "g", "banana"),
            ("", "g", "a\u{1f600}b"),
            ("", "gu", "a\u{1f600}b"),
            ("", "gv", "\u{1f600}"),
            ("(a)|(b)?", "g", "xaby"),
            ("a", "gy", "aabaa"),
            ("a*", "gy", "aab"),
            ("(a)(b)", "g", long.as_str()),
            ("", "g", long.as_str()),
        ] {
            let r = re(cx, proto, p, f);
            let s = cx.new_string(subject).unwrap();
            let units: Vec<u16> = subject.encode_utf16().collect();
            let wide = f.contains(['u', 'v']);
            // The spec's loop.
            let (mut want, mut at) = (Vec::new(), 0);
            while let Some(m) = cx.regexp_exec(r, s, at).unwrap() {
                want.push((0..=m.group_count()).map(|i| m.get(i)).collect::<Vec<_>>());
                at = m.end();
                if m.start() == m.end() {
                    let pair = wide
                        && at + 1 < units.len()
                        && (0xD800..0xDC00).contains(&units[at])
                        && (0xDC00..0xE000).contains(&units[at + 1]);
                    at += 1 + usize::from(pair);
                }
            }
            let mut got: Vec<Vec<_>> = Vec::new();
            let mut at = 0;
            let mut b = MatchBatch::new();
            loop {
                let end = cx.regexp_exec_batch(r, s, at, &mut b).unwrap();
                assert!(b.len() <= 64);
                for m in 0..b.len() {
                    assert_eq!(b.get(m, 0), Some(b.whole(m)));
                    got.push((0..=b.group_count()).map(|g| b.get(m, g)).collect());
                }
                match end {
                    BatchEnd::Done => break,
                    BatchEnd::More(next) => {
                        assert_eq!(b.len(), 64);
                        at = next;
                    }
                }
            }
            assert_eq!(got, want, "/{p}/{f}");
        }
    });
}

/// An interrupt in a batch: the callback runs once and the matches are the same; a termination ends
/// it with an error, with nothing found before it.
#[test]
fn a_batch_answers_an_interrupt() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};
    let mut iso = isolate(config(Dispatch::DEFAULT, false));
    let batch = |iso: &mut Isolate| {
        let mut b = MatchBatch::new();
        let end = iso.with_cx(|cx| {
            let proto = cx.new_object().value();
            let r = re(cx, proto, "a", "g");
            let s = cx.new_string(&"ab".repeat(100))?;
            cx.regexp_exec_batch(r, s, 0, &mut b)
        });
        let spans: Vec<_> = (0..b.len()).map(|m| b.whole(m)).collect();
        (end.ok(), spans)
    };
    let want = (
        Some(BatchEnd::More(127)),
        (0..64).map(|i| (2 * i, 2 * i + 1)).collect::<Vec<_>>(),
    );
    assert_eq!(batch(&mut iso), want);
    let ran = Arc::new(AtomicU32::new(0));
    let count = Arc::clone(&ran);
    iso.interrupt_handle().request(Box::new(move || {
        count.fetch_add(1, Ordering::SeqCst);
    }));
    assert_eq!(batch(&mut iso), want);
    assert_eq!(ran.load(Ordering::SeqCst), 1);
    iso.terminate_handle().terminate();
    assert_eq!(batch(&mut iso), (None, Vec::new()));
}

/// RegExp objects of one pattern string and flag set share their slots cell, so one program entry
/// too: also across a GC while one of them lives; not with the fast paths off, and not after
/// `compile` or the end of the legacy features of one of them.
#[test]
fn one_pattern_has_one_slots_cell() {
    use crate::regexp::{ProgramTable, slot};
    let mut iso = isolate(config(Dispatch::DEFAULT, false));
    let p = crate::object::new_string(&iso.rt, "a(b)");
    let make = |iso: &mut Isolate, f: &str| -> u64 {
        iso.with_cx(|cx| {
            let p: Local<'_> = Local::from_bits(p);
            let (proto, f) = (cx.new_object(), cx.new_string(f)?);
            Ok(cx
                .regexp_create(proto, p.as_string().unwrap(), f)?
                .value()
                .bits())
        })
        .unwrap()
    };
    let entry = |r: u64| ProgramTable::index_of(r).unwrap();
    let live = |iso: &Isolate| iso.rt.regexp_programs.live();
    let a = make(&mut iso, "g");
    let b = make(&mut iso, "g");
    assert_eq!((entry(a), live(&iso)), (entry(b), 1));
    let c = make(&mut iso, "i");
    assert_ne!(entry(a), entry(c), "other flags");
    for minor in [true, false] {
        if minor {
            iso.rt.heap.collect_minor();
        } else {
            iso.collect_garbage();
        }
        let d = make(&mut iso, "g");
        assert_eq!((entry(d), live(&iso)), (entry(a), 2), "minor={minor}");
    }
    // The legacy bit of one object only: a new cell, a new entry, one program.
    crate::regexp::disable_legacy_features(&iso.rt, b);
    let bit =
        |r: u64| crate::frame::int32_of(crate::object::slot_get(r, slot::RECORD)) & slot::LEGACY;
    assert_eq!((bit(a), bit(b)), (slot::LEGACY, 0));
    assert_ne!(entry(a), entry(b));
    let own = entry(b);
    crate::regexp::disable_legacy_features(&iso.rt, b);
    assert_eq!(entry(b), own, "nothing to do the second time");
    let n = iso.rt.regexp_programs.compiles();
    iso.with_cx(|cx| {
        cx.set_human_fast_paths(false);
        Ok(())
    })
    .unwrap();
    let e = make(&mut iso, "g");
    assert_ne!(entry(e), entry(a), "the fast paths off");
    assert_eq!(iso.rt.regexp_programs.compiles(), n, "one program");
    // The T0 call path reads one flag of the process: leave it on for the other tests.
    iso.with_cx(|cx| {
        cx.set_human_fast_paths(true);
        Ok(())
    })
    .unwrap();
    core::hint::black_box((a, b, c, e, p));
    iso.verify_heap().unwrap();
}

/// Builtin ids that no table has: [`RegExpUse::Exec`] asks for none of them.
static NO_IDS: RegExpIds = {
    let none = BuiltinId::new(63, 511);
    RegExpIds {
        exec: none,
        flags: [none; 9],
        species: none,
        match_: none,
        match_all: none,
        replace: none,
        search: none,
        split: none,
    }
};

/// A RegExp of a realm with plain objects as %RegExp% and %RegExp.prototype%, after so many calls that
/// `exec` of it is one step.
fn ready_regexp<'s>(cx: &mut Cx<'s>) -> Local<'s, JsObject> {
    let (ctor, proto) = (cx.new_object().value(), cx.new_object().value());
    let rt = cx.inner().rt();
    builtins::load_intrinsic(rt, IntrinsicId::RegExp, ctor.bits());
    builtins::load_intrinsic(rt, IntrinsicId::RegExpPrototype, proto.bits());
    let r = re(cx, proto, "b(c)", "");
    let s = cx.new_string("abcd").unwrap();
    for _ in 0..2 {
        assert!(cx.regexp_fast(r, &NO_IDS, RegExpUse::Exec).is_some());
        assert!(cx.regexp_exec_last(r, s, 0).unwrap().is_some());
        assert!(cx.regexp_last_array(s).unwrap().is_some());
        cx.regexp_exec_direct(r, s, &NO_IDS, RegExpUse::Exec);
    }
    let a = cx.regexp_exec_direct(r, s, &NO_IDS, RegExpUse::Exec);
    let a = a.expect("one step").as_object().expect("a match");
    let first = cx.get_index(a, 0).unwrap();
    assert_eq!(text(cx, first), "bc");
    r
}

#[test]
fn a_string_for_the_pattern_leaves_no_note() {
    with_cx(false, |cx, rt| {
        let r = ready_regexp(cx).value().bits();
        let undefined = Local::undefined().bits();
        let s = cx.new_string("abcd").unwrap().value().bits();
        let pattern = cx.new_string("bc").unwrap().value().bits();
        for form in [ready::match_, ready::search] {
            assert!(!rt.regexp_programs.take_declined());
            assert_eq!(form(cx.inner(), s, pattern, undefined), leaf::DECLINE);
            assert!(!rt.regexp_programs.take_declined(), "a String");
            // (The entry has no answer about @@match and @@search.)
            assert_eq!(form(cx.inner(), s, r, undefined), leaf::DECLINE);
            assert!(rt.regexp_programs.take_declined(), "a RegExp");
        }
        core::hint::black_box((&r, &s, &pattern));
    });
}

#[test]
fn the_forms_know_no_receiver_when_the_shape_is_dead() {
    let mut iso = isolate(config(Dispatch::DEFAULT, false));
    below_a_pad(|| {
        iso.with_cx(|cx| {
            // (No word of the RegExp and its shape gets into the frame of the test.)
            ready_regexp(cx);
            assert_ne!(cx.inner().rt().regexp_programs.plain_object(), Some(0));
            Ok(())
        })
        .unwrap();
    });
    scrub_stack();
    iso.collect_garbage();
    // The realm and the prototype live: the entry stays, with no shape.
    assert_eq!(iso.rt.regexp_programs.plain_object(), Some(0));
    let iso: &mut Isolate = &mut iso;
    let mut cx = Cx::new(&mut iso.cx);
    let undefined = Local::undefined().bits();
    let s = cx.new_string("abcd").unwrap().value().bits();
    let mut values: Vec<u64> = ["", "b", "bc", "eight un", "more than eight units"]
        .map(|t| cx.new_string(t).unwrap().value().bits())
        .to_vec();
    values.push(cx.new_symbol(Local::undefined()).unwrap().value().bits());
    values.push(cx.new_object().value().bits());
    values.extend([undefined, Local::null().bits(), Local::int32(7).bits()]);
    for &v in &values {
        for (form, a, b) in [
            (ready::exec as leaf::LeafFn, v, s),
            (ready::test, v, s),
            (ready::match_, s, v),
            (ready::search, s, v),
        ] {
            assert_eq!(form(cx.inner(), a, b, undefined), leaf::DECLINE);
            assert!(!iso.rt.regexp_programs.take_declined());
        }
    }
    core::hint::black_box((&values, &s));
}

#[test]
fn the_copy_of_a_rope_is_work_for_the_next_poll() {
    with_cx(false, |cx, _| {
        let r = ready_regexp(cx).value().bits();
        let undefined = Local::undefined().bits();
        let part = cx.new_string(&"a".repeat(500)).unwrap();
        let rope = cx.string_concat(part, part).unwrap().value().bits();
        for (units, name) in [(1000 >> 6, "a rope"), (0, "the same rope, flat now")] {
            let before = cx.inner().budget;
            let answer = ready::exec(cx.inner(), r, rope, undefined);
            assert_eq!(answer, Local::null().bits(), "{name}");
            assert_eq!(before - cx.inner().budget, units, "{name}");
        }
        core::hint::black_box((&r, &rope, &part));
    });
}

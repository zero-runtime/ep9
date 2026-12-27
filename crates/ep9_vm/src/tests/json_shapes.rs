//! The JSON table of the shapes (route JSON-KEY-FAST, `shape_cache/json.rs`): the key text
//! that `Cx::json_shape_members` (`abi/json.rs`) gives, the same members, polls and errors as
//! `Cx::json_members`, the bounds, and the empty table after each collection. The loops have
//! fixed counts, and each body has a time limit ([`in_time`]).

use std::sync::mpsc;
use std::time::Duration;

use super::{config, isolate};
use crate::object::attr;
use crate::runtime::Runtime;
use crate::shape_cache::json::{MAX_BYTES, MAX_CHAIN_WALKS, MAX_KEYS, MAX_SHAPE_BYTES, MAX_SHAPES};
use crate::{
    Args, Cx, Dispatch, Isolate, JsKey, JsObject, JsResult, JsonText, Local, PropertyDescriptor,
};

/// Runs the body `f` of a test on its own thread. A body that does not end in 5 minutes is a
/// failure of the test, not a hang.
pub(super) fn in_time(f: impl FnOnce() + Send + 'static) {
    within(Duration::from_secs(300), f);
}

/// [`in_time`] with the time limit `limit`.
fn within(limit: Duration, f: impl FnOnce() + Send + 'static) {
    let (end, ended) = mpsc::channel();
    let body = std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || {
            f();
            let _ = end.send(());
        })
        .expect("a thread");
    if ended.recv_timeout(limit) == Err(mpsc::RecvTimeoutError::Timeout) {
        panic!("no end after {limit:?}");
    }
    // The body ended or panicked: its panic is the test's.
    if let Err(panic) = body.join() {
        std::panic::resume_unwind(panic);
    }
}

/// The time limit works: a body that waits for ever fails the test.
#[test]
#[should_panic(expected = "no end after 50ms")]
fn a_body_that_does_not_end_fails_its_test() {
    let (_open, wait) = mpsc::channel::<()>();
    within(Duration::from_millis(50), move || {
        let _ = wait.recv();
    });
}

/// [`in_isolate`] in time ([`in_time`]).
fn with_cx(stress: bool, f: impl FnOnce(&mut Cx<'_>, &Runtime) + Send + 'static) {
    in_time(move || in_isolate(stress, f));
}

/// Runs `f` with a builtin-ABI context of a fresh isolate. `stress`: a collection before
/// every allocation, then the heap verifier.
fn in_isolate(stress: bool, f: impl FnOnce(&mut Cx<'_>, &Runtime)) {
    let mut iso = isolate(config(Dispatch::DEFAULT, stress));
    {
        let iso: &mut Isolate = &mut iso;
        let mut cx = Cx::new(&mut iso.cx);
        f(&mut cx, &iso.rt);
    }
    iso.collect_garbage();
    assert_eq!(iso.rt.shape_cache.json().size(), (0, 0));
    iso.verify_heap().unwrap();
}

/// A member of a walk: "key=value" and the text.
type Member = (String, Option<Vec<u8>>);

/// The members that `Cx::json_shape_members` gives for `o`.
fn members<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> Vec<Member> {
    let mut out = Vec::new();
    let took = cx
        .json_shape_members(o, |cx, p, text, v| {
            let k = cx.to_rust_string(p.value()).unwrap();
            out.push((format!("{k}={}", cx.display(v)), text.map(<[u8]>::to_vec)));
            Ok(())
        })
        .expect("no throw");
    assert!(took);
    out
}

/// The members that `Cx::json_members` gives for `o`, with the text that the old steps make
/// of each key (`,`, the quote, `:`), or `None` if it is two-byte.
fn want<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> Vec<Member> {
    let mut out = Vec::new();
    let took = cx
        .json_members(o, |cx, p, v| {
            let k = cx.to_rust_string(p.value()).unwrap();
            let s = p.value().as_string().unwrap();
            let flat = cx.flatten(s)?;
            let mut t = JsonText::new();
            t.push_ascii(b",");
            cx.json_quote_into(flat, &mut t);
            t.push_ascii(b":");
            let text = t.to_utf16();
            let text = text.iter().map(|&u| u8::try_from(u).ok()).collect();
            out.push((format!("{k}={}", cx.display(v)), text));
            Ok(())
        })
        .expect("no throw");
    assert!(took);
    out
}

/// Sets `key` = `v` as JS does.
fn set<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>, key: &str, v: i32) {
    cx.set(o, key, Local::int32(v), true).unwrap();
}

/// True if each member has its text.
fn has_text(m: &[Member]) -> bool {
    !m.is_empty() && m.iter().all(|(_, t)| t.is_some())
}

fn seven<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::int32(7))
}

/// An enumerable accessor `key` of `o` with the getter [`seven`].
fn define_seven<'s>(cx: &mut Cx<'s>, rt: &Runtime, o: Local<'s, JsObject>, key: &str) {
    let get = Local::from_bits(crate::realm::new_host_function(rt, seven, "get", 0, false));
    let d = PropertyDescriptor {
        get: Some(get),
        enumerable: Some(true),
        configurable: Some(true),
        ..PropertyDescriptor::default()
    };
    cx.define_property_or_throw(o, key, d).unwrap();
}

/// The object of the 7 + 5 polls of `json_members`' test: a symbol, a private name, a
/// non-enumerable key and an accessor among the members.
fn mixed<'s>(cx: &mut Cx<'s>, rt: &Runtime) -> Local<'s, JsObject> {
    let o = cx.new_object();
    set(cx, o, "b", 1);
    set(cx, o, "a", 2);
    let sym = cx.new_symbol(Local::undefined()).unwrap();
    cx.set(o, sym, Local::int32(2), true).unwrap();
    let hidden = PropertyDescriptor {
        value: Some(Local::int32(3)),
        writable: Some(true),
        enumerable: Some(false),
        configurable: Some(true),
        ..PropertyDescriptor::default()
    };
    cx.define_property_or_throw(o, "h", hidden).unwrap();
    define_seven(cx, rt, o, "g");
    set(cx, o, "n", 4);
    let private = crate::symbol::new_private(rt, crate::frame::UNDEFINED);
    crate::props::own_add(rt, o.bits(), private, crate::conv::num(5.0), attr::DEFAULT);
    set(cx, o, "q\"\n", 6);
    o
}

/// The first walk of a shape gives no text and makes none; the second one makes it; each walk
/// gives the members, in order, and takes the interrupt units of `json_members`.
#[test]
fn the_second_walk_of_a_shape_has_the_key_text() {
    with_cx(false, |cx, rt| {
        let o = mixed(cx, rt);
        let want = want(cx, o);
        assert_eq!(
            want.iter().map(|m| m.0.as_str()).collect::<Vec<_>>(),
            ["b=1", "a=2", "g=7", "n=4", "q\"\n=6"]
        );
        assert_eq!(want[4].1.as_deref(), Some(&b",\"q\\\"\\n\":"[..]));
        assert_eq!(rt.shape_cache.json().size(), (0, 0));
        for walk in 0..4 {
            let b0 = 1_000_000;
            cx.inner().budget = b0;
            let got = members(cx, o);
            assert_eq!(b0 - cx.inner().budget, 7 + 5, "walk {walk}");
            let text = walk > 0;
            for (g, w) in got.iter().zip(&want) {
                assert_eq!(g.0, w.0, "walk {walk}");
                assert_eq!(g.1, w.1.clone().filter(|_| text), "walk {walk}");
            }
            assert_eq!(got.len(), want.len());
            let bytes: usize = want.iter().map(|m| m.1.as_ref().unwrap().len()).sum();
            let size = (1, if text { bytes } else { 0 });
            assert_eq!(rt.shape_cache.json().size(), size, "walk {walk}");
        }
        // Another object of the shape has the text at once; an empty object has no key.
        let empty = cx.new_object();
        for _ in 0..3 {
            assert_eq!(members(cx, empty), []);
        }
        // With the human fast paths off the walk declines.
        cx.set_human_fast_paths(false);
        assert!(!cx.json_shape_members(o, |_, _, _, _| Ok(())).unwrap());
        cx.set_human_fast_paths(true);
    });
}

/// A termination request at each budget: the walk with a text ends after the same number of
/// members as `json_members`, so a budget that ends in the polls of the keys polls there.
#[test]
fn a_walk_with_a_text_ends_at_the_poll_of_the_walk_without_one() {
    in_time(|| {
        let ends = |budget: i64, text: bool| {
            let mut iso = isolate(config(Dispatch::DEFAULT, false));
            let handle = iso.terminate_handle();
            let iso: &mut Isolate = &mut iso;
            let mut cx = Cx::new(&mut iso.cx);
            let cx = &mut cx;
            let o = mixed(cx, &iso.rt);
            assert!(!has_text(&members(cx, o)) && has_text(&members(cx, o)));
            handle.terminate();
            cx.inner().budget = budget;
            let mut n = 0;
            let r = if text {
                cx.json_shape_members(o, |_, _, t, _| {
                    assert!(t.is_some());
                    n += 1;
                    Ok(())
                })
            } else {
                cx.json_members(o, |_, _, _| {
                    n += 1;
                    Ok(())
                })
            };
            (n, r.is_ok())
        };
        for budget in 1..=7 + 5 + 2 {
            let (walk, with_text) = (ends(budget, false), ends(budget, true));
            assert_eq!(walk, with_text, "budget {budget}");
            // The getter of `g` is a host function: it takes no unit.
            let want = (budget - 8).clamp(0, 5);
            assert_eq!(walk, (want, budget > 12), "budget {budget}");
        }
    });
}

/// Keys whose quoted text is not plain: escapes, Latin-1 units above 0x7F, lone surrogates (an
/// ASCII escape), and keys with a unit above 0xFF (no text; the keys after one have theirs).
#[test]
fn a_key_has_the_text_of_its_quote_or_none() {
    with_cx(false, |cx, _rt| {
        let o = cx.new_object();
        let keys: [&[u16]; 10] = [
            &[0x61],
            &[],
            &[0x22, 0x5C, 0x08, 0x1F, 0x7F, 0x2F],
            &[0x4E2D, 0x6587],
            &[0xE9, 0xFF],
            &[0xD800],
            &[0x78, 0xDC00, 0xD800, 0x79],
            &[0xD83D, 0xDE00],
            &[0x2028, 0x7A],
            &[0x7A],
        ];
        for (i, units) in keys.iter().enumerate() {
            let s = cx.new_string_utf16(units).unwrap();
            let k = cx.intern(s);
            cx.set(o, k, Local::int32(i as i32), true).unwrap();
        }
        let want = want(cx, o);
        let texts: Vec<bool> = want.iter().map(|m| m.1.is_some()).collect();
        assert_eq!(
            texts,
            [
                true, true, true, false, true, true, true, false, false, true
            ]
        );
        assert_eq!(want[5].1.as_deref(), Some(&b",\"\\ud800\":"[..]));
        members(cx, o);
        for _ in 0..3 {
            assert_eq!(members(cx, o), want);
        }
    });
}

/// The bounds: a shape with more than `MAX_KEYS` keys or `MAX_SHAPE_BYTES` of text has no
/// text; the table takes at most `MAX_SHAPES` shapes and `MAX_BYTES` of text. The members are
/// right on each side of a bound.
#[test]
fn past_a_bound_a_shape_has_no_text() {
    with_cx(false, |cx, rt| {
        for (n, len, text) in [
            (MAX_KEYS, 1, true),
            (MAX_KEYS + 1, 1, false),
            // `,"` + the key + `":` for each key.
            (8, MAX_SHAPE_BYTES / 8 - 4, true),
            (8, MAX_SHAPE_BYTES / 8 - 3, false),
            (1, MAX_SHAPE_BYTES + 100, false),
            (1, 100_000, false),
        ] {
            let o = cx.new_object();
            for i in 0..n {
                // Not an index key: at least one "k" before the number.
                let key = format!("{}{i}", "k".repeat((len - 1).max(1)));
                set(cx, o, &key, i as i32);
            }
            let want = want(cx, o);
            for walk in 0..3 {
                let got = members(cx, o);
                assert!(got.iter().map(|m| &m.0).eq(want.iter().map(|m| &m.0)));
                assert_eq!(has_text(&got), text && walk > 0, "{n} keys of {len}");
            }
        }
        // More shapes than the table takes (one root shape per prototype).
        cx.collect_garbage();
        assert_eq!(rt.shape_cache.json().size(), (0, 0));
        let mut texts = 0;
        for i in 0..3 * MAX_SHAPES {
            let proto = cx.new_object();
            let o = cx.new_object_with_proto(proto);
            set(cx, o, "a", i as i32);
            members(cx, o);
            let got = members(cx, o);
            assert_eq!(got[0].0, format!("a={i}"));
            texts += u32::from(has_text(&got));
        }
        let (used, bytes) = rt.shape_cache.json().size();
        // A collection can come in the loop: then the table starts again.
        assert!(used <= MAX_SHAPES && bytes <= MAX_BYTES, "{used} {bytes}");
        assert!(texts >= MAX_SHAPES, "{texts} texts");
        // More text than the table takes.
        cx.collect_garbage();
        let long = "k".repeat(MAX_SHAPE_BYTES - 5);
        let mut texts = 0;
        for i in 0..3 * MAX_BYTES / MAX_SHAPE_BYTES {
            let proto = cx.new_object();
            let o = cx.new_object_with_proto(proto);
            set(cx, o, &long, i as i32);
            members(cx, o);
            texts += usize::from(has_text(&members(cx, o)));
            assert!(rt.shape_cache.json().size().1 <= MAX_BYTES);
        }
        assert!(texts >= MAX_BYTES / MAX_SHAPE_BYTES, "{texts} long texts");
    });
}

/// A collection empties the table, so no ShapeId of a freed shape stays. A walk whose callback
/// collects (and walks other shapes into the table) keeps its own text, its keys and its shape.
#[test]
fn a_collection_empties_the_table_and_a_walk_keeps_its_text() {
    for stress in [false, true] {
        with_cx(stress, move |cx, rt| {
            let o = cx.new_object();
            for (i, k) in ["a", "b", "c\n", "d"].iter().enumerate() {
                set(cx, o, k, i as i32);
            }
            let want = want(cx, o);
            members(cx, o);
            assert!(has_text(&members(cx, o)), "stress {stress}");
            assert_eq!(rt.shape_cache.json().size().0, 1);
            let mut out: Vec<Member> = Vec::new();
            cx.json_shape_members(o, |cx, p: Local<'_, JsKey>, text, v| {
                cx.collect_garbage();
                assert_eq!(rt.shape_cache.json().size(), (0, 0));
                for i in 0..20 {
                    let proto = cx.new_object();
                    let other = cx.new_object_with_proto(proto);
                    set(cx, other, "zzzzzzzz", i);
                    members(cx, other);
                    members(cx, other);
                }
                let k = cx.to_rust_string(p.value()).unwrap();
                out.push((format!("{k}={}", cx.display(v)), text.map(<[u8]>::to_vec)));
                Ok(())
            })
            .unwrap();
            assert_eq!(out, want, "stress {stress}");
            cx.collect_garbage();
            assert_eq!(rt.shape_cache.json().size(), (0, 0));
            // The two sights start again.
            assert!(!has_text(&members(cx, o)));
            assert_eq!(members(cx, o), want);
        });
    }
}

/// User code in the walk: an object that changes its shape is read by `[[Get]]` for the keys
/// of the start, and a throw ends the walk. The text of each key stays the one of the start.
#[test]
fn a_walk_with_a_text_reads_the_object_again_after_each_callback() {
    with_cx(false, |cx, rt| {
        let make = |cx: &mut Cx<'_>| {
            let o = cx.new_object();
            for (i, k) in ["a", "b", "c", "d"].iter().enumerate() {
                set(cx, o, k, i as i32);
            }
            o.bits()
        };
        for _ in 0..2 {
            let o = Local::from_bits(make(cx));
            members(cx, o);
        }
        let o: Local<'_, JsObject> = Local::from_bits(make(cx));
        let mut out = Vec::new();
        cx.json_shape_members(o, |cx, p, text, v| {
            let k = cx.to_rust_string(p.value()).unwrap();
            match k.as_str() {
                "a" => set(cx, o, "b", 10),
                "b" => {
                    cx.delete(o, "c").unwrap();
                    define_seven(cx, rt, o, "d");
                    set(cx, o, "e", 5);
                }
                _ => {}
            }
            let text = String::from_utf8(text.unwrap().to_vec()).unwrap();
            out.push(format!("{text}{}", cx.display(v)));
            Ok(())
        })
        .unwrap();
        assert_eq!(
            out,
            [",\"a\":0", ",\"b\":10", ",\"c\":undefined", ",\"d\":7"]
        );
        let o = Local::<'_, JsObject>::from_bits(make(cx));
        let mut n = 0;
        let r = cx.json_shape_members(o, |cx, _, text, _| {
            assert!(text.is_some());
            n += 1;
            Err(cx.throw_range_error("from the callback"))
        });
        assert!(r.is_err() && n == 1);
        let _ = rt.take_pending();
    });
}

/// The callback takes the start shape from the object and collects. Then only the walk holds
/// that shape, and it must stay: the walk reads its next keys from it.
#[test]
fn a_walk_keeps_its_start_shape_over_a_collection() {
    for stress in [false, true] {
        with_cx(stress, move |cx, rt| {
            let o = cx.new_object();
            for (i, k) in ["a", "b", "c", "d"].iter().enumerate() {
                set(cx, o, k, i as i32);
            }
            members(cx, o);
            assert!(has_text(&members(cx, o)), "stress {stress}");
            let mut out = Vec::new();
            cx.json_shape_members(o, |cx, p: Local<'_, JsKey>, text, v| {
                let k = cx.to_rust_string(p.value()).unwrap();
                if k == "a" {
                    // `o` leaves the start shape (a refit, then dictionary mode).
                    cx.delete(o, "b").unwrap();
                    cx.delete(o, "c").unwrap();
                    crate::props::to_dictionary(rt, o.bits());
                    for _ in 0..3 {
                        let _ = cx.new_object();
                        cx.collect_garbage();
                    }
                }
                assert!(text.is_some());
                out.push(format!("{k}={}", cx.display(v)));
                Ok(())
            })
            .unwrap();
            assert_eq!(
                out,
                ["a=0", "b=undefined", "c=undefined", "d=3"],
                "stress {stress}"
            );
        });
    }
}

/// Two isolates on one thread have their own tables.
#[test]
fn each_isolate_has_its_own_table() {
    with_cx(false, |a, rta| {
        let o = a.new_object();
        set(a, o, "x", 1);
        members(a, o);
        assert!(has_text(&members(a, o)));
        in_isolate(false, |b, rtb| {
            assert_eq!(rtb.shape_cache.json().size(), (0, 0));
            let p = b.new_object();
            set(b, p, "y", 2);
            assert!(!has_text(&members(b, p)));
            assert!(has_text(&members(b, p)));
            b.collect_garbage();
            assert_eq!(rtb.shape_cache.json().size(), (0, 0));
        });
        assert_eq!(rta.shape_cache.json().size().0, 1);
        assert!(has_text(&members(a, o)));
    });
}

// ---- toJSON that is not there (`Cx::json_lacks_to_json`) -------------------------------------

/// The answers of `Cx::json_lacks_to_json` for `o`, `n` times.
fn lacks<'s>(cx: &mut Cx<'s>, o: Local<'s>, n: usize) -> Vec<bool> {
    (0..n).map(|_| cx.json_lacks_to_json(o)).collect()
}

/// Adds "toJSON" to `p` and deletes it again: the chain of each object below `p` changed.
fn touch<'s>(cx: &mut Cx<'s>, p: Local<'s, JsObject>) {
    set(cx, p, "toJSON", 1);
    cx.delete(p, "toJSON").unwrap();
}

/// The first object of a shape gives no answer; the second one walks the chain. A plain object
/// and an Array, with their realm's prototypes, null, and prototypes of each mode. Each way to
/// put a "toJSON" on the object or on its chain is seen at the next call.
#[test]
fn an_object_lacks_to_json_until_its_chain_has_one() {
    for stress in [false, true] {
        with_cx(stress, move |cx, rt| {
            let (o, a) = (cx.new_object(), cx.new_array());
            set(cx, o, "x", 1);
            cx.set_index(a, 0, Local::int32(1), true).unwrap();
            let bare = cx.new_object_with_proto(Local::null());
            for v in [o.value(), a.value(), bare.value()] {
                assert_eq!(lacks(cx, v, 4), [false, true, true, true], "{stress}");
            }
            // A chain of 3: fast, dictionary mode (a deleted key), fast.
            let top = cx.new_object();
            let dict = cx.new_object_with_proto(top);
            for k in ["p", "q", "r"] {
                set(cx, dict, k, 1);
            }
            cx.delete(dict, "q").unwrap();
            crate::props::to_dictionary(rt, dict.bits());
            assert!(crate::shape::is_dictionary(crate::shape::shape_of(
                dict.bits()
            )));
            let low = cx.new_object_with_proto(dict);
            for p in [top, dict, low] {
                let o = cx.new_object_with_proto(low);
                assert_eq!(lacks(cx, o.value(), 3)[1..], [true, true]);
                // A data property, not callable: GetV has to give it.
                set(cx, p, "toJSON", 1);
                assert_eq!(lacks(cx, o.value(), 2), [false, false]);
                cx.delete(p, "toJSON").unwrap();
                cx.collect_garbage();
                assert_eq!(lacks(cx, o.value(), 3), [false, true, true]);
                define_seven(cx, rt, p, "toJSON");
                assert!(!cx.json_lacks_to_json(o.value()));
                cx.delete(p, "toJSON").unwrap();
                cx.collect_garbage();
            }
            // Another prototype, and an own key, are other shapes.
            let with = cx.new_object();
            set(cx, with, "toJSON", 1);
            let o = cx.new_object_with_proto(low);
            assert_eq!(lacks(cx, o.value(), 3)[2..], [true]);
            assert!(cx.set_prototype_of(o, with).unwrap());
            assert_eq!(lacks(cx, o.value(), 3), [false; 3]);
            assert!(cx.set_prototype_of(o, low).unwrap());
            assert!(lacks(cx, o.value(), 2)[1]);
            assert!(cx.set_prototype_of(low, with).unwrap());
            assert!(!cx.json_lacks_to_json(o.value()));
            let own = cx.new_object();
            set(cx, own, "y", 1);
            assert!(lacks(cx, own.value(), 2)[1]);
            set(cx, own, "toJSON", 1);
            assert_eq!(lacks(cx, own.value(), 3), [false; 3]);
        });
    }
}

/// The values that always take GetV: no object, the other kinds, dictionary mode, a kind on the
/// chain that answers keys through hooks, a chain past `validity::MAX_DEPTH`, the human fast
/// paths off.
#[test]
fn other_values_always_take_get_v() {
    with_cx(false, |cx, rt| {
        let text = cx.new_string("s").unwrap();
        for v in [
            Local::undefined(),
            Local::null(),
            Local::int32(1),
            Local::number(0.5),
            text.value(),
        ] {
            assert_eq!(lacks(cx, v, 3), [false; 3]);
        }
        let f = cx.global_binding("print").unwrap().unwrap();
        assert_eq!(lacks(cx, f, 3), [false; 3], "a function");
        let target = cx.new_object();
        let handler = cx.new_object();
        let proxy = cx.proxy_create(target, handler).unwrap();
        assert_eq!(lacks(cx, proxy.value(), 3), [false; 3], "a proxy");
        let below = cx.new_object_with_proto(proxy);
        assert_eq!(lacks(cx, below.value(), 3), [false; 3], "below a proxy");
        let frozen = cx.new_object();
        set(cx, frozen, "a", 1);
        cx.prevent_extensions(frozen).unwrap();
        assert_eq!(lacks(cx, frozen.value(), 3), [false, true, true], "locked");
        crate::props::to_dictionary(rt, frozen.bits());
        assert_eq!(lacks(cx, frozen.value(), 3), [false; 3], "a dictionary");
        for (depth, want) in [(60, true), (64, true), (65, false), (70, false)] {
            let mut p = cx.new_object_with_proto(Local::null());
            for _ in 1..depth {
                p = cx.new_object_with_proto(p);
            }
            let o = cx.new_object_with_proto(p);
            assert_eq!(lacks(cx, o.value(), 3), [false, want, want], "{depth}");
        }
        let o = cx.new_object();
        set(cx, o, "z", 1);
        assert!(lacks(cx, o.value(), 2)[1]);
        cx.set_human_fast_paths(false);
        assert_eq!(lacks(cx, o.value(), 3), [false; 3], "the switch");
        cx.set_human_fast_paths(true);
        assert!(cx.json_lacks_to_json(o.value()));
    });
}

/// A chain that changes again and again is walked `MAX_CHAIN_WALKS` times, then the shape takes
/// GetV until the next collection.
#[test]
fn a_chain_that_changes_again_and_again_is_given_up_until_a_collection() {
    with_cx(false, |cx, _rt| {
        let p = cx.new_object();
        let o = cx.new_object_with_proto(p);
        for round in 0..2 {
            assert!(!cx.json_lacks_to_json(o.value()));
            for i in 0..MAX_CHAIN_WALKS {
                assert_eq!(lacks(cx, o.value(), 3), [true; 3], "{round} {i}");
                touch(cx, p);
            }
            assert_eq!(lacks(cx, o.value(), 3), [false; 3], "{round}");
            cx.collect_garbage();
        }
        // The collection is a new start for the text too, and the two facts share a slot.
        set(cx, o, "k", 1);
        assert_eq!(lacks(cx, o.value(), 2), [false, true]);
        members(cx, o);
        assert!(has_text(&members(cx, o)));
        assert!(cx.json_lacks_to_json(o.value()));
    });
}

// ---- the texts of doubles (`shape_cache::json::push_double`) ---------------------------------

/// A double gives the text of `numconv::number_to_string` when its place is empty, has it, or
/// has another one: 3 rounds over more doubles than there are places, then pairs that share a
/// place in turn. A text of more than 23 bytes is right and not kept. A collection keeps the
/// texts.
#[test]
fn a_double_has_its_digits_whatever_its_place_has() {
    with_cx(false, |cx, rt| {
        let push = |cx: &mut Cx<'_>, d: f64| {
            let mut out = JsonText::new();
            out.push_ascii(b"[");
            assert!(cx.json_push_number(Local::number(d), &mut out));
            let want = format!("[{}", crate::numconv::number_to_string(d));
            assert_eq!(String::from_utf16(&out.to_utf16()).unwrap(), want, "{d:e}");
        };
        let long = -1.234_567_890_123_456_8e-300;
        assert_eq!(crate::numconv::number_to_string(long).len(), 24);
        push(cx, long);
        push(cx, long);
        assert_eq!(rt.shape_cache.json().doubles(), 0);
        let (zero, text) = (f64::from_bits(1 << 63), 1.234_567_890_123_456_8e-300);
        for d in [zero, text, 0.5, -0.5, 1e21, f64::MAX, 5e-324] {
            push(cx, d);
            push(cx, d);
        }
        for _ in 0..3 {
            for i in 0..2_000 {
                push(cx, f64::from(i) / 100.0);
                push(cx, f64::from(i) * 0.1 + 1e9);
            }
        }
        let full = rt.shape_cache.json().doubles();
        assert!(full > 200, "{full} places");
        // The same place: the fold of the bits is linear, and it gives 0 for the difference.
        let a = 0.1f64;
        let b = f64::from_bits(a.to_bits() ^ (1 << 30 | 1 << 13));
        for _ in 0..4 {
            push(cx, a);
            push(cx, b);
        }
        cx.collect_garbage();
        assert_eq!(rt.shape_cache.json().size(), (0, 0));
        assert!(rt.shape_cache.json().doubles() >= full);
        push(cx, b);
    });
}

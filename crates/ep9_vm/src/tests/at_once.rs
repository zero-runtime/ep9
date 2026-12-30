//! The Arrays that the entries of a table become at once (`abi/collections.rs`), and the Set that an Array fills
//! (`Cx::walk_into_set`).
//!
//! | Test | It proves |
//! |---|---|
//! | [`the_entries_take_the_units_of_their_steps`] | one interrupt unit for each entry and one for the end, from any start budget and across polls, as the steps take them; and the values of the steps |
//! | [`the_entries_are_read_after_the_last_poll`] | a poll that adds and removes keys, one that clears the table, and one that ends the isolate: the Array has what the table holds then, and an iterator is done only if there is an Array |
//! | [`a_new_array_of_holes_is_that_of_a_set_of_length`] | `natives::new_array_of_holes` gives the shape, the kind and the length that a write of `length` to `[]` gives, on both sides of the dense limit |
//! | [`an_array_goes_into_a_set_up_to_the_next_poll`] | one unit for each value, none more than the budget has; the walk goes on from the same place |

use super::abi_index::{budget_after_spec_units, number_array, with_cx};
use super::{config, isolate};
use crate::runtime::Runtime;
use crate::{
    BuiltinId, Cx, Dispatch, IntrinsicId, Isolate, JsObject, Local, ObjectClass, WalkIds, object,
};

/// Gives the realm a prototype for the Map and Set Iterators (the builtins make the real ones).
fn install_iterators(cx: &mut Cx<'_>, rt: &Runtime) {
    for id in [
        IntrinsicId::MapIteratorPrototype,
        IntrinsicId::SetIteratorPrototype,
    ] {
        crate::builtins::set_intrinsic(rt, id, cx.new_object().bits());
    }
}

/// A Set, or a Map to twice the key, of the keys `0..n` without those that 7 divides.
fn table<'s>(cx: &mut Cx<'s>, class: ObjectClass, n: i32) -> Local<'s, JsObject> {
    let proto = cx.new_object();
    let o = cx.new_collection(proto, class);
    for k in 0..n {
        put(cx, o, class, k);
    }
    for k in (0..n).step_by(7) {
        cx.collection_delete(o, class, Local::int32(k)).unwrap();
    }
    o
}

fn put<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>, class: ObjectClass, k: i32) {
    if class == ObjectClass::Set {
        cx.collection_set(o, class, Local::int32(k), Local::undefined())
            .unwrap();
    } else {
        cx.collection_set(o, class, Local::int32(k), Local::int32(2 * k))
            .unwrap();
    }
}

/// The int32 elements of the Array `a`; an Array inside gives `key * 1000 + value`.
fn ints(a: u64) -> Vec<i32> {
    (0..object::array_len(a))
        .map(|i| {
            let v = object::array_get(a, i).expect("no hole");
            let v: Local<'_> = Local::from_bits(v);
            v.as_int32().unwrap_or_else(|| {
                let p = ints(v.bits());
                assert_eq!(p.len(), 2);
                p[0] * 1000 + p[1]
            })
        })
        .collect()
}

#[test]
fn the_entries_take_the_units_of_their_steps() {
    with_cx(false, |cx, rt| {
        rt.call_window_jitter.set(crate::profile::JITTER_OFF);
        install_iterators(cx, rt);
        for n in [0, 1, 8, 300, 24_000] {
            let want: Vec<i32> = (0..n).filter(|k| k % 7 != 0).collect();
            let units = want.len() as u64 + 1;
            // (a poll gives less when a collection is near, so the budget is compared for small tables only)
            let budget = |cx: &mut Cx<'_>| if n < 1_000 { cx.inner().budget } else { 0 };
            let (set, map) = (
                table(cx, ObjectClass::Set, n),
                table(cx, ObjectClass::Map, n),
            );
            for b0 in [-3, 0, 1, 2, 3, 100, 9_999, 10_000, 10_001, 25_000] {
                budget_after_spec_units(cx, b0, units);
                let left = budget(cx);
                let what = format!("{n} keys from budget {b0}");
                cx.inner().budget = b0;
                let c = cx.collection_cursor(set, ObjectClass::Set).unwrap();
                let a = cx.array_of_cursor(&c, false).unwrap().expect("a table");
                assert_eq!((ints(a.bits()), budget(cx)), (want.clone(), left), "{what}");
                crate::elements::check(a.bits()).unwrap();
                for (keys, values) in [(true, false), (false, true), (true, true)] {
                    let of = |k: &i32| match (keys, values) {
                        (true, true) => k * 1000 + 2 * k,
                        (true, _) => *k,
                        _ => 2 * k,
                    };
                    let class = ObjectClass::Map;
                    let it = cx
                        .new_collection_iterator(map, class, keys, values)
                        .unwrap();
                    cx.inner().budget = b0;
                    let a = cx.array_of_iterator(it, ObjectClass::MapIterator).unwrap();
                    assert_eq!(budget(cx), left, "{what}, {keys} {values}");
                    let want: Vec<i32> = want.iter().map(of).collect();
                    assert_eq!(
                        ints(a.expect("a table").bits()),
                        want,
                        "{what}, {keys} {values}"
                    );
                    // The iterator is done, and an iterator that is done has no table.
                    assert!(
                        cx.array_of_iterator(it, ObjectClass::MapIterator)
                            .unwrap()
                            .is_none()
                    );
                }
            }
        }
    });
}

#[test]
fn the_entries_are_read_after_the_last_poll() {
    /// The runtime, the Set, and what the callback does.
    struct Change(*const Runtime, u64, u8);
    // SAFETY: the callback runs on the isolate thread, at a poll inside this test, while the
    // isolate (and its boxed runtime) lives.
    unsafe impl Send for Change {}
    impl Change {
        fn run(&self) {
            // SAFETY: see `unsafe impl Send for Change`.
            let rt = unsafe { &*self.0 };
            let set = |k| {
                crate::ordered_table::set(
                    rt,
                    self.1,
                    Local::int32(k).bits(),
                    crate::frame::UNDEFINED,
                )
                .is_ok()
            };
            match self.2 {
                0 => {
                    // (more keys than the table has room for: the cursor's table is an old one then)
                    assert!((100..200).all(set));
                    assert!(crate::ordered_table::delete(
                        rt,
                        self.1,
                        Local::int32(3).bits()
                    ));
                }
                _ => crate::ordered_table::clear(rt, self.1),
            }
        }
    }
    let mut iso = isolate(config(Dispatch::DEFAULT, false));
    let (h, t) = (iso.interrupt_handle(), iso.terminate_handle());
    let iso: &mut Isolate = &mut iso;
    let mut cx = Cx::new(&mut iso.cx);
    let rt: &Runtime = &iso.rt;
    let cx = &mut cx;
    install_iterators(cx, rt);
    let class = ObjectClass::Set;
    for change in 0..2u8 {
        for iterator in [false, true] {
            let o = table(cx, class, 6);
            let c = cx.collection_cursor(o, class).unwrap();
            let it = cx.new_collection_iterator(o, class, false, true).unwrap();
            let change_at_poll = Change(rt, o.bits(), change);
            h.request(Box::new(move || change_at_poll.run()));
            cx.inner().budget = 3;
            let a = if iterator {
                cx.array_of_iterator(it, ObjectClass::SetIterator)
            } else {
                cx.array_of_cursor(&c, false)
            };
            let got = ints(a.unwrap().expect("a table").bits());
            let want: Vec<i32> = match change {
                0 => [1, 2, 4, 5].into_iter().chain(100..200).collect(),
                _ => Vec::new(),
            };
            assert_eq!(got, want, "change {change}, iterator {iterator}");
        }
    }
    let o = table(cx, class, 6);
    let it = cx.new_collection_iterator(o, class, false, true).unwrap();
    t.terminate();
    cx.inner().budget = 3;
    assert!(cx.array_of_iterator(it, ObjectClass::SetIterator).is_err());
    assert!(rt.terminating.replace(false), "a termination");
    rt.take_pending();
    let a = cx.array_of_iterator(it, ObjectClass::SetIterator).unwrap();
    assert_eq!(ints(a.expect("not done").bits()), [1, 2, 3, 4, 5]);
}

#[test]
fn an_array_goes_into_a_set_up_to_the_next_poll() {
    // (an Array's walk reads none of them)
    const IDS: WalkIds = WalkIds {
        set_values: BuiltinId::new(1, 0),
        set_next: BuiltinId::new(1, 1),
        map_entries: BuiltinId::new(1, 2),
        map_next: BuiltinId::new(1, 3),
    };
    with_cx(false, |cx, rt| {
        let a = number_array(rt, 500, 503);
        for (budget, taken) in [
            (-1, 0),
            (0, 0),
            (1, 0),
            (2, 1),
            (100, 99),
            (504, 503),
            (9_000, 503),
        ] {
            let proto = cx.new_object();
            let o = cx.new_collection(proto, ObjectClass::Set);
            let mut w = cx
                .walk(a, &IDS)
                .expect("an Array that iterates as it was made");
            assert_eq!(cx.walk_count(&w), 503);
            cx.inner().budget = budget;
            cx.walk_into_set(&mut w, o);
            assert_eq!(cx.inner().budget, budget - taken, "budget {budget}");
            let size = cx.collection_size(o, ObjectClass::Set).unwrap();
            assert_eq!(size as i64, taken.min(501), "budget {budget}");
            cx.inner().budget = 1_000;
            let mut rest = 0;
            while cx.walk_next(&mut w).unwrap().is_some() {
                rest += 1;
            }
            assert_eq!(rest, 503 - taken, "budget {budget}");
        }
    });
}

#[test]
fn a_new_array_of_holes_is_that_of_a_set_of_length() {
    with_cx(false, |_, rt| {
        let most = object::arr::MAX_HOLEY;
        for len in [0, 1, 10, 5_000, most, most + 1, u32::MAX] {
            let a = crate::natives::new_array_of_holes(rt, len);
            let b = object::new_array(rt, 0);
            assert!(object::array_set_length(rt, b, len));
            let facts = |o| {
                let of_shape = crate::shape::shape_of(o);
                (of_shape, crate::elements::kind_of(o), object::array_len(o))
            };
            assert_eq!(facts(a), facts(b), "length {len}");
            assert_eq!(object::array_get(a, 0), None, "length {len}");
            crate::elements::check(a).unwrap();
        }
    });
}

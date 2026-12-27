//! Refits (`shape/refit.rs`, `props/refit.rs`, `shape_cache/refits.rs`): the fast shape of an object
//! after a delete, a change of attributes, a new prototype and a lock; the limits after which it
//! goes to dictionary mode; the table of the refits that ran. The JS side is in
//! `ep9_builtins/tests/object_refits.rs`.
//!
//! Each test runs without and with GC stress (a collection before every allocation) and the heap
//! verifier. A shape that no object has is weak, so a test holds an object of each shape that it
//! looks at again.

use super::{config, isolate, on_big_stack};
use crate::frame::{HOLE, NULL, UNDEFINED, int32_bits as int};
use crate::interp::Cx as VmCx;
use crate::object::{self, attr};
use crate::props::refit::{MAX_UNITS, lock, set_integrity, units};
use crate::runtime::{Atom, Root, Runtime};
use crate::shape::refit::{MAX_COPY, MAX_STEPS};
use crate::shape::{self, ACCESSOR, MAX_TRANSITIONS};
use crate::shape_cache::refits::{PRICE, Purse};
use crate::{Dispatch, atoms, field_rep, kinds, property, props, realm, symbol};

/// The credit of the objects that are no function, and the shapes that it pays.
const CREDIT: u32 = Purse::Objects.full();
const FULL: u32 = CREDIT / PRICE;

/// The attributes of a normal data property.
const W: i32 = attr::DEFAULT;

/// Runs `f` in a new isolate without and with GC stress; `f` gets whether it runs under stress.
fn each(f: fn(&mut VmCx, &Runtime, bool)) {
    for stress in [false, true] {
        on_big_stack(move || {
            let mut c = config(Dispatch::DEFAULT, stress);
            c.heap.verify_after_gc = true;
            let mut iso = isolate(c);
            {
                let iso = &mut iso;
                f(&mut iso.cx, &iso.rt, stress);
            }
            iso.collect_garbage();
            iso.verify_heap().unwrap();
        });
    }
}

fn key(rt: &Runtime, name: &str) -> u64 {
    atoms::intern_str(rt, name)
}

/// The names `<p>0`, `<p>1`, ... The global object gets a property of each name: no collection looks
/// into the `Vec`.
fn names(rt: &Runtime, p: &str, n: usize) -> Vec<u64> {
    let name = |i| {
        let k = key(rt, &format!("{p}{i}"));
        props::own_define(rt, rt.global(), k, int(0), W);
        k
    };
    (0..n).map(name).collect()
}

fn fast(o: u64) -> bool {
    !shape::is_dictionary(shape::shape_of(o))
}

fn new_proto(rt: &Runtime) -> u64 {
    object::new_plain_object(rt)
}

/// A property: key, value, attributes.
type Prop = (u64, u64, i32);

/// The data properties `keys` with the values 10, 11, ...
fn data(keys: &[u64]) -> Vec<Prop> {
    let v = |i: usize| int(10 + i as i32);
    keys.iter()
        .enumerate()
        .map(|(i, &k)| (k, v(i), W))
        .collect()
}

/// A new object under `proto` with `want`, made by adds only.
fn made(rt: &Runtime, proto: u64, want: &[Prop]) -> u64 {
    let o = object::new_object(rt, proto);
    for &(k, v, a) in want {
        props::own_define(rt, o, k, v, a);
    }
    o
}

/// `o` has the properties `want` in this order, and each lookup, field and representation is right.
fn holds(rt: &Runtime, o: u64, want: &[Prop]) {
    let got: Vec<Prop> = (0..props::own_count(o))
        .map(|i| props::own_entry(o, i))
        .collect();
    assert_eq!(got, want);
    let s = shape::shape_of(o);
    shape::check(rt, s).unwrap();
    for (i, &(k, v, a)) in want.iter().enumerate() {
        assert_eq!(props::own_get(o, k), Some((v, a)), "property {i}");
        if fast(o) {
            assert_eq!(shape::lookup(rt, s, k).map(|f| f.index), Some(i));
            assert_eq!(props::field_get(o, s, i), v);
            let r = shape::details_at(s, i).rep();
            assert!(
                field_rep::fits(r, v),
                "field {i}: {r} does not allow {v:#x}"
            );
        }
    }
}

/// `o` has a fast shape, and it is the one that adds alone give.
fn as_made(rt: &Runtime, o: u64, want: &[Prop]) {
    assert!(fast(o));
    holds(rt, o, want);
    let direct = made(rt, object::proto_of(o), want);
    assert_eq!(shape::shape_of(o), shape::shape_of(direct));
}

#[test]
fn a_delete_gives_the_shape_of_the_other_adds() {
    each(|_, rt, _| {
        let ks = names(rt, "p", 24);
        // In-object fields only, and in-object and out-of-line ones.
        for n in [1, 2, 3, 5, 13, 24] {
            for i in 0..n {
                let proto = new_proto(rt);
                let mut want = data(&ks[..n]);
                let o = made(rt, proto, &want);
                let s = shape::shape_of(o);
                assert_eq!(props::own_delete(rt, o, ks[i]), Some(W));
                want.remove(i);
                as_made(rt, o, &want);
                assert_eq!(props::own_get(o, ks[i]), None);
                // The field that nobody has now holds nothing (a GC would keep it alive).
                assert_eq!(props::field_get(o, s, n - 1), UNDEFINED);
                assert_eq!(units(o) == 0, i + 1 == n, "the last one costs nothing");
                // The next add goes to the end.
                props::own_define(rt, o, ks[i], int(1), W);
                want.push((ks[i], int(1), W));
                holds(rt, o, &want);
            }
        }
    });
}

#[test]
fn an_attribute_change_gives_the_shape_of_the_adds_with_it() {
    each(|_, rt, _| {
        let ks = names(rt, "p", 13);
        let get = realm::new_host_function(rt, |_, _, _, _| unreachable!(), "get", 0, false);
        for i in [0, 1, 6, 12] {
            let pair = crate::accessor::new_pair(rt, get, UNDEFINED);
            for (v, a) in [
                (int(5), W & !attr::WRITABLE),
                (get, W & !attr::ENUMERABLE),
                (crate::conv::num(0.5), 0),
                (pair, ACCESSOR | attr::CONFIGURABLE),
            ] {
                let o = made(rt, new_proto(rt), &data(&ks));
                props::own_define(rt, o, ks[i], v, a);
                let mut want = data(&ks);
                want[i] = (ks[i], v, a);
                as_made(rt, o, &want);
                // And back.
                props::own_define(rt, o, ks[i], int(3), W);
                want[i] = (ks[i], int(3), W);
                as_made(rt, o, &want);
            }
        }
    });
}

#[test]
fn a_new_prototype_gives_the_shape_of_the_adds_under_it() {
    each(|_, rt, _| {
        for n in [1, 4, 13] {
            let want = data(&names(rt, "p", n));
            for p in [new_proto(rt), NULL, rt.root(Root::ArrayPrototype)] {
                let o = made(rt, new_proto(rt), &want);
                assert!(property::set_prototype_of(rt, o, p));
                assert_eq!(object::proto_of(o), p);
                assert!(fast(o));
                holds(rt, o, &want);
                // The same step again finds the shape.
                let q = made(rt, new_proto(rt), &want);
                assert!(property::set_prototype_of(rt, q, p));
                assert_eq!(shape::shape_of(o), shape::shape_of(q));
                if p != NULL {
                    assert!(shape::is_prototype_object(p));
                }
            }
        }
    });
}

#[test]
fn a_lock_gives_a_shape_of_the_locked_tree() {
    each(|cx, rt, _| {
        let ks = names(rt, "p", 13);
        for n in [0, 1, 4, 13] {
            let (proto, want) = (new_proto(rt), data(&ks[..n]));
            let (o, q) = (made(rt, proto, &want), made(rt, proto, &want));
            assert!(property::prevent_extensions(rt, o));
            assert!(property::prevent_extensions(rt, q));
            let s = shape::shape_of(o);
            assert!(fast(o) && !property::is_extensible(o));
            assert_eq!(s, shape::shape_of(q), "one shape for the same steps");
            holds(rt, o, &want);
            // Neither a named add nor an element gets in, and another object is not locked.
            for k in [key(rt, "new"), key(rt, "0"), int(7)] {
                assert!(property::set_keyed(cx, o, k, int(1), true).is_err());
                rt.take_pending();
                assert!(property::define_keyed(cx, o, k, int(1)).is_err());
                rt.take_pending();
            }
            assert!(!property::set_prototype_of(rt, o, NULL));
            assert_eq!(shape::shape_of(o), s);
            holds(rt, o, &want);
            let free = made(rt, proto, &want);
            assert!(property::is_extensible(free));
            props::own_define(rt, free, key(rt, "new"), int(1), W);
            assert!(fast(free));
            // A locked object still loses properties, and stays locked.
            if n > 1 {
                for k in [ks[0], ks[n - 1]] {
                    assert!(props::own_delete(rt, o, k).is_some());
                    assert!(fast(o) && !property::is_extensible(o));
                }
                holds(rt, o, &want[1..n - 1]);
            }
        }
    });
}

#[test]
fn set_integrity_takes_the_attributes_of_each_property() {
    each(|_, rt, _| {
        let ks = names(rt, "p", 4);
        let private = symbol::new_private(rt, key(rt, "#x"));
        for frozen in [false, true] {
            for dictionary in [false, true] {
                let pair = crate::accessor::new_pair(rt, UNDEFINED, UNDEFINED);
                let get = ACCESSOR | attr::ENUMERABLE | attr::CONFIGURABLE;
                let ro = attr::ENUMERABLE;
                let o = made(
                    rt,
                    new_proto(rt),
                    &[
                        (ks[0], int(1), W),
                        (ks[1], pair, get),
                        (private, int(2), W),
                        (ks[2], int(3), ro),
                    ],
                );
                if dictionary {
                    props::to_dictionary(rt, o);
                }
                assert!(set_integrity(rt, o, frozen));
                assert_eq!((fast(o), property::is_extensible(o)), (!dictionary, false));
                let w = if frozen { 0 } else { attr::WRITABLE };
                holds(
                    rt,
                    o,
                    &[
                        (ks[0], int(1), attr::ENUMERABLE | w),
                        (ks[1], pair, ACCESSOR | attr::ENUMERABLE),
                        (private, int(2), W),
                        (ks[2], int(3), ro),
                    ],
                );
            }
        }
        // Refused, and nothing changed: another kind, elements, a value that the first read makes.
        let a = object::new_array(rt, 2);
        let e = made(rt, new_proto(rt), &data(&ks));
        assert!(object::element_set(rt, e, 0, int(1)));
        let lazy = made(rt, new_proto(rt), &[(ks[0], HOLE, W)]);
        for o in [a, e, lazy] {
            let s = shape::shape_of(o);
            assert!(!set_integrity(rt, o, true));
            assert_eq!(shape::shape_of(o), s);
        }
        for o in [a, e] {
            assert!(!lock(rt, o, 0));
        }
    });
}

/// A found shape gets the join of the field bits, on the walk and out of the table of the refits.
#[test]
fn a_found_shape_allows_the_values_of_the_new_object() {
    each(|_, rt, _| {
        let (a, b, c) = (key(rt, "a"), key(rt, "b"), key(rt, "c"));
        let half = crate::conv::num(0.5);
        for table in [false, true] {
            for (first, second) in [(int(1), half), (int(1), a), (half, a), (a, half)] {
                let proto = new_proto(rt);
                let ints = |v: u64| [(a, int(1), W), (b, v, W), (c, v, W)];
                // An object of the target shape, whose fields hold `first`.
                let target = made(rt, proto, &[(b, first, W), (c, first, W)]);
                let o = made(rt, proto, &ints(if table { first } else { second }));
                if table {
                    let o2 = made(rt, proto, &ints(first));
                    props::own_delete(rt, o2, a);
                    assert_eq!(shape::shape_of(o2), shape::shape_of(target));
                    assert!(props::own_replace(rt, o, b, second));
                    assert!(props::own_replace(rt, o, c, second));
                }
                props::own_delete(rt, o, a);
                assert_eq!(shape::shape_of(o), shape::shape_of(target));
                holds(rt, o, &[(b, second, W), (c, second, W)]);
                holds(rt, target, &[(b, first, W), (c, first, W)]);
                // A new value is no constant of the shape.
                let s = shape::shape_of(o);
                assert!(!table || !shape::details_at(s, 0).is_const());
            }
        }
        // The new value of an attribute change, too.
        for v in [half, a] {
            let proto = new_proto(rt);
            let ro = W & !attr::WRITABLE;
            let _hold = made(rt, proto, &[(a, int(1), ro), (b, int(1), W)]);
            for v in [int(1), v, v] {
                let o = made(rt, proto, &[(a, int(1), W), (b, int(1), W)]);
                props::own_define(rt, o, a, v, ro);
                as_made(rt, o, &[(a, v, ro), (b, int(1), W)]);
            }
        }
    });
}

/// While a field is const, each object of its family still has the value that it got there first: one
/// that comes back to a shape with another value finds the bit clear.
#[test]
fn a_field_that_an_object_left_is_not_const() {
    each(|_, rt, _| {
        let ks = names(rt, "k", 3);
        let ro = W & !attr::WRITABLE;
        let new = |o: u64, i: usize| props::own_define(rt, o, ks[i], int(7), W);
        for step in 0..5 {
            let (p, q) = (new_proto(rt), new_proto(rt));
            let (o, other) = (made(rt, p, &data(&ks)), made(rt, p, &data(&ks)));
            let s = shape::shape_of(o);
            let is_const = |i: usize| shape::details_at(s, i).is_const();
            assert!((0..3).all(is_const));
            // The last property, and two of them; an older one; an attribute; the prototype.
            let first = match step {
                0 => {
                    props::own_delete(rt, o, ks[2]);
                    new(o, 2);
                    2
                }
                1 => {
                    props::own_delete(rt, o, ks[2]);
                    props::own_delete(rt, o, ks[1]);
                    new(o, 1);
                    new(o, 2);
                    1
                }
                2 => {
                    props::own_delete(rt, o, ks[0]);
                    props::own_delete(rt, o, ks[2]);
                    props::own_delete(rt, o, ks[1]);
                    (0..3).for_each(|i| new(o, i));
                    0
                }
                3 => {
                    props::own_define(rt, o, ks[1], int(7), ro);
                    new(o, 1);
                    1
                }
                _ => {
                    assert!(property::set_prototype_of(rt, o, q));
                    assert!(props::own_replace(rt, o, ks[1], int(7)));
                    assert!(property::set_prototype_of(rt, o, p));
                    0
                }
            };
            assert_eq!(shape::shape_of(o), s, "step {step}: it came back");
            assert_eq!(shape::shape_of(other), s);
            for i in 0..3 {
                assert_eq!(is_const(i), i < first, "step {step}, field {i}");
            }
            holds(rt, other, &data(&ks));
        }
    });
}

/// The rule of `construct_ic.rs`: a fast function keeps the field index of its `prototype`.
#[test]
fn the_prototype_of_a_function_keeps_its_field() {
    each(|_, rt, _| {
        let ks = names(rt, "s", 3);
        let make = || {
            let f = realm::new_host_function(rt, |_, _, _, _| unreachable!(), "f", 0, false);
            let p = rt.atom(Atom::Prototype);
            for (k, a) in [(ks[0], W), (p, attr::WRITABLE), (ks[1], W), (ks[2], W)] {
                props::own_define(rt, f, k, int(1), a);
            }
            (f, p)
        };
        let index = |f: u64, p: u64| shape::lookup(rt, shape::shape_of(f), p).unwrap().index;
        let (f, p) = make();
        let at = index(f, p);
        assert!(props::own_delete(rt, f, ks[1]).is_some());
        assert!(property::set_prototype_of(rt, f, new_proto(rt)));
        props::own_define(rt, f, p, int(2), 0);
        assert!(set_integrity(rt, f, true));
        assert!(fast(f));
        assert_eq!(index(f, p), at);
        let (f, _) = make();
        assert!(props::own_delete(rt, f, ks[0]).is_some());
        assert!(!fast(f), "a property before `prototype`");
        // Any other object has no such rule.
        let o = made(rt, new_proto(rt), &data(&[ks[0], p, ks[1]]));
        assert!(props::own_delete(rt, o, ks[0]).is_some());
        assert!(fast(o));
    });
}

/// An object that is used as a map gets a table after a few deletes, whatever its keys are.
#[test]
fn an_object_has_a_number_of_units() {
    each(|_, rt, _| {
        // Keys that come back, and keys that are always new.
        for fresh in [false, true] {
            let mut o = Vec::new();
            for round in 0..3 {
                o.push(made(rt, new_proto(rt), &data(&names(rt, "k", 6))));
                let o = o[round];
                let mut steps = 0;
                while fast(o) {
                    let (first, _, _) = props::own_entry(o, 0);
                    assert!(props::own_delete(rt, o, first).is_some());
                    let k = if fresh {
                        key(rt, &format!("n{round}x{steps}"))
                    } else {
                        first
                    };
                    props::own_define(rt, o, k, int(steps), W);
                    steps += 1;
                    assert!(units(o) <= MAX_UNITS);
                }
                assert!((1..=7).contains(&steps), "{steps} deletes");
            }
        }
        // A new prototype and a change of attributes of a prototype, again and again.
        let (p, q) = (new_proto(rt), new_proto(rt));
        let o = made(rt, p, &data(&names(rt, "k", 3)));
        let n = (1..100).find(|i| {
            assert!(property::set_prototype_of(
                rt,
                o,
                if i % 2 == 0 { p } else { q }
            ));
            !fast(o)
        });
        assert!(n.is_some_and(|n| n <= 16), "{n:?} new prototypes");
        let c = object::new_object(rt, o);
        assert!(shape::is_prototype_object(object::proto_of(c)));
        let u = made(rt, NULL, &data(&names(rt, "k", 3)));
        let _child = object::new_object(rt, u);
        let k = key(rt, "k1");
        let n = (1..100).find(|&i| {
            props::own_define(rt, u, k, int(i), if i % 2 == 0 { W } else { 0 });
            !fast(u)
        });
        assert!(n.is_some_and(|n| n <= 17), "{n:?} changes");
    });
}

/// An object that lost a property pays for each shape that a later add makes; one that did not, and
/// an add that finds its shape, pay nothing.
#[test]
fn the_adds_after_a_delete_cost_units() {
    each(|_, rt, _| {
        let ks = names(rt, "k", 3);
        let proto = new_proto(rt);
        let o = made(rt, proto, &data(&ks));
        props::own_define(rt, o, key(rt, "more"), int(1), W);
        assert_eq!(units(o), 0);
        assert!(props::own_delete(rt, o, ks[0]).is_some());
        let left = shape::shape_of(o);
        let was = units(o);
        assert!(was > 0);
        let twin = made(rt, proto, &[(ks[1], int(1), W), (ks[2], int(1), W)]);
        props::own_define(rt, twin, key(rt, "more"), int(1), W);
        assert_eq!(shape::shape_of(twin), left);
        props::own_define(rt, twin, key(rt, "x"), int(1), W);
        props::own_define(rt, o, key(rt, "x"), int(1), W);
        assert_eq!((units(o), units(twin)), (was, 0), "the shape was there");
        props::own_define(rt, o, key(rt, "y"), int(1), W);
        assert_eq!(units(o), was + 1, "a new shape");
        for i in 0.. {
            if !fast(o) {
                assert_eq!(units(o), MAX_UNITS);
                break;
            }
            assert!(i <= MAX_UNITS);
            props::own_define(rt, o, key(rt, &format!("z{i}")), int(1), W);
        }
        // With the credit of the isolate used up, too.
        let (o, w) = (made(rt, new_proto(rt), &data(&ks)), key(rt, "w"));
        assert!(props::own_delete(rt, o, ks[0]).is_some());
        assert!(fast(o));
        rt.shape_cache.refits().pay(Purse::Objects, CREDIT);
        props::own_define(rt, o, w, int(1), W);
        assert!(!fast(o));
        assert_eq!(props::own_get(o, w), Some((int(1), W)));
    });
}

/// The credit of the isolate: many objects that change in ways that are always new get tables; a way
/// of the table, a function (it has a credit of its own) and a prototype do not need it.
#[test]
fn the_isolate_has_a_credit_for_new_shapes() {
    each(|_, rt, stress| {
        if stress {
            return; // (each collection refills it)
        }
        let refits = rt.shape_cache.refits();
        let room = || refits.room(Purse::Objects);
        assert_eq!(room(), FULL);
        let ks = names(rt, "k", 4);
        let want = data(&ks);
        let (proto, known) = (new_proto(rt), want[1..].to_vec());
        let hold = made(rt, proto, &known);
        let free = room();
        // Each has its own prototype, so each needs new shapes.
        let (mut kept, before) = (0, rt.heap.stats().collections);
        for _ in 0..3 * FULL {
            let o = made(rt, new_proto(rt), &want);
            assert!(props::own_delete(rt, o, ks[0]).is_some());
            kept += u32::from(fast(o));
            holds(rt, o, &known);
        }
        // (3 new shapes each; a collection gives 32)
        let more = (rt.heap.stats().collections - before) as u32;
        assert!((free / 3..=free / 3 + 11 * more).contains(&kept), "{kept}");
        // With no credit a delete takes only a way of the table, also if all its shapes are there.
        refits.pay(Purse::Objects, CREDIT);
        assert_eq!(room(), 0);
        let o = made(rt, proto, &want);
        assert!(props::own_delete(rt, o, ks[0]).is_some());
        assert!(!fast(o));
        holds(rt, o, &known);
        (0..40).for_each(|_| rt.heap.collect());
        let o = made(rt, proto, &want);
        assert!(props::own_delete(rt, o, ks[0]).is_some());
        assert!(fast(o));
        refits.pay(Purse::Objects, CREDIT);
        let o = made(rt, new_proto(rt), &want);
        assert!(props::own_delete(rt, o, ks[0]).is_some());
        assert!(!fast(o));
        // An object under a prototype that is new.
        let o = made(rt, proto, &want);
        assert!(property::set_prototype_of(rt, o, new_proto(rt)));
        assert!(!fast(o));
        // A known way.
        let o = made(rt, proto, &want);
        assert!(props::own_delete(rt, o, ks[0]).is_some());
        assert_eq!(shape::shape_of(o), shape::shape_of(hold));
        // A function, and a prototype.
        let f = realm::new_host_function(rt, |_, _, _, _| unreachable!(), "f", 0, false);
        for &(k, v, a) in &want {
            props::own_define(rt, f, k, v, a);
        }
        assert!(props::own_delete(rt, f, ks[0]).is_some());
        assert!(property::set_prototype_of(rt, f, new_proto(rt)));
        assert!(fast(f));
        let p = made(rt, new_proto(rt), &want);
        let _child = object::new_object(rt, p);
        assert!(props::own_delete(rt, p, ks[0]).is_some());
        assert!(fast(p));
        holds(rt, p, &known);
        // The known way gives credit back.
        for _ in 0..2 * PRICE {
            let o = made(rt, proto, &want);
            assert!(props::own_delete(rt, o, ks[0]).is_some());
            assert!(fast(o));
        }
        assert!((2..=3).contains(&room()), "{}", room());
        rt.heap.collect();
        assert!((34..=35).contains(&room()), "{}", room());
        refits.pay(Purse::Objects, 0);
        (0..40).for_each(|_| rt.heap.collect());
        assert_eq!(room(), FULL);
    });
}

/// Refits of an object that goes to dictionary mode later were in vain: that costs credit, so short
/// maps soon get a table at the first delete. An object with no refit before costs nothing.
#[test]
fn an_object_that_gives_up_costs_credit() {
    each(|_, rt, stress| {
        if stress {
            return; // (each collection refills it)
        }
        let room = || rt.shape_cache.refits().room(Purse::Objects);
        let ks = names(rt, "k", 4);
        let proto = new_proto(rt);
        let o = made(rt, proto, &data(&ks));
        let free = room();
        props::to_dictionary(rt, o);
        assert_eq!(room(), free);
        let o = made(rt, proto, &data(&ks));
        assert!(props::own_delete(rt, o, ks[1]).is_some());
        assert!(fast(o));
        let free = room();
        props::to_dictionary(rt, o);
        assert_eq!(room(), free - 1);
        // A function pays nothing for that.
        let f = realm::new_host_function(rt, |_, _, _, _| unreachable!(), "f", 0, false);
        data(&ks)
            .iter()
            .for_each(|&(k, v, a)| props::own_define(rt, f, k, v, a));
        assert!(props::own_delete(rt, f, ks[1]).is_some());
        assert!(units(f) != 0);
        props::to_dictionary(rt, f);
        assert_eq!(room(), free - 1);
        // Maps that end as tables: soon each goes there at its first delete.
        let mut first = 0;
        for _ in 0..2 * FULL {
            let o = made(rt, proto, &data(&ks));
            assert!(props::own_delete(rt, o, ks[1]).is_some());
            first += u32::from(!fast(o));
            props::to_dictionary(rt, o);
        }
        assert_eq!(room(), 0);
        assert_eq!(first, 0, "a way of the table is free");
        let o = made(rt, proto, &data(&ks));
        assert!(props::own_delete(rt, o, ks[2]).is_some());
        assert!(!fast(o), "a new way is not");
    });
}

#[test]
fn a_refit_takes_a_number_of_steps() {
    each(|_, rt, stress| {
        if stress {
            return; // the shapes of 64 keys under stress take long, and nothing here is about the GC
        }
        let ks = names(rt, "k", MAX_STEPS + 1);
        for (n, fits) in [(MAX_STEPS, true), (MAX_STEPS + 1, false)] {
            let proto = new_proto(rt);
            let want = data(&ks[..n]);
            let o = made(rt, proto, &want);
            assert!(props::own_delete(rt, o, ks[0]).is_some());
            assert_eq!(fast(o), fits, "delete of {n}");
            holds(rt, o, &want[1..]);
            let mut ro = want.clone();
            ro[0].2 = 0;
            let o = made(rt, proto, &want);
            props::own_define(rt, o, ks[0], ro[0].1, 0);
            assert_eq!(fast(o), fits, "attributes of {n}");
            holds(rt, o, &ro);
            let o = made(rt, proto, &want);
            assert!(property::set_prototype_of(rt, o, new_proto(rt)));
            assert_eq!(fast(o), fits, "a prototype for {n}");
            holds(rt, o, &want);
            let o = made(rt, proto, &want);
            assert!(property::prevent_extensions(rt, o));
            assert!(!property::is_extensible(o));
            assert_eq!(fast(o), fits, "a lock of {n}");
            holds(rt, o, &want);
        }
        // A step that makes more shapes than the object has units is its last one.
        let want = data(&ks[..40]);
        let o = made(rt, new_proto(rt), &want);
        assert!(props::own_delete(rt, o, ks[0]).is_some());
        assert!(fast(o) && units(o) == MAX_UNITS);
        assert!(props::own_delete(rt, o, ks[1]).is_some());
        assert!(!fast(o));
        holds(rt, o, &want[2..]);
        // All the shapes of a step or none: a credit for 38 makes none of the 39.
        let refits = rt.shape_cache.refits();
        let room = || refits.room(Purse::Objects);
        refits.pay(Purse::Objects, room() - 38);
        assert_eq!(room(), 38);
        let o = made(rt, new_proto(rt), &want);
        assert!(props::own_delete(rt, o, ks[0]).is_some());
        assert!(!fast(o));
        assert_eq!((room(), units(o)), (38, 0));
        let root = shape::shape_of(object::new_object(rt, object::proto_of(o)));
        assert_eq!(shape::transition_count(root), 1, "no shape made in vain");
        holds(rt, o, &want[1..]);
    });
}

/// A prototype gets a new unique shape; the descriptors of the old one stay as they are.
#[test]
fn a_prototype_gets_a_changed_copy() {
    each(|_, rt, stress| {
        for n in [1, 3, 9, MAX_COPY, MAX_COPY + 1] {
            if stress && n > 9 {
                continue;
            }
            let ks = names(rt, "k", n);
            let want = data(&ks);
            for step in 0..4 {
                let u = made(rt, new_proto(rt), &want);
                let child = object::new_object(rt, u);
                let s = shape::shape_of(u);
                let before: Vec<_> = (0..n).map(|i| shape::entry_at(s, i)).collect();
                let epoch = rt.shapes.proto_epoch.get();
                let (mut then, mut open) = (want.clone(), true);
                match step {
                    0 => {
                        assert!(props::own_delete(rt, u, ks[0]).is_some());
                        then.remove(0);
                    }
                    1 => {
                        props::own_define(rt, u, ks[n / 2], int(9), 0);
                        then[n / 2] = (ks[n / 2], int(9), 0);
                    }
                    2 => {
                        assert!(property::prevent_extensions(rt, u));
                        open = false;
                    }
                    _ => {
                        assert!(set_integrity(rt, u, true));
                        then.iter_mut().for_each(|p| p.2 = attr::ENUMERABLE);
                        open = false;
                    }
                }
                let limit = if step >= 2 { MAX_STEPS } else { MAX_COPY };
                // (the only property of `n` = 1 is its last one: no refit)
                assert_eq!(fast(u), n <= limit, "{n} properties, step {step}");
                assert_eq!(property::is_extensible(u), open);
                assert_eq!(object::proto_of(child), u);
                assert!(shape::is_prototype_object(u));
                assert!(rt.shapes.proto_epoch.get() > epoch, "a structural change");
                holds(rt, u, &then);
                let after: Vec<_> = (0..n).map(|i| shape::entry_at(s, i)).collect();
                if n > 1 || step > 0 {
                    assert!(before == after, "the old descriptors");
                }
            }
        }
    });
}

/// The table of the refits that ran: a shape, a limit, nothing after a collection.
#[test]
fn the_table_of_the_refits_is_empty_after_a_collection() {
    each(|_, rt, stress| {
        if stress {
            return; // (each allocation empties it)
        }
        let refits = rt.shape_cache.refits();
        let code = 1 << 28; // property 0 goes away
        let ks = names(rt, "k", 2);
        let proto = new_proto(rt);
        let o = made(rt, proto, &data(&ks));
        let s = shape::shape_of(o);
        assert!(refits.find(s, code).is_none());
        assert!(props::own_delete(rt, o, ks[0]).is_some());
        let known = |code: u32| refits.find(s, code).map(|k| (k.to, k.settled));
        assert_eq!(known(code), Some((Some(shape::shape_of(o)), true)));
        assert_eq!(known(code | 1), None);
        // A store that widens a field: the next refit compares the two shapes again.
        assert!(props::own_replace(rt, o, ks[1], ks[0]));
        assert_eq!(known(code), Some((Some(shape::shape_of(o)), false)));
        let o = made(rt, proto, &data(&ks));
        assert!(props::own_delete(rt, o, ks[0]).is_some());
        assert_eq!(known(code), Some((Some(shape::shape_of(o)), true)));
        rt.heap.collect();
        assert_eq!(known(code), None);
        // A root with half of its transitions: no refit makes one more, now and the next time.
        let (proto, hold) = (new_proto(rt), object::new_plain_object(rt));
        for (i, k) in names(rt, "t", MAX_TRANSITIONS / 2 - 1)
            .into_iter()
            .enumerate()
        {
            let o = made(rt, proto, &[(k, int(1), W)]);
            assert!(object::element_set(rt, hold, i as u32, o));
        }
        for _ in 0..2 {
            let o = made(rt, proto, &data(&ks));
            let s = shape::shape_of(o);
            assert!(fast(o));
            assert!(props::own_delete(rt, o, ks[0]).is_some());
            assert!(!fast(o));
            assert!(refits.find(s, code).is_some_and(|k| k.to.is_none()));
        }
        assert!(object::element_get(hold, 0).is_some());
        // The code of a prototype is a part of its address: an entry of another one is no answer.
        let (o, p, other) = (
            made(rt, new_proto(rt), &data(&ks)),
            new_proto(rt),
            new_proto(rt),
        );
        let wrong = shape::shape_of(made(rt, other, &data(&ks)));
        let code = 3 << 28 | (p >> 4) as u32 & 0x0FFF_FFFF;
        refits.note(shape::shape_of(o), code, Some(wrong));
        assert!(property::set_prototype_of(rt, o, p));
        assert_eq!(object::proto_of(o), p);
        as_made(rt, o, &data(&ks));
    });
}

/// Half of the transitions of a shape are for the objects that get there by adds alone: records with a
/// key of their own behind a deleted one do not take the places of the later first keys. The locked
/// tree takes no add, so refits have all of its transitions.
#[test]
fn a_refit_leaves_half_of_the_transitions_to_adds() {
    each(|_, rt, stress| {
        if stress {
            return; // (as `a_refit_takes_a_number_of_steps`)
        }
        let n = MAX_TRANSITIONS + 6;
        let (ks, tmp) = (names(rt, "r", n), key(rt, "tmp"));
        let hold = object::new_plain_object(rt);
        let mut held = 0;
        let mut keep = |o: u64| {
            assert!(object::element_set(rt, hold, held, o));
            held += 1;
        };
        let half = MAX_TRANSITIONS / 2;
        let proto = new_proto(rt);
        let root = shape::shape_of(object::new_object(rt, proto));
        for (i, &k) in ks.iter().enumerate() {
            let o = made(rt, proto, &[(tmp, int(0), W), (k, int(1), W)]);
            keep(o);
            assert!(props::own_delete(rt, o, tmp).is_some());
            holds(rt, o, &[(k, int(1), W)]);
            // (the root has the child for `tmp` too; under `tmp` 64 objects have places)
            assert_eq!(fast(o), i < half - 1, "record {i}");
        }
        assert_eq!(shape::transition_count(root), half);
        for (i, k) in names(rt, "first", half + 1).into_iter().enumerate() {
            let o = made(rt, proto, &[(k, int(1), W)]);
            keep(o);
            assert_eq!(fast(o), i < half, "a later object {i}");
        }
        // An object that lost a property makes no more of them by its adds; one that finds its shape,
        // and one that lost none, are fast.
        let proto = new_proto(rt);
        for (i, &k) in ks[..half + 1].iter().enumerate() {
            let o = made(rt, proto, &[(tmp, int(0), W), (ks[n - 1], int(1), W)]);
            assert!(props::own_delete(rt, o, tmp).is_some());
            props::own_define(rt, o, k, int(2), W);
            keep(o);
            assert_eq!(fast(o), i < half, "an add {i}");
            holds(rt, o, &[(ks[n - 1], int(1), W), (k, int(2), W)]);
        }
        let o = made(rt, proto, &[(tmp, int(0), W), (ks[n - 1], int(1), W)]);
        assert!(props::own_delete(rt, o, tmp).is_some());
        props::own_define(rt, o, ks[0], int(2), W);
        assert!(fast(o));
        let o = made(
            rt,
            proto,
            &[(ks[n - 1], int(1), W), (key(rt, "later"), int(2), W)],
        );
        assert!(fast(o));
        // The locked tree. (32 roads of 2 shapes each: the root has 64 first keys.)
        let proto = new_proto(rt);
        for (i, &k) in ks.iter().enumerate() {
            let o = made(rt, proto, &[(k, int(1), W)]);
            let was_fast = fast(o);
            keep(o);
            assert!(property::prevent_extensions(rt, o));
            assert_eq!(fast(o), was_fast, "a lock {i}");
            assert_eq!(was_fast, i < MAX_TRANSITIONS);
        }
    });
}

/// Functions have a credit of their own, for 4 times as many shapes: many functions, each with a
/// prototype of its own, get tables when it is used up. What the other objects do does not take it.
#[test]
fn functions_have_a_credit_of_their_own() {
    each(|_, rt, stress| {
        if stress {
            return; // (each collection refills it)
        }
        let refits = rt.shape_cache.refits();
        let want = data(&names(rt, "k", 6));
        let make = || {
            let f = realm::new_host_function(rt, |_, _, _, _| unreachable!(), "f", 0, false);
            for &(k, v, a) in &want {
                props::own_define(rt, f, k, v, a);
            }
            f
        };
        let full = Purse::Functions.full() / PRICE;
        assert_eq!(full, 4 * FULL);
        // (the constructors of a realm that have a parent paid for some)
        let start = refits.room(Purse::Functions);
        assert!((full - 100..=full).contains(&start), "{start}");
        refits.pay(Purse::Objects, CREDIT);
        // (8 properties with `length` and `name`)
        let f = make();
        assert!(property::set_prototype_of(rt, f, new_proto(rt)));
        assert!(fast(f));
        assert_eq!(refits.room(Purse::Functions), start - 8);
        assert_eq!(refits.room(Purse::Objects), 0);
        refits.pay(Purse::Functions, start - 8 - 7);
        let f = make();
        assert!(property::set_prototype_of(rt, f, new_proto(rt)));
        assert!(!fast(f), "7 shapes for 8 properties");
        assert_eq!(refits.room(Purse::Functions), 7);
        // Each other step pays too: the last 5 shapes of a function, and an add after a delete.
        let f = make();
        assert!(props::own_delete(rt, f, want[0].0).is_some());
        assert!(fast(f));
        assert_eq!(refits.room(Purse::Functions), 2);
        props::own_define(rt, f, key(rt, "x"), int(1), W);
        props::own_define(rt, f, key(rt, "y"), int(1), W);
        assert!(fast(f));
        assert_eq!(refits.room(Purse::Functions), 0);
        props::own_define(rt, f, key(rt, "z"), int(1), W);
        assert!(!fast(f));
        // A prototype needs no credit, also if it is a function.
        let f = make();
        let _child = object::new_object(rt, f);
        assert!(props::own_delete(rt, f, want[0].0).is_some());
        props::own_define(rt, f, key(rt, "z"), int(1), W);
        assert!(fast(f));
        // A collection gives 128 shapes.
        rt.heap.collect();
        assert_eq!(refits.room(Purse::Functions), full / 32);
    });
}

/// A second `Object.freeze` changes nothing: no new shape, and the caches for the objects under a
/// prototype stay right.
#[test]
fn a_level_that_is_there_stays() {
    each(|_, rt, _| {
        let ks = names(rt, "k", 3);
        // A plain object, a prototype, each in fast and in dictionary mode.
        for (child, table) in [(false, false), (true, false), (false, true), (true, true)] {
            for (first, second, changes) in [
                (true, true, false),
                (true, false, false),
                (false, false, false),
                (false, true, true),
            ] {
                let o = made(rt, new_proto(rt), &data(&ks));
                let secret = symbol::new_private(rt, ks[0]);
                props::own_define(rt, o, secret, int(5), attr::WRITABLE);
                let _child = child.then(|| object::new_object(rt, o));
                if table {
                    props::to_dictionary(rt, o);
                }
                assert!(set_integrity(rt, o, first));
                let (s, epoch) = (shape::shape_of(o), rt.shapes.proto_epoch.get());
                assert!(set_integrity(rt, o, second));
                assert_eq!(fast(o), !table);
                let same = (shape::shape_of(o), rt.shapes.proto_epoch.get()) == (s, epoch);
                // (one shape for each prototype in dictionary mode: only a prototype has an epoch)
                assert!(same || changes, "{child} {table} {first} {second}");
                if changes && !table {
                    assert!(!same);
                }
                let level = if first || second {
                    attr::ENUMERABLE
                } else {
                    attr::ENUMERABLE | attr::WRITABLE
                };
                for &(k, v, _) in &data(&ks) {
                    assert_eq!(props::own_get(o, k), Some((v, level)));
                }
                assert_eq!(props::own_get(o, secret), Some((int(5), attr::WRITABLE)));
            }
        }
        // Not extensible is no level: the properties can still change.
        let o = made(rt, new_proto(rt), &data(&ks));
        assert!(property::prevent_extensions(rt, o));
        assert!(set_integrity(rt, o, false));
        assert_eq!(
            props::own_get(o, ks[0]),
            Some((int(10), attr::ENUMERABLE | attr::WRITABLE))
        );
    });
}

/// The refits of the kinds that have fixed fields or elements beside their properties.
#[test]
fn other_kinds_keep_their_kind_and_their_elements() {
    each(|_, rt, _| {
        let ks = names(rt, "k", 5);
        let a = object::new_array(rt, 0);
        assert!(object::array_set(rt, a, 0, int(1)));
        let e = object::new_plain_object(rt);
        assert!(object::element_set(rt, e, 3, int(1)));
        for o in [a, e] {
            let k = (
                kinds::cell_kind(o),
                shape::elements_kind(shape::shape_of(o)),
            );
            for &(key, v, at) in &data(&ks) {
                props::own_define(rt, o, key, v, at);
            }
            assert!(props::own_delete(rt, o, ks[1]).is_some());
            props::own_define(rt, o, ks[2], int(0), 0);
            assert!(property::set_prototype_of(rt, o, new_proto(rt)));
            assert!(fast(o));
            let s = shape::shape_of(o);
            assert_eq!((kinds::cell_kind(o), shape::elements_kind(s)), k);
            holds(
                rt,
                o,
                &[
                    (ks[0], int(10), W),
                    (ks[2], int(0), 0),
                    (ks[3], int(13), W),
                    (ks[4], int(14), W),
                ],
            );
            assert_eq!(
                object::element_get(o, if o == a { 0 } else { 3 }),
                Some(int(1))
            );
        }
    });
}

/// Who has a fast shape without EXTENSIBLE: an object of the locked tree, a prototype (its own unique
/// shape), an object that gets its identity hash after the lock, and a function that gets its
/// `prototype` then.
#[test]
fn a_locked_prototype_and_a_locked_function() {
    each(|cx, rt, _| {
        let p = made(rt, new_proto(rt), &data(&names(rt, "p", 3)));
        let child = object::new_object(rt, p);
        assert!(set_integrity(rt, p, true));
        let s = shape::shape_of(p);
        assert!(fast(p) && !shape::is_extensible(s));
        assert!(shape::flags(s) & shape::flag::UNIQUE != 0, "in no tree");
        assert_eq!(object::proto_of(child), p);

        // The identity hash of a key of a Map is no property.
        let o = made(rt, new_proto(rt), &data(&names(rt, "p", 2)));
        assert!(property::prevent_extensions(rt, o));
        let locked = shape::shape_of(o);
        assert!(crate::ordered_table::identity_hash(rt, o, true).is_some());
        let s = shape::shape_of(o);
        assert!(fast(o) && !shape::is_extensible(s));
        assert_eq!(shape::parent(s), locked);

        let new = || realm::new_host_function(rt, |_, _, _, _| unreachable!(), "f", 0, true);
        let prototype = rt.atom(Atom::Prototype);
        let f = new();
        assert!(property::prevent_extensions(rt, f));
        let locked = shape::shape_of(f);
        assert!(fast(f) && !shape::is_extensible(locked));
        assert!(
            shape::lookup(rt, locked, prototype).is_none(),
            "not made yet"
        );
        let made = property::get(cx, f, prototype).unwrap();
        let s = shape::shape_of(f);
        assert!(fast(f) && !shape::is_extensible(s));
        assert_eq!(shape::parent(s), locked);
        assert_eq!(props::own_get(f, prototype), Some((made, attr::WRITABLE)));

        // The last property is no refit, also before a `prototype` that is not there yet.
        let f = new();
        assert!(props::own_delete(rt, f, rt.atom(Atom::Name)).is_some());
        assert!(fast(f) && units(f) == 0);
        property::get(cx, f, prototype).unwrap();
        assert_eq!(
            shape::lookup(rt, shape::shape_of(f), prototype)
                .unwrap()
                .index,
            1
        );
    });
}

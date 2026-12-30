//! The cache of the names that the prototypes of an object have (NAMES-ABOVE, `shape_cache/above.rs`), and
//! what `bind` keeps (BIND-KEPT, `bound.rs`).
//!
//! | Test | It proves |
//! |---|---|
//! | [`an_absent_and_an_inherited_name_are_found_above_a_dictionary`] | the second load of a name that the table lacks comes from an entry; each change of a prototype ends the entry, and the third load after it has one again; a new value ends none |
//! | [`a_megamorphic_site_finds_the_getter_of_a_prototype`] | the pair is found by its place, and a new pair or a data property in its place is seen |
//! | [`the_entry_of_t1_code_finds_the_getter_too`] | the access entry of T1 code reads the entries that its misses make: 1 walk for each shape |
//! | [`a_symbol_in_a_variable_is_found_above`] | `o[symbol]` comes from an entry, and the table of an object in dictionary mode is asked first |
//! | [`a_place_changes_hands_at_the_second_request_in_a_row`] | two pairs with one place: who has it, and who gets it |
//! | [`two_shapes_with_one_place_are_two_pairs`] | an entry for the same name and the place of another shape is no answer |
//! | [`a_kind_of_request_with_few_answers_rests`] | more misses than answers: no search and no entry for a while, for this kind only, and the same results; how long, and when it is short again |
//! | [`what_gets_no_entry`] | a holder in dictionary mode, an index, the epoch at its end, `length` of an Array |
//! | [`every_collection_empties_the_caches`] | no entry is left after a collection |
//! | [`bind_reads_its_target_each_time`] | the kept fields belong to one shape, and the values are read from the function |
//!
//! `tests/e2e/objects/names-above.js`, `names-above-ways.js` and `bound-forms.js` (`ep9_cli`) check the same
//! ways in programs, against node. In a debug build each hit is compared with the walk (`Above::get`).

use ep9_heap::GlobalHandle;

use super::ic::{SLOT, Site, T, each, int, key, method, object_prototype, object_with};
use crate::abi::ready;
use crate::accessor;
use crate::bound;
use crate::error::FrameRef;
use crate::frame::UNDEFINED;
use crate::ic::{Front, State};
use crate::interp::{Cx as Vm, EXIT_STUB, slow};
use crate::kinds;
use crate::layout::NativeCx;
use crate::native::RUNTIME_TABLE;
use crate::object::{self, attr};
use crate::props;
use crate::realm;
use crate::runtime::Runtime;
use crate::shape;
use crate::shape_cache::above::{self, Use};
use crate::symbol;
use crate::{Args, Cx, JsResult, Local};

/// How many loads that `f` makes come from an entry.
fn hits(f: impl FnOnce()) -> u32 {
    let n = above::HITS.with(|n| n.get());
    f();
    above::HITS.with(|n| n.get()) - n
}

/// An object in dictionary mode with the prototype `p` and no property `x`.
fn table(rt: &Runtime, p: u64) -> u64 {
    let o = object_with(rt, p, &[("a", int(1))]);
    props::to_dictionary(rt, o);
    o
}

/// Objects of `n` shapes with the prototype `p`, in `kept`: each has its own place for the name `k`, so none
/// of them takes the entry of another one.
fn apart(t: &T, kept: &mut Vec<GlobalHandle>, p: u64, k: u64, n: usize) -> Vec<u64> {
    let (mut os, mut places) = (Vec::new(), Vec::new());
    for i in 0.. {
        let o = object_with(t.rt(), p, &[(&format!("p{i}"), int(0))]);
        kept.push(t.keep(o));
        let place = t.rt().shape_cache.above().place_of(o, k);
        if !places.contains(&place) {
            places.push(place);
            os.push(o);
        }
        if os.len() == n {
            break;
        }
    }
    os
}

fn put(t: &T, o: u64, name: &str, v: u64) {
    props::own_define(t.rt(), o, key(t.rt(), name), v, attr::DEFAULT);
}

/// Loads `x` 3 times from each of `os` and gets `want`; `walks` of the loads have no entry.
fn read(t: &mut T, stress: bool, os: &[u64], want: u64, walks: u32) {
    let n = hits(|| {
        for _ in 0..3 {
            for &o in os {
                assert_eq!(t.ok(0, o, UNDEFINED), want);
            }
        }
    });
    let all = 3 * os.len() as u32;
    // Under GC stress a collection can empty the cache between two loads.
    assert!(n == all - walks || stress, "{n} of {all}, {walks} walks");
}

/// `f` with a live frame of `f0(o)` at the base of the empty stack, published: the state in which T1 code
/// and the handlers call the runtime for the first instruction of `f0`, its site.
fn at_the_site(t: &mut T, o: u64, f: impl FnOnce(&mut Vm, *mut u64) -> u64) -> u64 {
    let f0 = t.iso.global_raw("f0").unwrap().to_bits();
    let cx = &mut t.iso.cx;
    let before = cx.rt().stack().fp();
    // SAFETY: no frame is live, and `o` is a Value that the caller keeps alive.
    let fp = unsafe {
        crate::call::push_frame(
            cx.rt().stack().base(),
            cx.stack_limit,
            object::function_info(f0),
            f0,
            UNDEFINED,
            1,
            |_| o,
            core::ptr::null_mut(),
            EXIT_STUB.as_ptr(),
            object::function_context(f0),
            UNDEFINED,
        )
    }
    .expect("the frame fits");
    cx.rt().stack().set_fp(fp);
    let r = f(cx, fp);
    cx.rt().stack().set_fp(before);
    r
}

/// The load `o.x` of `f0` as T1 code makes it after the miss of its text: entry 24.
fn t1_load(t: &mut T, o: u64) -> u64 {
    at_the_site(t, o, |cx, fp| {
        let native = core::ptr::from_mut(cx).cast::<NativeCx>();
        // SAFETY: the Cx of this isolate, its live top frame, and the offset of its first instruction.
        unsafe { (RUNTIME_TABLE.tail.access_push)(native, fp, 0, UNDEFINED) }
    })
}

#[test]
fn an_absent_and_an_inherited_name_are_found_above_a_dictionary() {
    each(|c| {
        let stress = c.heap.gc_stress != 0;
        let mut t = T::new(c, &[Site::Get("x")]);
        let top = object_with(t.rt(), object_prototype(t.rt()), &[("t", int(0))]);
        let middle = object_with(t.rt(), top, &[("m", int(0))]);
        let os = [table(t.rt(), middle), table(t.rt(), middle)];
        let kept = t.keep_all(&[top, middle, os[0], os[1]]);
        // The first load of a site makes its case.
        t.ok(0, os[0], UNDEFINED);
        // The 2 objects have one shape, so 1 load walks for both.
        read(&mut t, stress, &os, UNDEFINED, 1);
        put(&t, top, "x", int(1));
        // The place is not free: the entry of the time before the change has it.
        read(&mut t, stress, &os, int(1), 2);
        // A new value changes no shape: the entry has the place of it.
        put(&t, top, "x", int(2));
        read(&mut t, stress, &os, int(2), 0);
        put(&t, middle, "x", int(3));
        read(&mut t, stress, &os, int(3), 2);
        props::own_delete(t.rt(), middle, key(t.rt(), "x"));
        read(&mut t, stress, &os, int(2), 2);
        // The name in the table itself.
        put(&t, os[0], "x", int(4));
        assert_eq!(t.ok(0, os[0], UNDEFINED), int(4));
        assert_eq!(t.ok(0, os[1], UNDEFINED), int(2));
        t.release_all(kept);
    });
}

#[test]
fn a_megamorphic_site_finds_the_getter_of_a_prototype() {
    each(|c| {
        let stress = c.heap.gc_stress != 0;
        let mut t = T::new(c, &[Site::Get("x")]);
        let p = object_with(t.rt(), object_prototype(t.rt()), &[]);
        let pair = |t: &T| {
            let v = accessor::new_pair(t.rt(), UNDEFINED, UNDEFINED);
            let x = key(t.rt(), "x");
            props::own_define(t.rt(), p, x, v, attr::ACCESSOR | attr::CONFIGURABLE);
        };
        pair(&t);
        let x = key(t.rt(), "x");
        let mut kept = t.keep_all(&[p, x]);
        let os = apart(&t, &mut kept, p, x, 6);
        for &o in &os {
            assert_eq!(t.ok(0, o, UNDEFINED), UNDEFINED);
        }
        assert_eq!(t.state(0), State::Megamorphic);
        for &o in &os {
            t.ok(0, o, UNDEFINED);
        }
        read(&mut t, stress, &os, UNDEFINED, 0);
        // A new pair is a change of the prototype, so each shape walks again.
        pair(&t);
        read(&mut t, stress, &os, UNDEFINED, 2 * os.len() as u32);
        // A data property in place of the pair: the stub cache has it.
        props::own_delete(t.rt(), p, key(t.rt(), "x"));
        put(&t, p, "x", int(5));
        for _ in 0..3 {
            for &o in &os {
                assert_eq!(t.ok(0, o, UNDEFINED), int(5));
            }
        }
        // The storage of an object in dictionary mode tells all of its names, but not of those of an Array
        // (`length`).
        let plain = table(t.rt(), p);
        let array = object::new_array(t.rt(), 0);
        kept.extend(t.keep_all(&[plain, array]));
        props::to_dictionary(t.rt(), array);
        for (o, want) in [(plain, true), (array, false)] {
            let known = at_the_site(&mut t, o, |cx, fp| {
                let front = slow::property::load_front(cx.rt(), FrameRef(fp).info(), o, SLOT, x);
                u64::from(matches!(front, Some(Front::Dictionary)))
            });
            assert_eq!(known == 1, want);
        }
        t.release_all(kept);
    });
}

/// A getter: 7.
fn seven<'s>(_: &mut Cx<'s>, _: Local<'s>, _: Args<'s>, _: Local<'s>) -> JsResult<Local<'s>> {
    Ok(Local::int32(7))
}

#[test]
fn the_entry_of_t1_code_finds_the_getter_too() {
    each(|c| {
        let stress = c.heap.gc_stress != 0;
        let mut t = T::new(c, &[Site::Get("x")]);
        let p = object_with(t.rt(), object_prototype(t.rt()), &[]);
        let get = realm::new_host_function(t.rt(), seven, "x", 0, false);
        let pair = accessor::new_pair(t.rt(), get, UNDEFINED);
        let x = key(t.rt(), "x");
        props::own_define(t.rt(), p, x, pair, attr::ACCESSOR | attr::CONFIGURABLE);
        let mut kept = t.keep_all(&[p, x]);
        let os = apart(&t, &mut kept, p, x, 6);
        for &o in &os {
            assert_eq!(t.ok(0, o, UNDEFINED), int(7));
        }
        assert_eq!(t.state(0), State::Megamorphic);
        let loads = |t: &mut T, rounds: u32| {
            hits(|| {
                for _ in 0..rounds {
                    for &o in &os {
                        assert_eq!(t1_load(t, o), int(7));
                    }
                }
            })
        };
        let all = os.len() as u32;
        // No entry of T0 is left: the first load of each shape walks and makes one for the next loads.
        t.collect();
        let credit = |t: &T| t.rt().shape_cache.above().credit(Use::Getter);
        let before = credit(&t);
        let n = loads(&mut t, 4);
        assert!(n == 3 * all || stress, "{n} of {}", 4 * all);
        assert!(stress || credit(&t) == before + 3 * all as i32);
        // A change of the prototype ends the entries: 2 walks for each shape, as in T0.
        put(&t, p, "y", int(1));
        let n = loads(&mut t, 4);
        assert!(n == 2 * all || stress, "{n} of {}", 4 * all);
        // An object in dictionary mode has its own name, and the one of the prototype.
        let o = table(t.rt(), p);
        kept.push(t.keep(o));
        assert_eq!(t1_load(&mut t, o), int(7));
        put(&t, o, "x", int(1));
        assert_eq!(t1_load(&mut t, o), int(1));
        t.release_all(kept);
    });
}

#[test]
fn a_symbol_in_a_variable_is_found_above() {
    each(|c| {
        let stress = c.heap.gc_stress != 0;
        let mut t = T::new(c, &[Site::Get("x")]);
        let s = symbol::new_symbol(t.rt(), UNDEFINED);
        let mut kept = t.keep_all(&[s]);
        let p = object_with(t.rt(), object_prototype(t.rt()), &[]);
        kept.push(t.keep(p));
        props::own_define(t.rt(), p, s, int(1), attr::DEFAULT);
        // Two tables with one shape, and an object whose entry has another place.
        let (other, own) = (table(t.rt(), p), table(t.rt(), p));
        kept.extend(t.keep_all(&[other, own]));
        let place = |o: u64| t.rt().shape_cache.above().place_of(o, s);
        let two = apart(&t, &mut kept, p, s, 2);
        let fast = *two.iter().find(|&&o| place(o) != place(other)).unwrap();
        let load = |t: &mut T, o: u64| {
            at_the_site(t, o, |cx, fp| {
                let pc = FrameRef(fp).info().code;
                slow::property::get_symbol(cx, fp, pc, o, s)
            })
        };
        for (o, walks) in [(fast, 1), (other, 1), (own, 0)] {
            let n = hits(|| {
                for _ in 0..4 {
                    assert_eq!(load(&mut t, o), int(1));
                }
            });
            assert!(n == 4 - walks || stress, "{n} hits, {walks} walks");
        }
        props::own_define(t.rt(), own, s, int(2), attr::DEFAULT);
        let n = hits(|| {
            for _ in 0..3 {
                assert_eq!((load(&mut t, own), load(&mut t, other)), (int(2), int(1)));
            }
        });
        assert!(n == 3 || stress, "{n} hits: those of the table without it");
        t.release_all(kept);
    });
}

#[test]
fn a_place_changes_hands_at_the_second_request_in_a_row() {
    each(|c| {
        if c.heap.gc_stress != 0 {
            return; // (each collection makes all places free)
        }
        let t = T::new(c, &[Site::Get("x")]);
        let rt = t.rt();
        let o = table(rt, object_prototype(rt));
        let all = object::new_array(rt, 0);
        let kept = t.keep_all(&[o, all]);
        let above = rt.shape_cache.above();
        // More names than places: 3 of them have one place.
        let mut of_place = std::collections::HashMap::<usize, Vec<u64>>::new();
        let three = (0..)
            .find_map(|i| {
                let k = key(rt, &format!("n{i}"));
                object::array_set(rt, all, i, k);
                let ks = of_place.entry(above.place_of(o, k)).or_default();
                ks.push(k);
                (ks.len() == 3).then(|| ks.clone())
            })
            .unwrap();
        let has = |k: u64| above.get(rt, o, k, Use::Name).is_some();
        let load = |k: u64| {
            let hit = has(k);
            assert_eq!(above.find(rt, o, k, Use::Name), Some((UNDEFINED, 0)));
            hit
        };
        let [a, b, c] = three[..] else { unreachable!() };
        // A free place: at once.
        assert_eq!((load(a), load(a)), (false, true));
        // The first request of another pair leaves it, the second one in a row takes it.
        assert_eq!((load(b), has(a), has(b)), (false, true, false));
        assert_eq!((load(b), has(a), has(b)), (false, false, true));
        // Two pairs in turn that ask for it: the one that has it stays.
        for _ in 0..3 {
            assert_eq!((load(a), load(c), load(b)), (false, false, true));
        }
        t.release_all(kept);
    });
}

#[test]
fn two_shapes_with_one_place_are_two_pairs() {
    each(|c| {
        if c.heap.gc_stress != 0 {
            return; // (each collection makes all places free)
        }
        let t = T::new(c, &[Site::Get("x")]);
        let rt = t.rt();
        let (op, x) = (object_prototype(rt), key(rt, "x"));
        let all = object::new_array(rt, 0);
        let kept = t.keep_all(&[op, all]);
        let above = rt.shape_cache.above();
        // The shape of a table is that of its prototype: more prototypes than places.
        let make = |i: u32| {
            let o = table(rt, object_with(rt, op, &[("x", int(i as i32))]));
            object::array_set(rt, all, i, o);
            o
        };
        let first = make(0);
        let place = above.place_of(first, x);
        let (i, other) = (1..)
            .map(|i| (i, make(i)))
            .find(|&(_, o)| above.place_of(o, x) == place)
            .unwrap();
        let get = |o: u64| above.get(rt, o, x, Use::Name).map(|hit| hit.0);
        let find = |o: u64| above.find(rt, o, x, Use::Name).unwrap().0;
        let value = int(i as i32);
        assert_eq!(find(first), int(0));
        assert_eq!((get(first), get(other)), (Some(int(0)), None));
        assert_eq!((find(other), find(other)), (value, value));
        assert_eq!((get(first), get(other)), (None, Some(value)));
        t.release_all(kept);
    });
}

#[test]
fn a_kind_of_request_with_few_answers_rests() {
    each(|c| {
        if c.heap.gc_stress != 0 {
            return; // (each collection takes the entries)
        }
        let t = T::new(c, &[Site::Get("x")]);
        let rt = t.rt();
        let o = table(rt, object_prototype(rt));
        let (k, other) = (key(rt, "none"), key(rt, "other"));
        let kept = t.keep_all(&[o, k, other]);
        let above = rt.shape_cache.above();
        let absent = Some((UNDEFINED, 0));
        // To fill a free place costs nothing.
        assert_eq!(above.find(rt, o, k, Use::Name), absent);
        assert_eq!(above.credit(Use::Name), above::START);
        assert_eq!(above.get(rt, o, other, Use::Name), None);
        assert_eq!(above.credit(Use::Name), above::START - 1);
        // An answer gives 1 back, up to the largest credit.
        let fill_up = || {
            for _ in 0..=above::FULL {
                assert_eq!(above.get(rt, o, k, Use::Name), absent);
            }
            assert_eq!(above.credit(Use::Name), above::FULL);
        };
        // Requests with no answer until the kind rests: how long.
        let use_up = || {
            while above.credit(Use::Name) >= 0 {
                assert_eq!(above.get(rt, o, other, Use::Name), None);
            }
            -above.credit(Use::Name)
        };
        let sleep = || {
            while above.credit(Use::Name) < 0 {
                assert_eq!(above.get(rt, o, k, Use::Name), None);
            }
            assert_eq!(above.credit(Use::Name), above::START);
        };
        fill_up();
        assert_eq!(use_up(), above::REST_MIN);
        // It rests: no answer though the entry is there, no new entry, the results of the walk. The other
        // kinds go on.
        assert_eq!(above.get(rt, o, k, Use::Name), None);
        assert!(!above.wants(rt, o, other, Use::Name));
        assert_eq!(above.find(rt, o, other, Use::Name), absent);
        assert_eq!(above.get(rt, o, k, Use::Getter), absent);
        assert_eq!(above.get(rt, o, other, Use::Getter), None);
        assert_eq!(above.credit(Use::Symbol), above::START);
        sleep();
        // Used up again with no full credit in between: a longer rest, up to the longest one.
        for want in [4 * above::REST_MIN, above::REST_MAX, above::REST_MAX] {
            assert_eq!(use_up(), want);
            sleep();
        }
        fill_up();
        assert_eq!(use_up(), above::REST_MIN);
        t.release_all(kept);
    });
}

#[test]
fn what_gets_no_entry() {
    each(|c| {
        let mut t = T::new(c, &[Site::Get("x")]);
        let op = object_prototype(t.rt());
        // A holder in dictionary mode: found, but its table has no place that stays.
        let holder = table(t.rt(), op);
        put(&t, holder, "x", int(1));
        let o = table(t.rt(), holder);
        let kept = t.keep_all(&[holder, o]);
        t.ok(0, o, UNDEFINED);
        read(&mut t, false, &[o], int(1), 3);
        // An index: an element is in no shape.
        let rt = t.rt();
        let above = rt.shape_cache.above();
        let five = key(rt, "5");
        assert_eq!(above.find(rt, o, five, Use::Name), Some((UNDEFINED, 0)));
        assert_eq!(above.get(rt, o, five, Use::Name), None);
        // `length` of an Array is in no storage.
        let a = object::new_array(rt, 0);
        let length = key(rt, "length");
        assert_eq!(above.find(rt, a, length, Use::Name), None);
        assert_eq!(above.get(rt, a, length, Use::Name), None);
        // The epoch at its end counts no change.
        let none = key(rt, "none");
        rt.shapes.proto_epoch.set(shape::EPOCH_SATURATED);
        assert_eq!(above.find(rt, o, none, Use::Name), Some((UNDEFINED, 0)));
        assert_eq!(above.get(rt, o, none, Use::Name), None);
        t.release_all(kept);
    });
}

#[test]
fn every_collection_empties_the_caches() {
    each(|c| {
        let stress = c.heap.gc_stress != 0;
        let mut t = T::new(c, &[Site::Get("x")]);
        let o = table(t.rt(), object_prototype(t.rt()));
        let f = method(t.rt(), "f");
        let kept = t.keep_all(&[o, f]);
        let k = key(t.rt(), "none");
        let kept_k = t.keep(k);
        let get = |t: &T| t.rt().shape_cache.above().get(t.rt(), o, k, Use::Name);
        t.rt().shape_cache.above().find(t.rt(), o, k, Use::Name);
        assert_eq!(get(&t), Some((UNDEFINED, 0)));
        bound::bind_plain(t.rt(), f, UNDEFINED, 0, |_| UNDEFINED).unwrap();
        // The kept fields, first shapes, reads and atoms of the builtins (`abi/ready.rs`).
        let name = key(t.rt(), "name");
        for _ in 0..2 {
            assert!(ready::get(&mut t.iso.cx, f, name).is_ok());
        }
        let rt = t.rt();
        ready::of(rt).find_on_primitive(rt, f, name);
        ready::of(rt).root_shape(rt, object_prototype(rt), kinds::OBJECT, 4);
        ready::of(rt).atom_of_text(rt, "aNameOfNoProgram");
        let kept_now = ready::of(rt).kept();
        assert!(!kept_now.contains(&0) || stress, "{kept_now:?}");
        t.collect();
        assert_eq!(get(&t), None);
        assert!(t.rt().shape_cache.binds().is_empty());
        assert_eq!(ready::of(t.rt()).kept(), [0; 4]);
        t.release(kept_k);
        t.release_all(kept);
    });
}

#[test]
fn bind_reads_its_target_each_time() {
    each(|c| {
        let t = T::new(c, &[Site::Get("x")]);
        let rt = t.rt();
        let (f, g) = (method(rt, "f"), method(rt, "g"));
        let kept = t.keep_all(&[f, g]);
        let hidden = attr::CONFIGURABLE;
        let of = |f: u64| {
            let b = bound::bind_plain(rt, f, UNDEFINED, 1, |_| UNDEFINED)?;
            let v = |name: &str| props::own_get(b, key(rt, name)).unwrap();
            assert_eq!((v("length").1, v("name").1), (hidden, hidden));
            Some((v("length").0, crate::string::to_rust_string(v("name").0)))
        };
        let want = |n: i32, name: &str| Some((int(n), format!("bound {name}")));
        for _ in 0..2 {
            assert_eq!(of(f), want(0, "f"));
            assert_eq!(of(g), want(0, "g"));
        }
        // Another value in the same fields.
        props::own_replace(rt, f, key(rt, "length"), int(7));
        assert_eq!((of(f), of(g)), (want(6, "f"), want(0, "g")));
        props::own_replace(rt, f, key(rt, "name"), key(rt, "h"));
        assert_eq!(
            (of(f), of(f), of(g)),
            (want(6, "h"), want(6, "h"), want(0, "g"))
        );
        // No int32, no string: the steps of `bind` tell.
        props::own_replace(rt, f, key(rt, "name"), int(1));
        assert_eq!((of(f), of(g)), (None, want(0, "g")));
        props::own_delete(rt, g, key(rt, "length"));
        assert_eq!(of(g), None);
        t.release_all(kept);
    });
}

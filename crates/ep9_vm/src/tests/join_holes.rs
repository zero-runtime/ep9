//! What `join` reads to leave out a long run of holes (`natives::next_element`): how often it
//! searches, and how much of each object. The texts are checked by the programs of `ep9_cli` and by
//! the FASTDIFF row `join-holes`.

use super::{config, isolate};
use crate::natives::searches::{self, Search};
use crate::runtime::Runtime;
use crate::{Cx, Dispatch, Isolate, JsObject, Local, object, shape};

/// Runs `f` with a builtin-ABI context of a fresh isolate.
fn with(f: impl Fn(&mut Cx<'_>, &Runtime)) {
    let mut iso = isolate(config(Dispatch::DEFAULT, false));
    let iso: &mut Isolate = &mut iso;
    f(&mut Cx::new(&mut iso.cx), &iso.rt);
}

/// `Array.prototype.join.call(o, '')` and its searches. Each one keeps to the limits.
fn join<'s>(cx: &mut Cx<'s>, o: impl Into<Local<'s, JsObject>>) -> (String, Vec<Search>) {
    let o = o.into();
    let array = cx.new_array();
    let f = cx.get(array, "join").unwrap();
    let sep = cx.new_string("").unwrap().value();
    searches::take();
    let text = cx.call(f, o, &[sep]).unwrap();
    let text = cx.to_rust_string(text).unwrap();
    let all = searches::take();
    for s in &all {
        assert!(s.names <= s.most, "names: {s:?}");
        assert!(s.places <= s.most, "places: {s:?}");
        assert!(s.elements <= 16 * s.most, "elements: {s:?}");
    }
    (text, all)
}

/// `{ length: len }` with the number 7 at each index of `at`.
fn object_with<'s>(cx: &mut Cx<'s>, len: i32, at: &[u64]) -> Local<'s, JsObject> {
    let o = cx.new_object();
    cx.set(o, "length", Local::int32(len), true).unwrap();
    for &i in at {
        cx.set_index(o, i, Local::int32(7), true).unwrap();
    }
    o
}

/// `n` more names.
fn name<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>, n: usize) {
    for i in 0..n {
        let k = format!("name{i}");
        cx.set(o, k.as_str(), Local::int32(0), true).unwrap();
    }
}

/// An Array of `len` holes with a dense store, and 7 at each index of `at`.
fn holes<'s>(cx: &mut Cx<'s>, len: u32, at: &[u32]) -> Local<'s, JsObject> {
    let a = cx.new_array();
    for i in 0..u64::from(len) {
        cx.set_index(a, i, Local::int32(7), true).unwrap();
    }
    for i in (0..len).filter(|i| !at.contains(i)) {
        assert!(cx.delete_index(a, i.into(), true).unwrap());
    }
    assert_eq!(object::dense_end(a.bits()), len, "a dense store");
    a.into()
}

/// A run of `n` indices has at most log2(n / 64) + 1 searches, also if none of them leaves anything
/// out: here each element is undefined.
#[test]
fn a_run_is_searched_again_when_it_is_twice_as_long() {
    with(|cx, _| {
        let o = object_with(cx, 10_000, &[]);
        for i in 0..10_000 {
            cx.set_index(o, i, Local::undefined(), true).unwrap();
        }
        let (text, all) = join(cx, o);
        assert_eq!(text, "");
        let runs: Vec<u32> = all.iter().map(|s| s.most).collect();
        assert_eq!(runs, [64, 128, 256, 512, 1024, 2048, 4096, 8192]);
    });
}

/// An object with more names than the run is long is not read; later it is, and the rest left out.
#[test]
fn many_names_are_read_after_a_long_run() {
    with(|cx, _| {
        let o = object_with(cx, 10_000, &[0]);
        name(cx, o, 200);
        let (text, all) = join(cx, o);
        assert_eq!(text, "7");
        let read: Vec<_> = all.iter().map(|s| (s.most, s.names)).collect();
        assert_eq!(read, [(64, 0), (128, 0), (256, 201)]);
    });
}

/// The same for the places of a sparse store.
#[test]
fn a_large_sparse_store_is_read_after_a_long_run() {
    with(|cx, rt| {
        let a = cx.new_array();
        for i in 1..=200u64 {
            cx.set_index(a, i * 100_000, Local::int32(7), true).unwrap();
        }
        let d = crate::elements::dict_of(a.bits()).expect("a sparse store");
        let places = crate::elements::dict_buckets(d);
        assert!(places > 200 && !shape::proto_index_keys(rt));
        let (text, all) = join(cx, a);
        assert_eq!(text, "7".repeat(200));
        let first = all.iter().find(|s| s.places > 0).expect("a search");
        assert!(
            first.most >= places && first.most < 2 * places.max(64),
            "{first:?}"
        );
    });
}

/// A search of a dense store stops at 16 times the run, and the next one starts there: each element
/// is read once.
#[test]
fn a_dense_store_is_read_once_in_steps() {
    with(|cx, _| {
        let a = holes(cx, 100_000, &[90_000]);
        let (text, all) = join(cx, a);
        assert_eq!(text, "7");
        assert_eq!((all[0].most, all[0].elements), (64, 1024));
        assert!(all.iter().map(|s| s.elements).sum::<u32>() <= 100_000);
        assert!(all.len() < 10, "{all:?}");
    });
}

/// While no prototype has an index key the search looks at the receiver alone, as the `[[Get]]` does.
/// After that it looks at each object of the chain up to `%Array.prototype%`.
#[test]
fn the_search_looks_where_the_get_looks() {
    with(|cx, rt| {
        let a = cx.new_array_of_length(20_000);
        let mut o: Local<'_, JsObject> = a.into();
        for i in 1..=5u64 {
            cx.set_index(a, i * 3_000, Local::int32(7), true).unwrap();
        }
        for _ in 0..3 {
            let above = cx.get_prototype_of(o).unwrap();
            let p = cx.new_object_with_proto(above);
            name(cx, p, 60);
            cx.set_prototype_of(o, p).unwrap();
            o = p;
        }
        assert!(!shape::proto_index_keys(rt));
        let (text, all) = join(cx, a);
        assert_eq!(text, "77777");
        assert!(!all.is_empty() && all.iter().all(|s| (s.objects, s.names) == (1, 0)));
        // Any object with an element becomes a prototype.
        let with_element = object_with(cx, 1, &[0]);
        cx.new_object_with_proto(with_element);
        assert!(shape::proto_index_keys(rt));
        let (text, all) = join(cx, a);
        assert_eq!(text, "77777");
        assert!(!all.is_empty() && all.iter().all(|s| (s.objects, s.names) == (4, 60)));
        // One in the chain is found, also far behind.
        cx.set_index(o, 17_000, Local::int32(8), true).unwrap();
        assert_eq!(join(cx, a).0, "777778");
    });
}

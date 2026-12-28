//! Tests of ordered hash tables (ORDERED_TABLE, kind 77) and the identity hash (H12-Q1)
//! (owner M3-P1 B-COLLECTIONS). Most run under GC stress (a collection before every
//! allocation, then the heap verifier). JS-level tests are in
//! `crates/ep9_builtins/tests/collections.rs`.
//!
//! | Test | Shows |
//! |---|---|
//! | `a_cursor_follows_a_spec_list_model_over_10000_steps` | inserts, deletes, clears and rehashes against a model of the spec List with a live cursor |
//! | `a_rehash_during_iteration_keeps_the_cursor` | a cursor in an obsolete table moves to the same entry of the new one |
//! | `same_value_zero_keys` | -0 = +0, one NaN, an int32 = its double, strings by content |
//! | `a_dead_weak_key_is_cleared_with_its_value` | the ephemeron trace: a dead key and its value are freed by the same GC, both slots read undefined; a later write keeps its live key |
//! | `weak_map_entries_are_ephemerons` | a value that reaches its own key, a cycle of two entries and a key1 -> value1 -> key2 chain (M4-P2 GC2: the fixpoint) |
//! | `a_strong_key_slot_keeps_the_key` | the negative control: the same steps on a Map keep the key, so the weak test can fail |
//! | `a_rehash_drops_dead_weak_entries` | a rehash of a weak table copies only live keys |
//! | `undefined_finds_no_dead_weak_key` | the key word of a dead weak key reads undefined, and is no key |
//! | `a_table_filled_by_a_walk_has_the_size_of_single_inserts` | `reserve`, `fit`, `Cx::walk_reserve` and `Cx::walk_fit`: no table stays larger than growth by doubling makes it, and a walk over an Array starts with a small one |
//! | `an_identity_hash_is_stable_hidden_and_not_an_address` | H12-Q1: stored once, flag bit 9, not listed, frozen objects too, the same sequence in two isolates |
//! | `the_words_of_a_chain_follow_every_rehash` | the hash and the filter in the chain words, for keys of each kind |
//! | `keys_with_equal_hashes_stay_apart` | a number and a string, and two strings, with one 32-bit hash |
//! | `a_copied_table_is_the_one_of_single_inserts` | `copy_into`: the entries and the size of the new table, and the ways out |
//! | `a_map_whose_table_slot_holds_another_cell_panics` and 3 more (SAFE-COLL-FORGE) | a table or index slot written by safe `Cx` calls: a panic in every build or a bounded walk, never a raw access outside the table |
//! | `an_obsolete_map_table_retains_no_deleted_entries_across_rehashes` and 3 more | obsolete tables forward a live cursor without retaining deleted or cleared keys and values, including across S1 minor GCs (small and large tables) and WeakMap rehashes |

use std::collections::HashMap;
use std::hint::black_box;

use ep9_heap::{GlobalHandle, WeakHandle};

use super::{config, isolate, on_big_stack};
use crate::abi::ObjectClass;
use crate::frame::{HOLE, UNDEFINED, int32_bits};
use crate::kinds::{self, FLAG_HASH_PRESENT};
use crate::object::{self, cell};
use crate::ordered_table::{self as table, Class, MAP_WIDTH, SET_WIDTH};
use crate::runtime::{Root, Runtime, val};
use crate::{Cx, Dispatch, Isolate, JsObject, Local, conv, property, string};

/// Bytes of zeros between the test's frame and the frames that make the cells (the pattern
/// of tests/layout3.rs; tests/mod.rs is frozen, so each file has its own copy).
const DEEP: usize = 64 << 10;

/// Overwrites 256 KiB of stack below the caller.
#[inline(never)]
fn scrub_stack() {
    let mut words = [0usize; 1 << 15];
    black_box(&mut words);
}

/// Runs `made` with [`DEEP`] bytes of zeros between its frames and the caller's.
#[inline(never)]
fn below_a_pad<R>(made: impl FnOnce() -> R) -> R {
    let mut pad = [0u8; DEEP];
    black_box(&mut pad);
    let r = made();
    black_box(&mut pad);
    r
}

/// A new collection object of `class` (a SLOT_OBJECT with an empty table in slot 0), as
/// `Cx::new_collection` makes it. GC point.
fn new_collection(rt: &Runtime, class: ObjectClass) -> u64 {
    let (width, weak) = match class {
        ObjectClass::Map => (MAP_WIDTH, false),
        ObjectClass::Set => (SET_WIDTH, false),
        ObjectClass::WeakMap => (MAP_WIDTH, true),
        _ => (SET_WIDTH, true),
    };
    let o = object::new_slot_object(rt, rt.root(Root::ObjectPrototype), class.id(), 1);
    let t = table::new_empty(rt, width, weak);
    object::slot_set(rt, o, table::TABLE_SLOT, t);
    o
}

/// The value of `k` in the collection `o`, if `k` is a key.
fn get(rt: &Runtime, o: u64, k: u64) -> Option<u64> {
    let t = table::table_of(o);
    table::lookup(rt, t, k).map(|i| table::value_at(t, i))
}

fn num(d: f64) -> u64 {
    conv::num(d)
}

/// A small deterministic PRNG (xorshift64*), for the model test.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// The spec's view of a Map: a List of entries in insertion order, where delete and clear
/// set an entry to empty (`None`) and never shrink the List; a walk keeps an index into it
/// (§24.1.3.5 forEach, §24.1.5.1 CreateMapIterator).
#[derive(Default)]
struct Model {
    list: Vec<Option<(i32, i32)>>,
}

impl Model {
    fn set(&mut self, k: i32, v: i32) {
        match self.list.iter_mut().flatten().find(|e| e.0 == k) {
            Some(e) => e.1 = v,
            None => self.list.push(Some((k, v))),
        }
    }

    fn delete(&mut self, k: i32) -> bool {
        match self.list.iter().position(|e| e.is_some_and(|e| e.0 == k)) {
            Some(i) => {
                self.list[i] = None;
                true
            }
            None => false,
        }
    }

    fn clear(&mut self) {
        self.list.fill(None);
    }

    fn next(&self, index: &mut usize) -> Option<(i32, i32)> {
        while *index < self.list.len() {
            let e = self.list[*index];
            *index += 1;
            if e.is_some() {
                return e;
            }
        }
        None
    }

    fn live(&self) -> usize {
        self.list.iter().flatten().count()
    }
}

/// 10,000 random steps (set, delete, clear, cursor step) on a Map of small int keys, with
/// two live cursors, under GC stress and the heap verifier: the table and its cursors give
/// what the spec List gives, also across the rehashes (grow, compaction, shrink) and clears.
#[test]
fn a_cursor_follows_a_spec_list_model_over_10000_steps() {
    on_big_stack(|| {
        let iso = isolate(config(Dispatch::DEFAULT, true));
        let rt: &Runtime = &iso.rt;
        let map = new_collection(rt, ObjectClass::Map);
        let h = rt.heap.new_global(val(map));
        let mut model = Model::default();
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        // Two cursors: (table, index) here, the model's index.
        let mut cursors = [(table::table_of(map), 0usize, 0usize); 2];
        let mut rehashes = 0;
        for step in 0..10_000 {
            let before = table::table_of(map);
            match rng.below(100) {
                0..=54 => {
                    let k = rng.below(400) as i32;
                    table::set(rt, map, num(f64::from(k)), num(f64::from(step))).unwrap();
                    model.set(k, step);
                }
                55..=84 => {
                    let k = rng.below(400) as i32;
                    assert_eq!(
                        table::delete(rt, map, num(f64::from(k))),
                        model.delete(k),
                        "delete {k} at step {step}"
                    );
                }
                85 => {
                    table::clear(rt, map);
                    model.clear();
                }
                _ => {
                    let c = &mut cursors[rng.below(2) as usize];
                    let got = table::cursor_next(&mut c.0, &mut c.1).map(|i| {
                        let k = val(table::key_at(c.0, i)).as_int32().unwrap();
                        let v = val(table::value_at(c.0, i)).as_int32().unwrap();
                        (k, v)
                    });
                    assert_eq!(got, model.next(&mut c.2), "cursor step at step {step}");
                    if got.is_none() && rng.below(4) == 0 {
                        // A new walk from the start.
                        *c = (table::table_of(map), 0, 0);
                    }
                }
            }
            if table::table_of(map) != before {
                rehashes += 1;
            }
            assert_eq!(table::live_count(table::table_of(map)), model.live());
        }
        assert!(rehashes > 20, "only {rehashes} rehashes and clears");
        // Every key the model has, with its value.
        for e in model.list.iter().flatten() {
            assert_eq!(
                get(rt, map, num(f64::from(e.0))),
                Some(int32_bits(e.1)),
                "key {}",
                e.0
            );
        }
        iso.verify_heap().unwrap();
        rt.heap.drop_global(h);
    });
}

/// A cursor parked at entry 1 of a table with a deleted entry 0 keeps its place across two
/// rehashes (the old tables forward), and sees the entries added after it.
#[test]
fn a_rehash_during_iteration_keeps_the_cursor() {
    for stress in [false, true] {
        on_big_stack(move || {
            let iso = isolate(config(Dispatch::DEFAULT, stress));
            let rt: &Runtime = &iso.rt;
            let set = new_collection(rt, ObjectClass::Set);
            let h = rt.heap.new_global(val(set));
            for k in 0..3 {
                table::set(rt, set, num(f64::from(k)), UNDEFINED).unwrap();
            }
            let (mut t, mut i) = (table::table_of(set), 0);
            let first = table::cursor_next(&mut t, &mut i).unwrap();
            assert_eq!(table::key_at(t, first), num(0.0));
            assert!(table::delete(rt, set, num(0.0)));
            let old = table::table_of(set);
            for k in 3..40 {
                table::set(rt, set, num(f64::from(k)), UNDEFINED).unwrap();
            }
            assert!(table::delete(rt, set, num(5.0)));
            assert_ne!(table::table_of(set), old, "the inserts rehashed the table");
            let mut rest = Vec::new();
            while let Some(e) = table::cursor_next(&mut t, &mut i) {
                rest.push(val(table::key_at(t, e)).as_int32().unwrap());
            }
            let want: Vec<i32> = (1..40).filter(|&k| k != 5).collect();
            assert_eq!(rest, want);
            assert_eq!(
                t,
                table::table_of(set),
                "the cursor reached the current table"
            );
            // At the end it stays there: an entry added later is still seen.
            table::set(rt, set, num(99.0), UNDEFINED).unwrap();
            let e = table::cursor_next(&mut t, &mut i).unwrap();
            assert_eq!(table::key_at(t, e), num(99.0));
            iso.verify_heap().unwrap();
            rt.heap.drop_global(h);
        });
    }
}

/// SameValueZero keys: -0 is stored as +0, every NaN is one key, a number has one stored
/// form, and two strings with the same code units (not atoms) are one key.
#[test]
fn same_value_zero_keys() {
    on_big_stack(|| {
        let iso = isolate(config(Dispatch::DEFAULT, true));
        let rt: &Runtime = &iso.rt;
        let map = new_collection(rt, ObjectClass::Map);
        let h = rt.heap.new_global(val(map));
        table::set(rt, map, num(-0.0), num(1.0)).unwrap();
        assert_eq!(table::key_at(table::table_of(map), 0), int32_bits(0));
        assert_eq!(get(rt, map, num(0.0)), Some(num(1.0)));
        let nan = ep9_value::Value::double(f64::NAN).to_bits();
        table::set(rt, map, nan, num(2.0)).unwrap();
        assert_eq!(get(rt, map, num(f64::NAN)), Some(num(2.0)));
        // 7 as a double Value finds the int32 key 7.
        table::set(rt, map, num(7.0), num(3.0)).unwrap();
        let seven = ep9_value::Value::double(7.0).to_bits();
        assert_ne!(seven, num(7.0));
        assert_eq!(get(rt, map, seven), Some(num(3.0)));
        let a = object::new_string(rt, "a key text");
        table::set(rt, map, a, num(4.0)).unwrap();
        let b = object::new_string(rt, "a key text");
        assert_ne!(a, b);
        assert!(!string::is_atom(a) && !string::is_atom(b));
        assert_eq!(get(rt, map, b), Some(num(4.0)));
        assert_eq!(get(rt, map, object::new_string(rt, "a key tex")), None);
        assert_eq!(table::live_count(table::table_of(map)), 4);
        iso.verify_heap().unwrap();
        rt.heap.drop_global(h);
    });
}

/// The handles of [`weak_entry`].
struct WeakEntry {
    map: GlobalHandle,
    key: WeakHandle,
    value: WeakHandle,
}

/// A collection of `class` with one entry (a fresh key object, a fresh value object), made
/// below a pad so that no stack word keeps the key or the value: the map is rooted by a
/// global handle, the key and the value only by the table (and weak handles).
#[inline(never)]
fn weak_entry(rt: &Runtime, class: ObjectClass) -> WeakEntry {
    below_a_pad(|| {
        let map = new_collection(rt, class);
        let key = object::new_plain_object(rt);
        let value = object::new_plain_object(rt);
        table::set(rt, map, key, value).unwrap();
        WeakEntry {
            map: rt.heap.new_global(val(map)),
            key: rt.heap.new_weak(val(key)),
            value: rt.heap.new_weak(val(value)),
        }
    })
}

/// A write into the map of `e`: a new entry whose key a global handle keeps (no rehash: the
/// table has room for it).
#[inline(never)]
fn write_one(rt: &Runtime, e: &WeakEntry) -> GlobalHandle {
    below_a_pad(|| {
        let map = rt.heap.global(e.map).to_bits();
        let k = object::new_plain_object(rt);
        let h = rt.heap.new_global(val(k));
        let t = table::table_of(map);
        table::set(rt, map, k, UNDEFINED).unwrap();
        assert_eq!(table::table_of(map), t, "no rehash");
        h
    })
}

/// True if the cell of the weak handle `h` is alive. Read below a pad, so the cell's bits do
/// not stay in the caller's frame for the next stack scan.
#[inline(never)]
fn alive(rt: &Runtime, h: WeakHandle) -> bool {
    below_a_pad(|| black_box(rt.heap.weak(h)).is_some())
}

/// Collects after a stack scrub, so that only real references keep cells (rule 35: the scrub
/// runs in the test's own frame, before and after). Inlined, so the zeros of the first scrub
/// also lie under the frame of [`gc_now`]. An out-of-line helper's own frame is not under
/// its own scrub, and a slot that it never writes (on Win64 the 32-byte home space it gives
/// its callees) keeps what the last call at that depth left there: on windows-x64 release
/// `Heap::verify` (run by the test just before) left the address of the last cell it checked
/// there, the table of the Map value made last by `weak_map_entries_are_ephemerons` (it holds
/// the next key strongly), and the scan kept the rest of the graph after its root was dropped
/// (CI run 40733504045). The second scrub
/// clears the collection's frames before later calls lie over them.
#[inline(always)]
fn collect(iso: &Isolate) {
    scrub_stack();
    gc_now(iso);
    scrub_stack();
}

/// A full collection, out of line, so that its frames lie on the zeros of the caller's scrub.
#[inline(never)]
fn gc_now(iso: &Isolate) {
    iso.rt.heap.collect();
}

/// A minor collection after a stack scrub (same layout rule as [`collect`]).
#[inline(always)]
fn collect_minor(iso: &Isolate) {
    scrub_stack();
    gc_minor_now(iso);
    scrub_stack();
}

/// A minor collection, out of line, so that its frames lie on the zeros of the caller's scrub.
#[inline(never)]
fn gc_minor_now(iso: &Isolate) {
    iso.rt.heap.collect_minor();
}

/// The weak trace (the B-COLLECTIONS acceptance, with the M4-P2 ephemeron fixpoint): a
/// WeakMap key that only the table holds is cleared to undefined by `collect_garbage`, and
/// its value, which only that entry holds, dies in the same GC (the value is traced only
/// while its key is live) and its slot is cleared. With GC stress and the heap verifier on,
/// a dangling slot fails the verifier.
#[test]
fn a_dead_weak_key_is_cleared_with_its_value() {
    for stress in [false, true] {
        on_big_stack(move || {
            let iso = isolate(config(Dispatch::DEFAULT, stress));
            let e = weak_entry(&iso.rt, ObjectClass::WeakMap);
            collect(&iso);
            let rt: &Runtime = &iso.rt;
            assert!(!alive(rt, e.key), "the key died (stress={stress})");
            assert!(!alive(rt, e.value), "its value died in the same GC");
            let t = table::table_of(rt.heap.global(e.map).to_bits());
            assert_eq!(table::key_at(t, 0), UNDEFINED, "the key slot is cleared");
            assert_eq!(
                table::value_at(t, 0),
                UNDEFINED,
                "the value slot is cleared"
            );
            // `WeakMap.prototype.get(undefined)` does not find the cleared entry.
            assert_eq!(table::lookup(rt, t, UNDEFINED), None);
            let k2 = write_one(rt, &e);
            collect(&iso);
            let rt: &Runtime = &iso.rt;
            let t = table::table_of(rt.heap.global(e.map).to_bits());
            assert_ne!(table::key_at(t, 1), UNDEFINED, "the live key stays");
            iso.verify_heap().unwrap();
            rt.heap.drop_global(k2);
            rt.heap.drop_global(e.map);
        });
    }
}

/// The handles of [`ephemeron_graph`]: the WeakMap and weak handles of its keys and values.
struct EphemeronGraph {
    map: GlobalHandle,
    cells: Vec<WeakHandle>,
}

/// A WeakMap with one entry per (key, value) pair of `links`: entry i maps a fresh key object
/// k_i to a Map v_i, and v_i holds k_j (as a Map key) for each `j` in `links[i]`. Made below a
/// pad; `root` keeps k_0 by a global handle.
#[inline(never)]
fn ephemeron_graph(
    rt: &Runtime,
    links: &[&[usize]],
    root: bool,
) -> (EphemeronGraph, Option<GlobalHandle>) {
    below_a_pad(|| {
        let map = new_collection(rt, ObjectClass::WeakMap);
        let hm = rt.heap.new_global(val(map));
        let keys: Vec<GlobalHandle> = links
            .iter()
            .map(|_| rt.heap.new_global(val(object::new_plain_object(rt))))
            .collect();
        let mut cells = Vec::new();
        // Insert in reverse order: the trace meets the end of a chain first.
        for (i, to) in links.iter().enumerate().rev() {
            let v = new_collection(rt, ObjectClass::Map);
            for &j in *to {
                table::set(rt, v, rt.heap.global(keys[j]).to_bits(), UNDEFINED).unwrap();
            }
            let k = rt.heap.global(keys[i]).to_bits();
            table::set(rt, rt.heap.global(hm).to_bits(), k, v).unwrap();
            cells.push(rt.heap.new_weak(val(k)));
            cells.push(rt.heap.new_weak(val(v)));
        }
        let r = root.then(|| rt.heap.new_global(rt.heap.global(keys[0])));
        for k in keys {
            rt.heap.drop_global(k);
        }
        (EphemeronGraph { map: hm, cells }, r)
    })
}

/// WeakMap entries are ephemerons (M4-P2 GC2): a value is traced only once its key is live
/// by another path. A value that reaches its own key, and a cycle of two entries, die with
/// their keys; a chain key1 -> value1 -> key2 -> value2 -> key3 lives while key1 is rooted
/// and dies when it is not. With and without GC stress (heap verifier on).
#[test]
fn weak_map_entries_are_ephemerons() {
    let own: &[&[usize]] = &[&[0]];
    let cycle: &[&[usize]] = &[&[1], &[0]];
    let chain: &[&[usize]] = &[&[1], &[2], &[]];
    for stress in [false, true] {
        for (links, root) in [
            (own, false),
            (cycle, false),
            (chain, false),
            (chain, true),
            (cycle, true),
        ] {
            on_big_stack(move || {
                let iso = isolate(config(Dispatch::DEFAULT, stress));
                let (g, r) = ephemeron_graph(&iso.rt, links, root);
                collect(&iso);
                let rt: &Runtime = &iso.rt;
                for (n, &h) in g.cells.iter().enumerate() {
                    assert_eq!(
                        alive(rt, h),
                        root,
                        "cell {n} of {links:?} (root {root}, stress {stress})"
                    );
                }
                iso.verify_heap().unwrap();
                if let Some(r) = r {
                    rt.heap.drop_global(r);
                    collect(&iso);
                    let rt: &Runtime = &iso.rt;
                    let live: Vec<usize> = (0..g.cells.len())
                        .filter(|&n| alive(rt, g.cells[n]))
                        .collect();
                    assert!(
                        live.is_empty(),
                        "all die without the root: cells {live:?} of {links:?} live (stress \
                         {stress})"
                    );
                    iso.verify_heap().unwrap();
                }
                iso.rt.heap.drop_global(g.map);
            });
        }
    }
}

/// The negative control of the weak test: the same steps with a Map (strong key slots) keep
/// the key and the value, so `a_dead_weak_key_is_cleared_with_its_value` fails if the
/// trace visits a weak table's keys strongly.
#[test]
fn a_strong_key_slot_keeps_the_key() {
    on_big_stack(|| {
        let iso = isolate(config(Dispatch::DEFAULT, false));
        let e = weak_entry(&iso.rt, ObjectClass::Map);
        collect(&iso);
        collect(&iso);
        let rt: &Runtime = &iso.rt;
        assert!(alive(rt, e.key), "a Map keeps its key");
        assert!(alive(rt, e.value), "and its value");
        let t = table::table_of(rt.heap.global(e.map).to_bits());
        assert_ne!(table::key_at(t, 0), UNDEFINED);
        rt.heap.drop_global(e.map);
    });
}

/// A rehash of a weak table drops the entries whose keys died (and the deleted ones); the
/// live keys keep their values.
#[test]
fn a_rehash_drops_dead_weak_entries() {
    on_big_stack(|| {
        let iso = isolate(config(Dispatch::DEFAULT, false));
        let e = weak_entry(&iso.rt, ObjectClass::WeakSet);
        collect(&iso);
        let rt: &Runtime = &iso.rt;
        assert!(!alive(rt, e.key));
        let set = rt.heap.global(e.map).to_bits();
        let mut keep = Vec::new();
        for _ in 0..20 {
            let k = object::new_plain_object(rt);
            keep.push(rt.heap.new_global(val(k)));
            table::set(rt, set, k, UNDEFINED).unwrap();
        }
        let t = table::table_of(set);
        assert_eq!(table::live_count(t), 20, "the dead entry is gone");
        assert_ne!(table::key_at(t, 0), UNDEFINED);
        for h in &keep {
            let k = rt.heap.global(*h).to_bits();
            assert!(table::lookup(rt, t, k).is_some());
        }
        iso.verify_heap().unwrap();
        for h in keep {
            rt.heap.drop_global(h);
        }
        rt.heap.drop_global(e.map);
    });
}

/// `weakSet.has(undefined)` is false for a table with dead keys too: their words read undefined. The
/// filter of a bucket hides most of them (it has the bits of the old keys), so many tables.
#[test]
fn undefined_finds_no_dead_weak_key() {
    on_big_stack(|| {
        let iso = isolate(config(Dispatch::DEFAULT, false));
        let rt: &Runtime = &iso.rt;
        let four_keys = || {
            let set = new_collection(rt, ObjectClass::WeakSet);
            for _ in 0..4 {
                table::set(rt, set, object::new_plain_object(rt), UNDEFINED).unwrap();
            }
            rt.heap.new_global(val(set))
        };
        let sets: Vec<GlobalHandle> = (0..300).map(|_| below_a_pad(four_keys)).collect();
        collect(&iso);
        let mut dead = 0;
        for h in sets {
            let t = table::table_of(rt.heap.global(h).to_bits());
            dead += (0..4).filter(|&i| table::key_at(t, i) == UNDEFINED).count();
            assert_eq!(table::lookup(rt, t, UNDEFINED), None);
            rt.heap.drop_global(h);
        }
        assert!(dead > 1000, "{dead} dead keys");
    });
}

/// `Cx::walk_reserve` and `Cx::walk_fit` around the inserts of `new Set(array)` and
/// `new Map(array)`: at the end the table has the size that the inserts alone give it, for each
/// count of distinct keys; and at the start it has room for at most 256 of them, since a long
/// Array can have few. `reserve` with the number of the keys (a Set into a Set) makes one table.
#[test]
fn a_table_filled_by_a_walk_has_the_size_of_single_inserts() {
    let size = |o: u64| table::size_of_table(table::table_of(o));
    let mut iso = isolate(config(Dispatch::DEFAULT, false));
    let iso: &mut Isolate = &mut iso;
    let mut cx = Cx::new(&mut iso.cx);
    let rt: &Runtime = &iso.rt;
    let ids = crate::WalkIds {
        set_values: crate::BuiltinId::new(1, 0),
        set_next: crate::BuiltinId::new(1, 1),
        map_entries: crate::BuiltinId::new(1, 2),
        map_next: crate::BuiltinId::new(1, 3),
    };
    for class in [ObjectClass::Set, ObjectClass::Map] {
        for len in [0u32, 1, 4, 5, 8, 9, 100, 256, 257, 1_000, 5_000] {
            for distinct in [1, 2, 4, 5, 60, 256, 300, 5_000] {
                let a = object::new_array(rt, 0);
                for i in 0..len {
                    assert!(object::array_set(rt, a, i, num(f64::from(i % distinct))));
                }
                let a: Local<'_, JsObject> = Local::from_bits(a);
                let what = format!("{} of {len}, {distinct} distinct", class.name());
                let (one, all) = (new_collection(rt, class), new_collection(rt, class));
                let o: Local<'_, JsObject> = Local::from_bits(all);
                let mut walk = cx.walk(a, &ids).expect("a plain Array");
                cx.walk_reserve(o, &walk);
                let start = size(all);
                assert!(
                    start <= 56 + 8 * (128 + 256 * 3),
                    "{what}: {start} at the start"
                );
                let mut kept = 0;
                while let Some(v) = cx.walk_next(&mut walk).unwrap() {
                    kept += usize::from(get(rt, all, v.bits()).is_none());
                    cx.collection_set(o, class, v, v).unwrap();
                    table::set(rt, one, v.bits(), v.bits()).unwrap();
                }
                cx.walk_fit(o);
                assert_eq!(size(all), size(one), "{what}");
                assert_eq!(table::live_count(table::table_of(all)), kept, "{what}");
                let t = table::table_of(all);
                for i in 0..kept {
                    assert_eq!(table::key_at(t, i), num(i as f64), "{what}");
                    assert_eq!(get(rt, all, num(i as f64)), Some(num(i as f64)), "{what}");
                }
                // The next insert finds its place.
                table::set(rt, all, num(-1.0), UNDEFINED).unwrap();
                assert!(get(rt, all, num(-1.0)).is_some(), "{what}");
                // Room for exactly the distinct keys: no other table is made.
                let exact = new_collection(rt, class);
                table::reserve(rt, exact, kept);
                let made = table::table_of(exact);
                for i in 0..kept {
                    table::set(rt, exact, num(i as f64), UNDEFINED).unwrap();
                }
                table::fit(rt, exact);
                assert_eq!(table::table_of(exact), made, "{what}");
                assert_eq!(size(exact), size(one), "{what}");
            }
        }
    }
}

/// The identity hashes of `n` new objects in a new isolate (with extra allocations between
/// them when `shift`, so the addresses differ from a run without).
fn hashes(n: usize, shift: bool) -> Vec<u32> {
    on_big_stack(move || {
        let iso = isolate(config(Dispatch::DEFAULT, false));
        let rt: &Runtime = &iso.rt;
        (0..n)
            .map(|_| {
                if shift {
                    object::new_plain_object(rt);
                }
                let o = object::new_plain_object(rt);
                table::identity_hash(rt, o, true).unwrap()
            })
            .collect()
    })
}

/// H12-Q1 (the H12 review row 4 output): an object gets its identity hash on first use: 30
/// bits from the isolate's PRNG, stored once (the same hash after GCs), marked by word0 flag
/// bit 9, under a private name that `[[OwnPropertyKeys]]` does not list, also on a frozen
/// object; a lookup does not make one. Two isolates give the same hashes in the same order
/// although their objects sit at other addresses (no address goes into a hash, H12-Q2).
#[test]
fn an_identity_hash_is_stable_hidden_and_not_an_address() {
    on_big_stack(|| {
        let mut iso = isolate(config(Dispatch::DEFAULT, true));
        let rt: &Runtime = &iso.rt;
        let o = object::new_plain_object(rt);
        let ho = rt.heap.new_global(val(o));
        // SAFETY: `o` is a live object cell (a global handle or a Rust local holds it).
        let flags = |o: u64| unsafe { cell(o).header() }.flags();
        assert_eq!(flags(o) & FLAG_HASH_PRESENT, 0);
        assert_eq!(
            table::identity_hash(rt, o, false),
            None,
            "a lookup makes none"
        );
        assert_eq!(flags(o) & FLAG_HASH_PRESENT, 0);
        let h = table::identity_hash(rt, o, true).unwrap();
        assert!(h < 1 << 30);
        assert_ne!(flags(o) & FLAG_HASH_PRESENT, 0);
        iso.collect_garbage();
        let rt: &Runtime = &iso.rt;
        let o = rt.heap.global(ho).to_bits();
        assert_eq!(table::identity_hash(rt, o, true), Some(h), "stored once");
        assert_eq!(table::identity_hash(rt, o, false), Some(h));
        // Not listed: the object still has no own keys.
        let keys = iso.with_cx(|cx| {
            let o = crate::abi::Local::<crate::abi::JsObject>::from_bits(o);
            let keys = cx.own_property_keys(o)?;
            let len = cx.get(keys, "length")?;
            cx.to_number(len)
        });
        assert_eq!(keys.unwrap(), 0.0);
        // A non-extensible object takes a hash too.
        let rt: &Runtime = &iso.rt;
        let f = object::new_plain_object(rt);
        property::prevent_extensions(rt, f);
        assert!(!property::is_extensible(f));
        assert!(table::identity_hash(rt, f, true).is_some());
        assert!(!property::is_extensible(f));
        assert!(kinds::is_object(f));
        iso.verify_heap().unwrap();
        iso.rt.heap.drop_global(ho);
    });
    let a = hashes(8, false);
    assert_eq!(a, hashes(8, true), "the same hashes at other addresses");
    assert_eq!(a, hashes(8, false));
    let mut unique = a.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(unique.len(), a.len());
}

/// Keys of a deleted entry hold HOLE (never a JS value), so a lookup of undefined in a Map
/// does not find a deleted entry.
#[test]
fn a_deleted_entry_is_a_hole_not_undefined() {
    on_big_stack(|| {
        let iso = isolate(config(Dispatch::DEFAULT, false));
        let rt: &Runtime = &iso.rt;
        let map = new_collection(rt, ObjectClass::Map);
        let h = rt.heap.new_global(val(map));
        table::set(rt, map, num(1.0), num(1.0)).unwrap();
        assert!(table::delete(rt, map, num(1.0)));
        assert_eq!(table::key_at(table::table_of(map), 0), HOLE);
        assert_eq!(get(rt, map, UNDEFINED), None);
        table::set(rt, map, UNDEFINED, num(2.0)).unwrap();
        assert_eq!(get(rt, map, UNDEFINED), Some(num(2.0)));
        rt.heap.drop_global(h);
    });
}

// ---- SAFE-COLL-FORGE: slots that safe code can write ----------------------------------------
//
// `Cx::set_slot` writes any slot of a Map, Set or iterator object, and `Cx::slot` reads a real
// table out of one. The table code trusts the fields of the cell it gets, so before the release
// checks these steps wrote or read outside the table cell in release builds (SIGSEGV, SIGBUS
// or a hang; route SAFE-COLL-FORGE). Each test uses safe `Cx` calls only.

/// Runs `f` with a builtin-ABI context of a fresh isolate (the `tests::slots` form).
fn with_cx<R>(f: impl FnOnce(&mut Cx<'_>) -> R) -> R {
    let mut iso = isolate(config(Dispatch::DEFAULT, false));
    let iso: &mut Isolate = &mut iso;
    let mut cx = Cx::new(&mut iso.cx);
    f(&mut cx)
}

/// A plain object whose words at +8 .. +56 would read as table fields (the TA-1 judge repro).
fn table_look_alike<'s>(cx: &mut Cx<'s>) -> Local<'s, JsObject> {
    let x = cx.new_object();
    for (k, v) in [("a", 1), ("b", 1), ("c", 1), ("d", 0), ("e", -1)] {
        cx.set(x, k, Local::int32(v), true).unwrap();
    }
    x
}

/// A Map Iterator made from safe calls: `[[IteratedObject]]` table `t`, index 0, kind keys.
fn forged_map_iterator<'s>(cx: &mut Cx<'s>, t: Local<'s>) -> Local<'s, JsObject> {
    let it = cx.new_object_with_slots(Local::null(), ObjectClass::MapIterator, 3);
    let class = ObjectClass::MapIterator;
    cx.set_slot(it, class, 0, t).unwrap();
    cx.set_slot(it, class, 1, Local::int32(0)).unwrap();
    cx.set_slot(it, class, 2, Local::int32(0)).unwrap();
    it
}

#[test]
#[should_panic(expected = "a collection slot holds no ORDERED_TABLE cell")]
fn a_map_whose_table_slot_holds_another_cell_panics() {
    with_cx(|cx| {
        let x = table_look_alike(cx);
        let m = cx.new_object_with_slots(Local::null(), ObjectClass::Map, 1);
        cx.set_slot(m, ObjectClass::Map, 0, x).unwrap();
        let _ = cx.collection_set(m, ObjectClass::Map, Local::int32(7), Local::number(1e6));
    });
}

#[test]
#[should_panic(expected = "the table slot of a collection holds an obsolete table")]
fn a_map_whose_table_slot_holds_an_obsolete_table_panics() {
    with_cx(|cx| {
        let map = ObjectClass::Map;
        let a = cx.new_collection(Local::null(), map);
        let old = cx.slot(a, map, 0).unwrap();
        // A new table has room for 4 entries: the 5th set rehashes, so `old` forwards (its
        // bucket head 0 holds the new table, not an entry index).
        for k in 0..5 {
            cx.collection_set(a, map, Local::int32(k), Local::int32(k))
                .unwrap();
        }
        let b = cx.new_collection(Local::null(), map);
        cx.set_slot(b, map, 0, old).unwrap();
        // Some key hashes to bucket 0 (2 buckets).
        for k in 0..16 {
            let _ = cx.collection_get(b, map, Local::int32(k));
        }
    });
}

#[test]
#[should_panic(expected = "a collection slot holds no ORDERED_TABLE cell")]
fn an_iterator_whose_table_slot_holds_another_cell_panics() {
    with_cx(|cx| {
        let x = table_look_alike(cx);
        let it = forged_map_iterator(cx, x.into());
        let _ = cx.collection_iterator_next(it, ObjectClass::MapIterator);
    });
}

/// An iterator index past the entries of an obsolete table counts as their end: the walk goes
/// on in the new table after the entries the rehash copied.
#[test]
fn an_iterator_index_past_the_entries_of_an_obsolete_table_is_their_end() {
    with_cx(|cx| {
        let (map, iter) = (ObjectClass::Map, ObjectClass::MapIterator);
        let m = cx.new_collection(Local::null(), map);
        for k in 0..4 {
            cx.collection_set(m, map, Local::int32(k), Local::int32(k))
                .unwrap();
        }
        let t = cx.slot(m, map, 0).unwrap();
        let it = forged_map_iterator(cx, t);
        let first = cx.collection_iterator_next(it, iter).unwrap();
        assert_eq!(first.and_then(|v| v.as_number()), Some(0.0));
        // The 5th set rehashes: the iterator's table is obsolete now.
        cx.collection_set(m, map, Local::int32(4), Local::int32(4))
            .unwrap();
        cx.set_slot(it, iter, 1, Local::int32(-1)).unwrap();
        let next = cx.collection_iterator_next(it, iter).unwrap();
        assert_eq!(next.and_then(|v| v.as_number()), Some(4.0));
        assert!(cx.collection_iterator_next(it, iter).unwrap().is_none());
    });
}

// ---- keyed number hashes (M10-P0 HASH-SEED, R20 §7 HB-2) ----------------------------------------

/// The splitmix64 finalizer that `table::mix` used before M10-P0 (all 64 bits).
fn old_finalizer(x: u64) -> u64 {
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// The inverse of the odd `a` modulo 2^64 (Newton: each step doubles the good low bits).
fn inverse_u64(a: u64) -> u64 {
    let mut x = a;
    for _ in 0..6 {
        x = x.wrapping_mul(2u64.wrapping_sub(a.wrapping_mul(x)));
    }
    x
}

/// The inverse of `z ^= z >> s`.
fn undo_xorshift(z: u64, s: u32) -> u64 {
    let mut x = z;
    for _ in 0..64 / s + 1 {
        x = z ^ (x >> s);
    }
    x
}

/// The inverse of [`old_finalizer`]: the old hash is a bijection, so JS can pick its output.
fn old_finalizer_inverse(z: u64) -> u64 {
    let z = undo_xorshift(z, 31).wrapping_mul(inverse_u64(0x94d0_49bb_1331_11eb));
    let z = undo_xorshift(z, 27).wrapping_mul(inverse_u64(0xbf58_476d_1ce4_e5b9));
    undo_xorshift(z, 30)
}

/// HB-2: number keys made by the inverse of the old finalizer, with the same low 32 bits of
/// the old hash (so the old hash put them all in one bucket of every table), now spread: no
/// bucket of a 2^16 table gets more than 8 of the 2,000 keys (est. bound; the mean is 0.03),
/// for any per-process key. Only the finite numbers in their normal double form are kept. A
/// Map with all of them finds each one.
#[test]
fn number_keys_built_from_the_old_mix_inverse_spread() {
    let offset = ep9_value::encoding::DOUBLE_ENCODE_OFFSET;
    let keys: Vec<u64> = (1..u64::from(u32::MAX))
        .map(|hi| old_finalizer_inverse((hi << 32) | 0x5EED_0001))
        .filter(|&x| {
            let d = f64::from_bits(x.wrapping_sub(offset));
            d.is_finite() && num(d) == x && table::normalize(x) == x
        })
        .take(2000)
        .collect();
    assert_eq!(keys.len(), 2000);
    for &k in &keys {
        assert_eq!(
            old_finalizer(k) as u32,
            0x5EED_0001,
            "the old low bits are equal"
        );
    }
    let mut per_bucket = vec![0u32; 1 << 16];
    for &k in &keys {
        per_bucket[(table::mix(k) & 0xFFFF) as usize] += 1;
    }
    let most = per_bucket.iter().copied().max().unwrap();
    assert!(most <= 8, "a bucket has {most} of the 2,000 keys");
    on_big_stack(move || {
        let iso = isolate(config(Dispatch::DEFAULT, true));
        let rt: &Runtime = &iso.rt;
        let map = new_collection(rt, ObjectClass::Map);
        let h = rt.heap.new_global(val(map));
        for (n, &k) in keys.iter().enumerate() {
            table::set(rt, map, k, int32_bits(n as i32)).unwrap();
        }
        assert_eq!(table::live_count(table::table_of(map)), keys.len());
        for (n, &k) in keys.iter().enumerate() {
            assert_eq!(get(rt, map, k), Some(int32_bits(n as i32)));
        }
        iso.verify_heap().unwrap();
        rt.heap.drop_global(h);
    });
}

/// HB-2: SameValueZero number keys still meet under the keyed hash: +0 and -0 are one key,
/// every NaN form is one key, and an int32 and the same double are one key.
#[test]
fn equal_number_keys_still_meet() {
    let nans = [
        f64::NAN,
        -f64::NAN,
        f64::from_bits(0x7FF0_0000_0000_0001),
        f64::from_bits(0xFFFF_FFFF_FFFF_FFFF),
    ];
    let zero = table::normalize(num(0.0));
    assert_eq!(table::normalize(num(-0.0)), zero);
    assert_eq!(table::mix(table::normalize(num(-0.0))), table::mix(zero));
    let seven = ep9_value::Value::double(7.0).to_bits();
    assert_eq!(table::normalize(seven), num(7.0));
    on_big_stack(move || {
        let iso = isolate(config(Dispatch::DEFAULT, true));
        let rt: &Runtime = &iso.rt;
        let map = new_collection(rt, ObjectClass::Map);
        let h = rt.heap.new_global(val(map));
        table::set(rt, map, num(0.0), num(1.0)).unwrap();
        table::set(rt, map, num(-0.0), num(2.0)).unwrap();
        for (n, &d) in nans.iter().enumerate() {
            let k = ep9_value::Value::double(d).to_bits();
            table::set(rt, map, k, num(3.0 + n as f64)).unwrap();
        }
        table::set(rt, map, num(7.0), num(8.0)).unwrap();
        table::set(rt, map, seven, num(9.0)).unwrap();
        assert_eq!(table::live_count(table::table_of(map)), 3);
        assert_eq!(get(rt, map, num(0.0)), Some(num(2.0)));
        assert_eq!(get(rt, map, num(-0.0)), Some(num(2.0)));
        for &d in &nans {
            assert_eq!(
                get(rt, map, ep9_value::Value::double(d).to_bits()),
                Some(num(6.0))
            );
        }
        assert_eq!(get(rt, map, num(7.0)), Some(num(9.0)));
        iso.verify_heap().unwrap();
        rt.heap.drop_global(h);
    });
}

// ---- the pin to keyed SipHash-1-3 (M10-P0 HASH-SEED re-check F1) -------------------------------

/// The 64-bit words `w` as code units (4 per word, little end first): the `sip13` form of
/// `Sip::word`. With no tail, the last word is (8 * words) << 56, the same as `sip13_word`.
fn units_of(w: &[u64]) -> Vec<u16> {
    w.iter()
        .flat_map(|&x| (0..4).map(move |j| (x >> (16 * j)) as u16))
        .collect()
}

/// The reference SipHash-1-3 of the words `w` with the per-process key.
fn keyed_sip13(w: &[u64]) -> u64 {
    string::testing::sip13(string::testing::keys(), &units_of(w))
}

/// HB-2: `mix` is the low 32 bits of SipHash-1-3 with the per-process key, not a fixed mix
/// (a fixed mix has no key, so JS can find keys that share a bucket). The set is the HB-2 set
/// of `number_keys_built_from_the_old_mix_inverse_spread`, plus +0 and the NaN key. The assert
/// holds for any key, so the test does not set `EP9_HASH_SEED`.
#[test]
fn mix_is_keyed_siphash13_of_the_key_bits() {
    let offset = ep9_value::encoding::DOUBLE_ENCODE_OFFSET;
    let mut keys: Vec<u64> = (1..u64::from(u32::MAX))
        .map(|hi| old_finalizer_inverse((hi << 32) | 0x5EED_0001))
        .filter(|&x| {
            let d = f64::from_bits(x.wrapping_sub(offset));
            d.is_finite() && num(d) == x && table::normalize(x) == x
        })
        .take(2000)
        .collect();
    assert_eq!(keys.len(), 2000);
    keys.push(table::normalize(num(0.0)));
    keys.push(table::normalize(num(f64::NAN)));
    for &k in &keys {
        assert_eq!(table::mix(k), keyed_sip13(&[k]) as u32, "key {k:#x}");
    }
}

/// INT-HASH: `mix` of a small int32 key is read from the process table after its first use. It is
/// the SipHash value then too, on both sides of the bound of the table (4,096), and a second
/// thread reads the same value.
#[test]
fn mix_of_a_small_int_key_is_its_siphash_at_every_use() {
    let check = || {
        for i in (-3..40).chain(4090..4100).chain([i32::MIN, i32::MAX]) {
            let k = crate::frame::int32_bits(i);
            for _ in 0..3 {
                assert_eq!(table::mix(k), keyed_sip13(&[k]) as u32, "key {i}");
            }
        }
    };
    check();
    std::thread::spawn(check).join().unwrap();
}

/// The bucket of each live entry of the table `t` (a walk of each bucket chain in the cell,
/// as `table::find` walks it), as (key, bucket) pairs, and the longest chain.
fn chain_walk(t: u64) -> (Vec<(u64, usize)>, usize) {
    let c = cell(t);
    let field = |off: usize| object::rd_i32(c, off);
    let (buckets, width) = (
        field(table::otf::BUCKETS) as usize,
        field(table::otf::WIDTH) as usize,
    );
    let mut placed = Vec::new();
    let mut longest = 0;
    for b in 0..buckets {
        let mut n = 0;
        let head = object::rd(c, table::otf::DATA + 8 * b);
        let mut next = table::link::next(head);
        while next != 0 {
            let e = table::otf::DATA + 8 * (buckets + (next - 1) * width);
            let k = object::rd(c, e);
            let w = object::rd(c, e + 8 * (width - 1));
            assert_eq!(table::link::hash(w) as usize & (buckets - 1), b);
            assert!(table::link::may_hold(head, table::link::hash(w)));
            if k != HOLE {
                placed.push((k, b));
            }
            n += 1;
            next = table::link::next(w);
        }
        assert!(n > 0 || head == table::link::NONE);
        longest = longest.max(n);
    }
    (placed, longest)
}

/// Codex r1 next step (HB-2 through the real insert and lookup): 2,000 number keys with one
/// low 32 bits of the old hash (one bucket of any table under the old mix), added to a Map
/// and to a Set by `Cx::collection_set`. In the table cell, each key is in the chain of the
/// bucket of `table::mix` (the keyed hash), no chain is longer than 16 (est. bound; the mean
/// is about 2), and `Cx::collection_has` finds each key, for any per-process key.
#[test]
fn map_and_set_place_number_keys_by_the_keyed_hash() {
    let offset = ep9_value::encoding::DOUBLE_ENCODE_OFFSET;
    let keys: Vec<u64> = (1..u64::from(u32::MAX))
        .map(|hi| old_finalizer_inverse((hi << 32) | 0x5EED_0001))
        .filter(|&x| {
            let d = f64::from_bits(x.wrapping_sub(offset));
            d.is_finite() && num(d) == x && table::normalize(x) == x
        })
        .take(2000)
        .collect();
    assert_eq!(keys.len(), 2000);
    with_cx(|cx| {
        for class in [ObjectClass::Map, ObjectClass::Set] {
            let o = cx.new_collection(Local::null(), class);
            for &k in &keys {
                let key: Local<'_> = Local::from_bits(k);
                cx.collection_set(o, class, key, Local::int32(1)).unwrap();
            }
            let t = table::table_of(o.bits());
            let buckets = object::rd_i32(cell(t), table::otf::BUCKETS) as usize;
            let (placed, longest) = chain_walk(t);
            assert_eq!(placed.len(), keys.len(), "{class:?}");
            for (k, b) in placed {
                assert_eq!(b, table::mix(k) as usize & (buckets - 1), "{class:?}");
            }
            assert!(longest <= 16, "{class:?}: a chain of {longest}");
            for &k in &keys {
                let key: Local<'_> = Local::from_bits(k);
                assert!(cx.collection_has(o, class, key).unwrap());
            }
        }
    });
}

/// Every entry of the table `t` that has a key is in the chain of its hash, its chain word has
/// that hash, and a lookup finds it. `chain_walk` checks the filter of each bucket.
fn check_words(rt: &Runtime, t: u64) {
    let (placed, _) = chain_walk(t);
    let buckets = object::rd_i32(cell(t), table::otf::BUCKETS) as usize;
    let live = object::rd_i32(cell(t), table::otf::LIVE) as usize;
    // A key that the GC cleared stays in its chain as undefined and is still counted.
    assert_eq!(placed.len(), live, "live entries in the chains");
    for (k, b) in placed {
        if k == UNDEFINED && table::is_weak(t) {
            continue;
        }
        let h = table::hash_of(rt, k, false).expect("a stored key has a hash");
        assert_eq!(h as usize & (buckets - 1), b, "the bucket of {k:#x}");
        let i = table::lookup(rt, t, k).expect("a stored key is found");
        assert_eq!(table::key_at(t, i), k, "one entry for each key");
    }
}

/// The hash in the chain word and the filter in the bucket head (H17 has only the places of these
/// words) stay right for keys of every kind through growth, deletes, compactions, `reserve`,
/// `fit` and a rehash of a weak table with dead keys, with a collection before each allocation.
#[test]
fn the_words_of_a_chain_follow_every_rehash() {
    on_big_stack(|| {
        let iso = isolate(config(Dispatch::DEFAULT, true));
        let rt: &Runtime = &iso.rt;
        for class in [ObjectClass::Map, ObjectClass::Set] {
            let o = new_collection(rt, class);
            let h = rt.heap.new_global(val(o));
            let mut keys = Vec::new();
            let mut held = Vec::new();
            for i in 0..90i32 {
                let k = match i % 6 {
                    0 => int32_bits(i * 1000),
                    1 => num(f64::from(i) + 0.5),
                    2 => string::new_string(rt, &format!("a key that is no atom {i}")),
                    3 => crate::atoms::intern_str(rt, &format!("k{i}")),
                    4 => object::new_plain_object(rt),
                    _ => crate::symbol::new_symbol(rt, UNDEFINED),
                };
                held.push(rt.heap.new_global(val(k)));
                table::set(rt, o, k, int32_bits(i)).unwrap();
                keys.push(k);
                if i % 3 == 0 {
                    let gone = keys[i as usize / 2];
                    table::delete(rt, o, gone);
                    assert!(table::lookup(rt, table::table_of(o), gone).is_none());
                }
                check_words(rt, table::table_of(o));
            }
            for &k in &keys {
                table::set(rt, o, k, UNDEFINED).unwrap();
            }
            assert_eq!(
                object::rd_i32(cell(table::table_of(o)), table::otf::LIVE),
                90
            );
            for (i, &k) in keys.iter().enumerate() {
                check_words(rt, table::table_of(o));
                assert!(table::delete(rt, o, k), "key {i}");
                assert!(!table::delete(rt, o, k), "key {i} twice");
            }
            check_words(rt, table::table_of(o));
            iso.verify_heap().unwrap();
            for g in held {
                rt.heap.drop_global(g);
            }
            rt.heap.drop_global(h);
        }
    });
}

/// Two keys with one 32-bit hash in one chain: a number and a string (a lookup reads the kind before
/// the text), and two strings (it reads the text too, not only the hash).
#[test]
fn keys_with_equal_hashes_stay_apart() {
    on_big_stack(|| {
        let iso = isolate(config(Dispatch::DEFAULT, false));
        let rt: &Runtime = &iso.rt;
        let text = |i: i32| string::new_string(rt, &format!("text {i} that is long"));
        // The hash seed is another one in each process, so the test looks for its pairs: a string
        // has a hash of 30 bits, so 2 of about 2^15 strings share one, and one of about 2^15 strings
        // has the hash of one of 2^17 numbers.
        let numbers: HashMap<u32, u64> = (0..1 << 17)
            .map(|i| (table::mix(int32_bits(i)), int32_bits(i)))
            .collect();
        let mut strings = HashMap::new();
        let (mut mixed, mut texts) = (Vec::new(), Vec::new());
        for i in 0..1 << 20 {
            let h = string::hash(text(i));
            mixed.extend(numbers.get(&h).map(|&n| (n, i)));
            texts.extend(strings.insert(h, i).map(|first| (first, i)));
            if mixed.len() > 1 && texts.len() > 1 {
                break;
            }
        }
        assert!(mixed.len() > 1 && texts.len() > 1, "no pair of keys");
        let check = |a: &dyn Fn() -> u64, b: &dyn Fn() -> u64| {
            let o = new_collection(rt, ObjectClass::Map);
            table::set(rt, o, a(), int32_bits(1)).unwrap();
            assert_eq!(get(rt, o, b()), None);
            assert!(!table::delete(rt, o, b()));
            table::set(rt, o, b(), int32_bits(2)).unwrap();
            assert_eq!(get(rt, o, a()), Some(int32_bits(1)));
            assert_eq!(get(rt, o, b()), Some(int32_bits(2)));
            assert!(table::delete(rt, o, a()));
            assert_eq!(get(rt, o, a()), None);
            assert_eq!(get(rt, o, b()), Some(int32_bits(2)));
        };
        for (n, i) in mixed {
            check(&|| n, &|| text(i));
            check(&|| text(i), &|| n);
        }
        for (i, j) in texts {
            check(&|| text(i), &|| text(j));
        }
    });
}

/// `copy_into` (`new Set(set)`): the same entries, and the table that one insert after the other
/// makes. It does nothing if the target has an entry, or is of another class.
#[test]
fn a_copied_table_is_the_one_of_single_inserts() {
    on_big_stack(|| {
        let iso = isolate(config(Dispatch::DEFAULT, false));
        let rt: &Runtime = &iso.rt;
        for (class, of) in [
            (ObjectClass::Map, Class::MAP),
            (ObjectClass::Set, Class::SET),
        ] {
            for n in [0, 1, 4, 5, 8, 9, 100, 256, 257, 1000] {
                let what = format!("{} of {n}", class.name());
                let new = || new_collection(rt, class);
                let (from, one, copy) = (new(), new(), new());
                // 3 of 4 keys are deleted again: their room is not copied.
                for i in 0..4 * n {
                    table::set(rt, from, int32_bits(i), int32_bits(i + 1)).unwrap();
                }
                for i in 0..4 * n {
                    if i % 4 == 0 {
                        table::set(rt, one, int32_bits(i), int32_bits(i + 1)).unwrap();
                    } else {
                        assert!(table::delete(rt, from, int32_bits(i)));
                    }
                }
                let n = n as usize;
                assert_eq!(table::copy_into(rt, copy, from, of), Some(n), "{what}");
                let (t, want) = (table::table_of(copy), table::table_of(one));
                assert_eq!(
                    table::size_of_table(t),
                    table::size_of_table(want),
                    "{what}"
                );
                assert_eq!(table::live_count(t), n, "{what}");
                check_words(rt, t);
                for i in 0..n {
                    assert_eq!(table::key_at(t, i), table::key_at(want, i), "{what}");
                }
                if n > 0 {
                    assert_eq!(get(rt, copy, int32_bits(0)), get(rt, one, int32_bits(0)));
                    assert_eq!(
                        table::copy_into(rt, copy, from, of),
                        None,
                        "{what}: a used one"
                    );
                    assert_eq!(table::table_of(copy), t, "{what}: nothing done");
                }
                for other in [ObjectClass::WeakMap, ObjectClass::WeakSet] {
                    let other = new_collection(rt, other);
                    assert_eq!(table::copy_into(rt, other, from, of), None, "{what}");
                    assert_eq!(table::copy_into(rt, new(), other, of), None, "{what}");
                }
            }
        }
    });
}

/// A link word is a Value that is no cell: the smallest and the largest one, for the heap verifier,
/// the trace function and the checked reads of a slot. Its parts come back.
#[test]
fn each_link_word_is_a_finite_double() {
    use table::link;
    let first = link::head(link::NONE, 0, 0);
    let mut full = link::NONE;
    for bit in 0..32 {
        full = link::head(full, bit << 25, table::MAX_CAPACITY);
    }
    let last = link::chain(full, u32::MAX);
    for w in [link::NONE, first, full, last, link::chain(link::NONE, 0)] {
        assert!(val(w).as_double().is_some_and(f64::is_finite), "{w:#x}");
    }
    assert_eq!(
        (link::next(link::NONE), link::next(full)),
        (0, table::MAX_CAPACITY)
    );
    assert_eq!(
        (link::next(last), link::hash(last)),
        (table::MAX_CAPACITY, u32::MAX)
    );
    assert_eq!(link::hash(full), u32::MAX, "the filter of 32 keys");
    assert!(
        !link::may_hold(link::NONE, 7)
            && link::may_hold(first, 7)
            && !link::may_hold(first, 1 << 25)
    );
}

// ---- obsolete tables retain no old entries --------------------------------------------------

/// Handles returned from setting up a collection with a paused cursor across rehashes.
struct RehashRetention {
    collection: GlobalHandle,
    old_table: GlobalHandle,
    shrunk_table: GlobalHandle,
    shrunk_old_cap: usize,
    shrunk_new_cap: usize,
    kept: Vec<(GlobalHandle, GlobalHandle)>,
    deleted: Vec<WeakHandle>,
    rehashes: usize,
}

/// Builds a Map (`values = true`) or Set (`values = false`) below a stack pad, parks a cursor
/// on its initial `cap = 4` table (index 0, and a second logical cursor after the first entry),
/// and runs insert + delete batches that exercise growth (`4 -> 8 -> 16 -> 32`), shrink
/// (`32 -> 8`) and compaction while `old_table` and `shrunk_table` stay rooted.
#[inline(never)]
fn setup_rehash_retention(rt: &Runtime, class: ObjectClass) -> RehashRetention {
    below_a_pad(|| {
        let is_map = class == ObjectClass::Map;
        let col = new_collection(rt, class);
        let collection = rt.heap.new_global(val(col));
        let old_table = rt.heap.new_global(val(table::table_of(col)));
        let mut kept = Vec::new();
        let mut deleted = Vec::new();
        let mut rehashes = 0;
        let mut shrunk: Option<(GlobalHandle, usize, usize)> = None;

        // First two entries sit in the initial cap = 4 table: entry 0 stays (so a cursor at
        // index 1 has 1 surviving entry before it), entry 1 is deleted right away.
        let k0 = object::new_plain_object(rt);
        let v0 = if is_map {
            object::new_plain_object(rt)
        } else {
            k0
        };
        table::set(rt, col, k0, v0).unwrap();
        kept.push((rt.heap.new_global(val(k0)), rt.heap.new_global(val(v0))));

        let d0 = object::new_plain_object(rt);
        let dv0 = if is_map {
            object::new_plain_object(rt)
        } else {
            UNDEFINED
        };
        table::set(rt, col, d0, dv0).unwrap();
        deleted.push(rt.heap.new_weak(val(d0)));
        if is_map {
            deleted.push(rt.heap.new_weak(val(dv0)));
        }
        assert!(table::delete(rt, col, d0));

        // First batch (30 inserts) grows 4 -> 8 -> 16 -> 32 (used = 31) and deletes 29 of 30;
        // batch 2 fills slot 31 and triggers a real shrink (32 -> 8), then later batches grow
        // and compact while deleted entries were live at earlier rehashes.
        for batch_len in [30usize, 12, 12, 12] {
            let mut batch_del = Vec::with_capacity(batch_len - 1);
            for j in 0..batch_len {
                let before = table::table_of(rt.heap.global(collection).to_bits());
                let before_cap = object::rd_i32(cell(before), table::otf::CAPACITY) as usize;
                let k = object::new_plain_object(rt);
                let v = if is_map {
                    object::new_plain_object(rt)
                } else {
                    k
                };
                table::set(rt, rt.heap.global(collection).to_bits(), k, v).unwrap();
                let after = table::table_of(rt.heap.global(collection).to_bits());
                if after != before {
                    rehashes += 1;
                    let after_cap = object::rd_i32(cell(after), table::otf::CAPACITY) as usize;
                    if after_cap < before_cap && shrunk.is_none() {
                        shrunk = Some((rt.heap.new_global(val(before)), before_cap, after_cap));
                    }
                }
                if j == 0 {
                    kept.push((rt.heap.new_global(val(k)), rt.heap.new_global(val(v))));
                } else {
                    deleted.push(rt.heap.new_weak(val(k)));
                    if is_map {
                        deleted.push(rt.heap.new_weak(val(v)));
                    }
                    batch_del.push(rt.heap.new_global(val(k)));
                }
            }
            for kh in batch_del {
                let k = rt.heap.global(kh).to_bits();
                assert!(table::delete(rt, rt.heap.global(collection).to_bits(), k));
                rt.heap.drop_global(kh);
            }
        }

        let (shrunk_table, shrunk_old_cap, shrunk_new_cap) =
            shrunk.expect("expected a shrink rehash");
        RehashRetention {
            collection,
            old_table,
            shrunk_table,
            shrunk_old_cap,
            shrunk_new_cap,
            kept,
            deleted,
            rehashes,
        }
    })
}

/// Resumes a cursor parked at `(old_table, start_index)` and collects every `(key, value)` it
/// yields, asserting the cursor reaches the current live table of `collection`.
#[inline(never)]
fn drain_cursor(
    rt: &Runtime,
    collection: GlobalHandle,
    old_table: GlobalHandle,
    start_index: usize,
) -> Vec<(u64, u64)> {
    let mut t = rt.heap.global(old_table).to_bits();
    let mut i = start_index;
    let mut out = Vec::new();
    while let Some(pair) = table::next_entry(&mut t, &mut i) {
        out.push(pair);
    }
    assert_eq!(t, table::table_of(rt.heap.global(collection).to_bits()));
    out
}

/// Appends one trailing `(key, value)` entry below a pad and returns its global handles.
#[inline(never)]
fn append_tail(
    rt: &Runtime,
    collection: GlobalHandle,
    is_map: bool,
) -> (GlobalHandle, GlobalHandle) {
    below_a_pad(|| {
        let k = object::new_plain_object(rt);
        let v = if is_map {
            object::new_plain_object(rt)
        } else {
            k
        };
        table::set(rt, rt.heap.global(collection).to_bits(), k, v).unwrap();
        (rt.heap.new_global(val(k)), rt.heap.new_global(val(v)))
    })
}

/// Verifies that every entry in an obsolete table after a rehash holds the expected non-cell
/// key marker (`int32(0)` for surviving, `HOLE` for deleted/dead) and `UNDEFINED` for Map values.
/// Runs below a stack pad so the table's raw address does not stay in the caller's frame (where
/// CSS's one-past-end rule `word - 1` could keep the cell allocated right before the table alive).
#[inline(never)]
fn assert_scrubbed_rehash(rt: &Runtime, handle: GlobalHandle, is_map: bool, expected_keys: &[u64]) {
    below_a_pad(|| {
        let t = rt.heap.global(handle).to_bits();
        for (i, &want_key) in expected_keys.iter().enumerate() {
            assert_eq!(
                table::key_at(t, i),
                want_key,
                "obsolete table key[{i}] not scrubbed as expected"
            );
            if is_map {
                assert_eq!(
                    table::value_at(t, i),
                    UNDEFINED,
                    "obsolete Map table value[{i}] not cleared to UNDEFINED"
                );
            }
        }
    });
}

/// Verifies that every used entry in an obsolete table after `clear()` holds `UNDEFINED`.
/// Runs below a stack pad for the same CSS one-past-end reason as [`assert_scrubbed_rehash`].
#[inline(never)]
fn assert_scrubbed_clear(rt: &Runtime, handle: GlobalHandle, is_map: bool, count: usize) {
    below_a_pad(|| {
        let t = rt.heap.global(handle).to_bits();
        for i in 0..count {
            assert_eq!(
                table::key_at(t, i),
                UNDEFINED,
                "cleared table key[{i}] not cleared to UNDEFINED"
            );
            if is_map {
                assert_eq!(
                    table::value_at(t, i),
                    UNDEFINED,
                    "cleared Map table value[{i}] not cleared to UNDEFINED"
                );
            }
        }
    });
}

/// A paused cursor holding an obsolete Map table across multiple rehashes does not keep deleted
/// keys or values alive, yet resuming it visits every surviving and newly added entry in exact
/// insertion order.
#[test]
fn an_obsolete_map_table_retains_no_deleted_entries_across_rehashes() {
    for stress in [false, true] {
        on_big_stack(move || {
            let iso = isolate(config(Dispatch::DEFAULT, stress));
            let r = setup_rehash_retention(&iso.rt, ObjectClass::Map);
            assert!(
                r.rehashes >= 4,
                "expected several rehashes, got {}",
                r.rehashes
            );
            assert!(
                r.shrunk_new_cap < r.shrunk_old_cap,
                "expected shrink rehash, got {} -> {}",
                r.shrunk_old_cap,
                r.shrunk_new_cap
            );
            assert_eq!((r.shrunk_old_cap, r.shrunk_new_cap), (32, 8));
            assert_scrubbed_rehash(
                &iso.rt,
                r.old_table,
                true,
                &[int32_bits(0), HOLE, int32_bits(0), int32_bits(0)],
            );
            let mut want_shrunk = vec![HOLE; r.shrunk_old_cap];
            want_shrunk[0] = int32_bits(0);
            want_shrunk[1] = int32_bits(0);
            want_shrunk[31] = int32_bits(0);
            assert_scrubbed_rehash(&iso.rt, r.shrunk_table, true, &want_shrunk);
            collect(&iso);
            let rt: &Runtime = &iso.rt;
            let live_deleted = r.deleted.iter().filter(|&&w| alive(rt, w)).count();
            assert_eq!(
                live_deleted,
                0,
                "obsolete Map tables retained {live_deleted} of {} deleted cells (stress={stress})",
                r.deleted.len()
            );
            iso.verify_heap().unwrap();

            let tail = append_tail(rt, r.collection, true);
            let mut want: Vec<(u64, u64)> = r
                .kept
                .iter()
                .map(|&(k, v)| (rt.heap.global(k).to_bits(), rt.heap.global(v).to_bits()))
                .collect();
            want.push((
                rt.heap.global(tail.0).to_bits(),
                rt.heap.global(tail.1).to_bits(),
            ));

            // Cursor parked at index 0 of the initial obsolete table sees all surviving entries.
            assert_eq!(drain_cursor(rt, r.collection, r.old_table, 0), want);
            // Cursor parked at index 1 (past entry 0, before deleted entry 1) skips entry 0.
            assert_eq!(drain_cursor(rt, r.collection, r.old_table, 1), want[1..]);

            iso.verify_heap().unwrap();
            rt.heap.drop_global(tail.0);
            rt.heap.drop_global(tail.1);
            for (k, v) in r.kept {
                rt.heap.drop_global(k);
                rt.heap.drop_global(v);
            }
            rt.heap.drop_global(r.shrunk_table);
            rt.heap.drop_global(r.old_table);
            rt.heap.drop_global(r.collection);
        });
    }
}

/// Handles returned from setting up a collection cleared while a cursor holds its pre-clear table.
struct ClearRetention {
    collection: GlobalHandle,
    old_table: GlobalHandle,
    cleared: Vec<WeakHandle>,
}

#[inline(never)]
fn setup_clear_retention(rt: &Runtime, class: ObjectClass) -> ClearRetention {
    below_a_pad(|| {
        let is_map = class == ObjectClass::Map;
        let col = new_collection(rt, class);
        let collection = rt.heap.new_global(val(col));
        let mut cleared = Vec::new();
        for _ in 0..20 {
            let k = object::new_plain_object(rt);
            let v = if is_map {
                object::new_plain_object(rt)
            } else {
                UNDEFINED
            };
            table::set(rt, rt.heap.global(collection).to_bits(), k, v).unwrap();
            cleared.push(rt.heap.new_weak(val(k)));
            if is_map {
                cleared.push(rt.heap.new_weak(val(v)));
            }
        }
        let old_table = rt
            .heap
            .new_global(val(table::table_of(rt.heap.global(collection).to_bits())));
        table::clear(rt, rt.heap.global(collection).to_bits());
        ClearRetention {
            collection,
            old_table,
            cleared,
        }
    })
}

/// A paused cursor holding a pre-`clear()` Map table retains none of the cleared keys or values,
/// finishes cleanly on the empty table, and sees entries inserted after `clear()`.
#[test]
fn a_cleared_map_table_retains_no_entries() {
    for stress in [false, true] {
        on_big_stack(move || {
            let iso = isolate(config(Dispatch::DEFAULT, stress));
            let r = setup_clear_retention(&iso.rt, ObjectClass::Map);
            assert_scrubbed_clear(&iso.rt, r.old_table, true, 20);
            collect(&iso);
            let rt: &Runtime = &iso.rt;
            let live_cleared = r.cleared.iter().filter(|&&w| alive(rt, w)).count();
            assert_eq!(
                live_cleared,
                0,
                "cleared Map table retained {live_cleared} of {} cells (stress={stress})",
                r.cleared.len()
            );
            iso.verify_heap().unwrap();

            let mut t = rt.heap.global(r.old_table).to_bits();
            let mut i = 5usize;
            assert_eq!(table::next_entry(&mut t, &mut i), None);
            assert_eq!(t, table::table_of(rt.heap.global(r.collection).to_bits()));
            assert_eq!(i, 0);

            // An entry inserted after `clear` is still seen by the cursor.
            let tail = append_tail(rt, r.collection, true);
            let want = (
                rt.heap.global(tail.0).to_bits(),
                rt.heap.global(tail.1).to_bits(),
            );
            assert_eq!(table::next_entry(&mut t, &mut i), Some(want));
            assert_eq!(table::next_entry(&mut t, &mut i), None);

            iso.verify_heap().unwrap();
            rt.heap.drop_global(tail.0);
            rt.heap.drop_global(tail.1);
            rt.heap.drop_global(r.old_table);
            rt.heap.drop_global(r.collection);
        });
    }
}

/// Obsolete Set tables (width 2) retain no deleted or cleared keys across rehashes and `clear()`,
/// while keeping paused cursors accurate.
#[test]
fn an_obsolete_set_table_retains_no_entries_across_rehashes_and_clear() {
    for stress in [false, true] {
        on_big_stack(move || {
            let iso = isolate(config(Dispatch::DEFAULT, stress));
            let r = setup_rehash_retention(&iso.rt, ObjectClass::Set);
            assert!(
                r.rehashes >= 4,
                "expected several rehashes, got {}",
                r.rehashes
            );
            assert!(
                r.shrunk_new_cap < r.shrunk_old_cap,
                "expected shrink rehash, got {} -> {}",
                r.shrunk_old_cap,
                r.shrunk_new_cap
            );
            assert_eq!((r.shrunk_old_cap, r.shrunk_new_cap), (32, 8));
            assert_scrubbed_rehash(
                &iso.rt,
                r.old_table,
                false,
                &[int32_bits(0), HOLE, int32_bits(0), int32_bits(0)],
            );
            let mut want_shrunk = vec![HOLE; r.shrunk_old_cap];
            want_shrunk[0] = int32_bits(0);
            want_shrunk[1] = int32_bits(0);
            want_shrunk[31] = int32_bits(0);
            assert_scrubbed_rehash(&iso.rt, r.shrunk_table, false, &want_shrunk);
            collect(&iso);
            let rt: &Runtime = &iso.rt;
            let live_deleted = r.deleted.iter().filter(|&&w| alive(rt, w)).count();
            assert_eq!(
                live_deleted,
                0,
                "obsolete Set tables retained {live_deleted} of {} deleted keys (stress={stress})",
                r.deleted.len()
            );
            iso.verify_heap().unwrap();

            let tail = append_tail(rt, r.collection, false);
            let mut want: Vec<(u64, u64)> = r
                .kept
                .iter()
                .map(|&(k, _)| {
                    let bits = rt.heap.global(k).to_bits();
                    (bits, bits)
                })
                .collect();
            let tb = rt.heap.global(tail.0).to_bits();
            want.push((tb, tb));

            assert_eq!(drain_cursor(rt, r.collection, r.old_table, 0), want);
            assert_eq!(drain_cursor(rt, r.collection, r.old_table, 1), want[1..]);

            rt.heap.drop_global(tail.0);
            rt.heap.drop_global(tail.1);
            for (k, v) in r.kept {
                rt.heap.drop_global(k);
                rt.heap.drop_global(v);
            }
            rt.heap.drop_global(r.shrunk_table);
            rt.heap.drop_global(r.old_table);
            rt.heap.drop_global(r.collection);

            // Clear retention on a Set.
            let c = setup_clear_retention(rt, ObjectClass::Set);
            assert_scrubbed_clear(rt, c.old_table, false, 20);
            collect(&iso);
            let live_cleared = c.cleared.iter().filter(|&&w| alive(rt, w)).count();
            assert_eq!(
                live_cleared,
                0,
                "cleared Set table retained {live_cleared} of {} keys (stress={stress})",
                c.cleared.len()
            );
            iso.verify_heap().unwrap();

            let mut t = rt.heap.global(c.old_table).to_bits();
            let mut i = 7usize;
            assert_eq!(table::next_entry(&mut t, &mut i), None);
            assert_eq!(t, table::table_of(rt.heap.global(c.collection).to_bits()));
            assert_eq!(i, 0);

            let after = append_tail(rt, c.collection, false);
            let ab = rt.heap.global(after.0).to_bits();
            assert_eq!(table::next_entry(&mut t, &mut i), Some((ab, ab)));
            iso.verify_heap().unwrap();

            rt.heap.drop_global(after.0);
            rt.heap.drop_global(after.1);
            rt.heap.drop_global(c.old_table);
            rt.heap.drop_global(c.collection);
        });
    }
}

/// Phase 1 of the generational forwarding test: allocate a Map with `fill` entries so its table
/// is either a small cell (`fill = 4`, capacity 4) or a large cell in LOS (`fill = 512`,
/// capacity 512, 14,392 B > `MAX_SMALL_SIZE`).
#[inline(never)]
fn make_gen_map(rt: &Runtime, fill: usize) -> (GlobalHandle, Vec<WeakHandle>) {
    below_a_pad(|| {
        let map = new_collection(rt, ObjectClass::Map);
        let hm = rt.heap.new_global(val(map));
        let mut del = Vec::new();
        for i in 0..fill {
            let v = object::new_plain_object(rt);
            if i % 2 == 0 {
                // Keep int32 key -> object value (deleted after rehash).
                table::set(rt, rt.heap.global(hm).to_bits(), int32_bits(i as i32), v).unwrap();
                del.push(rt.heap.new_weak(val(v)));
            } else {
                // Keep int32 key -> int32 value so we can verify surviving entries after minor GC.
                table::set(
                    rt,
                    rt.heap.global(hm).to_bits(),
                    int32_bits(i as i32),
                    int32_bits((i * 10) as i32),
                )
                .unwrap();
            }
        }
        (hm, del)
    })
}

/// Phase 2 of the generational forwarding test (after `old` is promoted to old gen): for the
/// large LOS table (`fill > 4`), dirty a high entry on `old` (card > 0) while leaving card 0
/// clean; for the small table (`fill == 4`), leave `old` completely clean before `forward()`.
/// Then rehash `old` into a fresh young table `new`, delete the even entries from `new`, clear
/// the old Map's `TABLE_SLOT` so the old Map's remembered `SLOTS` cell cannot keep `new` alive,
/// and drop the Map handle so `new` is reachable ONLY through `old`'s `otf::DATA` forward pointer.
#[inline(never)]
fn rehash_old_and_drop_map(
    rt: &Runtime,
    map: GlobalHandle,
    fill: usize,
) -> (GlobalHandle, Option<WeakHandle>) {
    below_a_pad(|| {
        let m = rt.heap.global(map).to_bits();
        let old = table::table_of(m);
        let old_handle = rt.heap.new_global(val(old));
        // Only pre-dirty a high entry on the LOS table (card > 0); on the small table doing so
        // would remember the whole cell before `forward()` and mask a missing forward barrier.
        let tmp_weak = if fill > 4 {
            let last_even = ((fill - 1) & !1) as i32;
            let buckets = object::rd_i32(cell(old), table::otf::BUCKETS) as usize;
            let last_off = table::otf::DATA + 8 * (buckets + (last_even as usize) * MAP_WIDTH);
            assert!(
                last_off >= 512,
                "expected pre-dirty slot on card > 0, got offset {last_off}"
            );
            let young_tmp = object::new_plain_object(rt);
            let w = rt.heap.new_weak(val(young_tmp));
            table::set(rt, m, int32_bits(last_even), young_tmp).unwrap();
            Some(w)
        } else {
            None
        };
        // One more insert overflows capacity and allocates a young `new` table, forwarding `old` -> `new`.
        table::set(
            rt,
            rt.heap.global(map).to_bits(),
            int32_bits(fill as i32),
            int32_bits((fill * 10) as i32),
        )
        .unwrap();
        let new_t = table::table_of(rt.heap.global(map).to_bits());
        assert_ne!(new_t, old, "insert rehashed the old-gen table");
        // Delete every even entry from the young `new` table so only `old` could have retained them.
        for i in (0..fill).step_by(2) {
            assert!(table::delete(
                rt,
                rt.heap.global(map).to_bits(),
                int32_bits(i as i32),
            ));
        }
        // Clear the old Map's TABLE_SLOT before dropping `map` so its remembered SLOTS cell
        // cannot provide a second survival path for `new_t` during minor GC.
        object::slot_set(
            rt,
            rt.heap.global(map).to_bits(),
            table::TABLE_SLOT,
            UNDEFINED,
        );
        rt.heap.drop_global(map);
        (old_handle, tmp_weak)
    })
}

/// Sets up a WeakMap whose old table is kept alive by a GlobalHandle across a rehash: entry 0
/// stays live, entry 1 is deleted before the rehash, entries 2..4 survive the rehash and are
/// then unrooted so we verify obsolete weak tables register no ephemeron/weak slots and still
/// let `settle` compute the exact surviving count (3 of 4 before index 4, 1 of 2 before index 2).
#[inline(never)]
fn setup_obsolete_weakmap(
    rt: &Runtime,
) -> (GlobalHandle, GlobalHandle, GlobalHandle, Vec<WeakHandle>) {
    below_a_pad(|| {
        let wm = new_collection(rt, ObjectClass::WeakMap);
        let hwm = rt.heap.new_global(val(wm));
        let old = rt.heap.new_global(val(table::table_of(wm)));
        let live_k = object::new_plain_object(rt);
        let live_v = object::new_plain_object(rt);
        let hlive = rt.heap.new_global(val(live_k));
        table::set(rt, rt.heap.global(hwm).to_bits(), live_k, live_v).unwrap();

        let mut dead = Vec::new();
        let mut temp_roots = Vec::new();
        // Entries 1..=3 fill the cap = 4 table; entry 1 is deleted before the 5th insert
        // triggers a rehash; entries 2..=4 stay rooted until after the rehash so the surviving
        // count in `old` is deterministically 3 (entries 0, 2, 3).
        for j in 0..4 {
            let k = object::new_plain_object(rt);
            let v = object::new_plain_object(rt);
            dead.push(rt.heap.new_weak(val(k)));
            dead.push(rt.heap.new_weak(val(v)));
            let hk = rt.heap.new_global(val(k));
            table::set(rt, rt.heap.global(hwm).to_bits(), k, v).unwrap();
            if j == 0 {
                assert!(table::delete(
                    rt,
                    rt.heap.global(hwm).to_bits(),
                    rt.heap.global(hk).to_bits(),
                ));
                rt.heap.drop_global(hk);
            } else {
                temp_roots.push(hk);
            }
        }
        assert_ne!(
            table::table_of(rt.heap.global(hwm).to_bits()),
            rt.heap.global(old).to_bits()
        );
        for hk in temp_roots {
            rt.heap.drop_global(hk);
        }
        (hwm, old, hlive, dead)
    })
}

/// Returns the byte size of the collection's current table below a stack pad so no raw cell
/// pointer enters the caller's frame before a collection.
#[inline(never)]
fn collection_table_size(rt: &Runtime, map: GlobalHandle) -> usize {
    below_a_pad(|| table::size_of_table(table::table_of(rt.heap.global(map).to_bits())))
}

/// Resumes a cursor parked at `(old_handle, 0)` below a stack pad and returns its int32 `(k, v)`
/// pairs, so neither `old` nor `new` enters the caller's frame before the following collection.
#[inline(never)]
fn drain_int_cursor(rt: &Runtime, old_handle: GlobalHandle) -> Vec<(i32, i32)> {
    below_a_pad(|| {
        let mut t = rt.heap.global(old_handle).to_bits();
        let mut idx = 0usize;
        let mut got = Vec::new();
        while let Some((k, v)) = table::next_entry(&mut t, &mut idx) {
            got.push((val(k).as_int32().unwrap(), val(v).as_int32().unwrap()));
        }
        got
    })
}

/// S1 generational GC + V1 remembered-set verification + zap: an old-gen obsolete table (both a
/// small cell and a large LOS cell with dirty high cards) keeps its young replacement table alive
/// across minor GC via the card-0 write barrier on `otf::DATA` even when the Map itself is gone,
/// releases deleted values on major GC, and obsolete WeakMap tables do not retain dead entries.
#[test]
fn an_obsolete_old_table_forwards_to_a_young_table_under_generational_gc() {
    on_big_stack(|| {
        let mut cfg = config(Dispatch::DEFAULT, false);
        cfg.heap.generational = true;
        cfg.heap.verify_after_gc = true;
        cfg.heap.zap = true;
        let iso = isolate(cfg);

        // Both a small table (cap 4, 152 B <= MAX_SMALL_SIZE) and a large LOS table (cap 512,
        // 14,392 B > MAX_SMALL_SIZE, multi-card).
        for fill in [4usize, 512] {
            let (map, mut deleted) = make_gen_map(&iso.rt, fill);
            // Minor GC promotes the Map and its table to old generation.
            collect_minor(&iso);
            let rt: &Runtime = &iso.rt;
            let old_size = collection_table_size(rt, map);
            if fill == 512 {
                assert!(
                    old_size > 8192,
                    "expected LOS table (> MAX_SMALL_SIZE), got {old_size}"
                );
            }
            let (old_handle, tmp_weak) = rehash_old_and_drop_map(rt, map, fill);
            if let Some(w) = tmp_weak {
                deleted.push(w);
            }
            let want_scrubbed = vec![int32_bits(0); fill];
            assert_scrubbed_rehash(rt, old_handle, true, &want_scrubbed);

            // Minor GC with V1 verifier: `new` is young and reachable ONLY from old `old_handle`
            // via `otf::DATA` (card 0).
            collect_minor(&iso);
            iso.verify_heap().unwrap();

            // Resuming a cursor from `old_handle` reaches the promoted `new` table with every
            // surviving odd entry plus the final trigger entry intact.
            let got = drain_int_cursor(rt, old_handle);
            let mut want: Vec<(i32, i32)> = (1..fill)
                .step_by(2)
                .map(|i| (i as i32, (i * 10) as i32))
                .collect();
            want.push((fill as i32, (fill * 10) as i32));
            assert_eq!(got, want, "cursor mismatch after minor GC (fill={fill})");

            // Major GC collects every deleted value that sat in `old` before the rehash.
            collect(&iso);
            let live_deleted = deleted.iter().filter(|&&w| alive(rt, w)).count();
            assert_eq!(
                live_deleted, 0,
                "old obsolete table retained {live_deleted} deleted values (fill={fill})"
            );
            iso.verify_heap().unwrap();
            rt.heap.drop_global(old_handle);
        }

        // Obsolete WeakMap table: retained only via `old_wm`, must not pin dead keys/values and
        // still lets `settle` advance cleanly.
        let (wm, old_wm, live_k, dead_wm) = setup_obsolete_weakmap(&iso.rt);
        assert_scrubbed_rehash(
            &iso.rt,
            old_wm,
            true,
            &[int32_bits(0), HOLE, int32_bits(0), int32_bits(0)],
        );
        collect(&iso);
        let rt: &Runtime = &iso.rt;
        let live_dead = dead_wm.iter().filter(|&&w| alive(rt, w)).count();
        assert_eq!(
            live_dead, 0,
            "obsolete WeakMap table retained {live_dead} dead entries"
        );
        let mut t = rt.heap.global(old_wm).to_bits();
        let mut idx = 4usize;
        table::settle(&mut t, &mut idx);
        assert_eq!(t, table::table_of(rt.heap.global(wm).to_bits()));
        assert_eq!(idx, 3);
        let mut t2 = rt.heap.global(old_wm).to_bits();
        let mut idx2 = 2usize;
        table::settle(&mut t2, &mut idx2);
        assert_eq!(t2, table::table_of(rt.heap.global(wm).to_bits()));
        assert_eq!(idx2, 1);
        assert!(table::lookup(rt, t, rt.heap.global(live_k).to_bits()).is_some());
        iso.verify_heap().unwrap();

        rt.heap.drop_global(live_k);
        rt.heap.drop_global(old_wm);
        rt.heap.drop_global(wm);
    });
}

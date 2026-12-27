//! What JSON.parse makes its objects and arrays with (`abi/json_object.rs`: the key tree, the stack
//! of values, the table of the last strings) and the kept buffer of JSON.stringify
//! (`shape_cache/json.rs`): the parts that no script can see. Each test runs with and without GC
//! stress (a collection before every allocation, then the heap verifier) unless it says else.

use core::sync::atomic::Ordering;

use super::{config, isolate};
use crate::abi::json_object::{MAX_BUFFER, MAX_ROOM, MAX_TAKEN, PROBES, first_place};
use crate::object::attr;
use crate::runtime::{Atom, Root, Runtime};
use crate::string::JsStr;
use crate::string::json_quote::{LONG_FROM, OWN_ROOM, testing};
use crate::{
    Cx, Dispatch, Isolate, JsKey, JsObject, JsonNode, JsonObjects, JsonValues, Local, kinds, shape,
    shape_cache, string,
};

/// Runs `f` with a builtin-ABI context of a fresh isolate, then collects and verifies the heap.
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

/// xorshift32: a number below `n`.
fn next(seed: &mut u32, n: u32) -> u32 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 17;
    *seed ^= *seed << 5;
    *seed % n
}

/// The node of the keys `keys` in this order, new nodes where the tree has none.
fn path<'s>(cx: &mut Cx<'s>, t: &mut JsonObjects<'s>, keys: &[&str]) -> Option<JsonNode> {
    let mut n = JsonNode::ROOT;
    for k in keys {
        let k: Local<'s, JsKey> = cx.key(k);
        n = cx.json_add_key(t, n, JsonNode::ROOT, k)?;
    }
    Some(n)
}

fn shape_id(o: Local<'_, JsObject>) -> u64 {
    shape::shape_of(o.bits())
}

/// `JsonValues` against a `Vec` of numbers: random pushes (each with `json_spill` when there is no
/// room), pops, `set_last`, `last`, and arrays of the last 0 to 200 values, which are strings (a
/// lost one is freed under GC stress).
#[test]
fn values_are_a_stack_across_the_window_and_its_cells() {
    for (stress, steps) in [(false, 6000), (true, 500)] {
        with_cx(stress, |cx, _| {
            let (mut seed, mut fresh) = (17, 0u32);
            let mut objects = cx.json_objects();
            let mut values = JsonValues::default();
            let mut model: Vec<String> = Vec::new();
            for step in 0..steps {
                match next(&mut seed, 12) {
                    0 if !model.is_empty() => {
                        let v = values.pop();
                        assert_eq!(cx.to_rust_string(v).unwrap(), model.pop().unwrap());
                    }
                    1 if !model.is_empty() => {
                        fresh += 1;
                        let s = format!("set {fresh}");
                        let v = cx.new_string(&s).unwrap();
                        values.set_last(v.value());
                        *model.last_mut().unwrap() = s;
                    }
                    2 if !model.is_empty() => {
                        let i = next(&mut seed, 32.min(model.len() as u32)) as usize;
                        let v = values.last(i);
                        let want = &model[model.len() - 1 - i];
                        assert_eq!(&cx.to_rust_string(v).unwrap(), want);
                    }
                    3 if next(&mut seed, 8) == 0 => {
                        let count = next(&mut seed, 1 + 200.min(model.len() as u32)) as usize;
                        let a = cx.json_array(&mut objects, &mut values, count).unwrap();
                        let want = model.split_off(model.len() - count);
                        let len = cx.get(a, "length").unwrap().as_int32();
                        assert_eq!(len, Some(count as i32), "step {step}");
                        for (i, w) in want.iter().enumerate() {
                            let v = cx.get_index(a, i as u64).unwrap();
                            assert_eq!(&cx.to_rust_string(v).unwrap(), w, "step {step}");
                        }
                    }
                    _ => {
                        if !values.has_room(1) {
                            cx.json_spill(&mut values);
                        }
                        fresh += 1;
                        let s = format!("value {fresh}");
                        let v = cx.new_string(&s).unwrap();
                        values.push(v.value());
                        model.push(s);
                    }
                }
                assert_eq!(values.len(), model.len(), "step {step}");
                assert_eq!(values.is_empty(), model.is_empty());
            }
            cx.json_objects_keep(objects);
        });
    }
}

/// The value `id` of the tests with long runs: a string if 7 divides it, else an int32.
fn value_of<'s>(cx: &mut Cx<'s>, id: u32) -> Local<'s> {
    if id.is_multiple_of(7) {
        cx.new_string(&format!("value {id}")).unwrap().value()
    } else {
        Local::int32(id as i32)
    }
}

#[track_caller]
fn assert_value<'s>(cx: &mut Cx<'s>, v: Local<'s>, id: u32) {
    if id.is_multiple_of(7) {
        assert_eq!(cx.to_rust_string(v).unwrap(), format!("value {id}"));
    } else {
        assert_eq!(v.as_int32(), Some(id as i32));
    }
}

fn push<'s>(cx: &mut Cx<'s>, values: &mut JsonValues<'s>, v: Local<'s>) {
    if !values.has_room(1) {
        cx.json_spill(values);
    }
    values.push(v);
}

/// The values in the cells when the newest cell is full: 9 cells have room for 32 values each, then
/// each has room for an eighth of the values so far (in steps of 32), and from the 35th on for 992.
fn cell_ends() -> Vec<usize> {
    let mut ends = vec![32usize];
    while ends.len() < 36 {
        let last = *ends.last().unwrap();
        ends.push(last + (last / 8).next_multiple_of(32).clamp(32, MAX_ROOM));
    }
    assert_eq!(ends[7..12], [256, 288, 352, 416, 480]);
    assert_eq!(ends[31..], [6304, 7104, 8000, 8992, 9984]);
    ends
}

/// `JsonValues` against a `Vec` in long steps: each step grows the stack, or drops the last values
/// into an array, to a length near an end of a cell. Then a collection (minor or full, and the
/// verifier), a pop, a `set_last` or nothing, and a look at one of the last 32 values.
#[test]
fn values_are_a_stack_across_the_ends_of_the_cells() {
    let ends = cell_ends();
    // The ends up to 1,408, all of them (few steps), and the ones up to 352.
    for (stress, count, steps) in [(false, 20, 300), (false, 36, 60), (true, 10, 50)] {
        with_cx(stress, |cx, rt| {
            let (mut seed, mut id) = (23, 0u32);
            let mut objects = cx.json_objects();
            let mut values = JsonValues::default();
            let mut model: Vec<u32> = Vec::new();
            for step in 0..steps {
                let end = ends[next(&mut seed, count) as usize];
                // The window holds up to 64 more.
                let to = (end + next(&mut seed, 140) as usize).saturating_sub(40);
                while model.len() < to {
                    id += 1;
                    let v = value_of(cx, id);
                    push(cx, &mut values, v);
                    model.push(id);
                }
                if model.len() > to {
                    let count = model.len() - to;
                    let a = cx.json_array(&mut objects, &mut values, count).unwrap();
                    let len = cx.get(a, "length").unwrap().as_int32();
                    assert_eq!(len, Some(count as i32), "step {step}");
                    for (i, id) in model.split_off(to).into_iter().enumerate() {
                        let v = cx.get_index(a, i as u64).unwrap();
                        assert_value(cx, v, id);
                    }
                }
                match next(&mut seed, 6) {
                    0 => rt.heap.collect_minor(),
                    1 => rt.heap.collect(),
                    2 if to > 0 => {
                        let v = values.pop();
                        assert_value(cx, v, model.pop().unwrap());
                    }
                    3 if to > 0 => {
                        id += 1;
                        let v = value_of(cx, id);
                        values.set_last(v);
                        *model.last_mut().unwrap() = id;
                    }
                    _ => {}
                }
                rt.heap.verify().unwrap();
                assert_eq!(values.len(), model.len(), "step {step}");
                if !model.is_empty() {
                    let i = next(&mut seed, 32.min(model.len() as u32)) as usize;
                    let v = values.last(i);
                    assert_value(cx, v, model[model.len() - 1 - i]);
                }
            }
            let a = cx
                .json_array(&mut objects, &mut values, model.len())
                .unwrap();
            for (i, &id) in model.iter().enumerate() {
                let v = cx.get_index(a, i as u64).unwrap();
                assert_value(cx, v, id);
            }
            assert!(values.is_empty());
            cx.json_objects_keep(objects);
        });
    }
}

/// A value that leaves the stack leaves the cells too, once an old cell got a younger value. The
/// newest cell is old here, and gets strings: with them still in it, the next minor collection would
/// keep them.
#[test]
fn the_cells_let_go_of_the_values_that_left() {
    with_cx(false, |cx, rt| {
        let mut values = JsonValues::default();
        // 2,464 values are in cells, the last 96 of them in one with room for 320.
        for i in 0..2500 {
            push(cx, &mut values, Local::int32(i));
        }
        rt.heap.collect_minor();
        let text = "x".repeat(2000);
        for i in 0..500 {
            let s = cx.new_string(&format!("{text}{i}")).unwrap();
            push(cx, &mut values, s.value());
        }
        for _ in 0..500 {
            values.pop();
        }
        rt.heap.collect_minor();
        // The window may have the bits of 64 of them.
        let marked = rt.heap.stats().last_marked_bytes;
        assert!(marked < 100 * 2000, "{marked} bytes of 500 dead strings");
        assert_eq!(values.pop().as_int32(), Some(2499));
    });
}

/// The cells that a long array needs, and that many short arrays after `k` values need, for `k`
/// around each end of a cell. Under GC stress each allocation is one collection, and int32 values
/// allocate nothing: so the collections count the cells.
#[test]
fn long_arrays_and_short_ones_at_the_end_of_a_cell_need_few_cells() {
    let ends = cell_ends();
    with_cx(true, |cx, rt| {
        let mut objects = cx.json_objects();
        let mut values = JsonValues::default();
        // The first array makes the shape too.
        cx.json_array(&mut objects, &mut values, 0).unwrap();
        let collections = || rt.heap.stats().collections as usize;
        let at = collections();
        for i in 0..100_000 {
            push(cx, &mut values, Local::int32(i));
        }
        // 8,000 values are in the first 34 cells, then 992 more in each.
        let cells = 34 + (100_000 - 64 - 8000_usize).div_ceil(MAX_ROOM);
        assert_eq!(collections() - at, cells);
        cx.json_array(&mut objects, &mut values, 100_000).unwrap();
        assert!(values.is_empty());

        for end in ends[..20].iter().step_by(2) {
            for k in (end - 8..=end + 72).step_by(10) {
                let mut values = JsonValues::default();
                for i in 0..k {
                    push(cx, &mut values, Local::int32(i as i32));
                }
                let at = collections();
                for r in 0..10 {
                    let count = 40 + (r * 23) % 61;
                    for i in 0..count {
                        push(cx, &mut values, Local::int32(i));
                    }
                    cx.json_array(&mut objects, &mut values, count as usize)
                        .unwrap();
                    assert_eq!(values.len(), k);
                }
                // Each array is an elements cell and an Array.
                let cells = collections() - at - 2 * 10;
                // The first cells are smaller than the arrays, so an array can go over 2 or 3 ends
                // (with no spare cell: 1 to 3 cells for each array).
                let most = if *end < 352 { 6 } else { 2 };
                assert!(
                    cells <= most,
                    "{cells} cells for 10 arrays after {k} values"
                );
            }
        }
        cx.json_objects_keep(objects);
    });
}

/// Two objects of one node have one shape, with the keys in order, and each its values; a value of
/// another representation widens the field (the first object still reads its own). No key gives the
/// shape of `{}`. 8 keys have 8 in-object slots, 9 keys 16.
#[test]
fn objects_of_a_node_share_a_shape() {
    for stress in [false, true] {
        with_cx(stress, |cx, _| {
            let mut t = cx.json_objects();
            let mut values = JsonValues::default();
            let n = path(cx, &mut t, &["a", "b", "c"]).unwrap();
            assert_eq!(t.key_count(n), 3);
            for v in [1.0, 2.0, 3.0] {
                values.push(Local::number(v));
            }
            let one = cx.json_object(&mut t, n, &mut values).unwrap();
            values.push(Local::number(4.0));
            values.push(Local::number(5.5));
            let s = cx.new_string("six").unwrap();
            values.push(s.value());
            let two = cx.json_object(&mut t, n, &mut values).unwrap();
            assert!(values.is_empty());
            assert_eq!(shape_id(one), shape_id(two));
            assert!(!shape::is_dictionary(shape_id(one)));
            for (o, want) in [(one, "1,2,3"), (two, "4,5.5,six")] {
                let got = ["a", "b", "c"].map(|k| {
                    let v = cx.get(o, k).unwrap();
                    cx.to_rust_string(v).unwrap()
                });
                assert_eq!(got.join(","), want);
            }
            let empty = cx.json_object(&mut t, JsonNode::ROOT, &mut values).unwrap();
            let plain = cx.new_object();
            assert_eq!(shape_id(empty), shape_id(plain));
            for (count, slots) in [(8, 8), (9, 16)] {
                let names: Vec<String> = (0..count).map(|i| format!("n{i}")).collect();
                let names: Vec<&str> = names.iter().map(String::as_str).collect();
                let n = path(cx, &mut t, &names).unwrap();
                for i in 0..count {
                    values.push(Local::int32(i));
                }
                let o = cx.json_object(&mut t, n, &mut values).unwrap();
                assert_eq!(shape::capacity(shape_id(o)), slots);
            }
            cx.json_objects_keep(t);
        });
    }
}

/// `json_add_key` takes no index key, no key that is on the path already, no key with an escape or
/// of more than 256 units; it gives the same node for the same key, and the expected key moves to
/// the last one asked for.
#[test]
fn the_tree_refuses_keys_that_an_object_cannot_have_as_a_new_member() {
    for stress in [false, true] {
        with_cx(stress, |cx, _| {
            let mut t = cx.json_objects();
            let ab = path(cx, &mut t, &["a", "b"]).unwrap();
            let long = "k".repeat(257);
            for k in [
                "a",
                "b",
                "0",
                "4294967294",
                "q\"q",
                "b\\b",
                "\n",
                long.as_str(),
            ] {
                let key = cx.key(k);
                assert!(
                    cx.json_add_key(&mut t, ab, JsonNode::ROOT, key).is_none(),
                    "{k:?}"
                );
            }
            for k in [
                "4294967295",
                "-1",
                "",
                "__proto__",
                "\u{e9}",
                "\u{4e2d}",
                &long[1..],
            ] {
                let key = cx.key(k);
                let n = cx.json_add_key(&mut t, ab, JsonNode::ROOT, key).expect(k);
                assert_eq!(cx.json_add_key(&mut t, ab, JsonNode::ROOT, key), Some(n));
                let text: Vec<u16> = format!("{k}\":1").encode_utf16().collect();
                let end = text.len() - 2;
                assert_eq!(
                    t.next_key(ab, JsStr::Utf16(&text), 0),
                    Some((n, end)),
                    "{k:?}"
                );
                assert_eq!(t.next_key(ab, JsStr::Utf16(&text[..end - 1]), 0), None);
            }
            // The expected key after `a` is `b`, until another one comes.
            let a = path(cx, &mut t, &["a"]).unwrap();
            assert_eq!(t.next_key(a, JsStr::Latin1(b"b\""), 0), Some((ab, 2)));
            let ac = path(cx, &mut t, &["a", "c"]).unwrap();
            assert_eq!(t.next_key(a, JsStr::Latin1(b"b\""), 0), None);
            assert_eq!(t.next_key(a, JsStr::Latin1(b"c\""), 0), Some((ac, 2)));
            assert_eq!(t.find_key(a, JsonNode::ROOT, JsStr::Latin1(b"b")), Some(ab));
            assert_eq!(t.find_key(a, JsonNode::ROOT, JsStr::Latin1(b"d")), None);
            cx.json_objects_keep(t);
        });
    }
}

/// A key with a unit above 0xFF is no one-byte text, also when the mix of its units looks like the
/// bytes of one: the mix of the first key is 0 (the bytes of a key that no byte of the text is
/// compared with), of the second one the 3 bytes `oJR` (which a text ends with: `{"oJR":1}`).
#[test]
fn a_key_of_two_byte_units_is_no_one_byte_text() {
    for stress in [false, true] {
        with_cx(stress, |cx, _| {
            for (wide, plain) in [
                ("\u{5f25}\u{5417}\u{714b}\u{6089}\u{5390}", "admin"),
                ("\u{7131}\u{1012}\u{658d}", "oJR"),
            ] {
                let mut t = cx.json_objects();
                let n = path(cx, &mut t, &[wide]).unwrap();
                for rest in ["\"", "\":1}", "\":12345678}"] {
                    let text = format!("{plain}{rest}");
                    let one = JsStr::Latin1(text.as_bytes());
                    assert_eq!(t.first_key(JsonNode::ROOT, one, 0), None, "{text}");
                    let text: Vec<u16> = format!("{wide}{rest}").encode_utf16().collect();
                    let end = plain.len() + 1;
                    let two = JsStr::Utf16(&text);
                    assert_eq!(t.first_key(JsonNode::ROOT, two, 0), Some((n, end)));
                }
                let key = JsStr::Latin1(plain.as_bytes());
                assert_eq!(t.find_key(JsonNode::ROOT, JsonNode::ROOT, key), None);
                let m = path(cx, &mut t, &[plain]).unwrap();
                assert_ne!(m, n);
                assert_eq!(path(cx, &mut t, &[wide]), Some(n));
            }
        });
    }
}

/// The expected key is seen in the text of each width, whatever cell its atom is: also a two-byte cell
/// with one-byte units only (a name joined from parts of a two-byte text).
#[test]
fn a_key_is_the_expected_one_whatever_cell_its_atom_is() {
    for stress in [false, true] {
        with_cx(stress, |cx, rt| {
            for len in [1, 8, 9, 16, 17, 40, 256] {
                for wide in [false, true] {
                    let name = format!("{}{}", if wide { "w" } else { "n" }, "k".repeat(len - 1));
                    let units: Vec<u16> = name.encode_utf16().collect();
                    let cell = if wide {
                        string::testing::new_utf16_cell(rt, &units)
                    } else {
                        string::new_string_latin1(rt, name.as_bytes())
                    };
                    let key = cx.intern(Local::from_bits(cell));
                    let mut t = cx.json_objects();
                    let n = cx.json_add_key(&mut t, JsonNode::ROOT, JsonNode::ROOT, key);
                    let n = n.expect("a new key");
                    // The same text, and one that differs in the unit before the last 8.
                    for (at, seen) in [(None, true), (len.checked_sub(9), len < 9)] {
                        let mut text = format!("{name}\":1}}").into_bytes();
                        if let Some(at) = at {
                            text[at] = b'-';
                        }
                        let two: Vec<u16> = text.iter().map(|&b| b.into()).collect();
                        let want = seen.then_some((n, len + 1));
                        for text in [JsStr::Latin1(&text), JsStr::Utf16(&two)] {
                            assert_eq!(t.first_key(JsonNode::ROOT, text, 0), want, "{len} {wide}");
                        }
                    }
                    cx.json_objects_keep(t);
                }
            }
        });
    }
}

/// Ordinary keys all get a node, and each is found. Keys that somebody made to have one place in the
/// index: [`PROBES`] of them get a node, the others none, so no search is longer; then only the
/// few ordinary keys with this place get none.
#[test]
fn keys_of_one_place_get_few_nodes() {
    with_cx(false, |cx, _| {
        let find = |t: &mut JsonObjects<'_>, k: &str| {
            t.find_key(JsonNode::ROOT, JsonNode::ROOT, JsStr::Latin1(k.as_bytes()))
        };
        let names: Vec<String> = (0..400).map(|i| format!("packages/name-{i}")).collect();
        let mut t = cx.json_objects();
        let nodes: Vec<_> = names.iter().map(|k| path(cx, &mut t, &[k])).collect();
        for (k, &n) in names.iter().zip(&nodes) {
            assert!(n.is_some() && find(&mut t, k) == n, "{k}");
        }

        let mut t = cx.json_objects();
        let one = first_place("k0");
        let same: Vec<String> = (0..)
            .map(|i| format!("k{i}"))
            .filter(|k| first_place(k) == one)
            .take(3 * PROBES)
            .collect();
        for k in &same {
            path(cx, &mut t, &[k]);
        }
        let nodes = same.iter().filter(|k| find(&mut t, k).is_some()).count();
        assert_eq!(nodes, PROBES);
        let none = names
            .iter()
            .filter(|k| path(cx, &mut t, &[k]).is_none())
            .count();
        assert!(none < 10, "{none} ordinary keys with no node");
    });
}

/// Objects of a text with many different keys take at most half of the transitions of a shape. The
/// rest of the program has the others: an object literal with as many keys starts at the same root
/// shape, and so does the iterator result `{value, done}`. An object that gets no shape of the tree
/// is made by the steps, with the same members.
#[test]
fn the_objects_of_a_text_leave_free_transitions() {
    for stress in [false, true] {
        with_cx(stress, |cx, rt| {
            let (mut t, mut values) = (cx.json_objects(), JsonValues::default());
            // What keeps the objects, and so their shapes, alive.
            let list = cx.scratch_list();
            for i in 0..80 {
                let k = format!("key {i}");
                // First 40 keys after `value`, then 40 first keys.
                let keys = if i < 40 { ["value", &k] } else { [&k, "z"] };
                let n = path(cx, &mut t, &keys).unwrap();
                values.push(Local::int32(i));
                values.push(Local::int32(-i));
                let o = cx.json_object(&mut t, n, &mut values).unwrap();
                list.push(o.value());
                let got = keys.map(|k| cx.get(o, k).unwrap().as_int32());
                assert_eq!(got, [Some(i), Some(-i)], "{keys:?}");
            }
            let proto = rt.root(Root::ObjectPrototype);
            let root = shape::initial_shape(rt, proto, kinds::OBJECT, 2);
            assert_eq!(shape::transition_count(root), MAX_TAKEN);
            let add = |s: u64, k: u64| match shape::add(rt, s, k, attr::DEFAULT) {
                shape::Added::Shape(s) => s,
                shape::Added::Dictionary => panic!("no free transition"),
            };
            let value = add(root, rt.atom(Atom::ValueKey));
            assert_eq!(shape::transition_count(value), MAX_TAKEN);
            assert!(shape::iter_result_shape(rt).is_some());
            for i in 0..MAX_TAKEN - 1 {
                let k = cx.key(&format!("literal {i}"));
                list.push(k.value());
                let s = add(root, k.bits());
                assert_eq!(shape::count(s), 1);
            }
            cx.json_objects_keep(t);
        });
    }
}

/// The tree stays for the next parse, unless it is half full of first keys, and goes at a
/// collection; a parse that starts while another one runs has its own. (A second realm: ep9_builtins `tests/json_stringify_fast.rs`.)
#[test]
fn the_tree_lives_until_the_next_collection() {
    let b = JsStr::Latin1(b"a\"");
    let mut iso = isolate(config(Dispatch::DEFAULT, false));
    {
        let mut cx = Cx::new(&mut iso.cx);
        let mut t = cx.json_objects();
        let n = path(&mut cx, &mut t, &["a"]).unwrap();
        cx.json_objects_keep(t);
        let t = cx.json_objects();
        assert_eq!(t.first_key(JsonNode::ROOT, b, 0), Some((n, 2)), "kept");
        // A second parse while the first one runs has its own.
        let inner = cx.json_objects();
        assert_eq!(inner.first_key(JsonNode::ROOT, b, 0), None);
        cx.json_objects_keep(t);
        for (count, kept) in [(256, true), (257, false)] {
            let mut t = cx.json_objects();
            for i in 1..count {
                path(&mut cx, &mut t, &[&format!("k{i}")]).unwrap();
            }
            let a = path(&mut cx, &mut t, &["a"]).unwrap();
            cx.json_objects_keep(t);
            let t = cx.json_objects();
            let seen = t.first_key(JsonNode::ROOT, b, 0);
            assert_eq!(seen, kept.then_some((a, 2)), "{count} first keys");
            cx.json_objects_keep(t);
        }
        let mut t = cx.json_objects();
        path(&mut cx, &mut t, &["a"]).unwrap();
        cx.json_objects_keep(t);
    }
    iso.collect_garbage();
    {
        let mut cx = Cx::new(&mut iso.cx);
        let t = cx.json_objects();
        assert_eq!(
            t.first_key(JsonNode::ROOT, b, 0),
            None,
            "after a collection"
        );
        cx.json_objects_keep(t);
    }
    iso.verify_heap().unwrap();
}

/// The buffers of a parse stay with its tree, but none that a long string made larger than
/// [`MAX_BUFFER`].
#[test]
fn a_large_buffer_does_not_stay_with_the_tree() {
    with_cx(false, |cx, _| {
        for (n, stays) in [(16, true), (MAX_BUFFER, true), (MAX_BUFFER + 1, false)] {
            for wide in [false, true] {
                let mut t = cx.json_objects();
                let (bytes, units) = t.buffers();
                (*bytes, *units) = (Vec::new(), Vec::new());
                if wide {
                    units.reserve_exact(n);
                } else {
                    bytes.reserve_exact(n);
                }
                cx.json_objects_keep(t);
                let mut t = cx.json_objects();
                let (bytes, units) = t.buffers();
                let room = bytes.capacity().max(units.capacity());
                assert_eq!(room >= n, stays, "{n} units, two-byte {wide}: room {room}");
                assert!(stays || room == 0);
                cx.json_objects_keep(t);
            }
        }
    });
}

/// `json_known_string` gives only strings with the asked text, each from `json_string`; after a
/// collection it knows none but the empty and the one-unit strings (which the isolate has).
#[test]
fn known_strings_go_at_a_collection() {
    let mut iso = isolate(config(Dispatch::DEFAULT, false));
    let words: Vec<String> = (0..40).map(|i| format!("word {}", i % 4)).collect();
    let text = words.join("|");
    let known = |cx: &Cx<'_>, w: &str| cx.json_known_string(JsStr::Latin1(w.as_bytes())).is_some();
    {
        let mut cx = Cx::new(&mut iso.cx);
        let t = cx.new_string(&text).unwrap();
        let t = cx.flatten(t).unwrap();
        // The first strings of an isolate take no look; so some rounds of the text.
        for _ in 0..3 {
            let mut at = 0;
            for w in &words {
                let s = cx.json_string(t, at, at + w.len());
                assert_eq!(&cx.to_rust_string(s).unwrap(), w);
                at += w.len() + 1;
            }
        }
        for w in &words[..4] {
            let s = cx
                .json_known_string(JsStr::Latin1(w.as_bytes()))
                .expect("kept");
            assert_eq!(&cx.to_rust_string(s).unwrap(), w);
        }
        assert!(!known(&cx, "word 9") && !known(&cx, "word") && known(&cx, ""));
    }
    iso.collect_garbage();
    let cx = Cx::new(&mut iso.cx);
    assert!(words.iter().all(|w| !known(&cx, w)) && known(&cx, ""));
}

/// The buffer of a text is the room of the next one; a collection drops it if no text since the
/// one before had a quarter of the longest one in it; that of a text of more than 16 MiB never stays; a text made
/// while another one is open does not take the larger buffer away.
#[test]
fn the_buffer_of_a_text_stays_until_it_is_too_large() {
    testing::LONG_ROOMS.set(Some(true));
    let mut iso = isolate(config(Dispatch::DEFAULT, false));
    let room = |iso: &Isolate| shape_cache::json::room(&iso.rt);
    let write = |iso: &mut Isolate, n: usize| {
        let mut cx = Cx::new(&mut iso.cx);
        let mut t = cx.json_text_begin();
        assert!(t.is_empty());
        t.push_ascii(&vec![b'x'; n]);
        let s = cx.json_text_end(t).unwrap();
        assert_eq!(cx.string_len(s), n);
    };
    assert_eq!(room(&iso), 0);
    write(&mut iso, 100_000);
    let large = room(&iso);
    assert!(large >= 100_000);
    write(&mut iso, 10);
    assert_eq!(room(&iso), large, "the same buffer");
    iso.collect_garbage();
    assert_eq!(room(&iso), large, "a text of its size since the start");
    write(&mut iso, 10);
    iso.collect_garbage();
    assert_eq!(room(&iso), 0, "only a short text since the last collection");
    // A long text has a buffer of 16 or 34 MiB, but only its written part takes memory, so that counts.
    write(&mut iso, 3 * LONG_FROM);
    assert_eq!(room(&iso), OWN_ROOM);
    write(&mut iso, 10);
    iso.collect_garbage();
    write(&mut iso, 3 * LONG_FROM / 4);
    iso.collect_garbage();
    assert_eq!(room(&iso), OWN_ROOM, "a quarter of the longest text");
    write(&mut iso, 3 * LONG_FROM / 4 - 4);
    iso.collect_garbage();
    assert_eq!(room(&iso), 0, "less than a quarter of it");
    // The text that is gone does not count for the next buffer.
    write(&mut iso, LONG_FROM + 4);
    iso.collect_garbage();
    write(&mut iso, LONG_FROM / 4 + 1);
    iso.collect_garbage();
    assert_eq!(room(&iso), OWN_ROOM, "a quarter of the new longest text");
    write(&mut iso, 10);
    iso.collect_garbage();
    assert_eq!(room(&iso), 0);
    // Up to the bound the buffer stays, whatever room it has.
    let bound = shape_cache::json::MAX_ROOM;
    write(&mut iso, bound);
    let long = if cfg!(target_os = "linux") {
        OWN_ROOM
    } else {
        bound
    };
    assert_eq!(room(&iso), long, "a long room, or one that doubled");
    write(&mut iso, bound + 1);
    assert_eq!(room(&iso), 0, "past the bound");
    {
        let mut cx = Cx::new(&mut iso.cx);
        let (mut outer, mut inner) = (cx.json_text_begin(), cx.json_text_begin());
        outer.push_ascii(&[b'o'; 5000]);
        inner.push_ascii(b"in");
        for (t, n) in [(outer, 5000), (inner, 2)] {
            let s = cx.json_text_end(t).unwrap();
            assert_eq!(cx.string_len(s), n);
        }
        // The long one goes, and the buffer of the text inside it stays.
        let (mut outer, mut inner) = (cx.json_text_begin(), cx.json_text_begin());
        outer.push_ascii(&vec![b'o'; bound + 1]);
        inner.push_ascii(b"in");
        cx.json_text_end(inner).unwrap();
        cx.json_text_end(outer).unwrap();
        assert!((2..LONG_FROM).contains(&shape_cache::json::room(cx.rt())));
        // A two-byte text and an empty one.
        for (units, n) in [(&[0x4e2d_u16, 0x31][..], 2), (&[][..], 0)] {
            let mut t = cx.json_text_begin();
            t.push_units(units);
            let s = cx.json_text_end(t).unwrap();
            assert_eq!(cx.string_len(s), n);
        }
    }
    iso.verify_heap().unwrap();
}

/// A collection while a short text is open finds no buffer: the text has it. The buffer of a long text goes at
/// the next one all the same, also if a text in the open one left a small buffer.
#[test]
fn a_collection_in_an_open_text_forgets_no_long_buffer() {
    testing::LONG_ROOMS.set(Some(true));
    for inner in [false, true] {
        let mut iso = isolate(config(Dispatch::DEFAULT, false));
        let room = |iso: &Isolate| shape_cache::json::room(&iso.rt);
        let end = |iso: &mut Isolate, t: crate::JsonText| {
            Cx::new(&mut iso.cx).json_text_end(t).unwrap();
        };
        let mut long = Cx::new(&mut iso.cx).json_text_begin();
        long.push_ascii(&vec![b'x'; 3 * LONG_FROM]);
        end(&mut iso, long);
        for _ in 0..2 {
            // The first turn: the long text is one of those since the last collection.
            let mut open = Cx::new(&mut iso.cx).json_text_begin();
            assert_eq!(room(&iso), 0, "the open text has the buffer");
            open.push_ascii(b"[1,");
            if inner {
                let mut t = Cx::new(&mut iso.cx).json_text_begin();
                t.push_ascii(b"2");
                end(&mut iso, t);
                assert!((1..LONG_FROM).contains(&room(&iso)));
            }
            iso.collect_garbage();
            open.push_ascii(b"2]");
            end(&mut iso, open);
            assert_eq!(room(&iso), OWN_ROOM);
        }
        iso.collect_garbage();
        assert_eq!(room(&iso), 0, "only short texts since the long one");
    }
}

/// `poll_interrupts(n)` takes n units of the budget, as n calls of `poll_interrupt` do.
#[test]
fn polls_in_one_step_take_their_units() {
    with_cx(false, |cx, _| {
        for (budget, n) in [(1000, 0), (1000, 1), (1000, 999)] {
            cx.inner().budget = budget;
            cx.poll_interrupts(n).unwrap();
            assert_eq!(cx.inner().budget, budget - i64::from(n));
        }
        // The budget ends in the polls: the interrupt runs and fills it again.
        for n in [5, 8, 100_000, u32::MAX] {
            cx.inner().budget = 5;
            cx.poll_interrupts(n).unwrap();
            assert!(cx.inner().budget > 0, "{n}");
        }
        // The unit that uses the budget up polls, not the one before it.
        let stop = cx.inner().rt().terminate.clone();
        for (n, stops) in [(4, false), (5, true), (30_000, true)] {
            cx.inner().budget = 5;
            stop.fetch_or(crate::interp::interrupt::TERMINATE, Ordering::Release);
            assert_eq!(cx.poll_interrupts(n).is_err(), stops, "{n}");
            stop.store(0, Ordering::Release);
            if stops {
                assert_eq!(cx.inner().rt().take_pending(), crate::frame::UNDEFINED);
            }
            cx.inner().rt().terminating.set(false);
        }
    });
}

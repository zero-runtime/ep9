//! The JSON.parse ABI of `abi/json_parse.rs` (route JSON-PARSE-FAST): `Cx::json_member` gives
//! the shape and the fields that CreateDataProperty gives, and refuses (changing nothing)
//! every object or key it does not take; `Cx::json_key`, `Cx::json_string`,
//! `Cx::json_parse_text` and `Cx::json_units` on each string form. Each test runs with and
//! without GC stress (a collection before every allocation, then the heap verifier).

use super::{config, isolate};
use crate::runtime::Runtime;
use crate::string::JsStr;
use crate::{Cx, Dispatch, FlatStr, Isolate, JsKey, JsObject, Local, atoms, kinds, shape, string};

/// Runs `f` with a builtin-ABI context of a fresh isolate (`stress`: GC stress), then
/// collects and verifies the heap.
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

/// The value of member `j` of record `r`: each representation (int32, double, string,
/// object, null, boolean), so the fields widen from record to record.
fn value<'s>(cx: &mut Cx<'s>, r: usize, j: usize) -> Local<'s> {
    match (r + j) % 6 {
        0 => Local::number((r * 10 + j) as f64),
        1 => Local::number(r as f64 + 0.5),
        2 => cx.new_string(&format!("s{r}.{j}")).unwrap().into(),
        3 => cx.new_object().into(),
        4 => Local::null(),
        _ => Local::boolean(r.is_multiple_of(2)),
    }
}

/// The own keys of `o` (`[[OwnPropertyKeys]]`), joined by commas.
fn keys_text<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> String {
    let ks = cx.own_property_keys(o).unwrap();
    let n = cx.get(ks, "length").unwrap().as_number().unwrap() as u64;
    let mut out = Vec::new();
    for i in 0..n {
        let k = cx.get_index(ks, i).unwrap();
        out.push(cx.to_rust_string(k).unwrap());
    }
    out.join(",")
}

/// Records of 6 keys (past the 4 in-object slots of a plain object, so the add grows the
/// SLOTS cell), each value of another representation in each record: an object that takes
/// `Cx::json_member` (with CreateDataProperty when it gives false) gets the same shape (the
/// same cell) and the same values as one that takes CreateDataProperty only. First the
/// CreateDataProperty object of each record makes the transitions (every json_member add
/// takes one), then with new keys the json_member object goes first (its first record
/// takes none: CreateDataProperty makes them).
#[test]
fn json_member_gives_the_shape_and_fields_of_create_data_property() {
    for stress in [false, true] {
        with_cx(stress, |cx, _| {
            let list = cx.scratch_list();
            for (keys, member_first) in [
                (["id", "name", "x", "y", "tags", "z"], false),
                (["id2", "name2", "x2", "y2", "tags2", "z2"], true),
            ] {
                let mut taken = 0;
                for r in 0..6 {
                    let a = cx.new_object();
                    list.push(a);
                    let b = cx.new_object();
                    list.push(b);
                    for (j, k) in keys.iter().enumerate() {
                        let k = cx.key(k);
                        let v = value(cx, r, j);
                        if member_first {
                            if cx.json_member(b, k, v) {
                                taken += 1;
                            } else {
                                cx.create_data_property_or_throw(b, k, v).unwrap();
                            }
                            cx.create_data_property_or_throw(a, k, v).unwrap();
                        } else {
                            cx.create_data_property_or_throw(a, k, v).unwrap();
                            if cx.json_member(b, k, v) {
                                taken += 1;
                            } else {
                                cx.create_data_property_or_throw(b, k, v).unwrap();
                            }
                        }
                        let (ga, gb) = (cx.get(a, k).unwrap(), cx.get(b, k).unwrap());
                        assert!(ga.is_same_bits(&gb), "member {j} of record {r}");
                        assert!(cx.is_strictly_equal(ga, v), "member {j} of record {r}");
                    }
                    assert_eq!(
                        shape::shape_of(a.bits()),
                        shape::shape_of(b.bits()),
                        "record {r}"
                    );
                    assert_eq!(keys_text(cx, b), keys.join(","));
                }
                assert_eq!(taken, if member_first { 5 * 6 } else { 6 * 6 });
            }
        });
    }
}

/// `Cx::json_member(o, k, 1)` gives false and `o` keeps its shape (`what` names the case).
fn refuses<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>, k: Local<'s, JsKey>, what: &str) {
    let s = shape::shape_of(o.bits());
    assert!(!cx.json_member(o, k, Local::number(1.0)), "{what}");
    assert_eq!(shape::shape_of(o.bits()), s, "{what}: shape");
}

/// `Cx::json_member` gives false, and the object keeps its shape, for: the human fast paths
/// off, an Array, an object in dictionary mode, a prototype (a unique shape), a key with no
/// transition yet, a key the object has (a duplicate), and an array-index key (it never has a
/// transition). Then CreateDataProperty gives the spec result.
#[test]
fn json_member_refuses_what_it_does_not_take() {
    for stress in [false, true] {
        with_cx(stress, |cx, rt| {
            let list = cx.scratch_list();
            let (p, q, r) = (cx.key("p"), cx.key("q"), cx.key("r"));
            let one = Local::number(1.0);
            // A model object makes the transitions {} -> {p} -> {p, q} -> {p, q, r}.
            let model = cx.new_object();
            list.push(model);
            for k in [p, q, r] {
                cx.create_data_property_or_throw(model, k, one).unwrap();
            }
            // The switch off.
            let o = cx.new_object();
            list.push(o);
            cx.set_human_fast_paths(false);
            refuses(cx, o, p, "fast paths off");
            cx.set_human_fast_paths(true);
            assert!(cx.json_member(o, p, one), "the same add with the switch on");
            // An Array (kind ARRAY, not OBJECT).
            let a = cx.new_array();
            list.push(a);
            refuses(cx, a.into(), p, "an Array");
            // Dictionary mode.
            let d = cx.new_object();
            list.push(d);
            cx.create_data_property_or_throw(d, p, one).unwrap();
            cx.create_data_property_or_throw(d, q, one).unwrap();
            assert!(cx.delete(d, p).unwrap());
            crate::props::to_dictionary(rt, d.bits());
            assert!(shape::is_dictionary(shape::shape_of(d.bits())));
            refuses(cx, d, r, "dictionary mode");
            // A prototype: its shape is unique.
            let pr = cx.new_object();
            list.push(pr);
            cx.create_data_property_or_throw(pr, p, one).unwrap();
            let child = cx.new_object_with_proto(pr);
            list.push(child);
            assert!(shape::is_prototype_object(pr.bits()));
            refuses(cx, pr, q, "a prototype");
            // No transition yet, a duplicate, an array-index key.
            let n = cx.new_object();
            list.push(n);
            let fresh = cx.key("never-added-anywhere");
            refuses(cx, n, fresh, "no transition");
            assert!(cx.json_member(n, p, one));
            refuses(cx, n, p, "a key the object has");
            let zero = cx.key("0");
            refuses(cx, n, zero, "an index key");
            // CreateDataProperty then: the last value of a duplicate, the index key first.
            cx.create_data_property_or_throw(n, p, Local::number(2.0))
                .unwrap();
            cx.create_data_property_or_throw(n, zero, one).unwrap();
            assert_eq!(keys_text(cx, n), "0,p");
            assert_eq!(cx.get(n, p).unwrap().as_number(), Some(2.0));
        });
    }
}

/// `Cx::json_key` gives the atom of a range (the same cell as `Cx::key`, and no new atom when
/// it exists) of a Latin-1 and of a UTF-16 text; `Cx::json_string` gives a SEQ copy (never a
/// SLICED string, also for a range of 13 units or more), Latin-1 when every unit fits.
#[test]
fn json_key_and_json_string_read_ranges() {
    for stress in [false, true] {
        with_cx(stress, |cx, rt| {
            let atoms_now = || rt.atoms.borrow().len();
            let latin = cx
                .new_string("{\"length\":1,\"zz-new-key\":\"0123456789abcdefghij\"}")
                .unwrap();
            let latin = cx.flatten(latin).unwrap();
            assert!(matches!(cx.json_units(latin), JsStr::Latin1(_)));
            let before = atoms_now();
            let k = cx.json_key(latin, 2, 8);
            assert!(k.is_same_bits(&cx.key("length")));
            assert_eq!(atoms_now(), before, "an existing atom: no new one");
            let k = cx.json_key(latin, 13, 23);
            assert_eq!(atoms_now(), before + 1);
            assert!(k.is_same_bits(&cx.key("zz-new-key")));
            let s = cx.json_string(latin, 26, 46);
            assert_eq!(kinds::cell_kind(s.bits()), kinds::SEQ_LATIN1.get());
            assert_eq!(cx.to_rust_string(s).unwrap(), "0123456789abcdefghij");
            let e = cx.json_string(latin, 3, 3);
            assert_eq!(cx.string_len(e), 0);
            let e = cx.json_key(latin, 3, 3);
            assert!(e.is_same_bits(&cx.key("")));
            // A UTF-16 text: ranges with and without a unit above 0xFF.
            let wide = cx
                .new_string("[\"ab\",\"\u{4e2d}x\",\"\u{e9}0123456789abcd\"]")
                .unwrap();
            let wide = cx.flatten(wide).unwrap();
            assert!(matches!(cx.json_units(wide), JsStr::Utf16(_)));
            assert!(cx.json_key(wide, 2, 4).is_same_bits(&cx.key("ab")));
            assert!(cx.json_key(wide, 7, 9).is_same_bits(&cx.key("\u{4e2d}x")));
            let s = cx.json_string(wide, 7, 9);
            assert_eq!(kinds::cell_kind(s.bits()), kinds::SEQ_UTF16.get());
            let s = cx.json_string(wide, 12, 27);
            assert_eq!(kinds::cell_kind(s.bits()), kinds::SEQ_LATIN1.get());
            assert_eq!(cx.to_rust_string(s).unwrap(), "\u{e9}0123456789abcd");
        });
    }
}

/// `Cx::json_parse_text` gives a SEQ string: the string itself, the flat form of a rope, the
/// atom of a THIN string; and `None` for a SLICED string (no copy: the spec steps read it; the
/// string stays SLICED, and with feature `fastdiff-hits` the fast build counts no hit) and with
/// the human fast paths off.
#[test]
fn json_parse_text_gives_a_seq_string() {
    for stress in [false, true] {
        with_cx(stress, |cx, rt| {
            // The `json-parse` hits since the last call (feature `fastdiff-hits`).
            #[cfg(feature = "fastdiff-hits")]
            let hits = || {
                crate::call::fast_hits::take()
                    .into_iter()
                    .find(|(n, _)| *n == "json-parse")
                    .map_or(0, |(_, c)| c)
            };
            #[cfg(feature = "fastdiff-hits")]
            let _ = hits();
            let list = cx.scratch_list();
            let kind = |l: Local<'_, FlatStr>| kinds::cell_kind(l.bits());
            let seq = cx.new_string("[\"0123456789\",\"abcdefghij\"]").unwrap();
            list.push(seq);
            let t = cx.json_parse_text(seq).expect("on");
            assert!(t.is_same_bits(&seq));
            // A rope (CONS) of 2 SEQ parts.
            let a = cx.new_string("[\"0123456789\",").unwrap();
            list.push(a);
            let b = cx.new_string("\"abcdefghij\"]").unwrap();
            list.push(b);
            let rope = string::concat(rt, a.bits(), b.bits()).expect("a rope");
            assert_eq!(kinds::cell_kind(rope), kinds::CONS.get());
            let rope: Local<'_, crate::JsString> = Local::from_bits(rope);
            list.push(rope);
            let t = cx.json_parse_text(rope).expect("on");
            assert_eq!(kind(t), kinds::SEQ_LATIN1.get());
            assert_eq!(
                cx.to_rust_string(t).unwrap(),
                "[\"0123456789\",\"abcdefghij\"]"
            );
            // A SLICED string: `None` (the spec steps), no hit, and it stays SLICED.
            let sliced = cx.substring(seq, 1, 26).unwrap();
            list.push(sliced);
            assert_eq!(kinds::cell_kind(sliced.bits()), kinds::SLICED.get());
            #[cfg(feature = "fastdiff-hits")]
            assert_eq!(hits(), 2, "the SEQ text and the rope");
            assert!(cx.json_parse_text(sliced).is_none(), "a SLICED text");
            #[cfg(feature = "fastdiff-hits")]
            assert_eq!(hits(), 0, "a SLICED text: no hit");
            assert_eq!(kinds::cell_kind(sliced.bits()), kinds::SLICED.get());
            assert_eq!(
                cx.to_rust_string(sliced).unwrap(),
                "\"0123456789\",\"abcdefghij\""
            );
            // A THIN string (an atomized SLICED string): its SEQ atom.
            let sliced2 = cx.substring(seq, 2, 15).unwrap();
            list.push(sliced2);
            let atom = atoms::atomize(rt, sliced2.bits());
            assert_eq!(kinds::cell_kind(sliced2.bits()), kinds::THIN.get());
            let t = cx.json_parse_text(sliced2).expect("on");
            assert_eq!(t.bits(), atom);
            #[cfg(feature = "fastdiff-hits")]
            assert_eq!(hits(), 1, "a THIN text");
            // A UTF-16 SEQ string reads as UTF-16 units.
            let wide = cx.new_string("\"\u{4e2d}\"").unwrap();
            let t = cx.json_parse_text(wide).expect("on");
            assert!(matches!(cx.json_units(t), JsStr::Utf16(u) if u == &[0x22, 0x4e2d, 0x22][..]));
            // The switch off.
            cx.set_human_fast_paths(false);
            assert!(cx.json_parse_text(seq).is_none());
            cx.set_human_fast_paths(true);
        });
    }
}

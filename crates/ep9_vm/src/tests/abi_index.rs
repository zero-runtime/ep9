//! Index access and the iterator protocol on the builtin ABI (H20 ABI-1, ABI-3): the index
//! ObjectOps make no atom for a dense element or a missing index and agree with the key path;
//! `get_iterator`, `iterator_step_value` and `iterator_close` follow §7.4.

use super::{config, isolate};
use crate::object;
use crate::runtime::Runtime;
use crate::{Args, Cx, Dispatch, HostFn, Isolate, JsObject, JsResult, Local, PropertyDescriptor};

/// Runs `f` with a builtin-ABI context of a fresh isolate. `stress`: a collection before
/// every allocation, then the heap verifier.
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

/// The number of atoms in the isolate's table.
fn atom_count(rt: &Runtime) -> usize {
    rt.atoms.borrow().len()
}

/// Takes the pending exception: "Name: message".
fn take_error(cx: &mut Cx<'_>, rt: &Runtime) -> String {
    let e: Local<'_> = Local::from_bits(rt.take_pending());
    let e = e.as_object().expect("an Error object");
    let name = cx.get(e, "name").unwrap();
    let msg = cx.get(e, "message").unwrap();
    format!(
        "{}: {}",
        cx.to_rust_string(name).unwrap(),
        cx.to_rust_string(msg).unwrap()
    )
}

/// A host function object `name` (not on the global).
fn host_fn<'s>(rt: &Runtime, f: HostFn, name: &str) -> Local<'s> {
    Local::from_bits(crate::realm::new_host_function(rt, f, name, 0, false))
}

/// A new array of `len` elements `0, 1, ..`, then holes up to `holes_to` (its length).
fn number_array<'s>(rt: &Runtime, len: u32, holes_to: u32) -> Local<'s, JsObject> {
    let a = object::new_array(rt, 0);
    for i in 0..len {
        object::array_set(rt, a, i, crate::conv::num(f64::from(i)));
    }
    object::array_set_length(rt, a, holes_to);
    Local::from_bits(a)
}

/// `! ToString(𝔽(i))` as Rust text (Rust prints an integral f64 below 10^21 as its digits).
fn key_text(i: u64) -> String {
    (i as f64).to_string()
}

// ---- index access (ABI-1) -------------------------------------------------------------------

/// The acceptance check: 10^4 `get_index` calls on dense elements leave the atom table as it
/// was, and so do holes, missing indices and the scan of a small dictionary object.
#[test]
fn get_index_on_dense_elements_makes_no_atom() {
    with_cx(false, |cx, rt| {
        const N: u32 = 10_000;
        let a = number_array(rt, N, 2 * N);
        let al = cx.new_object();
        cx.set(al, "length", Local::int32(5), true).unwrap();
        cx.set(al, "2", Local::int32(7), true).unwrap();
        let before = atom_count(rt);
        let mut sum = 0.0;
        for i in 0..u64::from(N) {
            sum += cx.get_index(a, i).unwrap().as_number().unwrap();
        }
        assert_eq!(sum, f64::from(N) * f64::from(N - 1) / 2.0);
        for i in u64::from(N)..u64::from(2 * N) {
            assert!(!cx.has_index(a, i).unwrap());
            assert!(cx.get_index(a, i).unwrap().is_undefined());
        }
        // An array-like in dictionary mode (an index key): its keys are scanned.
        for i in 0..u64::from(N) {
            let present = i == 2;
            assert_eq!(cx.has_index(al, i).unwrap(), present, "{i}");
            assert_eq!(
                cx.get_index(al, i).unwrap().as_int32(),
                present.then_some(7)
            );
        }
        // Past the array-index range: the digits are compared, not interned.
        assert!(!cx.has_index(a, 4_294_967_296).unwrap());
        assert!(!cx.has_index(al, 9_007_199_254_740_990).unwrap());
        assert_eq!(atom_count(rt), before, "index access made atoms");
        // The key path does make them (the check above can fail).
        let k = cx.key(&key_text(u64::from(2 * N) + 1));
        assert!(!cx.has_property(a, k).unwrap());
        assert_eq!(atom_count(rt), before + 1);
    });
}

/// `has_index` and `get_index` give what `has_property` and `get` give with the key, on every
/// path: elements and holes, a String wrapper, a dictionary object (stored index keys, an
/// accessor, a non-canonical key), a fast object with an integer key past the array-index
/// range, an object with more keys than the scan reads, a prototype with index keys, and
/// indices up to and past 2^53 - 1.
#[test]
fn index_ops_agree_with_the_key_path() {
    with_cx(true, |cx, rt| {
        let indices: [u64; 14] = [
            0,
            1,
            2,
            3,
            5,
            70,
            4_294_967_294,
            4_294_967_295,
            4_294_967_296,
            9_007_199_254_740_990,
            9_007_199_254_740_991,
            9_007_199_254_740_992,
            9_007_199_254_740_993,
            u64::MAX,
        ];
        let objects: Local<'_, JsObject> = cx.new_array().into();
        let mut n = 0;
        // An array with holes, and one past the array-index range.
        let a = number_array(rt, 3, 6);
        cx.delete_index(a, 1, true).unwrap();
        cx.set(a, "4294967295", Local::int32(-1), true).unwrap();
        push(cx, objects, &mut n, a);
        // A String wrapper.
        let s = cx.new_string("wxyz").unwrap();
        if let Ok(w) = cx.to_object(s) {
            push(cx, objects, &mut n, w);
        } else {
            rt.take_pending();
        }
        // A dictionary object: index keys, an accessor at 3, a non-canonical "05".
        let d = cx.new_object();
        for (k, v) in [("0", 10), ("2", 12), ("05", 15), ("9007199254740990", 99)] {
            cx.set(d, k, Local::int32(v), true).unwrap();
        }
        let getter = host_fn(rt, return_this, "getter");
        let desc = PropertyDescriptor {
            get: Some(getter),
            enumerable: Some(true),
            configurable: Some(true),
            ..PropertyDescriptor::default()
        };
        cx.define_property_or_throw(d, "3", desc).unwrap();
        push(cx, objects, &mut n, d);
        // A fast object with an integer key that is not an array index.
        let f = cx.new_object();
        cx.set(f, "a", Local::int32(1), true).unwrap();
        cx.set(f, "4294967296", Local::int32(2), true).unwrap();
        push(cx, objects, &mut n, f);
        // More keys than the scan reads: the key path.
        let big = cx.new_object();
        for i in 0..100u64 {
            cx.set_index(big, i * 3, Local::number(i as f64), true)
                .unwrap();
            let k = format!("k{i}");
            cx.set(big, k.as_str(), Local::int32(0), true).unwrap();
        }
        push(cx, objects, &mut n, big);
        // An object whose prototype has index keys (`proto_index_keys` on).
        let proto = cx.new_object();
        cx.set(proto, "1", Local::int32(21), true).unwrap();
        cx.set(proto, "4294967296", Local::int32(22), true).unwrap();
        let child = cx.new_object_with_proto(proto);
        cx.set(child, "0", Local::int32(20), true).unwrap();
        push(cx, objects, &mut n, child);
        let child_array = number_array(rt, 1, 4);
        cx.set_prototype_of(child_array, proto).unwrap();
        push(cx, objects, &mut n, child_array);

        assert_eq!(n, 7, "every object kind is in the list");
        for j in 0..n {
            let o = cx.get_index(objects, j).unwrap().as_object().unwrap();
            for &i in &indices {
                let text = key_text(i);
                let key = cx.key(&text);
                let has = cx.has_property(o, key).unwrap();
                assert_eq!(cx.has_index(o, i).unwrap(), has, "object {j}, index {i}");
                let want = cx.get(o, key).unwrap();
                let got = cx.get_index(o, i).unwrap();
                assert!(
                    cx.same_value(got, want),
                    "object {j}, index {i}: {} vs {}",
                    cx.to_rust_string(got).unwrap(),
                    cx.to_rust_string(want).unwrap()
                );
            }
        }
    });
}

/// Appends `o` to the array `objects` at index `*n`.
fn push<'s>(cx: &mut Cx<'s>, objects: Local<'s, JsObject>, n: &mut u64, o: Local<'s, JsObject>) {
    cx.set_index(objects, *n, o, true).unwrap();
    *n += 1;
}

/// `o[k] = text` (a new string).
fn set_text<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>, k: &str, text: &str) {
    let s = cx.new_string(text).unwrap();
    cx.set(o, k, s, true).unwrap();
}

/// `getter`: returns its this value.
fn return_this<'s>(
    _cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(this)
}

/// A getter on a prototype's index runs with the receiver as this; an index on a prototype
/// shows through an array's hole; a failed `set_index` is false or a TypeError.
#[test]
fn index_ops_walk_the_prototype_chain() {
    with_cx(false, |cx, rt| {
        let a = number_array(rt, 1, 3);
        let proto = cx.new_object();
        let getter = host_fn(rt, return_this, "getter");
        let desc = PropertyDescriptor {
            get: Some(getter),
            configurable: Some(true),
            ..PropertyDescriptor::default()
        };
        cx.define_property_or_throw(proto, "1", desc).unwrap();
        cx.set(proto, "2", Local::int32(9), true).unwrap();
        cx.set_prototype_of(a, proto).unwrap();
        assert!(cx.has_index(a, 1).unwrap() && cx.has_index(a, 2).unwrap());
        assert!(cx.get_index(a, 1).unwrap().is_same_bits(&a));
        assert_eq!(cx.get_index(a, 2).unwrap().as_int32(), Some(9));
        // An inherited getter without a setter: the store fails.
        assert!(!cx.set_index(a, 1, Local::int32(5), false).unwrap());
        assert!(cx.set_index(a, 1, Local::int32(5), true).is_err());
        assert_eq!(
            take_error(cx, rt),
            "TypeError: Cannot assign to read only property '1' of object"
        );
        // An inherited data property: the store adds an element to the receiver.
        assert!(cx.set_index(a, 2, Local::int32(6), true).unwrap());
        let stored = object::array_get(a.bits(), 2).map(crate::runtime::val);
        assert_eq!(stored.and_then(|v| v.as_int32()), Some(6));
        assert_eq!(cx.get_index(proto, 2).unwrap().as_int32(), Some(9));
    });
}

/// `set_index` appends to a dense array without a key; a non-extensible array refuses a new
/// element. `delete_index` makes a hole, gives true for a missing index without a key, and
/// false or a TypeError for a non-configurable property.
#[test]
fn set_and_delete_index() {
    with_cx(false, |cx, rt| {
        let a = number_array(rt, 0, 0);
        let before = atom_count(rt);
        for i in 0..1000u64 {
            assert!(cx.set_index(a, i, Local::number(i as f64), true).unwrap());
        }
        assert_eq!(object::array_len(a.bits()), 1000);
        assert!(cx.delete_index(a, 500, true).unwrap());
        assert!(!cx.has_index(a, 500).unwrap());
        assert!(cx.delete_index(a, 5000, true).unwrap());
        let plain = cx.new_object();
        assert!(cx.delete_index(plain, 123_456, true).unwrap());
        assert_eq!(
            atom_count(rt),
            before,
            "set_index or delete_index made atoms"
        );

        cx.prevent_extensions(a).unwrap();
        assert!(cx.set_index(a, 1, Local::int32(-1), true).unwrap());
        assert!(!cx.set_index(a, 2000, Local::int32(-1), false).unwrap());
        assert!(cx.set_index(a, 2000, Local::int32(-1), true).is_err());
        assert_eq!(
            take_error(cx, rt),
            "TypeError: Cannot assign to read only property '2000' of object"
        );

        let o = cx.new_object();
        let desc = PropertyDescriptor::data(Local::int32(1), true, true, false);
        cx.define_property_or_throw(o, "3", desc).unwrap();
        assert!(!cx.delete_index(o, 3, false).unwrap());
        assert!(cx.delete_index(o, 3, true).is_err());
        assert_eq!(
            take_error(cx, rt),
            "TypeError: Cannot delete property '3' of object"
        );
        assert!(cx.has_index(o, 3).unwrap());
    });
}

/// `set_index` and `get_index` on a TypedArray view (§10.4.5.4, §10.4.5.5 with the view as the
/// receiver) make no atom: the TypedArray constructors, `from` and `of` fill a new view with
/// them, one call per element (TA-3 fixer r1: before, each index past 9 made its key, one
/// allocation per element). The values are the element type's (ToUint8, ToFloat32); an index
/// past the length reads undefined and stores nothing; a detached view reads undefined.
#[test]
fn index_ops_on_a_view_make_no_atom() {
    with_cx(false, |cx, rt| {
        const N: u64 = 10_000;
        let null = Local::null();
        let buf = cx.allocate_array_buffer(null, N * 4, None).unwrap();
        let u8v = cx.new_typed_array(null, 1, buf, 0, None).unwrap();
        let f32v = cx.new_typed_array(null, 10, buf, 0, Some(N)).unwrap();
        let before = atom_count(rt);
        for i in 0..N {
            assert!(
                cx.set_index(f32v, i, Local::number(i as f64 + 0.1), true)
                    .unwrap()
            );
        }
        for i in 0..N {
            let v = cx.get_index(f32v, i).unwrap().as_number().unwrap();
            assert_eq!(v, f64::from((i as f64 + 0.1) as f32), "{i}");
        }
        for i in 0..N {
            assert!(
                cx.set_index(u8v, i, Local::number(i as f64 + 256.5), true)
                    .unwrap()
            );
        }
        for i in 0..N {
            let v = cx.get_index(u8v, i).unwrap().as_number().unwrap();
            assert_eq!(v, (i % 256) as f64, "{i}");
        }
        // Past the length: undefined, and a store is true with nothing stored.
        for i in 4 * N..5 * N {
            assert!(cx.get_index(u8v, i).unwrap().is_undefined());
            assert!(cx.set_index(u8v, i, Local::int32(1), true).unwrap());
        }
        assert!(
            cx.get_index(u8v, 9_007_199_254_740_991)
                .unwrap()
                .is_undefined()
        );
        cx.detach_array_buffer(buf, Local::undefined()).unwrap();
        for i in 0..N {
            assert!(cx.get_index(u8v, i).unwrap().is_undefined());
            assert!(cx.set_index(u8v, i, Local::int32(1), true).unwrap());
        }
        assert_eq!(atom_count(rt), before, "index access on a view made atoms");
    });
}

/// Values stored and read by index survive a collection before every allocation.
#[test]
fn index_ops_under_gc_stress() {
    with_cx(true, |cx, _| {
        let a = cx.new_array();
        let o = cx.new_object();
        for i in 0..40u64 {
            let s = cx.new_string(&format!("v{i}")).unwrap();
            cx.set_index(a, i, s, true).unwrap();
            let s = cx.new_string(&format!("w{i}")).unwrap();
            cx.set_index(o, i * 7, s, true).unwrap();
        }
        cx.collect_garbage();
        for i in 0..40u64 {
            let v = cx.get_index(a, i).unwrap();
            assert_eq!(cx.to_rust_string(v).unwrap(), format!("v{i}"));
            let w = cx.get_index(o, i * 7).unwrap();
            assert_eq!(cx.to_rust_string(w).unwrap(), format!("w{i}"));
        }
    });
}

// ---- the iterator protocol (ABI-3) ----------------------------------------------------------

/// `next()` of the test iterators: `{value: this.n, done: this.n >= this.limit}`, then
/// `this.n += 1`; `this.mode` "bad" returns 1, "throw" throws.
fn test_next<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let it = this.as_object().unwrap();
    let calls = cx.get(it, "calls")?;
    let calls = cx.to_number(calls)?;
    cx.set(it, "calls", Local::number(calls + 1.0), true)?;
    let mode = cx.get(it, "mode")?;
    match cx.to_rust_string(mode)?.as_str() {
        "bad" => return Ok(Local::int32(1)),
        "throw" => return Err(cx.throw_range_error("next threw")),
        _ => {}
    }
    let n = cx.get(it, "n")?;
    let n = cx.to_number(n)?;
    let limit = cx.get(it, "limit")?;
    let limit = cx.to_number(limit)?;
    cx.set(it, "n", Local::number(n + 1.0), true)?;
    let r = cx.new_object();
    cx.create_data_property_or_throw(r, "value", Local::number(n))?;
    cx.create_data_property_or_throw(r, "done", Local::boolean(n >= limit))?;
    Ok(r.value())
}

/// `return()` of the test iterators: counts calls in `this.closed`; `this.ret` "bad" returns
/// 1, "throw" throws, else `{}`.
fn test_return<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let it = this.as_object().unwrap();
    let closed = cx.get(it, "closed")?;
    let closed = cx.to_number(closed)?;
    cx.set(it, "closed", Local::number(closed + 1.0), true)?;
    let mode = cx.get(it, "ret")?;
    match cx.to_rust_string(mode)?.as_str() {
        "bad" => Ok(Local::int32(1)),
        "throw" => Err(cx.throw_type_error("return threw")),
        _ => Ok(cx.new_object().value()),
    }
}

/// An iterable whose `@@iterator` returns itself (`return_this`), with `test_next`, the
/// `return` method `ret_method` (if any) and the counters at 0.
fn test_iterable<'s>(
    cx: &mut Cx<'s>,
    rt: &Runtime,
    limit: i32,
    ret_method: Option<Local<'s>>,
) -> Local<'s, JsObject> {
    let it = cx.new_object();
    let sym = crate::symbol::well_known(rt, crate::symbol::WellKnownSymbol::Iterator);
    let key: Local<'s, crate::JsSymbol> = Local::from_bits(sym);
    let me = host_fn(rt, return_this, "[Symbol.iterator]");
    cx.set(it, key, me, true).unwrap();
    let next = host_fn(rt, test_next, "next");
    cx.set(it, "next", next, true).unwrap();
    if let Some(r) = ret_method {
        cx.set(it, "return", r, true).unwrap();
    }
    for (k, v) in [("n", 0), ("limit", limit), ("calls", 0), ("closed", 0)] {
        cx.set(it, k, Local::int32(v), true).unwrap();
    }
    it
}

fn int_prop<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>, k: &str) -> i32 {
    cx.get(o, k).unwrap().as_int32().unwrap()
}

#[test]
fn get_iterator_steps_an_array_and_a_custom_iterator() {
    with_cx(true, |cx, rt| {
        let mut vals = [Local::undefined(); 3];
        for (i, v) in vals.iter_mut().enumerate() {
            *v = cx.new_string(&format!("s{i}")).unwrap().value();
        }
        let a = cx.create_array_from_list(&vals).unwrap();
        let mut rec = cx.get_iterator(a).unwrap();
        let mut seen = Vec::new();
        while let Some(v) = cx.iterator_step_value(&mut rec).unwrap() {
            seen.push(cx.to_rust_string(v).unwrap());
        }
        assert_eq!(seen, ["s0", "s1", "s2"]);
        assert!(rec.is_done());
        assert!(cx.iterator_step_value(&mut rec).unwrap().is_none());

        let it = test_iterable(cx, rt, 4, None);
        let mut rec = cx.get_iterator(it).unwrap();
        assert!(rec.iterator().is_same_bits(&it));
        assert!(rec.next_method().is_callable());
        let mut n = 0;
        while let Some(v) = cx.iterator_step_value(&mut rec).unwrap() {
            assert_eq!(v.as_number(), Some(f64::from(n)));
            n += 1;
        }
        assert_eq!(n, 4);
        // A done record makes no more calls.
        assert!(cx.iterator_step_value(&mut rec).unwrap().is_none());
        assert_eq!(int_prop(cx, it, "calls"), 5);
    });
}

#[test]
fn get_iterator_errors() {
    with_cx(false, |cx, rt| {
        assert!(cx.get_iterator(Local::undefined()).is_err());
        assert_eq!(take_error(cx, rt), "TypeError: undefined is not iterable");
        let o = cx.new_object();
        assert!(cx.get_iterator(o).is_err());
        assert_eq!(take_error(cx, rt), "TypeError: object is not iterable");
        assert!(cx.get_iterator(Local::int32(5)).is_err());
        assert_eq!(take_error(cx, rt), "TypeError: 5 is not iterable");
        // @@iterator returns a primitive.
        let f = host_fn(rt, return_this, "f");
        assert!(cx.get_iterator_from_method(Local::int32(1), f).is_err());
        assert_eq!(
            take_error(cx, rt),
            "TypeError: Result of the Symbol.iterator method is not an object"
        );
    });
}

/// IteratorStepValue sets `[[Done]]` when `next` throws or gives a non-object.
#[test]
fn a_throwing_step_marks_the_record_done() {
    with_cx(false, |cx, rt| {
        let it = test_iterable(cx, rt, 10, None);
        set_text(cx, it, "mode", "bad");
        let mut rec = cx.get_iterator(it).unwrap();
        assert!(cx.iterator_step_value(&mut rec).is_err());
        assert_eq!(
            take_error(cx, rt),
            "TypeError: Iterator result 1 is not an object"
        );
        assert!(rec.is_done());
        assert!(cx.iterator_step_value(&mut rec).unwrap().is_none());
        assert_eq!(int_prop(cx, it, "calls"), 1);

        let it = test_iterable(cx, rt, 10, None);
        set_text(cx, it, "mode", "throw");
        let mut rec = cx.get_iterator(it).unwrap();
        assert!(cx.iterator_step_value(&mut rec).is_err());
        assert_eq!(take_error(cx, rt), "RangeError: next threw");
        assert!(rec.is_done());
    });
}

/// IteratorClose with a normal completion: `return` runs once with the iterator as this; its
/// throw or a non-object result replaces the completion; no `return` leaves it.
#[test]
fn iterator_close_with_a_normal_completion() {
    with_cx(true, |cx, rt| {
        let ret = host_fn(rt, test_return, "return");
        let it = test_iterable(cx, rt, 10, Some(ret));
        let rec = cx.get_iterator(it).unwrap();
        assert_eq!(cx.iterator_close(&rec, Ok(7)).unwrap(), 7);
        assert_eq!(int_prop(cx, it, "closed"), 1);

        set_text(cx, it, "ret", "bad");
        assert!(cx.iterator_close(&rec, Ok(7)).is_err());
        assert_eq!(
            take_error(cx, rt),
            "TypeError: Iterator result 1 is not an object"
        );
        set_text(cx, it, "ret", "throw");
        assert!(cx.iterator_close(&rec, Ok(7)).is_err());
        assert_eq!(take_error(cx, rt), "TypeError: return threw");
        assert_eq!(int_prop(cx, it, "closed"), 3);

        // No `return`: nothing runs.
        let plain = test_iterable(cx, rt, 10, None);
        let rec = cx.get_iterator(plain).unwrap();
        assert_eq!(cx.iterator_close(&rec, Ok(1)).unwrap(), 1);
        cx.set(plain, "return", Local::null(), true).unwrap();
        assert_eq!(cx.iterator_close(&rec, Ok(2)).unwrap(), 2);
        // A `return` that is not callable: TypeError.
        cx.set(plain, "return", Local::int32(5), true).unwrap();
        assert!(cx.iterator_close(&rec, Ok(3)).is_err());
        assert_eq!(take_error(cx, rt), "TypeError: 5 is not a function");
    });
}

/// IteratorClose with a throw completion: `return` runs without a pending exception, and the
/// first exception is the result whatever `return` does.
#[test]
fn iterator_close_with_a_throw_completion_keeps_the_exception() {
    with_cx(true, |cx, rt| {
        let ret = host_fn(rt, test_return, "return");
        let it = test_iterable(cx, rt, 10, Some(ret));
        let rec = cx.get_iterator(it).unwrap();
        for mode in ["ok", "bad", "throw"] {
            set_text(cx, it, "ret", mode);
            let first = cx.throw_range_error("first");
            let r: JsResult<()> = cx.iterator_close(&rec, Err(first));
            assert!(r.is_err());
            assert_eq!(take_error(cx, rt), "RangeError: first", "{mode}");
        }
        assert_eq!(int_prop(cx, it, "closed"), 3);
        // A `return` that is not callable does not replace it either.
        cx.set(it, "return", Local::int32(5), true).unwrap();
        let first = cx.throw_range_error("first");
        let r: JsResult<()> = cx.iterator_close(&rec, Err(first));
        assert!(r.is_err());
        assert_eq!(take_error(cx, rt), "RangeError: first");
    });
}

// ---- the dense-Array fast paths (ARRAY-DENSE-FAST, `abi/dense.rs`) ---------------------------

/// The elements of the Array `a` as read from its store ("_" for a hole), then its length and
/// its elements kind: "1,_,3 len 3 kind 5".
fn store_text(cx: &mut Cx<'_>, a: Local<'_, JsObject>) -> String {
    let len = object::array_len(a.bits());
    let mut parts = Vec::new();
    for i in 0..len.min(64) {
        parts.push(match object::array_get(a.bits(), i) {
            None => "_".to_string(),
            Some(v) => {
                let v: Local<'_> = Local::from_bits(v);
                match v.as_number() {
                    Some(d) if d == 0.0 && d.is_sign_negative() => "-0".to_string(),
                    _ if v.as_object().is_some() => "obj".to_string(),
                    _ => cx.to_rust_string(v).unwrap(),
                }
            }
        });
    }
    let kind = crate::elements::kind_of(a.bits());
    format!("{} len {len} kind {kind}", parts.join(","))
}

/// An Array of the Values `vs` (`object::array_set` from index 0: a packed kind).
fn array_of<'s>(rt: &Runtime, vs: &[Local<'s>]) -> Local<'s, JsObject> {
    let a = object::new_array(rt, 0);
    for (i, v) in vs.iter().enumerate() {
        assert!(object::array_set(rt, a, i as u32, v.bits()));
    }
    Local::from_bits(a)
}

/// `dense_shift` gives the result of the spec steps on each dense form (INT32, DOUBLE,
/// ELEMENTS, a holey kind with no hole), down to `length` 0 and once more; the kind does not
/// change and the store passes `elements::check`. Under GC stress, so the heap verifier reads
/// each moved Value after the barriered stores.
#[test]
fn dense_shift_moves_the_elements_of_each_dense_form() {
    with_cx(true, |cx, rt| {
        let check = |a: Local<'_, JsObject>| crate::elements::check(a.bits()).unwrap();
        // PACKED_INT32, shifted to empty and once more.
        let a = number_array(rt, 4, 4);
        assert_eq!(store_text(cx, a), "0,1,2,3 len 4 kind 0");
        for want in 0..4 {
            let first = cx.dense_shift(a).expect("the fast path");
            assert_eq!(first.as_int32(), Some(want));
            check(a);
        }
        assert_eq!(store_text(cx, a), " len 0 kind 0");
        assert!(cx.dense_shift(a).expect("length 0").is_undefined());
        assert_eq!(store_text(cx, a), " len 0 kind 0");
        // PACKED_DOUBLE: -0 and NaN keep their values.
        let d = array_of(
            rt,
            &[
                Local::number(1.5),
                Local::number(-0.0),
                Local::number(f64::NAN),
                Local::number(2.5),
            ],
        );
        assert_eq!(store_text(cx, d), "1.5,-0,NaN,2.5 len 4 kind 2");
        assert_eq!(cx.dense_shift(d).unwrap().as_number(), Some(1.5));
        assert_eq!(store_text(cx, d), "-0,NaN,2.5 len 3 kind 2");
        let z = cx.dense_shift(d).unwrap().as_number().unwrap();
        assert!(z == 0.0 && z.is_sign_negative());
        check(d);
        // PACKED_ELEMENTS: strings and an object move with the barrier.
        let s0 = cx.new_string("s0").unwrap().value();
        let o = cx.new_object().value();
        let s2 = cx.new_string("s2").unwrap().value();
        let e = array_of(rt, &[s0, o, s2]);
        let first = cx.dense_shift(e).unwrap();
        assert_eq!(first.bits(), s0.bits());
        assert_eq!(object::array_get(e.bits(), 0), Some(o.bits()));
        cx.collect_garbage();
        assert_eq!(store_text(cx, e), "obj,s2 len 2 kind 4");
        check(e);
        // A holey kind with no hole below `length` (as `new Array(n)` then filled, or `slice`).
        let h = number_array(rt, 0, 3);
        for i in 0..3u64 {
            cx.set_index(h, i, Local::number(i as f64 + 10.0), true)
                .unwrap();
        }
        assert_eq!(store_text(cx, h), "10,11,12 len 3 kind 1");
        assert_eq!(cx.dense_shift(h).unwrap().as_int32(), Some(10));
        assert_eq!(store_text(cx, h), "11,12 len 2 kind 1");
        check(h);
        // A 52-element deck shifted to the end.
        let deck = number_array(rt, 52, 52);
        let mut sum = 0;
        while object::array_len(deck.bits()) > 0 {
            sum += cx.dense_shift(deck).unwrap().as_int32().unwrap();
        }
        assert_eq!(sum, 51 * 52 / 2);
        check(deck);
    });
}

/// `dense_shift` declines (`None`, nothing changed) for each failed guard: a hole, a `length`
/// past the elements, not extensible, sealed, frozen, a read-only `length`, DICTIONARY
/// elements, a prototype, an object that is not an Array (a plain object, a proxy of an
/// Array), and the human fast paths off.
#[test]
fn dense_shift_declines_each_failed_guard() {
    with_cx(false, |cx, rt| {
        // The objects live in a JS array (H20 R2: no Local in a Rust heap container).
        let objects: Local<'_, JsObject> = cx.new_array().into();
        let mut names: Vec<&str> = Vec::new();
        let mut n = 0;
        let hole = number_array(rt, 3, 3);
        cx.delete_index(hole, 1, true).unwrap();
        push(cx, objects, &mut n, hole);
        names.push("a hole");
        let short = number_array(rt, 2, 3);
        push(cx, objects, &mut n, short);
        names.push("length past the elements");
        let ne = number_array(rt, 3, 3);
        cx.prevent_extensions(ne).unwrap();
        push(cx, objects, &mut n, ne);
        names.push("not extensible");
        for frozen in [false, true] {
            let lv = number_array(rt, 3, 3);
            cx.prevent_extensions(lv).unwrap();
            assert!(cx.set_elements_integrity(lv, frozen));
            push(cx, objects, &mut n, lv);
            names.push(if frozen { "frozen" } else { "sealed" });
        }
        let ro = number_array(rt, 3, 3);
        let desc = PropertyDescriptor {
            writable: Some(false),
            ..PropertyDescriptor::default()
        };
        cx.define_property_or_throw(ro, "length", desc).unwrap();
        push(cx, objects, &mut n, ro);
        names.push("read-only length");
        let dict = number_array(rt, 3, 3);
        cx.set_index(dict, 100_000, Local::int32(7), true).unwrap();
        cx.delete_index(dict, 100_000, true).unwrap();
        cx.set(dict, "length", Local::int32(3), true).unwrap();
        assert_eq!(
            crate::elements::kind_of(dict.bits()),
            crate::elements::kind::DICTIONARY
        );
        push(cx, objects, &mut n, dict);
        names.push("DICTIONARY");
        let proto = number_array(rt, 3, 3);
        let child = cx.new_object_with_proto(proto);
        push(cx, objects, &mut n, proto);
        names.push("a prototype");
        let plain = cx.new_object();
        cx.set_index(plain, 0, Local::int32(1), true).unwrap();
        cx.set(plain, "length", Local::int32(1), true).unwrap();
        push(cx, objects, &mut n, plain);
        names.push("a plain object");
        let target = number_array(rt, 3, 3);
        let handler = cx.new_object();
        let proxy = cx.proxy_create(target, handler).unwrap();
        push(cx, objects, &mut n, proxy);
        names.push("a proxy of an Array");
        assert_eq!(names.len() as u64, n);
        for (j, name) in names.iter().enumerate() {
            let a = cx
                .get_index(objects, j as u64)
                .unwrap()
                .as_object()
                .unwrap();
            let before = if object::is_array(a.bits()) {
                store_text(cx, a)
            } else {
                String::new()
            };
            assert!(cx.dense_shift(a).is_none(), "{name}");
            if object::is_array(a.bits()) {
                assert_eq!(store_text(cx, a), before, "{name}");
            }
        }
        assert!(cx.get_prototype_of(child).unwrap().is_same_bits(&proto));
        // The guard that takes the fast path, with the human fast paths off.
        let a = number_array(rt, 3, 3);
        cx.set_human_fast_paths(false);
        let off = cx.dense_shift(a);
        cx.set_human_fast_paths(true);
        assert!(off.is_none(), "fast paths off");
        assert_eq!(store_text(cx, a), "0,1,2 len 3 kind 0");
        assert_eq!(cx.dense_shift(a).unwrap().as_int32(), Some(0));
    });
}

/// The loops of `indexOf`, `lastIndexOf` and `includes` answer each present element and stop
/// at a hole, at an index at or past `length`, and at the first index for an object without a
/// dense store or with the human fast paths off. IsStrictlyEqual: +0 = -0, NaN matches
/// nothing; SameValueZero: NaN matches NaN; a string by its text, an object by identity.
#[test]
fn dense_loops_answer_each_element_and_stop_at_a_hole() {
    use crate::DenseFind::{Absent, Found, Stop};
    with_cx(false, |cx, rt| {
        let i = |n: i32| Local::int32(n);
        let a = number_array(rt, 10, 10);
        assert_eq!(cx.dense_index_of(a, i(3), 0, 10), Found(3));
        assert_eq!(cx.dense_index_of(a, Local::number(3.0), 0, 10), Found(3));
        assert_eq!(cx.dense_index_of(a, i(3), 4, 10), Absent);
        assert_eq!(cx.dense_index_of(a, i(3), 0, 3), Absent);
        assert_eq!(cx.dense_includes(a, i(9), 9, 10), Found(9));
        assert_eq!(cx.dense_last_index_of(a, i(3), 9), Found(3));
        assert_eq!(cx.dense_last_index_of(a, i(3), 2), Absent);
        assert_eq!(cx.dense_last_index_of(a, i(0), 0), Found(0));
        // `to` (or `from`) past `length`: a stop at `length` (the Array got shorter).
        assert_eq!(cx.dense_index_of(a, i(-1), 0, 20), Stop(10));
        assert_eq!(cx.dense_last_index_of(a, i(-1), 15), Stop(15));
        assert_eq!(cx.dense_index_of(a, i(-1), 12, 20), Stop(12));
        // A hole.
        cx.delete_index(a, 5, true).unwrap();
        assert_eq!(cx.dense_index_of(a, i(7), 0, 10), Stop(5));
        assert_eq!(cx.dense_index_of(a, i(4), 0, 10), Found(4));
        assert_eq!(cx.dense_includes(a, Local::undefined(), 0, 10), Stop(5));
        assert_eq!(cx.dense_includes(a, i(7), 6, 10), Found(7));
        assert_eq!(cx.dense_last_index_of(a, i(2), 9), Stop(5));
        assert_eq!(cx.dense_last_index_of(a, i(8), 9), Found(8));
        // DOUBLE: +0 and -0, NaN.
        let d = array_of(
            rt,
            &[
                Local::number(f64::NAN),
                Local::number(-0.0),
                Local::number(1.5),
            ],
        );
        assert_eq!(cx.dense_index_of(d, Local::number(f64::NAN), 0, 3), Absent);
        assert_eq!(
            cx.dense_includes(d, Local::number(f64::NAN), 0, 3),
            Found(0)
        );
        assert_eq!(cx.dense_index_of(d, i(0), 0, 3), Found(1));
        assert_eq!(cx.dense_last_index_of(d, Local::number(-0.0), 2), Found(1));
        assert_eq!(cx.dense_index_of(d, Local::number(1.5), 0, 3), Found(2));
        let one_five = cx.new_string("1.5").unwrap();
        assert_eq!(cx.dense_index_of(d, one_five, 0, 3), Absent);
        // ELEMENTS: strings by text, objects by identity, NaN among other Values.
        let s = cx.new_string("abc").unwrap().value();
        let o = cx.new_object().value();
        let e = array_of(
            rt,
            &[
                s,
                o,
                Local::number(f64::NAN),
                Local::null(),
                Local::undefined(),
            ],
        );
        let s_again = cx.new_string("abc").unwrap();
        assert_ne!(s_again.bits(), s.bits(), "two string cells");
        assert_eq!(cx.dense_index_of(e, s_again, 0, 5), Found(0));
        assert_eq!(cx.dense_index_of(e, o, 0, 5), Found(1));
        let other = cx.new_object();
        assert_eq!(cx.dense_includes(e, other, 0, 5), Absent);
        assert_eq!(
            cx.dense_includes(e, Local::number(f64::NAN), 0, 5),
            Found(2)
        );
        assert_eq!(cx.dense_index_of(e, Local::number(f64::NAN), 0, 5), Absent);
        assert_eq!(cx.dense_index_of(e, Local::undefined(), 0, 5), Found(4));
        assert_eq!(cx.dense_last_index_of(e, Local::null(), 4), Found(3));
        // BigInts by value.
        let b1 = cx.bigint_from_i128(1 << 70).unwrap();
        let b2 = cx.bigint_from_i128(1 << 70).unwrap();
        let bs = array_of(rt, &[i(1), b1]);
        assert_eq!(cx.dense_includes(bs, b2, 0, 2), Found(1));
        // A frozen Array: its elements are data properties, so the loops read it.
        let fz = number_array(rt, 3, 3);
        cx.prevent_extensions(fz).unwrap();
        assert!(cx.set_elements_integrity(fz, true));
        assert_eq!(cx.dense_index_of(fz, i(2), 0, 3), Found(2));
        // No dense store: a stop at the first index.
        let plain = cx.new_object();
        cx.set_index(plain, 0, i(1), true).unwrap();
        assert_eq!(cx.dense_index_of(plain, i(1), 0, 1), Stop(0));
        let dict = number_array(rt, 3, 3);
        cx.set_index(dict, 100_000, i(7), true).unwrap();
        assert_eq!(cx.dense_includes(dict, i(1), 1, 3), Stop(1));
        assert_eq!(cx.dense_last_index_of(dict, i(1), 2), Stop(2));
        // The human fast paths off.
        let b = number_array(rt, 3, 3);
        cx.set_human_fast_paths(false);
        let off = (
            cx.dense_index_of(b, i(1), 0, 3),
            cx.dense_includes(b, i(1), 1, 3),
            cx.dense_last_index_of(b, i(1), 2),
        );
        cx.set_human_fast_paths(true);
        assert_eq!(off, (Stop(0), Stop(1), Stop(2)));
    });
}

/// A hole in a DOUBLE store (HOLEY_DOUBLE): the hole is the NaN bit pattern `delems::HOLE`,
/// not a Value, and no fast path reads it as a number. `dense_shift` declines and changes
/// nothing; each loop stops at the hole (so `includes(NaN)` does not match it), and a NaN
/// element after the hole still matches by SameValueZero. Also the hole that the `length` cut
/// of `dense_shift` writes in a DOUBLE store, read again after `length` grows.
#[test]
fn dense_paths_stop_at_a_hole_in_a_double_store() {
    use crate::DenseFind::{Absent, Found, Stop};
    with_cx(false, |cx, rt| {
        let nan = || Local::number(f64::NAN);
        let n = |x: f64| Local::number(x);
        // A hole from a delete.
        let d = array_of(rt, &[n(1.5), n(2.5), n(3.5)]);
        assert_eq!(store_text(cx, d), "1.5,2.5,3.5 len 3 kind 2");
        cx.delete_index(d, 1, true).unwrap();
        assert_eq!(store_text(cx, d), "1.5,_,3.5 len 3 kind 3");
        assert!(cx.dense_shift(d).is_none(), "a hole in a DOUBLE store");
        assert_eq!(store_text(cx, d), "1.5,_,3.5 len 3 kind 3");
        assert_eq!(cx.dense_includes(d, nan(), 0, 3), Stop(1));
        assert_eq!(cx.dense_includes(d, Local::undefined(), 0, 3), Stop(1));
        assert_eq!(cx.dense_index_of(d, nan(), 0, 3), Stop(1));
        assert_eq!(cx.dense_index_of(d, n(3.5), 0, 3), Stop(1));
        assert_eq!(cx.dense_index_of(d, n(1.5), 0, 3), Found(0));
        assert_eq!(cx.dense_last_index_of(d, n(1.5), 2), Stop(1));
        assert_eq!(cx.dense_last_index_of(d, n(3.5), 2), Found(2));
        assert_eq!(cx.dense_includes(d, nan(), 2, 3), Absent);
        // A NaN element after the hole.
        let h = array_of(rt, &[n(1.5), n(2.5), nan()]);
        cx.delete_index(h, 1, true).unwrap();
        assert_eq!(store_text(cx, h), "1.5,_,NaN len 3 kind 3");
        assert_eq!(cx.dense_includes(h, nan(), 0, 3), Stop(1));
        assert_eq!(cx.dense_includes(h, nan(), 2, 3), Found(2));
        assert_eq!(cx.dense_index_of(h, nan(), 2, 3), Absent);
        assert_eq!(cx.dense_last_index_of(h, nan(), 2), Stop(1));
        // The hole that the cut of `dense_shift` writes at the old last index.
        let s = array_of(rt, &[n(1.5), n(2.5), n(3.5)]);
        assert_eq!(cx.dense_shift(s).unwrap().as_number(), Some(1.5));
        assert_eq!(store_text(cx, s), "2.5,3.5 len 2 kind 2");
        cx.set(s, "length", Local::int32(3), true).unwrap();
        assert_eq!(store_text(cx, s), "2.5,3.5,_ len 3 kind 3");
        assert_eq!(cx.dense_includes(s, nan(), 0, 3), Stop(2));
        assert_eq!(cx.dense_includes(s, n(3.5), 0, 3), Found(1));
        assert_eq!(cx.dense_last_index_of(s, n(2.5), 2), Stop(2));
        assert!(cx.dense_shift(s).is_none(), "the hole the cut wrote");
        assert_eq!(store_text(cx, s), "2.5,3.5,_ len 3 kind 3");
    });
}

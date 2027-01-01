//! Index access and the iterator protocol on the builtin ABI (H20 ABI-1, ABI-3): the index
//! ObjectOps make no atom for a dense element or a missing index and agree with the key path;
//! `get_iterator`, `iterator_step_value` and `iterator_close` follow §7.4.

use super::{config, isolate};
use crate::object;
use crate::runtime::Runtime;
use crate::{
    Args, Cx, DenseShift, Dispatch, HostFn, Isolate, JsObject, JsResult, Local, PropertyDescriptor,
};

/// Runs `f` with a builtin-ABI context of a fresh isolate. `stress`: a collection before
/// every allocation, then the heap verifier.
pub(super) fn with_cx<R>(stress: bool, f: impl FnOnce(&mut Cx<'_>, &Runtime) -> R) -> R {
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
pub(super) fn number_array<'s>(rt: &Runtime, len: u32, holes_to: u32) -> Local<'s, JsObject> {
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
            "TypeError: Cannot delete property '3' of #<Object>"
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
        let end = "is not iterable (cannot read property Symbol(Symbol.iterator))";
        assert_eq!(take_error(cx, rt), format!("TypeError: undefined {end}"));
        let o = cx.new_object();
        assert!(cx.get_iterator(o).is_err());
        assert_eq!(take_error(cx, rt), format!("TypeError: object {end}"));
        assert!(cx.get_iterator(Local::int32(5)).is_err());
        assert_eq!(take_error(cx, rt), format!("TypeError: number 5 {end}"));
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

/// `Cx::dense_shift` with no poll that sees a change: the result of `shift` if the fast path
/// took it (`DenseShift::Done`), `None` if a guard failed.
fn shift<'s>(cx: &mut Cx<'s>, a: Local<'s, JsObject>) -> Option<Local<'s>> {
    match cx.dense_shift(a).expect("no termination") {
        None => None,
        Some(DenseShift::Done(first)) => Some(first),
        Some(s @ DenseShift::Stop { .. }) => panic!("a stop with no change at a poll: {s:?}"),
    }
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
            let first = shift(cx, a).expect("the fast path");
            assert_eq!(first.as_int32(), Some(want));
            check(a);
        }
        assert_eq!(store_text(cx, a), " len 0 kind 0");
        assert!(shift(cx, a).expect("length 0").is_undefined());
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
        assert_eq!(shift(cx, d).unwrap().as_number(), Some(1.5));
        assert_eq!(store_text(cx, d), "-0,NaN,2.5 len 3 kind 2");
        let z = shift(cx, d).unwrap().as_number().unwrap();
        assert!(z == 0.0 && z.is_sign_negative());
        check(d);
        // PACKED_ELEMENTS: strings and an object move with the barrier.
        let s0 = cx.new_string("s0").unwrap().value();
        let o = cx.new_object().value();
        let s2 = cx.new_string("s2").unwrap().value();
        let e = array_of(rt, &[s0, o, s2]);
        let first = shift(cx, e).unwrap();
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
        assert_eq!(shift(cx, h).unwrap().as_int32(), Some(10));
        assert_eq!(store_text(cx, h), "11,12 len 2 kind 1");
        check(h);
        // A 52-element deck shifted to the end.
        let deck = number_array(rt, 52, 52);
        let mut sum = 0;
        while object::array_len(deck.bits()) > 0 {
            sum += shift(cx, deck).unwrap().as_int32().unwrap();
        }
        assert_eq!(sum, 51 * 52 / 2);
        check(deck);
    });
}

/// `dense_shift` declines (`None`, nothing changed) for each failed guard: a hole and a `length`
/// past the elements while a prototype has an index key, not extensible, sealed, frozen, a read-only `length`, DICTIONARY
/// elements, a prototype, an object that is not an Array (a plain object, a proxy of an
/// Array), and the human fast paths off.
#[test]
fn dense_shift_declines_each_failed_guard() {
    with_cx(false, |cx, rt| {
        // The objects live in a JS array (H20 R2: no Local in a Rust heap container).
        let objects: Local<'_, JsObject> = cx.new_array().into();
        let mut names: Vec<&str> = Vec::new();
        let mut n = 0;
        let p = cx.new_object();
        cx.set_index(p, 9, Local::int32(-9), true).unwrap();
        let hole = number_array(rt, 3, 3);
        cx.delete_index(hole, 1, true).unwrap();
        assert!(cx.set_prototype_of(hole, p).unwrap());
        push(cx, objects, &mut n, hole);
        names.push("a hole");
        let short = number_array(rt, 2, 3);
        assert!(cx.set_prototype_of(short, p).unwrap());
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
            assert!(shift(cx, a).is_none(), "{name}");
            if object::is_array(a.bits()) {
                assert_eq!(store_text(cx, a), before, "{name}");
            }
        }
        assert!(cx.get_prototype_of(child).unwrap().is_same_bits(&proto));
        // The guard that takes the fast path, with the human fast paths off.
        let a = number_array(rt, 3, 3);
        cx.set_human_fast_paths(false);
        let off = shift(cx, a);
        cx.set_human_fast_paths(true);
        assert!(off.is_none(), "fast paths off");
        assert_eq!(store_text(cx, a), "0,1,2 len 3 kind 0");
        assert_eq!(shift(cx, a).unwrap().as_int32(), Some(0));
    });
}

/// `shift` with a hole and no index key on a prototype: the hole moves as a hole, and one at index 0 is
/// undefined; on a short Array, whose elements move, and on a long one, whose start does. A hole past the
/// end of the store is left to the steps of the spec.
#[test]
fn dense_shift_moves_a_hole_as_a_hole() {
    with_cx(false, |cx, rt| {
        for n in [5, 300, 2_000] {
            let a = number_array(rt, n, n);
            for i in [0, 2] {
                cx.delete_index(a, i, true).unwrap();
            }
            assert!(shift(cx, a).expect("the fast path").is_undefined());
            assert_eq!(shift(cx, a).unwrap().as_int32(), Some(1));
            assert_eq!(object::array_get(a.bits(), 0), None);
            assert_eq!(object::array_len(a.bits()), n - 2);
            assert!(shift(cx, a).unwrap().is_undefined());
            for i in 0..n - 3 {
                let v = object::array_get(a.bits(), i).map(crate::runtime::val);
                assert_eq!(v.and_then(|v| v.as_int32()), Some(i as i32 + 3), "{n}");
            }
            crate::elements::check(a.bits()).unwrap();
        }
        // `length` past the store, also by 1 with no store at all: the last index has no place to clear.
        for len in [1, 2, 50] {
            let sparse = number_array(rt, 0, len);
            assert!(shift(cx, sparse).is_none(), "{len}");
            assert!(cx.dense_shift_run(sparse).is_none(), "{len}");
            assert_eq!(object::array_len(sparse.bits()), len);
        }
    });
}

/// Gives %Array.prototype% an index key: from now on a hole of an Array may have a value there.
fn put_index_key_above(cx: &mut Cx<'_>, rt: &Runtime) {
    let p: Local<'_, JsObject> = Local::from_bits(rt.root(crate::runtime::Root::ArrayPrototype));
    cx.set_index(p, 99, Local::int32(-99), true).unwrap();
}

/// The loops of `indexOf`, `lastIndexOf` and `includes` answer each present element and stop
/// (with an index key on a prototype) at a hole and at an index at or past `length`, and at the
/// first index for an object without a dense store or with the human fast paths off. IsStrictlyEqual: +0 = -0, NaN matches
/// nothing; SameValueZero: NaN matches NaN; a string by its text, an object by identity.
#[test]
fn dense_loops_answer_each_element_and_stop_at_a_hole() {
    use crate::DenseFind::{Absent, Found, Stop};
    with_cx(false, |cx, rt| {
        put_index_key_above(cx, rt);
        let i = |n: i32| Local::int32(n);
        let a = number_array(rt, 10, 10);
        assert_eq!(cx.dense_index_of(a, i(3), 0, 10).unwrap(), Found(3));
        assert_eq!(
            cx.dense_index_of(a, Local::number(3.0), 0, 10).unwrap(),
            Found(3)
        );
        assert_eq!(cx.dense_index_of(a, i(3), 4, 10).unwrap(), Absent);
        assert_eq!(cx.dense_index_of(a, i(3), 0, 3).unwrap(), Absent);
        assert_eq!(cx.dense_includes(a, i(9), 9, 10).unwrap(), Found(9));
        assert_eq!(cx.dense_last_index_of(a, i(3), 9).unwrap(), Found(3));
        assert_eq!(cx.dense_last_index_of(a, i(3), 2).unwrap(), Absent);
        assert_eq!(cx.dense_last_index_of(a, i(0), 0).unwrap(), Found(0));
        // `to` (or `from`) past `length`: a stop at `length` (the Array got shorter).
        assert_eq!(cx.dense_index_of(a, i(-1), 0, 20).unwrap(), Stop(10));
        assert_eq!(cx.dense_last_index_of(a, i(-1), 15).unwrap(), Stop(15));
        assert_eq!(cx.dense_index_of(a, i(-1), 12, 20).unwrap(), Stop(12));
        // A hole.
        cx.delete_index(a, 5, true).unwrap();
        assert_eq!(cx.dense_index_of(a, i(7), 0, 10).unwrap(), Stop(5));
        assert_eq!(cx.dense_index_of(a, i(4), 0, 10).unwrap(), Found(4));
        assert_eq!(
            cx.dense_includes(a, Local::undefined(), 0, 10).unwrap(),
            Stop(5)
        );
        assert_eq!(cx.dense_includes(a, i(7), 6, 10).unwrap(), Found(7));
        assert_eq!(cx.dense_last_index_of(a, i(2), 9).unwrap(), Stop(5));
        assert_eq!(cx.dense_last_index_of(a, i(8), 9).unwrap(), Found(8));
        // DOUBLE: +0 and -0, NaN.
        let d = array_of(
            rt,
            &[
                Local::number(f64::NAN),
                Local::number(-0.0),
                Local::number(1.5),
            ],
        );
        assert_eq!(
            cx.dense_index_of(d, Local::number(f64::NAN), 0, 3).unwrap(),
            Absent
        );
        assert_eq!(
            cx.dense_includes(d, Local::number(f64::NAN), 0, 3).unwrap(),
            Found(0)
        );
        assert_eq!(cx.dense_index_of(d, i(0), 0, 3).unwrap(), Found(1));
        assert_eq!(
            cx.dense_last_index_of(d, Local::number(-0.0), 2).unwrap(),
            Found(1)
        );
        assert_eq!(
            cx.dense_index_of(d, Local::number(1.5), 0, 3).unwrap(),
            Found(2)
        );
        let one_five = cx.new_string("1.5").unwrap();
        assert_eq!(cx.dense_index_of(d, one_five, 0, 3).unwrap(), Absent);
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
        assert_eq!(cx.dense_index_of(e, s_again, 0, 5).unwrap(), Found(0));
        assert_eq!(cx.dense_index_of(e, o, 0, 5).unwrap(), Found(1));
        let other = cx.new_object();
        assert_eq!(cx.dense_includes(e, other, 0, 5).unwrap(), Absent);
        assert_eq!(
            cx.dense_includes(e, Local::number(f64::NAN), 0, 5).unwrap(),
            Found(2)
        );
        assert_eq!(
            cx.dense_index_of(e, Local::number(f64::NAN), 0, 5).unwrap(),
            Absent
        );
        assert_eq!(
            cx.dense_index_of(e, Local::undefined(), 0, 5).unwrap(),
            Found(4)
        );
        assert_eq!(
            cx.dense_last_index_of(e, Local::null(), 4).unwrap(),
            Found(3)
        );
        // BigInts by value.
        let b1 = cx.bigint_from_i128(1 << 70).unwrap();
        let b2 = cx.bigint_from_i128(1 << 70).unwrap();
        let bs = array_of(rt, &[i(1), b1]);
        assert_eq!(cx.dense_includes(bs, b2, 0, 2).unwrap(), Found(1));
        // A frozen Array: its elements are data properties, so the loops read it.
        let fz = number_array(rt, 3, 3);
        cx.prevent_extensions(fz).unwrap();
        assert!(cx.set_elements_integrity(fz, true));
        assert_eq!(cx.dense_index_of(fz, i(2), 0, 3).unwrap(), Found(2));
        // No dense store: a stop at the first index.
        let plain = cx.new_object();
        cx.set_index(plain, 0, i(1), true).unwrap();
        assert_eq!(cx.dense_index_of(plain, i(1), 0, 1).unwrap(), Stop(0));
        let dict = number_array(rt, 3, 3);
        cx.set_index(dict, 100_000, i(7), true).unwrap();
        assert_eq!(cx.dense_includes(dict, i(1), 1, 3).unwrap(), Stop(1));
        assert_eq!(cx.dense_last_index_of(dict, i(1), 2).unwrap(), Stop(2));
        // The human fast paths off.
        let b = number_array(rt, 3, 3);
        cx.set_human_fast_paths(false);
        let off = (
            cx.dense_index_of(b, i(1), 0, 3).unwrap(),
            cx.dense_includes(b, i(1), 1, 3).unwrap(),
            cx.dense_last_index_of(b, i(1), 2).unwrap(),
        );
        cx.set_human_fast_paths(true);
        assert_eq!(off, (Stop(0), Stop(1), Stop(2)));
    });
}

/// A hole in a DOUBLE store (HOLEY_DOUBLE): the hole is the NaN bit pattern `delems::HOLE`,
/// not a Value, and no fast path reads it as a number. `dense_shift` declines and changes
/// nothing; each loop stops at the hole (an index key on a prototype; without one,
/// `dense_searches_pass_a_hole_that_no_prototype_has`), and a NaN
/// element after the hole still matches by SameValueZero. Also the hole that the `length` cut
/// of `dense_shift` writes in a DOUBLE store, read again after `length` grows.
#[test]
fn dense_paths_stop_at_a_hole_in_a_double_store() {
    use crate::DenseFind::{Absent, Found, Stop};
    with_cx(false, |cx, rt| {
        put_index_key_above(cx, rt);
        let nan = || Local::number(f64::NAN);
        let n = |x: f64| Local::number(x);
        // A hole from a delete.
        let d = array_of(rt, &[n(1.5), n(2.5), n(3.5)]);
        assert_eq!(store_text(cx, d), "1.5,2.5,3.5 len 3 kind 2");
        cx.delete_index(d, 1, true).unwrap();
        assert_eq!(store_text(cx, d), "1.5,_,3.5 len 3 kind 3");
        assert!(shift(cx, d).is_none(), "a hole in a DOUBLE store");
        assert_eq!(store_text(cx, d), "1.5,_,3.5 len 3 kind 3");
        assert_eq!(cx.dense_includes(d, nan(), 0, 3).unwrap(), Stop(1));
        assert_eq!(
            cx.dense_includes(d, Local::undefined(), 0, 3).unwrap(),
            Stop(1)
        );
        assert_eq!(cx.dense_index_of(d, nan(), 0, 3).unwrap(), Stop(1));
        assert_eq!(cx.dense_index_of(d, n(3.5), 0, 3).unwrap(), Stop(1));
        assert_eq!(cx.dense_index_of(d, n(1.5), 0, 3).unwrap(), Found(0));
        assert_eq!(cx.dense_last_index_of(d, n(1.5), 2).unwrap(), Stop(1));
        assert_eq!(cx.dense_last_index_of(d, n(3.5), 2).unwrap(), Found(2));
        assert_eq!(cx.dense_includes(d, nan(), 2, 3).unwrap(), Absent);
        // A NaN element after the hole.
        let h = array_of(rt, &[n(1.5), n(2.5), nan()]);
        cx.delete_index(h, 1, true).unwrap();
        assert_eq!(store_text(cx, h), "1.5,_,NaN len 3 kind 3");
        assert_eq!(cx.dense_includes(h, nan(), 0, 3).unwrap(), Stop(1));
        assert_eq!(cx.dense_includes(h, nan(), 2, 3).unwrap(), Found(2));
        assert_eq!(cx.dense_index_of(h, nan(), 2, 3).unwrap(), Absent);
        assert_eq!(cx.dense_last_index_of(h, nan(), 2).unwrap(), Stop(1));
        // The hole that the cut of `dense_shift` writes at the old last index.
        let s = array_of(rt, &[n(1.5), n(2.5), n(3.5)]);
        assert_eq!(shift(cx, s).unwrap().as_number(), Some(1.5));
        assert_eq!(store_text(cx, s), "2.5,3.5 len 2 kind 2");
        cx.set(s, "length", Local::int32(3), true).unwrap();
        assert_eq!(store_text(cx, s), "2.5,3.5,_ len 3 kind 3");
        assert_eq!(cx.dense_includes(s, nan(), 0, 3).unwrap(), Stop(2));
        assert_eq!(cx.dense_includes(s, n(3.5), 0, 3).unwrap(), Found(1));
        assert_eq!(cx.dense_last_index_of(s, n(2.5), 2).unwrap(), Stop(2));
        assert!(shift(cx, s).is_none(), "the hole the cut wrote");
        assert_eq!(store_text(cx, s), "2.5,3.5,_ len 3 kind 3");
    });
}

// ---- the dense-Array fast paths and interrupt polls (DL M2-P2-POLL) --------------------------

/// While no prototype of the Array has an index key, a hole and an index at or past `length` have
/// no property: `indexOf` and `lastIndexOf` pass them, and `includes` finds undefined there. The
/// same with an index key on a prototype of another object. An Array whose own prototype has one,
/// or is a proxy, stops the loop.
#[test]
fn dense_searches_pass_a_hole_that_no_prototype_has() {
    use crate::DenseFind::{Absent, Found, Stop};
    with_cx(false, |cx, rt| {
        let holes = [0u64, 3, 4, 5, 11, 19];
        // 20 elements with holes, and `length` 30.
        let int_array = |cx: &mut Cx<'_>| {
            let a = number_array(rt, 20, 30);
            for h in holes {
                cx.delete_index(a, h, true).unwrap();
            }
            a.bits()
        };
        let double_array = |cx: &mut Cx<'_>| {
            let vs: Vec<f64> = (0..20).map(|i| f64::from(i) + 0.5).collect();
            let a = object::new_array(rt, 0);
            for (i, v) in vs.iter().enumerate() {
                object::array_set(rt, a, i as u32, Local::number(*v).bits());
            }
            let a: Local<'_, JsObject> = Local::from_bits(a);
            for h in holes {
                cx.delete_index(a, h, true).unwrap();
            }
            a.bits()
        };
        let undefined = Local::undefined();
        for popped in [false, true] {
            if popped {
                // The key is on a prototype of another object: the test for all prototypes is
                // off, and the one for the prototypes of these Arrays answers.
                let (p, o) = (cx.new_object(), cx.new_object());
                cx.set_index(p, 3, Local::int32(-3), true).unwrap();
                assert!(cx.set_prototype_of(o, p).unwrap());
                assert!(crate::shape::proto_index_keys(rt));
            }
            for (bits, add, len) in [(int_array(cx), 0.0, 30), (double_array(cx), 0.5, 20)] {
                let a: Local<'_, JsObject> = Local::from_bits(bits);
                for v in 0..20u64 {
                    let want = if holes.contains(&v) { Absent } else { Found(v) };
                    let x = Local::number(v as f64 + add);
                    assert_eq!(cx.dense_index_of(a, x, 0, len), Ok(want), "{v}");
                    assert_eq!(cx.dense_last_index_of(a, x, len - 1), Ok(want), "{v}");
                    assert_eq!(cx.dense_includes(a, x, 0, len), Ok(want), "{v}");
                }
                for (from, hole) in [(0, 0), (1, 3), (4, 4), (6, 11), (12, 19)] {
                    let got = cx.dense_includes(a, undefined, from, len);
                    assert_eq!(got, Ok(Found(hole)), "from {from}");
                }
                assert_eq!(cx.dense_includes(a, undefined, 6, 11), Ok(Absent));
                assert_eq!(cx.dense_index_of(a, undefined, 0, len), Ok(Absent));
                assert_eq!(cx.dense_last_index_of(a, undefined, len - 1), Ok(Absent));
                let nan = Local::number(f64::NAN);
                assert_eq!(cx.dense_includes(a, nan, 0, len), Ok(Absent));
                // Past `length` (a `fromIndex` that made the Array shorter).
                assert_eq!(cx.dense_includes(a, undefined, 40, 50), Ok(Found(40)));
                assert_eq!(cx.dense_index_of(a, undefined, 40, 50), Ok(Absent));
                let past = cx.dense_last_index_of(a, Local::number(1.0 + add), 50);
                assert_eq!(past, Ok(Found(1)));
                // An index past 2^32 - 2 is no array index: the test does not cover it.
                let far = u64::from(u32::MAX);
                assert_eq!(cx.dense_index_of(a, undefined, 0, far + 1), Ok(Stop(0)));
                assert_eq!(cx.dense_last_index_of(a, undefined, far), Ok(Stop(far)));
            }
            // No store at all.
            let empty = number_array(rt, 0, 7);
            assert_eq!(cx.dense_index_of(empty, undefined, 0, 7), Ok(Absent));
            assert_eq!(cx.dense_includes(empty, undefined, 2, 7), Ok(Found(2)));
            assert_eq!(cx.dense_last_index_of(empty, undefined, 6), Ok(Absent));
        }
        // The prototype of the Array itself has an index key.
        let a: Local<'_, JsObject> = Local::from_bits(int_array(cx));
        let p = cx.new_object();
        cx.set_index(p, 3, Local::int32(-3), true).unwrap();
        assert!(cx.set_prototype_of(a, p).unwrap());
        assert_eq!(cx.dense_index_of(a, Local::int32(6), 0, 30), Ok(Stop(0)));
        assert_eq!(cx.dense_index_of(a, Local::int32(6), 4, 30), Ok(Stop(4)));
        assert_eq!(cx.dense_index_of(a, Local::int32(6), 6, 30), Ok(Found(6)));
        assert_eq!(cx.dense_includes(a, undefined, 6, 30), Ok(Stop(11)));
        assert_eq!(cx.dense_last_index_of(a, undefined, 29), Ok(Stop(29)));
        assert_eq!(cx.dense_last_index_of(a, undefined, 18), Ok(Stop(11)));
        // No prototype.
        let n: Local<'_, JsObject> = Local::from_bits(int_array(cx));
        assert!(cx.set_prototype_of(n, Local::null()).unwrap());
        assert_eq!(cx.dense_index_of(n, Local::int32(6), 0, 30), Ok(Found(6)));
    });
}

/// The length of the Arrays of the poll tests: more than one interrupt budget (10,000 units,
/// plus a jitter below 128), so a loop that takes one unit per index polls in it.
const POLL_LEN: u32 = 20_000;

/// The budget after `units` calls of `Cx::poll_interrupt` from the budget `b0`: what the spec
/// loops of the four builtins take, one unit per index.
pub(super) fn budget_after_spec_units(cx: &mut Cx<'_>, b0: i64, units: u64) -> i64 {
    cx.inner().budget = b0;
    for _ in 0..units {
        cx.poll_interrupt().expect("no termination");
    }
    cx.inner().budget
}

/// An Array whose `shift` moves each element, in chunks with polls between them, and not its start:
/// `0, 1, .., len - 1` in a holey kind, below a prototype with an index key (99, [`put_index_key_above`]).
fn array_that_moves<'s>(cx: &mut Cx<'s>, rt: &Runtime, len: u32) -> Local<'s, JsObject> {
    put_index_key_above(cx, rt);
    let a = number_array(rt, len, len + 1);
    assert!(object::array_set_length(rt, a.bits(), len));
    a
}

/// The text `store_text` gives for the Array `0, 1, .., 19` after a `shift` that stopped
/// before the move of index 5: elements 1..=4 moved down one index, the rest as they were.
fn shift_stopped_at_5() -> String {
    let v: Vec<String> = (1..=4).chain(4..20).map(|x: u32| x.to_string()).collect();
    format!("{} len 20 kind 0", v.join(","))
}

/// Each dense fast path takes the interrupt budget units of its spec loop: one per index it
/// answers (a stop index takes none: the builtin's spec step for it takes one), from any start
/// budget and across polls. With the jitter off, the budget after the fast path is the budget
/// after that many `poll_interrupt` calls (Codex review of ARRAY-DENSE-FAST: the fast paths
/// took none, so a loop of calls polled once per 10,000 calls, not per 10,000 indices).
#[test]
fn dense_paths_take_one_budget_unit_per_index() {
    use crate::DenseFind::{Absent, Found, Stop};
    with_cx(false, |cx, rt| {
        rt.call_window_jitter.set(crate::profile::JITTER_OFF);
        let n = u64::from(POLL_LEN);
        let i = |x: i32| Local::int32(x);
        let a = number_array(rt, POLL_LEN, POLL_LEN);
        let holey = number_array(rt, POLL_LEN, POLL_LEN);
        cx.delete_index(holey, 12_345, true).unwrap();
        // The same hole, with an index key on the prototype.
        let barred = number_array(rt, POLL_LEN, POLL_LEN);
        cx.delete_index(barred, 12_345, true).unwrap();
        let p = cx.new_object();
        cx.set_index(p, 3, i(-3), true).unwrap();
        assert!(cx.set_prototype_of(barred, p).unwrap());
        let empty = number_array(rt, 7, POLL_LEN);
        // At or below 0 (a call can leave 0), at the poll edge, inside a period, above one.
        for b0 in [-3, 0, 1, 2, 3, 100, 9_999, 10_000, 10_001, 25_000] {
            // (no poll below finds a GC that waits for one: it would set another budget)
            cx.collect_garbage();
            macro_rules! check {
                ($name:expr, $call:expr, $want:expr, $units:expr) => {{
                    let want_budget = budget_after_spec_units(cx, b0, $units);
                    cx.inner().budget = b0;
                    let got = $call;
                    assert_eq!(got, $want, "{} from budget {b0}", $name);
                    let budget = cx.inner().budget;
                    assert_eq!(budget, want_budget, "{} from budget {b0}: units", $name);
                }};
            }
            check!(
                "indexOf, absent",
                cx.dense_index_of(a, i(-1), 0, n),
                Ok(Absent),
                n
            );
            check!(
                "indexOf, found",
                cx.dense_index_of(a, i(15_000), 0, n),
                Ok(Found(15_000)),
                15_001
            );
            check!(
                "indexOf from 5,000",
                cx.dense_index_of(a, i(19_999), 5_000, n),
                Ok(Found(19_999)),
                15_000
            );
            check!(
                "includes, absent",
                cx.dense_includes(a, i(-1), 0, n),
                Ok(Absent),
                n
            );
            check!(
                "includes, found",
                cx.dense_includes(a, i(10_000), 0, n),
                Ok(Found(10_000)),
                10_001
            );
            check!(
                "lastIndexOf, absent",
                cx.dense_last_index_of(a, i(-1), n - 1),
                Ok(Absent),
                n
            );
            check!(
                "lastIndexOf, found",
                cx.dense_last_index_of(a, i(3), n - 1),
                Ok(Found(3)),
                n - 3
            );
            check!(
                "indexOf, a stop at a hole",
                cx.dense_index_of(barred, i(-1), 0, n),
                Ok(Stop(12_345)),
                12_345
            );
            check!(
                "lastIndexOf, a stop at a hole",
                cx.dense_last_index_of(barred, i(-1), n - 1),
                Ok(Stop(12_345)),
                n - 1 - 12_345
            );
            check!(
                "indexOf past a hole",
                cx.dense_index_of(holey, i(-1), 0, n),
                Ok(Absent),
                n
            );
            check!(
                "lastIndexOf past a hole",
                cx.dense_last_index_of(holey, i(3), n - 1),
                Ok(Found(3)),
                n - 3
            );
            check!(
                "includes of undefined, a hole",
                cx.dense_includes(holey, Local::undefined(), 0, n),
                Ok(Found(12_345)),
                12_346
            );
            check!(
                "indexOf past the end of the store",
                cx.dense_index_of(empty, i(-1), 0, n),
                Ok(Absent),
                n
            );
            check!(
                "lastIndexOf from past the end of the store",
                cx.dense_last_index_of(empty, i(-1), n - 1),
                Ok(Absent),
                n
            );
            // shift: one unit per k of step 6 (1..len) if the elements move, none if the start does.
            let start = number_array(rt, POLL_LEN, POLL_LEN);
            let short = number_array(rt, 20, 20);
            let moves = number_array(rt, POLL_LEN, POLL_LEN + 1);
            assert!(object::array_set_length(rt, moves.bits(), POLL_LEN));
            assert!(cx.set_prototype_of(moves, p).unwrap());
            for (s, len, units) in [
                (start, POLL_LEN, 0),
                (short, 20, 19),
                (moves, POLL_LEN, n - 1),
            ] {
                check!(
                    format!("shift, {units} moves"),
                    shift(cx, s).and_then(|f| f.as_int32()),
                    Some(0),
                    units
                );
                assert_eq!(object::array_len(s.bits()), len - 1);
                assert_eq!(cx.get_index(s, 0).unwrap().as_int32(), Some(1));
            }
        }
    });
}

/// A dense fast path over more than one budget polls in its loop, as the spec loop: an
/// interrupt callback requested before it runs in it, and a termination requested before it
/// stops it with `Err` (`terminating` set: no JS can catch it). `shift` stops at the index of
/// the spec loop's poll: from budget 5, the units of k = 1..=4 leave 1, and the unit of k = 5
/// polls before its move, so elements 1..=4 have moved and `length` is the same.
#[test]
fn dense_paths_poll_for_callbacks_and_termination() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    use crate::DenseFind::Absent;
    let mut iso = isolate(config(Dispatch::DEFAULT, false));
    let (h, t) = (iso.interrupt_handle(), iso.terminate_handle());
    let iso: &mut Isolate = &mut iso;
    let mut cx = Cx::new(&mut iso.cx);
    let rt: &Runtime = &iso.rt;
    let n = u64::from(POLL_LEN);
    let m1 = Local::int32(-1);
    let a = number_array(rt, POLL_LEN, POLL_LEN);
    let ran = Arc::new(AtomicUsize::new(0));
    for name in ["indexOf", "includes", "lastIndexOf", "shift"] {
        let r = Arc::clone(&ran);
        h.request(Box::new(move || {
            r.fetch_add(1, SeqCst);
        }));
        cx.inner().budget = crate::interp::BUDGET;
        let before = ran.load(SeqCst);
        match name {
            "indexOf" => assert_eq!(cx.dense_index_of(a, m1, 0, n), Ok(Absent)),
            "includes" => assert_eq!(cx.dense_includes(a, m1, 0, n), Ok(Absent)),
            "lastIndexOf" => assert_eq!(cx.dense_last_index_of(a, m1, n - 1), Ok(Absent)),
            _ => {
                let s = array_that_moves(&mut cx, rt, POLL_LEN);
                assert_eq!(shift(&mut cx, s).and_then(|f| f.as_int32()), Some(0));
            }
        }
        assert_eq!(ran.load(SeqCst), before + 1, "{name}: the callback ran");
    }
    for name in ["indexOf", "includes", "lastIndexOf", "shift"] {
        t.terminate();
        let s = array_that_moves(&mut cx, rt, POLL_LEN);
        cx.inner().budget = crate::interp::BUDGET;
        let r = match name {
            "indexOf" => cx.dense_index_of(a, m1, 0, n).map(|_| ()),
            "includes" => cx.dense_includes(a, m1, 0, n).map(|_| ()),
            "lastIndexOf" => cx.dense_last_index_of(a, m1, n - 1).map(|_| ()),
            _ => cx.dense_shift(s).map(|_| ()),
        };
        assert!(r.is_err(), "{name}: terminated");
        assert!(rt.terminating.replace(false), "{name}: a termination");
        rt.take_pending();
    }
    let s = number_array(rt, 20, 20);
    t.terminate();
    cx.inner().budget = 5;
    assert!(cx.dense_shift(s).is_err());
    assert!(rt.terminating.replace(false));
    rt.take_pending();
    assert_eq!(store_text(&mut cx, s), shift_stopped_at_5());
}

/// After a poll each dense fast path reads the Array again, and stops where it can no longer
/// take it (`DenseFind::Stop`, `DenseShift::Stop`) at the index of the poll, whose unit it
/// leaves to the builtin's spec step: the budget is the reset one plus 1. A poll runs no JS
/// today; here a callback turns the human fast paths off at the poll, which fails the same
/// check, or cuts `length` (each stands in for a change that an inspector session's JS could
/// make at a poll, H23). From budget 5 the poll comes before the 5th index of the loop.
#[test]
fn dense_paths_read_the_array_again_after_a_poll() {
    use crate::DenseFind::Stop;
    /// The isolate's runtime for a test callback.
    struct RtPtr(*const Runtime);
    // SAFETY: the callbacks below run on the isolate thread, at a poll inside this test,
    // while the isolate (and its boxed runtime) lives.
    unsafe impl Send for RtPtr {}
    impl RtPtr {
        fn off(&self) {
            // SAFETY: see `unsafe impl Send for RtPtr`.
            crate::call::set_human_fast_paths(unsafe { &*self.0 }, false);
        }
    }
    let mut iso = isolate(config(Dispatch::DEFAULT, false));
    let h = iso.interrupt_handle();
    let iso: &mut Isolate = &mut iso;
    let mut cx = Cx::new(&mut iso.cx);
    let rt: &Runtime = &iso.rt;
    rt.call_window_jitter.set(crate::profile::JITTER_OFF);
    let reset = crate::interp::BUDGET + 1;
    let off_at_next_poll = || {
        let p = RtPtr(rt);
        h.request(Box::new(move || p.off()));
    };
    let a = number_array(rt, 20, 20);
    let m1 = Local::int32(-1);
    // indexOf, includes: indices 0..=3 take 4 units, the poll comes before index 4.
    for includes in [false, true] {
        off_at_next_poll();
        cx.inner().budget = 5;
        let r = if includes {
            cx.dense_includes(a, m1, 0, 20)
        } else {
            cx.dense_index_of(a, m1, 0, 20)
        };
        cx.set_human_fast_paths(true);
        assert_eq!(r, Ok(Stop(4)), "includes {includes}");
        assert_eq!(cx.inner().budget, reset, "includes {includes}");
    }
    // lastIndexOf from 19: indices 19..=16, the poll before index 15.
    off_at_next_poll();
    cx.inner().budget = 5;
    let r = cx.dense_last_index_of(a, m1, 19);
    cx.set_human_fast_paths(true);
    assert_eq!(r, Ok(Stop(15)));
    assert_eq!(cx.inner().budget, reset);
    // shift: k = 1..=4 move, the poll before the move of k = 5. The builtin goes on from
    // k = 5 with the old `length` and element 0.
    off_at_next_poll();
    cx.inner().budget = 5;
    let r = cx.dense_shift(a);
    cx.set_human_fast_paths(true);
    match r {
        Ok(Some(DenseShift::Stop { len, first, k })) => {
            assert_eq!((len, first.as_int32(), k), (20, Some(0), 5));
        }
        other => panic!("a stop at 5: {other:?}"),
    }
    assert_eq!(cx.inner().budget, reset);
    assert_eq!(store_text(&mut cx, a), shift_stopped_at_5());
    // A change that keeps the Array one the move takes: a callback cuts `length` to 8 at the
    // poll before the move of k = 5. The move goes on, finds that index 8 holds no element,
    // and stops there (k = 5..=7 moved, 3 units after the reset one plus 1).
    struct Cut(*const Runtime, u64);
    // SAFETY: as `RtPtr`.
    unsafe impl Send for Cut {}
    impl Cut {
        fn run(&self) {
            // SAFETY: as `RtPtr`. The cut of an extensible dense Array allocates nothing.
            assert!(object::array_set_length(unsafe { &*self.0 }, self.1, 8));
        }
    }
    let b = number_array(rt, 20, 20);
    let cut = Cut(rt, b.bits());
    h.request(Box::new(move || cut.run()));
    cx.inner().budget = 5;
    match cx.dense_shift(b) {
        Ok(Some(DenseShift::Stop { len, first, k })) => {
            assert_eq!((len, first.as_int32(), k), (20, Some(0), 8));
        }
        other => panic!("a stop at 8: {other:?}"),
    }
    assert_eq!(cx.inner().budget, reset - 3);
    assert_eq!(store_text(&mut cx, b), "1,2,3,4,5,6,7,7 len 8 kind 0");
}

thread_local! {
    /// The answer of the last [`replace_by_method`], and the budget that it left.
    static REPLACED: core::cell::Cell<(Option<u64>, i64)> =
        const { core::cell::Cell::new((None, 0)) };
}

/// `f(start, delete, budget, ...items)` on the Array `this`: `Cx::dense_replace` from that budget
/// (a host function, for the arguments).
fn replace_by_method<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = |i: usize| args.get(i).as_number().expect("a number");
    let (o, start, delete) = (this.as_object().unwrap(), n(0) as u64, n(1) as u64);
    cx.inner().budget = n(2) as i64;
    let r = cx.dense_replace(o, start, delete, args.rest(3));
    REPLACED.with(|c| c.set((r.unwrap_or(None), cx.inner().budget)));
    r.map(|_| Local::undefined())
}

/// [`replace_by_method`] on `a`: the answer and the budget that it left, or `None` if the isolate
/// must stop.
fn replace<'s>(
    cx: &mut Cx<'s>,
    rt: &Runtime,
    a: Local<'s, JsObject>,
    (start, delete, budget): (u32, u32, i64),
    item: Option<Local<'s>>,
) -> Option<(Option<u64>, i64)> {
    let f = host_fn(rt, replace_by_method, "replace");
    let [s, d, b] = [f64::from(start), f64::from(delete), budget as f64].map(Local::number);
    match item {
        Some(x) => cx.call(f, a, &[s, d, b, x]),
        None => cx.call(f, a, &[s, d, b]),
    }
    .ok()?;
    Some(REPLACED.with(core::cell::Cell::get))
}

/// `Cx::dense_replace` takes one budget unit per index that moves or goes (none if as many elements come as go), from
/// any start budget and across polls, before it writes; and the elements are those of `splice`. Near the start it
/// moves the elements before the change only, and a slide of all elements for free places at the front takes one unit
/// per 64 with no poll.
#[test]
fn dense_replace_takes_its_units_and_moves_the_elements() {
    with_cx(false, |cx, rt| {
        rt.call_window_jitter.set(crate::profile::JITTER_OFF);
        let n = POLL_LEN;
        for b0 in [-3, 0, 1, 2, 3, 100, 9_999, 10_000, 10_001, 25_000] {
            // (start, delete, an item?): unshift, a splice that deletes, one that inserts.
            for (start, delete, item) in [
                (0, 0, true),
                (5_000, 3, false),
                (15_000, 3, false),
                (14_000, 0, true),
                (7, 1, true),
            ] {
                let a = number_array(rt, n, n);
                let x = item.then(|| Local::int32(-7));
                let moved = u64::from(n - start - delete);
                let units = if start < n / 2 {
                    u64::from(start)
                } else {
                    moved + u64::from(delete.saturating_sub(u32::from(item)))
                };
                let slide = if start == 0 { i64::from(n / 64) } else { 0 };
                // (with as many items as deleted elements no loop runs, and no poll)
                let want_budget = if delete == u32::from(item) {
                    b0
                } else {
                    budget_after_spec_units(cx, b0, units) - slide
                };
                let new_len = u64::from(n - delete + u32::from(item));
                let got = replace(cx, rt, a, (start, delete, b0), x);
                let what = format!("splice({start}, {delete}) from budget {b0}");
                assert_eq!(got, Some((Some(new_len), want_budget)), "{what}");
                let mut want: Vec<i32> = (0..n as i32).collect();
                let at = start as usize;
                want.splice(at..at + delete as usize, item.then_some(-7));
                assert_eq!(u64::from(object::array_len(a.bits())), new_len, "{what}");
                for (i, w) in want.into_iter().enumerate() {
                    let v = object::array_get(a.bits(), i as u32);
                    assert_eq!(v, Some(Local::int32(w).bits()), "{what} at {i}");
                }
                crate::elements::check(a.bits()).unwrap();
            }
        }
    });
}

/// A stop at a poll of `Cx::dense_replace` leaves the Array as it was; a change of the Array at a
/// poll (each one stands in for the JS of an inspector session, H23) is seen by the guards that are
/// read after the last poll, and the builtin takes the spec steps.
#[test]
fn dense_replace_reads_the_array_again_after_its_polls() {
    /// The runtime, the Array, and what the callback does.
    struct Change(*const Runtime, u64, u8);
    // SAFETY: the callback runs on the isolate thread, at a poll inside this test, while the
    // isolate (and its boxed runtime) lives.
    unsafe impl Send for Change {}
    impl Change {
        fn run(&self) {
            // SAFETY: see `unsafe impl Send for Change`.
            let rt = unsafe { &*self.0 };
            match self.2 {
                0 => crate::call::set_human_fast_paths(rt, false),
                // The store has room and the kind is holey: nothing allocates.
                1 => assert!(object::array_set(rt, self.1, 15, crate::frame::HOLE)),
                _ => assert!(object::array_set_length(rt, self.1, 8)),
            }
        }
    }
    let mut iso = isolate(config(Dispatch::DEFAULT, false));
    let (h, t) = (iso.interrupt_handle(), iso.terminate_handle());
    let iso: &mut Isolate = &mut iso;
    let mut cx = Cx::new(&mut iso.cx);
    let rt: &Runtime = &iso.rt;
    let cx = &mut cx;
    let x = Local::int32(-7);
    for change in 0..3u8 {
        let a = number_array(rt, 20, 21);
        object::array_set_length(rt, a.bits(), 20);
        let before = store_text(cx, a);
        let c = Change(rt, a.bits(), change);
        h.request(Box::new(move || c.run()));
        let r = replace(cx, rt, a, (0, 0, 5), Some(x));
        cx.set_human_fast_paths(true);
        // (a hole that no prototype has a value for moves as a hole)
        let len = (change == 1).then_some(21);
        assert_eq!(r.map(|(len, _)| len), Some(len), "change {change}");
        let want = match change {
            0 => before,
            1 => format!(
                "-7,{}",
                before.replace(",15,", ",_,").replace("len 20", "len 21")
            ),
            _ => String::from("0,1,2,3,4,5,6,7 len 8 kind 1"),
        };
        assert_eq!(store_text(cx, a), want, "change {change}");
    }
    let a = number_array(rt, 20, 20);
    let before = store_text(cx, a);
    t.terminate();
    assert_eq!(replace(cx, rt, a, (0, 0, 5), Some(x)), None);
    assert!(rt.terminating.replace(false), "a termination");
    rt.take_pending();
    assert_eq!(store_text(cx, a), before);
}

/// `Array.prototype.shift` (§23.1.3.27) on the Array `o` after `r`, the result of
/// `Cx::dense_shift` on it, by the steps of the builtin in ep9_builtins array.rs (this crate's
/// tests cannot call it): `DenseShift::Done` ends it; with `None` the spec steps run from
/// step 2, and at `DenseShift::Stop` step 6 runs from its k with its `len` and `first`.
fn shift_steps_after<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    r: Option<DenseShift<'s>>,
) -> JsResult<Local<'s>> {
    let (len, first, from) = match r {
        Some(DenseShift::Done(first)) => return Ok(first),
        Some(DenseShift::Stop { len, first, k }) => (len, first, k),
        None => {
            // Steps 2-5 (`length` is above 0 here).
            let len = u64::from(object::array_len(o.bits()));
            (len, cx.get_index(o, 0)?, 1)
        }
    };
    // Step 6.
    for k in from..len {
        cx.poll_interrupt()?;
        if cx.has_index(o, k)? {
            let v = cx.get_index(o, k)?;
            cx.set_index(o, k - 1, v, true)?;
        } else {
            cx.delete_index(o, k - 1, true)?;
        }
    }
    // Steps 7-9.
    cx.delete_index(o, len - 1, true)?;
    cx.set(o, "length", Local::number((len - 1) as f64), true)?;
    Ok(first)
}

/// A change at a poll that cuts `length` below the k of the next move: from budget 5, a
/// callback cuts the Array `0, 1, .., 19` to `length` 0, 3 or 4 at the poll before the move of
/// k = 5. `dense_shift` moves nothing more and gives `DenseShift::Stop { len: 20, first: 0,
/// k: 5 }` (a debug build panicked here: the debug assert of `Store::shift_down` held only for
/// a `to` at or below the new `length`), and the builtin's step 6 goes on from k = 5. The
/// result, the store and the budget are those of the spec steps with the human fast paths off,
/// where the same callback runs at the poll of k = 5.
#[test]
fn dense_shift_stops_when_a_poll_cuts_length_below_k() {
    struct Cut(*const Runtime, u64, u32);
    // SAFETY: the callback runs on the isolate thread, at a poll inside this test, while the
    // isolate (and its boxed runtime) lives.
    unsafe impl Send for Cut {}
    impl Cut {
        fn run(&self) {
            // SAFETY: as `unsafe impl Send for Cut`.
            let rt = unsafe { &*self.0 };
            // The cut of an extensible dense Array allocates nothing.
            assert!(object::array_set_length(rt, self.1, self.2));
        }
    }
    let mut iso = isolate(config(Dispatch::DEFAULT, false));
    let h = iso.interrupt_handle();
    let iso: &mut Isolate = &mut iso;
    let mut cx = Cx::new(&mut iso.cx);
    let rt: &Runtime = &iso.rt;
    rt.call_window_jitter.set(crate::profile::JITTER_OFF);
    let reset = crate::interp::BUDGET + 1;
    for cut_to in [0, 3, 4] {
        let mut got = Vec::new();
        for fast in [true, false] {
            let a = number_array(rt, 20, 20);
            let cut = Cut(rt, a.bits(), cut_to);
            h.request(Box::new(move || cut.run()));
            cx.set_human_fast_paths(fast);
            cx.inner().budget = 5;
            let r = cx.dense_shift(a).expect("no termination");
            if fast {
                match r {
                    Some(DenseShift::Stop { len, first, k }) => {
                        assert_eq!((len, first.as_int32(), k), (20, Some(0), 5), "{cut_to}");
                    }
                    ref other => panic!("cut to {cut_to}: a stop at 5: {other:?}"),
                }
                assert_eq!(cx.inner().budget, reset, "cut to {cut_to}");
                let kept: Vec<String> = (1..=cut_to).map(|x| x.to_string()).collect();
                let cut_text = format!("{} len {cut_to} kind 0", kept.join(","));
                assert_eq!(store_text(&mut cx, a), cut_text);
            } else {
                assert!(r.is_none(), "cut to {cut_to}: the fast paths are off");
            }
            let first = shift_steps_after(&mut cx, a, r).expect("no throw");
            cx.set_human_fast_paths(true);
            let budget = cx.inner().budget;
            got.push((first.as_int32(), budget, store_text(&mut cx, a)));
        }
        // Elements 1..=cut_to moved down and stay, then holes up to the new `length` 19.
        let mut want: Vec<String> = (1..=cut_to).map(|x| x.to_string()).collect();
        want.resize(19, "_".to_string());
        let want = (
            Some(0),
            reset - 15,
            format!("{} len 19 kind 1", want.join(",")),
        );
        assert_eq!(
            got,
            [want.clone(), want],
            "cut to {cut_to}: fast path on, off"
        );
    }
}

thread_local! {
    /// The calls of [`log_set`] on this thread: "<this is an Array> <the value as int32>".
    static SET_LOG: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// `setter`: logs whether its this value is an Array, and its argument, in [`SET_LOG`].
fn log_set<'s>(
    _cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let array = this.as_object().is_some_and(|o| object::is_array(o.bits()));
    let v = args.get(0).as_int32();
    SET_LOG.with(|l| l.borrow_mut().push(format!("{array} {v:?}")));
    Ok(Local::undefined())
}

/// A change at a poll that exposes an inherited setter at the target of the next move: the
/// Array `0, 1, .., 19` (a holey kind) has a prototype with a setter at index 4, which its
/// own element 4 hides. From budget 5, a callback deletes element 4 at the poll before the
/// move of k = 5 (Codex review round 2 of ARRAY-DENSE-FAST: the move after a poll checked each
/// index it reads, but not k - 1, the first one it writes, and wrote element 5 there). The
/// spec step 6 for k = 5 is Set(O, "4", 5): O has no own "4", so the setter runs, with O as
/// its this value, and index 4 stays a hole. `dense_shift` gives `DenseShift::Stop { len: 20,
/// first: 0, k: 5 }` with nothing moved after the poll, and the builtin's step 6 from k = 5
/// runs the setter: the result, the store, the budget and the setter's calls are those of the
/// spec steps with the human fast paths off, where the same callback runs at the poll of
/// k = 5.
#[test]
fn dense_shift_stops_when_a_poll_exposes_an_inherited_setter() {
    struct Delete(*const Runtime, u64);
    // SAFETY: the callback runs on the isolate thread, at a poll inside this test, while the
    // isolate (and its boxed runtime) lives.
    unsafe impl Send for Delete {}
    impl Delete {
        fn run(&self) {
            // SAFETY: as `unsafe impl Send for Delete`.
            let rt = unsafe { &*self.0 };
            // The hole of a delete, in a holey kind: a store in place (allocates nothing).
            assert!(object::array_set(rt, self.1, 4, crate::frame::HOLE));
        }
    }
    let mut iso = isolate(config(Dispatch::DEFAULT, false));
    let h = iso.interrupt_handle();
    let iso: &mut Isolate = &mut iso;
    let mut cx = Cx::new(&mut iso.cx);
    let rt: &Runtime = &iso.rt;
    rt.call_window_jitter.set(crate::profile::JITTER_OFF);
    let reset = crate::interp::BUDGET + 1;
    let mut got = Vec::new();
    for fast in [true, false] {
        // 0, 1, .., 19 in a holey kind (the cut takes the hole at 20 away, not the kind).
        let a = number_array(rt, 20, 21);
        assert!(object::array_set_length(rt, a.bits(), 20));
        let proto = cx.new_object();
        let setter = host_fn(rt, log_set, "setter");
        let desc = PropertyDescriptor {
            set: Some(setter),
            configurable: Some(true),
            ..PropertyDescriptor::default()
        };
        cx.define_property_or_throw(proto, "4", desc).unwrap();
        assert!(cx.set_prototype_of(a, proto).unwrap());
        SET_LOG.with(|l| l.borrow_mut().clear());
        let delete = Delete(rt, a.bits());
        h.request(Box::new(move || delete.run()));
        cx.set_human_fast_paths(fast);
        cx.inner().budget = 5;
        let r = cx.dense_shift(a).expect("no termination");
        if fast {
            match r {
                Some(DenseShift::Stop { len, first, k }) => {
                    assert_eq!((len, first.as_int32(), k), (20, Some(0), 5));
                }
                ref other => panic!("a stop at 5: {other:?}"),
            }
            assert_eq!(cx.inner().budget, reset);
            let mut stopped: Vec<String> = (1..=4).map(|x| x.to_string()).collect();
            stopped.push("_".to_string());
            stopped.extend((5..20).map(|x| x.to_string()));
            let stopped = format!("{} len 20 kind 1", stopped.join(","));
            assert_eq!(store_text(&mut cx, a), stopped);
        } else {
            assert!(r.is_none(), "the fast paths are off");
        }
        assert!(
            SET_LOG.with(|l| l.borrow().is_empty()),
            "fast {fast}: no Set yet"
        );
        let first = shift_steps_after(&mut cx, a, r).expect("no throw");
        cx.set_human_fast_paths(true);
        let budget = cx.inner().budget;
        let log = SET_LOG.with(|l| l.borrow().clone());
        got.push((first.as_int32(), budget, store_text(&mut cx, a), log));
    }
    // Elements 1..=4 moved down, the hole at 4 stays (the setter got 5), 6..=19 moved down.
    let mut want: Vec<String> = (1..=4).map(|x| x.to_string()).collect();
    want.push("_".to_string());
    want.extend((6..20).map(|x| x.to_string()));
    let want = (
        Some(0),
        reset - 15,
        format!("{} len 19 kind 1", want.join(",")),
        vec!["true Some(5)".to_string()],
    );
    assert_eq!(got, [want.clone(), want], "fast path on, off");
}

/// A termination due when `dense_shift` starts stops it at the spec loop's poll, before it
/// reads an element past its first budget-sized chunk (Codex review round 2 of
/// ARRAY-DENSE-FAST: a hole scan of the whole store ran before the first unit, so a due poll
/// waited for a read of each element, up to 2^26). The Array holds `0, 1, .., 2^20 - 2` and a
/// hole at its last index, `2^20 - 1`: a scan of the whole store finds that hole first, and
/// then `dense_shift` gave `None` with no poll. From budget 1 the unit of k = 1 polls before
/// its move; from budget 2 and 100, k = 1 .. budget - 1 move first. Each gives `Err`, with
/// the termination pending; the elements below the poll's index moved, the rest and `length`
/// are as they were.
#[test]
fn dense_shift_polls_before_it_reads_past_its_first_chunk() {
    const N: u32 = 1 << 20;
    let mut iso = isolate(config(Dispatch::DEFAULT, false));
    let t = iso.terminate_handle();
    let iso: &mut Isolate = &mut iso;
    let mut cx = Cx::new(&mut iso.cx);
    let rt: &Runtime = &iso.rt;
    // (else the start of the store moves, and no element)
    put_index_key_above(&mut cx, rt);
    for b0 in [1u32, 2, 100] {
        let a = number_array(rt, N - 1, N);
        t.terminate();
        cx.inner().budget = i64::from(b0);
        assert!(cx.dense_shift(a).is_err(), "from budget {b0}: terminated");
        assert!(
            rt.terminating.replace(false),
            "from budget {b0}: a termination"
        );
        rt.take_pending();
        let at = |i: u32| {
            object::array_get(a.bits(), i)
                .map(crate::runtime::val)
                .and_then(|v| v.as_int32())
        };
        // k = 1 .. b0 - 1 moved: element j is j + 1 below b0 - 1, then j up to N - 2.
        let moved = (0..b0 - 1).all(|j| at(j) == Some(j as i32 + 1));
        let kept = (b0 - 1..N - 1).all(|j| at(j) == Some(j as i32));
        assert!(moved && kept, "from budget {b0}: elements");
        assert_eq!((object::array_len(a.bits()), at(N - 1)), (N, None));
    }
}

/// A hole past the first budget-sized chunk, with no change at a poll: the move stops at it
/// (`DenseShift::Stop` at the hole; the elements below it moved and took their units), and
/// the builtin's step 6 goes on from it. A hole in the first chunk still gives `None` with
/// nothing changed (`dense_shift_declines_each_failed_guard`). The Array `0, 1, .., 24,998`
/// with a hole at 24,999 (`length` 25,000), from budget 5 with the jitter off: the result, the
/// elements, `length`, the kind and the budget are those of the spec steps with the human
/// fast paths off.
#[test]
fn dense_shift_stops_at_a_hole_past_its_first_chunk() {
    const N: u32 = 25_000;
    with_cx(false, |cx, rt| {
        rt.call_window_jitter.set(crate::profile::JITTER_OFF);
        put_index_key_above(cx, rt);
        let mut got = Vec::new();
        for fast in [true, false] {
            let a = number_array(rt, N - 1, N);
            cx.set_human_fast_paths(fast);
            cx.inner().budget = 5;
            let r = cx.dense_shift(a).expect("no termination");
            if fast {
                match r {
                    Some(DenseShift::Stop { len, first, k }) => {
                        let want = (u64::from(N), Some(0), u64::from(N - 1));
                        assert_eq!((len, first.as_int32(), k), want);
                    }
                    ref other => panic!("a stop at the hole: {other:?}"),
                }
            } else {
                assert!(r.is_none(), "the fast paths are off");
            }
            let first = shift_steps_after(cx, a, r).expect("no throw");
            cx.set_human_fast_paths(true);
            let elements: Vec<Option<i32>> = (0..N)
                .map(|i| {
                    object::array_get(a.bits(), i)
                        .map(crate::runtime::val)
                        .and_then(|v| v.as_int32())
                })
                .collect();
            let len = object::array_len(a.bits());
            let kind = crate::elements::kind_of(a.bits());
            got.push((first.as_int32(), cx.inner().budget, len, kind, elements));
        }
        // Elements 1 .. N - 2 at 0 .. N - 3; step 6 for k = N - 1 deletes N - 2.
        let mut want: Vec<Option<i32>> = (1..N as i32 - 1).map(Some).collect();
        want.extend([None, None]);
        assert_eq!(got[0].4, want);
        assert_eq!(got[0], got[1], "fast path on, off");
        assert_eq!(got[0].2, N - 1);
    });
}

// ---- R39 ticket A-3 P0: the set_index loop of 9 numbers on each holder form ----------------

/// 9 int32 numbers (a URL with a port, a search and a hash), and 9 with 3 OMITTED (doubles).
const INT9: [f64; 9] = [5.0, 7.0, 7.0, 8.0, 8080.0, 13.0, 15.0, 17.0, 0.0];
const OMIT9: [f64; 9] = [
    6.0,
    8.0,
    8.0,
    19.0,
    4_294_967_295.0,
    19.0,
    4_294_967_295.0,
    4_294_967_295.0,
    2.0,
];

/// The holder forms of the 9 numbers, in the order of [`holder_form`] and [`P0_OUTCOMES`].
const HOLDER_FORMS: [&str; 14] = [
    "PACKED_INT32",
    "PACKED_DOUBLE",
    "PACKED_ELEMENTS",
    "holey, no hole",
    "a hole at 3",
    "short",
    "not extensible",
    "sealed",
    "frozen",
    "index 5 read-only",
    "a prototype",
    "a plain object",
    "a proxy of an Array with a set trap",
    "the human fast paths off",
];

/// The form of [`HOLDER_FORMS`] whose write runs with the human fast paths off.
const FAST_OFF_FORM: usize = 13;

/// The base's outcome ([`outcome`]) of the `set_index` loop on each holder form: INT9, OMIT9.
const P0_OUTCOMES: [[&str; 2]; 14] = [
    [
        "5,7,7,8,8080,13,15,17,0 len 9 kind 0 | ok",
        "6,8,8,19,4294967295,19,4294967295,4294967295,2 len 9 kind 2 | ok",
    ],
    [
        "5,7,7,8,8080,13,15,17,0 len 9 kind 2 | ok",
        "6,8,8,19,4294967295,19,4294967295,4294967295,2 len 9 kind 2 | ok",
    ],
    [
        "5,7,7,8,8080,13,15,17,0 len 9 kind 4 | ok",
        "6,8,8,19,4294967295,19,4294967295,4294967295,2 len 9 kind 4 | ok",
    ],
    [
        "5,7,7,8,8080,13,15,17,0 len 9 kind 1 | ok",
        "6,8,8,19,4294967295,19,4294967295,4294967295,2 len 9 kind 3 | ok",
    ],
    [
        "5,7,7,8,8080,13,15,17,0 len 9 kind 1 | ok",
        "6,8,8,19,4294967295,19,4294967295,4294967295,2 len 9 kind 3 | ok",
    ],
    [
        "5,7,7,8,8080,13,15,17,0 len 9 kind 0 | ok",
        "6,8,8,19,4294967295,19,4294967295,4294967295,2 len 9 kind 2 | ok",
    ],
    [
        "5,7,7,8,8080,13,15,17,0 len 9 kind 0 | ok",
        "6,8,8,19,4294967295,19,4294967295,4294967295,2 len 9 kind 2 | ok",
    ],
    [
        "5,7,7,8,8080,13,15,17,0 len 9 kind 0 | ok",
        "6,8,8,19,4294967295,19,4294967295,4294967295,2 len 9 kind 2 | ok",
    ],
    [
        "0,1,2,3,4,5,6,7,8 len 9 kind 0 | TypeError: Cannot assign to read only property '0' of object",
        "0,1,2,3,4,5,6,7,8 len 9 kind 0 | TypeError: Cannot assign to read only property '0' of object",
    ],
    [
        "5,7,7,8,8080,5,6,7,8 len 9 kind 6 | TypeError: Cannot assign to read only property '5' of object",
        "6,8,8,19,4294967295,5,6,7,8 len 9 kind 6 | TypeError: Cannot assign to read only property '5' of object",
    ],
    [
        "5,7,7,8,8080,13,15,17,0 len 9 kind 0 | ok",
        "6,8,8,19,4294967295,19,4294967295,4294967295,2 len 9 kind 2 | ok",
    ],
    [
        "5,7,7,8,8080,13,15,17,0 | ok",
        "6,8,8,19,4294967295,19,4294967295,4294967295,2 | ok",
    ],
    [
        "0,1,2,3,4,5,6,7,8 | ok | 0=5,1=7,2=7,3=8,4=8080,5=13,6=15,7=17,8=0",
        "0,1,2,3,4,5,6,7,8 | ok | 0=6,1=8,2=8,3=19,4=4294967295,5=19,6=4294967295,7=4294967295,8=2",
    ],
    [
        "5,7,7,8,8080,13,15,17,0 len 9 kind 0 | ok",
        "6,8,8,19,4294967295,19,4294967295,4294967295,2 len 9 kind 2 | ok",
    ],
];

/// `set` trap of the proxy holder form: logs "key=value" in [`SET_LOG`] and gives true with no
/// store (the target stays as it was).
fn log_trap<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = cx.to_rust_string(args.get(1))?;
    let v = cx.to_rust_string(args.get(2))?;
    SET_LOG.with(|l| l.borrow_mut().push(format!("{k}={v}")));
    Ok(Local::boolean(true))
}

/// A fresh holder of the form `HOLDER_FORMS[form]` (Cx API and test helpers only, no builtins).
fn holder_form<'s>(cx: &mut Cx<'s>, rt: &Runtime, form: usize) -> Local<'s, JsObject> {
    let mut vs: [Local<'s>; 9] = core::array::from_fn(|i| Local::number(i as f64));
    match form {
        0 | 13 => number_array(rt, 9, 9),
        1 => {
            vs[0] = Local::number(0.5);
            array_of(rt, &vs)
        }
        2 => {
            vs[0] = cx.new_string("s").unwrap().value();
            array_of(rt, &vs)
        }
        3 => {
            let a = number_array(rt, 0, 9);
            for i in 0..9u64 {
                cx.set_index(a, i, Local::number(i as f64), true).unwrap();
            }
            a
        }
        4 => {
            let a = number_array(rt, 9, 9);
            assert!(cx.delete_index(a, 3, true).unwrap());
            a
        }
        5 => number_array(rt, 2, 2),
        6 => {
            let a = number_array(rt, 9, 9);
            cx.prevent_extensions(a).unwrap();
            a
        }
        7 | 8 => {
            let a = number_array(rt, 9, 9);
            cx.prevent_extensions(a).unwrap();
            assert!(cx.set_elements_integrity(a, form == 8));
            a
        }
        9 => {
            let a = number_array(rt, 9, 9);
            let desc = PropertyDescriptor {
                writable: Some(false),
                ..PropertyDescriptor::default()
            };
            cx.define_property_or_throw(a, "5", desc).unwrap();
            a
        }
        10 => {
            let a = number_array(rt, 9, 9);
            let _child = cx.new_object_with_proto(a);
            a
        }
        11 => cx.new_object(),
        12 => {
            let target = number_array(rt, 9, 9);
            let handler = cx.new_object();
            let trap = host_fn(rt, log_trap, "set");
            cx.set(handler, "set", trap, true).unwrap();
            cx.proxy_create(target, handler).unwrap()
        }
        _ => panic!("no holder form {form}"),
    }
}

/// A write of numbers at the indices `from..` of a holder.
type Writer = for<'s> fn(&mut Cx<'s>, Local<'s, JsObject>, u64, &[f64]) -> JsResult<()>;

/// The `set_index` loop of `ep9_rt` url.rs `write_components` at the A-3 base: Set with throw
/// true at each index, in order; `Err` at the first throw.
fn set_by_loop<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>, from: u64, vs: &[f64]) -> JsResult<()> {
    for (i, &d) in (0u64..).zip(vs) {
        cx.set_index(o, from + i, Local::number(d), true)?;
    }
    Ok(())
}

/// The outcome of a write to the holder `o`: its values by `get_index` (an Array: `length` of
/// them, then "len <length> kind <elements kind>"; else indices 0-8), " | ", the error ("Name:
/// message", taken first) or "ok", and for a holder whose writes ran a trap, " | " and the trap
/// log ([`SET_LOG`], taken).
fn outcome<'s>(cx: &mut Cx<'s>, rt: &Runtime, o: Local<'s, JsObject>, r: JsResult<()>) -> String {
    let err = match r {
        Ok(()) => "ok".to_string(),
        Err(_) => take_error(cx, rt),
    };
    let array = object::is_array(o.bits());
    let n = if array {
        u64::from(object::array_len(o.bits()))
    } else {
        9
    };
    let mut parts = Vec::new();
    for i in 0..n.min(64) {
        let v = cx.get_index(o, i).unwrap();
        parts.push(match v.as_number() {
            Some(d) if d == 0.0 && d.is_sign_negative() => "-0".to_string(),
            _ => cx.to_rust_string(v).unwrap(),
        });
    }
    let mut text = parts.join(",");
    if array {
        let kind = crate::elements::kind_of(o.bits());
        text.push_str(&format!(" len {n} kind {kind}"));
    }
    text.push_str(" | ");
    text.push_str(&err);
    let log = SET_LOG.with(|l| std::mem::take(&mut *l.borrow_mut()));
    if !log.is_empty() {
        text.push_str(" | ");
        text.push_str(&log.join(","));
    }
    text
}

/// The outcome of `write` (from index 0) on a fresh holder of each form, with INT9 and OMIT9.
fn holder_outcomes<'s>(cx: &mut Cx<'s>, rt: &Runtime, write: Writer) -> Vec<[String; 2]> {
    let mut got = Vec::new();
    for form in 0..HOLDER_FORMS.len() {
        let mut row = [String::new(), String::new()];
        for (text, vs) in row.iter_mut().zip([&INT9, &OMIT9]) {
            SET_LOG.with(|l| l.borrow_mut().clear());
            let h = holder_form(cx, rt, form);
            let off = form == FAST_OFF_FORM;
            if off {
                cx.set_human_fast_paths(false);
            }
            let r = write(cx, h, 0, vs);
            if off {
                cx.set_human_fast_paths(true);
            }
            *text = outcome(cx, rt, h, r);
        }
        got.push(row);
    }
    got
}

/// Checks `got` against [`P0_OUTCOMES`]; on a difference, the message lists each one and the
/// whole `got` table in the form of [`P0_OUTCOMES`].
fn assert_p0_outcomes(got: &[[String; 2]], what: &str) {
    let mut diffs = Vec::new();
    for ((name, row), pinned) in HOLDER_FORMS.iter().zip(got).zip(&P0_OUTCOMES) {
        for ((vs, g), p) in ["INT9", "OMIT9"].iter().zip(row).zip(pinned) {
            if g != p {
                diffs.push(format!("  {name} {vs}:\n    got  {g:?}\n    want {p:?}"));
            }
        }
    }
    let table: Vec<String> = got
        .iter()
        .map(|r| format!("    [\n        {:?},\n        {:?},\n    ],", r[0], r[1]))
        .collect();
    assert!(
        diffs.is_empty(),
        "{what}: {} of 28 outcomes differ:\n{}\nthe outcomes:\n{}",
        diffs.len(),
        diffs.join("\n"),
        table.join("\n")
    );
}

/// R39 ticket A-3 P0: the `set_index` loop of 9 numbers (the `write_components` of `ep9_rt`
/// url.rs at the base) on each holder form, pinned: the values, `length`, the elements kind,
/// the error of the first Set that fails (a frozen holder, a read-only index 5) and the trap
/// calls of a proxy. B-1's `Cx::set_index_numbers` must give the same outcomes.
#[test]
fn the_set_index_loop_on_each_holder_form() {
    with_cx(false, |cx, rt| {
        let got = holder_outcomes(cx, rt, set_by_loop);
        assert_p0_outcomes(&got, "the set_index loop");
    });
}

/// The loop of [`the_set_index_loop_on_each_holder_form`] under GC stress on the forms whose
/// OMIT9 write allocates (a kind move, a growth, a hole filled): the same outcomes, and each
/// store passes `elements::check`.
#[test]
fn the_set_index_loop_under_gc_stress() {
    with_cx(true, |cx, rt| {
        for (form, (name, pinned)) in HOLDER_FORMS.iter().zip(&P0_OUTCOMES).enumerate().take(6) {
            let h = holder_form(cx, rt, form);
            let r = set_by_loop(cx, h, 0, &OMIT9);
            crate::elements::check(h.bits()).unwrap();
            assert_eq!(outcome(cx, rt, h, r), pinned[1], "{name}");
        }
    });
}

// ---- R39 ticket A-3 B-1: Cx::set_index_numbers (H40 hook HH-10) ----------------------------

/// The writer of B-1: `Cx::set_index_numbers`, one call.
fn set_by_method<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    from: u64,
    vs: &[f64],
) -> JsResult<()> {
    cx.set_index_numbers(o, from, vs)
}

/// The `array-dense-set` hits since the last call (feature `fastdiff-hits`).
#[cfg(feature = "fastdiff-hits")]
fn dense_set_hits() -> u64 {
    crate::call::fast_hits::take()
        .into_iter()
        .find(|(n, _)| *n == "array-dense-set")
        .map_or(0, |(_, c)| c)
}

/// `Cx::set_index_numbers` gives the outcomes of the `set_index` loop ([`P0_OUTCOMES`]) on each
/// holder form, and with feature `fastdiff-hits` takes its fast path exactly on the forms whose
/// guards hold: PACKED_INT32, PACKED_DOUBLE, PACKED_ELEMENTS and "holey, no hole" with INT9, and
/// PACKED_DOUBLE and PACKED_ELEMENTS with OMIT9 (PACKED_INT32 and the holey int32 form need a
/// kind move for OMIT9; the others: a hole, an index past `length`, not extensible, sealed,
/// frozen, DICTIONARY, a prototype, not an Array, the switch off).
#[test]
fn set_index_numbers_matches_the_loop_on_each_holder_form() {
    with_cx(false, |cx, rt| {
        let got = holder_outcomes(cx, rt, set_by_method);
        assert_p0_outcomes(&got, "Cx::set_index_numbers");
        #[cfg(feature = "fastdiff-hits")]
        {
            let mut hits = Vec::new();
            for form in 0..HOLDER_FORMS.len() {
                let mut row = [0u64; 2];
                for (n, vs) in row.iter_mut().zip([&INT9, &OMIT9]) {
                    let h = holder_form(cx, rt, form);
                    let off = form == FAST_OFF_FORM;
                    if off {
                        cx.set_human_fast_paths(false);
                    }
                    let _ = dense_set_hits();
                    let r = cx.set_index_numbers(h, 0, vs);
                    *n = dense_set_hits();
                    if off {
                        cx.set_human_fast_paths(true);
                    }
                    if r.is_err() {
                        let _ = take_error(cx, rt);
                    }
                    SET_LOG.with(|l| l.borrow_mut().clear());
                }
                hits.push(row);
            }
            let mut want = [[0u64; 2]; 14];
            want[0] = [1, 0];
            want[1] = [1, 1];
            want[2] = [1, 1];
            want[3] = [1, 0];
            assert_eq!(
                hits, want,
                "the array-dense-set hits per form ({HOLDER_FORMS:?})"
            );
        }
    });
}

/// `Cx::set_index_numbers` from an offset: only the indices `from..from + n` change; -0 and NaN
/// go into a DOUBLE store as they are; an empty slice writes nothing; a slice past `length`
/// takes the loop (which grows the Array).
#[test]
fn set_index_numbers_writes_from_an_offset_and_keeps_minus_zero_and_nan() {
    with_cx(false, |cx, rt| {
        #[cfg(feature = "fastdiff-hits")]
        let _ = dense_set_hits();
        let a = number_array(rt, 52, 52);
        cx.set_index_numbers(a, 40, &INT9).unwrap();
        let mut want: Vec<String> = (0..52).map(|i: u32| i.to_string()).collect();
        for (w, v) in want[40..49].iter_mut().zip(INT9) {
            *w = v.to_string();
        }
        assert_eq!(
            store_text(cx, a),
            format!("{} len 52 kind 0", want.join(","))
        );
        #[cfg(feature = "fastdiff-hits")]
        assert_eq!(dense_set_hits(), 1, "an int32 store from 40");
        let vs = [0.5, 1.5, 2.5].map(Local::number);
        let d = array_of(rt, &vs);
        cx.set_index_numbers(d, 1, &[-0.0, f64::NAN]).unwrap();
        assert_eq!(store_text(cx, d), "0.5,-0,NaN len 3 kind 2");
        #[cfg(feature = "fastdiff-hits")]
        assert_eq!(dense_set_hits(), 1, "a DOUBLE store with -0 and NaN");
        let before = store_text(cx, a);
        cx.set_index_numbers(a, 0, &[]).unwrap();
        assert_eq!(store_text(cx, a), before);
        #[cfg(feature = "fastdiff-hits")]
        assert_eq!(dense_set_hits(), 1, "an empty slice");
        cx.set_index_numbers(a, 51, &[1.0, 2.0]).unwrap();
        assert_eq!(object::array_len(a.bits()), 53);
        assert!(
            store_text(cx, a).ends_with(",1,2 len 53 kind 0"),
            "{}",
            store_text(cx, a)
        );
        #[cfg(feature = "fastdiff-hits")]
        assert_eq!(dense_set_hits(), 0, "past length: the loop");
        crate::elements::check(a.bits()).unwrap();
        crate::elements::check(d.bits()).unwrap();
    });
}

/// `Cx::set_index_numbers` under GC stress: on the first 6 holder forms INT9, then OMIT9, then
/// INT9 again on the same holder (the outcomes of the loop: the first 2 as pinned, the third the
/// INT9 values in the kind that OMIT9 left), each store passing `elements::check`; and a DOUBLE
/// store of 4,000 numbers written in 445 calls of at most 9 values.
#[test]
fn set_index_numbers_under_gc_stress() {
    with_cx(true, |cx, rt| {
        for (form, (name, pinned)) in HOLDER_FORMS.iter().zip(&P0_OUTCOMES).enumerate().take(6) {
            let h = holder_form(cx, rt, form);
            let r = set_by_method(cx, h, 0, &INT9);
            crate::elements::check(h.bits()).unwrap();
            assert_eq!(outcome(cx, rt, h, r), pinned[0], "{name} INT9");
            let r = set_by_method(cx, h, 0, &OMIT9);
            crate::elements::check(h.bits()).unwrap();
            assert_eq!(outcome(cx, rt, h, r), pinned[1], "{name} OMIT9");
            let r = set_by_method(cx, h, 0, &INT9);
            crate::elements::check(h.bits()).unwrap();
            let kind = crate::elements::kind_of(h.bits());
            assert_eq!(
                outcome(cx, rt, h, r),
                format!("5,7,7,8,8080,13,15,17,0 len 9 kind {kind} | ok"),
                "{name} INT9 again"
            );
            assert!(
                pinned[1].contains(&format!(" kind {kind} ")),
                "{name}: the kind of OMIT9"
            );
        }
        const N: u32 = 4_000;
        let a = object::new_array(rt, 0);
        for i in 0..N {
            assert!(object::array_set(
                rt,
                a,
                i,
                crate::conv::num(f64::from(i) + 0.5)
            ));
        }
        let a: Local<'_, JsObject> = Local::from_bits(a);
        assert_eq!(crate::elements::kind_of(a.bits()), 2);
        let value = |i: u32| -f64::from(i) - 0.25;
        let mut calls = 0;
        for from in (0..N).step_by(9) {
            let vs: Vec<f64> = (from..(from + 9).min(N)).map(value).collect();
            cx.set_index_numbers(a, u64::from(from), &vs).unwrap();
            calls += 1;
        }
        assert_eq!(calls, 445);
        crate::elements::check(a.bits()).unwrap();
        assert_eq!(object::array_len(a.bits()), N);
        for i in 0..N {
            let v: Local<'_> =
                Local::from_bits(object::array_get(a.bits(), i).expect("an element"));
            assert_eq!(v.as_number(), Some(value(i)), "index {i}");
        }
    });
}

// ---- R39 ticket A-3, review round 1: the index range of Cx::set_index_numbers ----------------

/// A fresh holder: an Array `[0, 1]`, or a plain object.
fn array_or_object<'s>(cx: &mut Cx<'s>, rt: &Runtime, array: bool) -> Local<'s, JsObject> {
    if array {
        number_array(rt, 2, 2)
    } else {
        cx.new_object()
    }
}

/// The own keys of `o` (`[[OwnPropertyKeys]]`) with their values: "key=value", joined by
/// commas.
fn own_text<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> String {
    let ks = cx.own_property_keys(o).unwrap();
    let mut out = Vec::new();
    for i in 0..u64::from(object::array_len(ks.bits())) {
        let k = cx.get_index(ks, i).unwrap();
        let k = cx.to_rust_string(k).unwrap();
        let v = cx.get(o, k.as_str()).unwrap();
        out.push(format!("{k}={}", cx.to_rust_string(v).unwrap()));
    }
    out.join(",")
}

/// `Cx::set_index_numbers` takes each index that the `set_index` loop takes: past 2^53 - 1 and
/// up to `u64::MAX` (the key `! ToString(𝔽(index))`, as `set_index` converts it) it gives the
/// loop's own keys and values, on an Array and on a plain object. A run whose last index would
/// pass `u64::MAX` has no loop form: a RangeError before the first write (no key
/// "18446744073709552000", and no wrap to index 0).
#[test]
fn set_index_numbers_takes_the_indices_of_set_index() {
    with_cx(false, |cx, rt| {
        const SAFE: u64 = (1 << 53) - 1;
        let runs: [(u64, &[f64]); 5] = [
            (SAFE, &[1.0, 2.0]),
            (SAFE - 1, &[1.0, 2.0, 3.0]),
            (u64::MAX, &[4.0]),
            (u64::MAX - 1, &[5.0, 6.0]),
            (u64::MAX, &[]),
        ];
        for (from, vs) in runs {
            for array in [false, true] {
                let by_loop = array_or_object(cx, rt, array);
                set_by_loop(cx, by_loop, from, vs).unwrap();
                let want = own_text(cx, by_loop);
                let o = array_or_object(cx, rt, array);
                cx.set_index_numbers(o, from, vs).unwrap();
                assert_eq!(
                    own_text(cx, o),
                    want,
                    "from {from}, {} values, an Array: {array}",
                    vs.len()
                );
            }
        }
        for array in [false, true] {
            let o = array_or_object(cx, rt, array);
            let before = own_text(cx, o);
            assert!(cx.set_index_numbers(o, u64::MAX, &[7.0, 8.0]).is_err());
            assert_eq!(
                take_error(cx, rt),
                "RangeError: Cx::set_index_numbers: an index past 2^64 - 1"
            );
            assert_eq!(own_text(cx, o), before, "an Array: {array}");
        }
    });
}

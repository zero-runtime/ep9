//! The member walk of JSON.stringify (route JSON-STRINGIFY-FAST, `abi/json.rs`
//! `Cx::json_members`): K and the Get of each key read from the shape and the fields of a plain
//! object, the guards that decline, the interrupt units of the spec steps, and the read again
//! after the callback changes the object.

use core::cell::Cell;

use super::{config, isolate};
use crate::frame::UNDEFINED;
use crate::object::attr;
use crate::runtime::Runtime;
use crate::{
    Args, Cx, Dispatch, HostFn, Isolate, JsKey, JsObject, JsResult, Local, PropertyDescriptor,
};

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

/// A host function object `name` (not on the global).
fn host_fn<'s>(rt: &Runtime, f: HostFn, name: &str) -> Local<'s> {
    Local::from_bits(crate::realm::new_host_function(rt, f, name, 0, false))
}

thread_local! {
    static GETS: Cell<u32> = const { Cell::new(0) };
}

/// A getter: counts its calls and gives 7.
fn seven<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    GETS.with(|g| g.set(g.get() + 1));
    Ok(Local::int32(7))
}

/// An enumerable accessor `key` of `o` with the getter [`seven`].
fn define_seven<'s>(cx: &mut Cx<'s>, rt: &Runtime, o: Local<'s, JsObject>, key: &str) {
    let get = host_fn(rt, seven, "get");
    let d = PropertyDescriptor {
        get: Some(get),
        enumerable: Some(true),
        configurable: Some(true),
        ..PropertyDescriptor::default()
    };
    cx.define_property_or_throw(o, key, d).unwrap();
}

/// "key=value" for a member that the walk gives.
fn text<'s>(cx: &mut Cx<'s>, p: Local<'s, JsKey>, v: Local<'s>) -> String {
    let k = cx.to_rust_string(p.value()).unwrap();
    format!("{k}={}", cx.display(v))
}

/// The members `Cx::json_members` gives for `o` ("key=value"), or `None` if it declined; and
/// the interrupt budget units it took.
fn members<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> (Option<Vec<String>>, i64) {
    let b0 = 1_000_000;
    cx.inner().budget = b0;
    let mut out = Vec::new();
    let took = cx
        .json_members(o, |cx, p, v| {
            out.push(text(cx, p, v));
            Ok(())
        })
        .expect("no throw");
    let units = b0 - cx.inner().budget;
    (took.then_some(out), units)
}

/// The walk gives K = the enumerable string keys in shape order, with the value of each: a
/// data property from its field, an accessor from its getter (called once, when its turn
/// comes). It skips a symbol, a private name and a non-enumerable key. It takes the interrupt
/// units of the spec steps: one per key of `[[OwnPropertyKeys]]` (all but the private name)
/// and one per key of K. An empty object and a null-prototype object take it too.
#[test]
fn json_members_gives_k_in_shape_order_with_each_value() {
    for stress in [false, true] {
        with_cx(stress, |cx, rt| {
            GETS.with(|g| g.set(0));
            let o = cx.new_object();
            cx.set(o, "b", Local::int32(1), true).unwrap();
            let x = cx.new_string("x").unwrap();
            cx.set(o, "a", x, true).unwrap();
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
            cx.set(o, "n", Local::null(), true).unwrap();
            let private = crate::symbol::new_private(rt, UNDEFINED);
            crate::props::own_add(rt, o.bits(), private, crate::conv::num(5.0), attr::DEFAULT);
            let inner = cx.new_object();
            cx.set(o, "o", inner, true).unwrap();
            assert!(!crate::shape::is_dictionary(crate::shape::shape_of(
                o.bits()
            )));
            let (got, units) = members(cx, o);
            assert_eq!(
                got.expect("a plain object"),
                ["b=1", "a=x", "g=7", "n=null", "o=object"],
                "stress={stress}"
            );
            assert_eq!(GETS.with(Cell::get), 1, "the getter runs once");
            // 8 keys: b, a, the symbol, h, g, n, o (7 listed; the private name is not), then
            // the 5 keys of K.
            assert_eq!(units, 7 + 5, "stress={stress}");
            let empty = cx.new_object();
            assert_eq!(members(cx, empty), (Some(Vec::new()), 0));
            let bare = cx.new_object_with_proto(Local::null());
            cx.set(bare, "k", Local::int32(9), true).unwrap();
            assert_eq!(members(cx, bare), (Some(vec!["k=9".to_string()]), 2));
        });
    }
}

/// The walk declines (`Ok(false)`: no callback, no interrupt unit) for an object it cannot
/// read from the shape: an Array, a proxy, a function, an object with an element (an index
/// key), a dictionary-mode object (a deleted property that was not the last, a non-extensible
/// object), and any object with the human fast paths off.
#[test]
fn json_members_declines_each_failed_guard() {
    fn check<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>, name: &str) {
        let (got, units) = members(cx, o);
        assert_eq!(got, None, "{name}");
        assert_eq!(units, 0, "{name}: no unit");
    }
    with_cx(false, |cx, rt| {
        let arr = cx.new_array();
        cx.set(arr, "x", Local::int32(1), true).unwrap();
        check(cx, arr.into(), "an Array with a named property");
        let target = cx.new_object();
        cx.set(target, "a", Local::int32(1), true).unwrap();
        let handler = cx.new_object();
        let proxy = cx.proxy_create(target, handler).unwrap();
        check(cx, proxy, "a proxy of a plain object");
        let f: Local<'_, JsObject> = cx
            .global_binding("print")
            .unwrap()
            .unwrap()
            .as_object()
            .unwrap();
        check(cx, f, "a function");
        let indexed = cx.new_object();
        cx.set(indexed, "a", Local::int32(1), true).unwrap();
        cx.set_index(indexed, 0, Local::int32(2), true).unwrap();
        check(cx, indexed, "an index key");
        let deleted = cx.new_object();
        for k in ["a", "b", "c"] {
            cx.set(deleted, k, Local::int32(1), true).unwrap();
        }
        cx.delete(deleted, "b").unwrap();
        let want = ["a=1", "c=1"].map(String::from).to_vec();
        assert_eq!(members(cx, deleted), (Some(want), 4), "a deleted property");
        crate::props::to_dictionary(rt, deleted.bits());
        check(cx, deleted, "dictionary mode");
        let ne = cx.new_object();
        cx.set(ne, "a", Local::int32(1), true).unwrap();
        cx.prevent_extensions(ne).unwrap();
        assert_eq!(
            members(cx, ne),
            (Some(vec!["a=1".to_string()]), 2),
            "not extensible"
        );
        // The last property deleted: the parent shape again, a fast one.
        let last = cx.new_object();
        for k in ["a", "b"] {
            cx.set(last, k, Local::int32(1), true).unwrap();
        }
        cx.delete(last, "b").unwrap();
        assert_eq!(members(cx, last), (Some(vec!["a=1".to_string()]), 2));
        cx.set_human_fast_paths(false);
        check(cx, last, "the human fast paths off");
        cx.set_human_fast_paths(true);
        assert_eq!(members(cx, last).0, Some(vec!["a=1".to_string()]));
    });
}

/// The callback may change the object (as a `toJSON` or a getter of SerializeJSONProperty
/// can): K stays the K of the start, and each later Get reads the object as it is then. A
/// new value of a later key (same shape: read from its field again); a later key deleted (a
/// dictionary: `[[Get]]`, undefined or the prototype's value); a new key (not in K); a later
/// key that became an accessor (its getter); a key added and deleted again (the same shape).
/// Under GC stress and with collections in the callback, so the shape of the start must stay
/// alive while the walk reads its keys.
#[test]
fn json_members_reads_the_object_again_after_each_callback() {
    for stress in [false, true] {
        with_cx(stress, |cx, rt| {
            GETS.with(|g| g.set(0));
            let proto = cx.new_object();
            cx.set(proto, "d", Local::int32(40), true).unwrap();
            let o = cx.new_object_with_proto(proto);
            for (i, k) in ["a", "b", "c", "d", "e", "f"].iter().enumerate() {
                cx.set(o, *k, Local::int32(i as i32 + 1), true).unwrap();
            }
            let mut out = Vec::new();
            let took = cx
                .json_members(o, |cx, p, v| {
                    let t = text(cx, p, v);
                    match t.as_str() {
                        "a=1" => {
                            let s = cx.new_string("B").unwrap();
                            cx.set(o, "b", s, true).unwrap();
                        }
                        "b=B" => {
                            // The deletes keep a fast shape; then dictionary mode.
                            cx.delete(o, "c").unwrap();
                            cx.delete(o, "d").unwrap();
                            crate::props::to_dictionary(rt, o.bits());
                            cx.set(o, "g", Local::int32(9), true).unwrap();
                            for _ in 0..3 {
                                let _ = cx.new_object();
                                cx.collect_garbage();
                            }
                        }
                        "d=40" => define_seven(cx, rt, o, "f"),
                        _ => {}
                    }
                    out.push(t);
                    Ok(())
                })
                .unwrap();
            assert!(took);
            assert_eq!(
                out,
                ["a=1", "b=B", "c=undefined", "d=40", "e=5", "f=7"],
                "stress={stress}"
            );
            assert_eq!(GETS.with(Cell::get), 1);
            // A key added and deleted again: the object has the shape of the start again.
            let back = cx.new_object();
            for k in ["a", "b", "c"] {
                cx.set(back, k, Local::int32(1), true).unwrap();
            }
            let s0 = crate::shape::shape_of(back.bits());
            let mut seen = Vec::new();
            cx.json_members(back, |cx, p, v| {
                let t = text(cx, p, v);
                if t == "a=1" {
                    cx.set(back, "z", Local::int32(2), true).unwrap();
                    cx.delete(back, "z").unwrap();
                    assert_eq!(crate::shape::shape_of(back.bits()), s0);
                    cx.set(back, "c", Local::int32(3), true).unwrap();
                }
                seen.push(t);
                Ok(())
            })
            .unwrap();
            assert_eq!(seen, ["a=1", "b=1", "c=3"], "stress={stress}");
        });
    }
}

/// An exception from the callback, or from the getter of a later key, ends the walk with it.
#[test]
fn json_members_ends_at_a_throw() {
    fn thrower<'s>(
        cx: &mut Cx<'s>,
        _this: Local<'s>,
        _args: Args<'s>,
        _nt: Local<'s>,
    ) -> JsResult<Local<'s>> {
        Err(cx.throw_type_error("from the getter"))
    }
    with_cx(false, |cx, rt| {
        let o = cx.new_object();
        cx.set(o, "a", Local::int32(1), true).unwrap();
        let get = host_fn(rt, thrower, "get");
        let d = PropertyDescriptor {
            get: Some(get),
            enumerable: Some(true),
            configurable: Some(true),
            ..PropertyDescriptor::default()
        };
        cx.define_property_or_throw(o, "t", d).unwrap();
        cx.set(o, "c", Local::int32(3), true).unwrap();
        let mut seen = Vec::new();
        let r = cx.json_members(o, |cx, p, v| {
            seen.push(text(cx, p, v));
            Ok(())
        });
        assert!(r.is_err());
        assert_eq!(seen, ["a=1"]);
        let _ = rt.take_pending();
        let mut calls = 0;
        let r = cx.json_members(o, |cx, _p, _v| {
            calls += 1;
            Err(cx.throw_range_error("from the callback"))
        });
        assert!(r.is_err());
        assert_eq!(calls, 1);
        let _ = rt.take_pending();
    });
}

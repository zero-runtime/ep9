use super::*;
use crate::abi::PropertyDescriptor;
use crate::tests::{config, isolate, on_big_stack};
use crate::{Args, Dispatch, HostTable, Isolate};

/// Runs `f` in a fresh isolate: plain, with a collection before every allocation, and with the short paths off.
fn with_cx(f: fn(&mut Cx<'_>)) {
    in_modes(&[(false, true), (true, true), (false, false)], f);
}

/// The same for these pairs of (a collection before every allocation, the short paths).
fn in_modes(modes: &[(bool, bool)], f: fn(&mut Cx<'_>)) {
    for &(stress, fast) in modes {
        on_big_stack(move || {
            let mut iso = isolate(config(Dispatch::DEFAULT, stress));
            {
                let iso: &mut Isolate = &mut iso;
                let mut cx = Cx::new(&mut iso.cx);
                cx.set_human_fast_paths(fast);
                f(&mut cx);
                // (the switch is one for the process: a dropped isolate must not leave it off)
                cx.set_human_fast_paths(true);
            }
            iso.collect_garbage();
            iso.verify_heap().unwrap();
        });
    }
}

const KEYS: [&str; 3] = ["x", "y", "z"];

fn is_fast(cx: &Cx<'_>) -> bool {
    call::human_fast_paths(cx.rt())
}

/// A getter and setter that count their calls in the field `calls` of the closure data.
fn counts<'s>(cx: &mut Cx<'s>, _: Local<'s>, args: Args<'s>, _: Local<'s>) -> JsResult<Local<'s>> {
    let log = cx.closure_data(args.callee());
    let n = cx.get_v(log, "calls")?.as_int32().unwrap_or(0) + 1;
    cx.put(log, "calls", Local::int32(n))?;
    Ok(Local::int32(100 + n))
}

fn accessor_on<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>, key: &str, log: Local<'s>) {
    let f = cx.new_builtin_closure(counts, "f", 0, log).into();
    let d = PropertyDescriptor {
        value: None,
        get: Some(f),
        set: Some(f),
        writable: None,
        enumerable: Some(true),
        configurable: Some(true),
    };
    cx.define_property_or_throw(o, key, d).unwrap();
}

fn read_only_on<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>, key: &str) {
    let d = PropertyDescriptor::data(Local::int32(9), false, true, true);
    cx.define_property_or_throw(o, key, d).unwrap();
}

/// Turns `o` into a dictionary with one property.
fn dictionary<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>) {
    cx.put(o, "first", Local::null()).unwrap();
    props::to_dictionary(cx.rt(), o.bits());
    assert!(shape::is_dictionary(shape::shape_of(o.bits())));
}

/// The base number `i` with no `y` of its own and the text of what it is; `log` counts the calls of its accessors.
fn base<'s>(cx: &mut Cx<'s>, i: usize, log: Local<'s>) -> Option<(&'static str, Local<'s>)> {
    let above = cx.new_object();
    if (7..=9).contains(&i) {
        dictionary(cx, above);
    }
    let o = cx.new_object_with_proto(above);
    let name = match i {
        0 => "plain",
        1 => {
            cx.put(above, "y", Local::int32(7)).unwrap();
            "a data property above"
        }
        2 => {
            accessor_on(cx, above, "y", log);
            "an accessor above"
        }
        3 => {
            read_only_on(cx, above, "y");
            "a read-only property above"
        }
        4 => {
            accessor_on(cx, o, "y", log);
            "an accessor of its own"
        }
        5 => {
            read_only_on(cx, o, "y");
            "a read-only property of its own"
        }
        6 => {
            cx.prevent_extensions(o).unwrap();
            "not extensible"
        }
        7 => "a dictionary above",
        8 => {
            cx.put(above, "y", Local::int32(7)).unwrap();
            "a dictionary above with the key"
        }
        9 => {
            read_only_on(cx, above, "y");
            "a dictionary above that refuses"
        }
        10 => {
            dictionary(cx, o);
            "a dictionary"
        }
        11 => {
            // (an object that is a prototype has a shape of its own)
            let _ = cx.new_object_with_proto(o);
            "a prototype"
        }
        12 => return Some(("an Array", cx.new_array().into())),
        13 => {
            let f = cx.new_builtin_closure(counts, "f", 0, log);
            return Some(("a function", f.into()));
        }
        14 => {
            let (target, handler) = (cx.new_object(), cx.new_object());
            return Some(("a proxy", cx.proxy_create(target, handler).unwrap().into()));
        }
        15 => {
            let (target, handler) = (cx.new_object(), cx.new_object());
            let p = cx.proxy_create(target, handler).unwrap();
            return Some(("a proxy above", cx.new_object_with_proto(p).into()));
        }
        16 => {
            return Some((
                "no prototype",
                cx.new_object_with_proto(Local::null()).into(),
            ));
        }
        17 => {
            for i in 0..20 {
                cx.put(o, format!("k{i}").as_str(), Local::int32(i))
                    .unwrap();
            }
            "more fields than the object has places"
        }
        18 => {
            cx.put(o, "0", Local::int32(1)).unwrap();
            "elements"
        }
        19 => return Some(("a string", cx.new_string("text").unwrap().into())),
        20 => return Some(("a number", Local::int32(5))),
        21 => return Some(("undefined", Local::undefined())),
        22 => return Some(("null", Local::null())),
        _ => return None,
    };
    Some((name, o.into()))
}

/// The value or the text of the error, and then each own key of `o` with its attributes and value.
fn answer<'s>(cx: &mut Cx<'s>, r: JsResult<Local<'s>>, o: Local<'s>, log: Local<'s>) -> String {
    let mut out = match r {
        Ok(v) => cx.display(v),
        Err(t) => {
            let e = cx.catch_exception(t).unwrap();
            let text = cx.get_v(e, "message").unwrap();
            cx.display(text)
        }
    };
    let calls = cx.get_v(log, "calls").unwrap();
    out += &format!(" calls={}", cx.display(calls));
    let Some(o) = o.as_object().filter(|&o| !cx.is_proxy(o)) else {
        return out;
    };
    let keys = cx.own_property_keys(o).unwrap();
    for i in 0..cx.array_length(keys).unwrap() {
        let key = cx.dense_element(keys, i).unwrap();
        let key = cx.to_property_key(key).unwrap();
        let d = cx.get_own_property(o, key).unwrap().unwrap();
        let v = d.value.map(|v| cx.display(v));
        out += &format!(
            " {}={v:?}{:?}{:?}{:?}",
            cx.display(key.value()),
            d.writable,
            d.enumerable,
            d.configurable
        );
    }
    out
}

/// `read_prop` and `write_prop` give what `get_v` and `put` give, for each base: the value or the error, the calls
/// of the accessors, and the properties after it. Twice each: the second one finds the caches full.
#[test]
fn one_property_has_the_steps_of_the_specification() {
    with_cx(|cx| {
        let mut i = 0;
        loop {
            let logs = [cx.new_object(), cx.new_object()].map(|o| -> Local<'_> { o.into() });
            let Some((what, short)) = base(cx, i, logs[0]) else {
                break;
            };
            let (_, twin) = base(cx, i, logs[1]).unwrap();
            for name in ["y", "length", "prototype", "__proto__", "3", "y"] {
                let key = cx.key(name);
                for round in 0..2 {
                    let what = format!("{what}: {name}, round {round}");
                    let kept = cx.kept_prop(short, key).map(|v| cx.display(v));
                    let stored = cx.stored_prop(short, key).map(|v| cx.display(v));
                    assert_eq!(kept, stored, "{what}: kept");
                    if let Some(v) = cx.stored_prop(short, key) {
                        let read = cx.get_v(twin, key).unwrap();
                        assert_eq!(cx.display(v), cx.display(read), "{what}: stored");
                    }
                    let a = cx.read_prop(short, key);
                    let a = answer(cx, a, short, logs[0]);
                    let b = cx.get_v(twin, key);
                    let b = answer(cx, b, twin, logs[1]);
                    assert_eq!(a, b, "{what}: read");
                    let v = Local::int32(round);
                    let a = cx.write_prop(short, key, v).map(|()| Local::null());
                    let a = answer(cx, a, short, logs[0]);
                    let b = cx.put(twin, key, v).map(|()| Local::null());
                    let b = answer(cx, b, twin, logs[1]);
                    assert_eq!(a, b, "{what}: write");
                }
            }
            i += 1;
        }
        assert_eq!(i, 23);
    });
}

fn each_reads<'s>(
    cx: &mut Cx<'s>,
    key: Local<'s, JsKey>,
    objects: &[Local<'s, JsObject>],
    step: &str,
    want: &dyn Fn(usize) -> Option<i32>,
) {
    for _ in 0..3 {
        for (i, &o) in objects.iter().enumerate() {
            let want = want(i);
            let v = cx.read_prop(o.into(), key).unwrap();
            assert_eq!(v.as_int32(), want, "{step}, {i}: read");
            let v = cx.kept_prop(o.into(), key).map(|v| v.as_int32());
            assert!(v.is_none_or(|v| v == want), "{step}, {i}: kept");
        }
    }
}

/// More classes in turn than the table has places, with one class above them: each read is that of its own object after
/// a new property in the middle, a new value above, another prototype and a delete.
#[test]
fn many_classes_with_one_above() {
    with_cx(|cx| {
        let x = cx.key("x");
        let top = cx.new_object();
        cx.put(top, "x", Local::int32(1)).unwrap();
        let above = cx.new_object_with_proto(top);
        // (arrays on the stack: a collection does not see what a Vec holds)
        let classes: [_; 100] = core::array::from_fn(|_| cx.new_object_with_proto(above));
        let objects: [_; 100] = core::array::from_fn(|i| cx.new_object_with_proto(classes[i]));
        each_reads(cx, x, &objects, "new", &|_| Some(1));
        cx.put(top, "x", Local::int32(2)).unwrap();
        each_reads(cx, x, &objects, "another value", &|_| Some(2));
        cx.put(classes[7], "x", Local::int32(7)).unwrap();
        each_reads(cx, x, &objects, "one class has it", &|i| {
            Some(if i == 7 { 7 } else { 2 })
        });
        cx.set_prototype_of(classes[9], Local::null()).unwrap();
        let of = |i| match i {
            7 => Some(7),
            9 => None,
            _ => Some(2),
        };
        each_reads(cx, x, &objects, "one class has nothing above", &of);
        cx.put(above, "x", Local::int32(3)).unwrap();
        each_reads(cx, x, &objects, "in the middle", &|i| {
            of(i).map(|v| if v == 2 { 3 } else { v })
        });
        cx.delete_property_or_throw(above, "x").unwrap();
        cx.delete_property_or_throw(top, "x").unwrap();
        each_reads(cx, x, &objects, "deleted", &|i| (i == 7).then_some(7));
    });
}

static Y: ReadSite = ReadSite::new(30, "y");
static X_IN_THE_SAME_PLACE: ReadSite = ReadSite::new(30, "x");
static PROTOTYPE: ReadSite = ReadSite::new(29, "prototype");

/// A read site has its own answer next to another one with the same number, keeps the `prototype` of a class, and a
/// collection empties it.
#[test]
fn each_read_site_has_its_answer() {
    with_cx(|cx| {
        let o = cx.new_object();
        cx.put(o, "x", Local::int32(1)).unwrap();
        cx.put(o, "y", Local::int32(2)).unwrap();
        let class = cx.new_builtin_closure(counts, "f", 0, Local::null());
        let first = cx.new_object();
        cx.put(class, "prototype", first).unwrap();
        if !is_fast(cx) {
            let v = cx.read_site(&Y, o.into());
            assert!(v.is_none() && cx.read_site(&PROTOTYPE, class.into()).is_none());
            return;
        }
        for round in 0..4 {
            let seen = [&Y, &X_IN_THE_SAME_PLACE, &Y].map(|site| cx.read_site(site, o.into()));
            let seen = seen.map(|v| v.and_then(|v| v.as_int32()));
            assert_eq!(seen, [Some(2), Some(1), Some(2)], "round {round}");
            let proto = cx.read_site(&PROTOTYPE, class.into()).unwrap();
            assert!(proto.is_same_bits(&cx.get(class, "prototype").unwrap()));
            assert!(proto.is_same_bits(&first.value()) == (round < 2));
            if round == 1 {
                let second = cx.new_object();
                cx.put(class, "prototype", second).unwrap();
            }
            if round == 2 {
                cx.collect_garbage();
            }
        }
        for v in [Local::undefined(), Local::null(), Local::int32(1)] {
            assert!(cx.read_site(&Y, v).is_none());
        }
    });
}

/// A read finds each change of the objects above, though the object that had the key is kept.
#[test]
fn a_read_sees_each_change_above() {
    with_cx(|cx| {
        type Change = for<'s> fn(&mut Cx<'s>, Local<'s, JsObject>, Local<'s, JsObject>, Local<'s>);
        // (what `y` reads after each step; the objects: `above`, and `top` above it)
        let steps: [(&str, Change); 10] = [
            ("undefined", |_, _, _, _| ()),
            ("5", |cx, _, top, _| {
                cx.put(top, "y", Local::int32(5)).unwrap()
            }),
            ("6", |cx, _, top, _| {
                cx.put(top, "y", Local::int32(6)).unwrap()
            }),
            ("0.5", |cx, _, top, _| {
                cx.put(top, "y", Local::number(0.5)).unwrap()
            }),
            ("7", |cx, above, _, _| {
                cx.put(above, "y", Local::int32(7)).unwrap()
            }),
            ("0.5", |cx, above, _, _| {
                cx.delete_property_or_throw(above, "y").unwrap()
            }),
            ("101", |cx, _, top, log| accessor_on(cx, top, "y", log)),
            ("8", |cx, _, top, _| {
                let d = PropertyDescriptor::data(Local::int32(8), true, true, true);
                cx.define_property_or_throw(top, "y", d).unwrap();
            }),
            ("undefined", |cx, above, _, _| {
                assert!(cx.set_prototype_of(above, Local::null()).unwrap());
            }),
            ("8", |cx, above, top, _| {
                assert!(cx.set_prototype_of(above, top).unwrap())
            }),
        ];
        let y = cx.key("y");
        for in_dictionary in [false, true] {
            let (top, log) = (cx.new_object(), cx.new_object());
            if in_dictionary {
                dictionary(cx, top);
            }
            let above = cx.new_object_with_proto(top);
            // (an object with a property of its own, one with none, and the prototype itself)
            let full = cx.new_object_with_proto(above);
            cx.put(full, "x", Local::null()).unwrap();
            let bare = cx.new_object_with_proto(above);
            for (i, (expected, change)) in steps.into_iter().enumerate() {
                change(cx, above, top, log.into());
                for o in [full, bare, above, full, bare, above] {
                    let kept = cx.kept_prop(o.into(), y).map(|v| cx.display(v));
                    let at_site = cx.read_site(&Y, o.into()).map(|v| cx.display(v));
                    assert_eq!(at_site, kept, "step {i}: site");
                    let stored = cx.stored_prop(o.into(), y).map(|v| cx.display(v));
                    assert_eq!(kept, stored, "step {i}: kept");
                    if let Some(v) = stored {
                        assert_eq!(v, expected, "step {i}: stored");
                    }
                    cx.put(log, "calls", Local::int32(0)).unwrap();
                    let v = cx.read_prop(o.into(), y).unwrap();
                    assert_eq!(cx.display(v), expected, "step {i}");
                }
            }
            // One of two objects of the same shape gets the key: the other one still has the one above.
            let twin = cx.new_object_with_proto(above);
            for _ in 0..2 {
                let v = cx.kept_prop(twin.into(), y);
                assert_eq!(v.and_then(|v| v.as_int32()), is_fast(cx).then_some(8));
                cx.put(bare, "y", Local::int32(9)).unwrap();
                let v = cx.kept_prop(bare.into(), y);
                assert_eq!(v.and_then(|v| v.as_int32()), v.is_some().then_some(9));
            }
        }
    });
}

/// A write of a double or an object goes into a field that held only small integers, or no object at all.
#[test]
fn a_write_takes_each_kind_of_value() {
    with_cx(|cx| {
        let key = cx.key("n");
        let text = cx.new_string("t").unwrap().into();
        let object: Local<'_> = cx.new_object().into();
        for first in [Local::int32(1), Local::number(0.5), text, object] {
            for second in [
                Local::int32(2),
                Local::number(1.5),
                text,
                object,
                Local::null(),
            ] {
                let o: Local<'_> = cx.new_object().into();
                cx.write_prop(o, key, first).unwrap();
                cx.write_prop(o, key, second).unwrap();
                let got = cx.read_prop(o, key).unwrap();
                assert!(cx.is_strictly_equal(got, second));
            }
        }
    });
}

/// A model with the keys [`KEYS`].
fn model<'s>(cx: &mut Cx<'s>) -> Local<'s, JsObject> {
    let above = cx.new_object();
    let fields = KEYS.map(|k| (cx.key(k), Local::null()));
    cx.new_template(above, &fields)
}

fn values<'s>() -> [Local<'s>; 3] {
    [Local::int32(1), Local::number(2.5), Local::null()]
}

/// The puts of a plan give what the same `put`s give, or the plan says nothing: for each base, twice.
#[test]
fn a_plan_has_the_result_of_its_puts() {
    with_cx(|cx| {
        let like = model(cx);
        let mut planned = Vec::new();
        for i in 0.. {
            let mut what = "";
            for _ in 0..2 {
                let logs = [cx.new_object(), cx.new_object()].map(|o| -> Local<'_> { o.into() });
                let Some((name, short)) = base(cx, i, logs[0]) else {
                    break;
                };
                what = name;
                let (_, twin) = base(cx, i, logs[1]).unwrap();
                let Some(puts) = cx.plan_puts(short, like, 0) else {
                    continue;
                };
                for (i, k) in KEYS.iter().enumerate() {
                    let (a, b) = (cx.above(&puts, i).unwrap(), cx.get_v(twin, *k).unwrap());
                    assert_eq!(cx.display(a), cx.display(b), "{what}: {k} before the puts");
                }
                assert!(cx.above(&puts, KEYS.len()).is_none());
                assert!(
                    !cx.run_puts(&puts, &values()[..2]),
                    "{what}: too few values"
                );
                assert!(cx.run_puts(&puts, &values()));
                for (k, v) in KEYS.iter().zip(values()) {
                    cx.put(twin, *k, v).unwrap();
                }
                let none = Ok(Local::null());
                let (a, b) = (
                    answer(cx, Ok(Local::null()), short, logs[0]),
                    answer(cx, none, twin, logs[1]),
                );
                assert_eq!(a, b, "{what}");
                assert!(!cx.run_puts(&puts, &values()), "{what}: twice");
                assert!(cx.above(&puts, 0).is_none());
                if planned.last() != Some(&what) {
                    planned.push(what);
                }
            }
            if what.is_empty() {
                break;
            }
        }
        let all = [
            "plain",
            "a data property above",
            "a dictionary above",
            "no prototype",
            "more fields than the object has places",
        ];
        let expected: &[&str] = if is_fast(cx) { &all } else { &[] };
        assert_eq!(planned, expected);
    });
}

/// No plan is good after a change that decides one of its puts: a kept one is not found, and one that the
/// caller holds does nothing.
#[test]
fn a_change_ends_a_plan() {
    with_cx(|cx| {
        if !is_fast(cx) {
            return;
        }
        type Change = for<'s> fn(&mut Cx<'s>, Local<'s, JsObject>, Local<'s, JsObject>, Local<'s>);
        let changes: [(&str, bool, Change); 7] = [
            ("an accessor above", false, |cx, above, _, log| {
                accessor_on(cx, above, "y", log);
            }),
            ("read-only above", false, |cx, above, _, _| {
                read_only_on(cx, above, "y")
            }),
            ("a new value above", true, |cx, above, _, _| {
                cx.put(above, "z", Local::int32(3)).unwrap();
            }),
            ("another prototype above", false, |cx, above, _, log| {
                let top = cx.new_object();
                accessor_on(cx, top, "y", log);
                assert!(cx.set_prototype_of(above, top).unwrap());
            }),
            ("another prototype", false, |cx, _, o, log| {
                let top = cx.new_object();
                accessor_on(cx, top, "y", log);
                assert!(cx.set_prototype_of(o, top).unwrap());
            }),
            ("a key of its own", false, |cx, _, o, _| {
                cx.put(o, "y", Local::int32(3)).unwrap();
            }),
            ("not extensible", false, |cx, _, o, _| {
                assert!(cx.prevent_extensions(o).unwrap());
            }),
        ];
        for in_dictionary in [false, true] {
            for (what, plans_after, change) in changes {
                let (like, log) = (model(cx), cx.new_object());
                let above = cx.new_object();
                if in_dictionary {
                    dictionary(cx, above);
                }
                let o = cx.new_object_with_proto(above);
                let held = cx.plan_puts(o.into(), like, 0).unwrap();
                assert!(cx.plan_puts(o.into(), like, 0).is_some(), "{what}: kept");
                change(cx, above, o, log.into());
                assert!(!cx.run_puts(&held, &values()), "{what}: held");
                assert!(cx.above(&held, 0).is_none(), "{what}: held");
                let after = cx.plan_puts(o.into(), like, 0);
                // (a dictionary with one of the keys has no plan)
                assert_eq!(after.is_some(), plans_after && !in_dictionary, "{what}");
                let calls = cx.get(log, "calls").unwrap();
                assert!(calls.is_undefined(), "{what}: ran code");
            }
        }
    });
}

/// Two objects above that have keys of the model, and a model with too many keys: no plan.
#[test]
fn a_plan_has_limits() {
    with_cx(|cx| {
        let like = model(cx);
        let top = cx.new_object();
        cx.put(top, "x", Local::int32(1)).unwrap();
        let above = cx.new_object_with_proto(top);
        cx.put(above, "y", Local::int32(2)).unwrap();
        let o = cx.new_object_with_proto(above);
        assert!(cx.plan_puts(o.into(), like, 0).is_none());
        // (the nearer one has both: the other is not asked)
        cx.put(above, "x", Local::int32(3)).unwrap();
        let plan = cx.plan_puts(o.into(), like, 0);
        assert_eq!(plan.is_some(), is_fast(cx));
        if let Some(plan) = plan {
            assert!(plan.holder().is_some_and(|h| h.is_same_bits(&above)));
            assert_eq!(cx.above(&plan, 0).and_then(|v| v.as_int32()), Some(3));
        }
        let o = cx.new_object();
        for (n, plans) in [(MOST_PUT, true), (MOST_PUT + 1, false)] {
            let mut fields = [(cx.key("f"), Local::null()); MOST_PUT + 1];
            for (i, field) in fields.iter_mut().enumerate() {
                field.0 = cx.key(&format!("f{i}"));
            }
            let above = cx.new_object();
            let like = cx.new_template(above, &fields[..n]);
            let plan = cx.plan_puts(o.into(), like, 0);
            assert_eq!(plan.is_some(), plans && is_fast(cx), "{n} keys");
        }
    });
}

/// The same for a read: more prototypes and keys than places.
#[test]
fn each_prototype_has_its_answer() {
    in_modes(&[(false, true), (false, false)], |cx| {
        let objects = cx.new_array();
        for i in 0..100 {
            let above = cx.new_object();
            for k in 0..3 {
                let v = Local::int32(10 * i + k);
                cx.put(above, format!("k{k}").as_str(), v).unwrap();
            }
            let o = cx.new_object_with_proto(above);
            cx.create_data_property_index_or_throw(objects, i as u64, o)
                .unwrap();
        }
        for round in 0..3 {
            for i in 0..100 {
                let o = cx.dense_element(objects, i).unwrap();
                for k in 0..4 {
                    let key = cx.key(&format!("k{k}"));
                    let v = cx.read_prop(o, key).unwrap().as_int32();
                    assert_eq!(v, (k < 3).then_some(10 * i as i32 + k));
                }
            }
            if round == 1 {
                cx.collect_garbage();
            }
        }
    });
}

/// A plan for an object that has the first key itself: that one is not written.
#[test]
fn a_plan_leaves_the_own_keys_alone() {
    with_cx(|cx| {
        let above = cx.new_object();
        cx.put(above, "x", Local::int32(5)).unwrap();
        for (keys, own, plans) in [
            (&["x"][..], 1, true),
            (&["more", "x"], 1, true),
            (&["x", "y"], 1, false),
            (&["y"], 1, false),
            (&[], 1, false),
            (&["y", "x"], 2, true),
            (&["x", "y", "z"], 3, false),
        ] {
            // (each model goes with one number)
            let like = model(cx);
            let make = |cx: &mut Cx<'_>| {
                let o = cx.new_object_with_proto(Cx::local::<JsObject>(above.bits()));
                for k in keys {
                    cx.put(o, *k, Local::int32(8)).unwrap();
                }
                o.bits()
            };
            for _ in 0..2 {
                let o: Local<'_, JsObject> = Cx::local(make(cx));
                let twin: Local<'_, JsObject> = Cx::local(make(cx));
                let puts = cx.plan_puts(o.into(), like, own);
                assert_eq!(puts.is_some(), plans && is_fast(cx), "{keys:?}");
                let Some(puts) = puts else { continue };
                assert_eq!(cx.above(&puts, 0).and_then(|v| v.as_int32()), Some(5));
                assert!(!cx.run_puts(&puts, &values()));
                assert!(cx.run_puts(&puts, &values()[own..]));
                for (k, v) in KEYS.iter().zip(values()).skip(own) {
                    cx.put(twin, *k, v).unwrap();
                }
                let log = cx.new_object().into();
                let a = answer(cx, Ok(Local::null()), o.into(), log);
                assert_eq!(
                    a,
                    answer(cx, Ok(Local::null()), twin.into(), log),
                    "{keys:?}"
                );
            }
        }
        // A read-only property above is no difference for a key that gets no put; an accessor has no value.
        for (accessor, plans) in [(false, true), (true, false)] {
            let (like, above, log) = (model(cx), cx.new_object(), cx.new_object());
            let o = cx.new_object_with_proto(above);
            cx.put(o, "x", Local::null()).unwrap();
            match accessor {
                true => accessor_on(cx, above, "x", log.into()),
                false => read_only_on(cx, above, "x"),
            }
            let puts = cx.plan_puts(o.into(), like, 1);
            assert_eq!(puts.is_some(), plans && is_fast(cx));
        }
    });
}

/// More pairs than places: each gives its own answer, before and after a collection.
#[test]
fn each_class_has_its_plan() {
    in_modes(&[(false, true), (false, false)], |cx| {
        let like = model(cx);
        let protos = cx.new_array();
        for i in 0..200 {
            let above = cx.new_object();
            cx.put(above, "z", Local::int32(i)).unwrap();
            cx.create_data_property_index_or_throw(protos, i as u64, above)
                .unwrap();
        }
        for round in 0..3 {
            for i in 0..200 {
                let above = cx.dense_element(protos, i).unwrap();
                let o = cx.new_instance(above);
                let Some(plan) = cx.plan_puts(o.into(), like, 0) else {
                    assert!(!is_fast(cx));
                    continue;
                };
                assert_eq!(
                    cx.above(&plan, 2).and_then(|v| v.as_int32()),
                    Some(i as i32)
                );
                assert!(cx.run_puts(&plan, &values()));
                let o_above = cx.get_prototype_of(o).unwrap();
                assert!(o_above.is_same_bits(&above));
                assert_eq!(cx.get(o, "x").unwrap().as_int32(), Some(1));
            }
            if round == 1 {
                cx.collect_garbage();
            }
        }
    });
}

/// The `y` that a plan sees above a new object of a new class (with a `y` of its own if `own`) below `library`.
fn see<'s>(
    cx: &mut Cx<'s>,
    library: Local<'s, JsObject>,
    like: Local<'s, JsObject>,
    own: bool,
) -> Option<Option<i32>> {
    let class = cx.new_object_with_proto(library);
    if own {
        cx.put(class, "y", Local::int32(8)).unwrap();
    }
    let o = cx.new_object_with_proto(class);
    let plan = cx.plan_puts(o.into(), like, 0)?;
    let y = cx.above(&plan, 1).unwrap().as_int32();
    assert!(cx.above(&plan, 0).unwrap().is_undefined());
    assert!(cx.run_puts(&plan, &values()));
    Some(y)
}

/// What one library class tells about the keys is found once for all classes below it. A class between with a key of
/// its own, and each change of the library class, is seen by the next plan.
#[test]
fn classes_share_what_is_above() {
    with_cx(|cx| {
        let like = model(cx);
        let log = cx.new_object();
        for change in 0..5 {
            let library = cx.new_object();
            cx.put(library, "y", Local::int32(7)).unwrap();
            let like_js = |cx: &Cx<'_>, y: Option<Option<i32>>| match is_fast(cx) {
                true => y,
                false => None,
            };
            for _ in 0..3 {
                let seen = see(cx, library, like, false);
                assert_eq!(seen, like_js(cx, Some(Some(7))));
                let seen = see(cx, library, like, true);
                assert_eq!(seen, like_js(cx, Some(Some(8))));
            }
            // An object that is the library class itself has the key: no plan.
            assert!(cx.plan_puts(library.into(), like, 0).is_none());
            let after = match change {
                0 => {
                    cx.put(library, "y", Local::int32(9)).unwrap();
                    Some(Some(9))
                }
                1 => {
                    cx.delete_property_or_throw(library, "y").unwrap();
                    Some(None)
                }
                2 => {
                    accessor_on(cx, library, "y", log.into());
                    None
                }
                3 => {
                    read_only_on(cx, library, "y");
                    None
                }
                _ => {
                    // (it is a prototype already, so it is no dictionary after that)
                    let above = cx.new_object();
                    assert!(cx.set_prototype_of(library, above).unwrap());
                    Some(Some(7))
                }
            };
            for _ in 0..3 {
                let seen = see(cx, library, like, false);
                assert_eq!(seen, like_js(cx, after), "change {change}");
            }
        }
        assert!(cx.get(log, "calls").unwrap().is_undefined());
    });
}

/// `fields_like` takes an object whose first fields are those of the model, whatever comes after them, and says
/// nothing for all others; an access after a change of the shape does nothing.
#[test]
fn fields_are_those_of_the_model() {
    with_cx(|cx| {
        let like = model(cx);
        let make = |cx: &mut Cx<'_>, keys: &[&str]| {
            let above = cx.new_object();
            let o = cx.new_object_with_proto(above);
            for (i, k) in keys.iter().enumerate() {
                cx.put(o, *k, Local::int32(i as i32)).unwrap();
            }
            o.bits()
        };
        let many: Vec<String> = (0..30).map(|i| format!("m{i}")).collect();
        let long: Vec<&str> = KEYS.into_iter().chain(many.iter().map(|s| &**s)).collect();
        let cases: [(&[&str], bool); 7] = [
            (&KEYS, true),
            (&["x", "y", "z", "more"], true),
            (&["x", "y"], false),
            (&["y", "x", "z"], false),
            (&["more", "x", "y", "z"], false),
            (&[], false),
            (&long, true),
        ];
        for (keys, takes) in cases {
            let o: Local<'_> = Cx::local(make(cx, keys));
            let f = cx.fields_like(o, like);
            assert_eq!(f.is_some(), takes && is_fast(cx), "{keys:?}");
            let Some(f) = f else { continue };
            assert_eq!(cx.field(&f, 2).and_then(|v| v.as_int32()), Some(2));
            assert!(cx.set_field(&f, 1, Local::number(0.5)));
            assert_eq!(cx.get_v(o, "y").unwrap().as_number(), Some(0.5));
            assert!(cx.field(&f, 3).is_none() && !cx.set_field(&f, 3, Local::null()));
            let o = o.as_object().unwrap();
            cx.delete_property_or_throw(o, "x").unwrap();
            assert!(cx.field(&f, 1).is_none() && !cx.set_field(&f, 1, Local::null()));
            assert_eq!(cx.get(o, "y").unwrap().as_number(), Some(0.5));
        }
        // Other attributes, an accessor and other kinds of objects.
        let o: Local<'_, JsObject> = Cx::local(make(cx, &KEYS));
        read_only_on(cx, o, "y");
        assert!(cx.fields_like(o.into(), like).is_none());
        let log = cx.new_object().into();
        let o: Local<'_, JsObject> = Cx::local(make(cx, &KEYS));
        accessor_on(cx, o, "y", log);
        assert!(cx.fields_like(o.into(), like).is_none());
        let a = cx.new_array();
        for k in KEYS {
            cx.put(a, k, Local::null()).unwrap();
        }
        for v in [a.into(), Local::null(), Local::int32(1)] {
            assert!(cx.fields_like(v, like).is_none());
        }
    });
}

/// Each function of a model has the keys of `function name() {}; name[key] = ..`, data and a `prototype` of its own.
#[test]
fn functions_of_a_model() {
    with_cx(|cx| {
        fn table(t: &mut HostTable) {
            t.method("wrapper", 3, counts).constructs();
            t.method("plain", 0, counts);
        }
        let (parts, x) = (cx.new_object(), cx.key("x"));
        cx.define_host_members(parts, table, Local::null()).unwrap();
        // A function with no `prototype` and one of the language are no models.
        for name in ["plain", "toString"] {
            let f = cx.get(parts, name).unwrap().as_function().unwrap();
            assert!(cx.closure_model(f, x).is_none(), "{name}");
        }
        let f = cx.get(parts, "wrapper").unwrap().as_function().unwrap();
        let model = cx.closure_model(f, x).unwrap();
        for step in 0..3 {
            let (log, last) = (cx.new_object(), cx.new_object());
            let g = cx.new_closure_like(model, log.into(), last.into()).unwrap();
            let h = cx
                .new_closure_like(model, Local::null(), Local::int32(step))
                .unwrap();
            let keys = cx.own_property_keys(g).unwrap();
            for (i, key) in ["length", "name", "prototype", "x"].into_iter().enumerate() {
                let own = cx.get_index(keys, i as u64).unwrap();
                assert_eq!(cx.display(own), key);
            }
            assert_eq!(cx.array_length(keys), Some(4));
            assert_eq!(cx.get(g, "length").unwrap().as_int32(), Some(3));
            let text = cx.get(g, "name").unwrap();
            assert_eq!(cx.display(text), "wrapper");
            assert!(cx.get(g, x).unwrap().is_same_bits(&last.value()));
            cx.call(g, Local::undefined(), &[]).unwrap();
            assert_eq!(cx.get(log, "calls").unwrap().as_int32(), Some(1));
            // `prototype` is no lazy one, and no other function has it.
            let (p, q) = (
                cx.get(g, "prototype").unwrap(),
                cx.get(h, "prototype").unwrap(),
            );
            assert!(p.is_object() && !p.is_same_bits(&q));
            assert!(cx.get_v(p, "constructor").unwrap().is_same_bits(&g.value()));
            assert!(cx.get_v(q, "constructor").unwrap().is_same_bits(&h.value()));
            // What a program does to one of them is not seen in the next one.
            let renamed = cx.new_string("other").unwrap();
            let d = PropertyDescriptor::data(renamed.into(), false, false, true);
            cx.define_property_or_throw(g, "name", d).unwrap();
            cx.delete_property_or_throw(g, "length").unwrap();
            cx.put(g, "x", Local::number(0.5)).unwrap();
            cx.put(g, "prototype", Local::null()).unwrap();
            cx.put(p.as_object().unwrap(), "constructor", Local::int32(1))
                .unwrap();
        }
    });
}

/// The last put of a function of a model is a `[[Set]]`: a setter above runs, a read-only property refuses it, and a
/// plain value above is no difference.
#[test]
fn a_function_of_a_model_with_the_key_above() {
    with_cx(|cx| {
        fn table(t: &mut HostTable) {
            t.method("wrapper", 0, counts).constructs();
        }
        let (parts, x) = (cx.new_object(), cx.key("x"));
        cx.define_host_members(parts, table, Local::null()).unwrap();
        let f = cx.get(parts, "wrapper").unwrap().as_function().unwrap();
        let model = cx.closure_model(f, x).unwrap();
        let above = cx.get_prototype_of(f).unwrap().as_object().unwrap();
        let top = cx.get_prototype_of(above).unwrap().as_object().unwrap();
        for holder in [above, top] {
            for step in 0..4 {
                let log = cx.new_object();
                match step {
                    0 => (),
                    1 => cx.put(holder, "x", Local::int32(1)).unwrap(),
                    2 => accessor_on(cx, holder, "x", log.into()),
                    _ => read_only_on(cx, holder, "x"),
                }
                for round in 1..=3 {
                    let g = cx.new_closure_like(model, Local::null(), Local::int32(7));
                    if step == 3 {
                        let Err(t) = g else { panic!("read-only") };
                        let e = cx.catch_exception(t).unwrap();
                        let name = cx.get_v(e, "name").unwrap();
                        assert_eq!(cx.display(name), "TypeError");
                        continue;
                    }
                    let keys = cx.own_property_keys(g.unwrap()).unwrap();
                    assert_eq!(cx.array_length(keys), Some(if step == 2 { 3 } else { 4 }));
                    let calls = cx.get(log, "calls").unwrap().as_int32();
                    assert_eq!(calls, (step == 2).then_some(round));
                }
                let _ = cx.delete_property_or_throw(holder, "x");
            }
        }
    });
}

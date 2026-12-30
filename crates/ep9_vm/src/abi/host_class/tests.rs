use super::*;
use crate::tests::{config, isolate, on_big_stack};
use crate::{Args, Dispatch, Isolate};

/// Runs `f` in a fresh isolate, plain and with a collection before every allocation.
fn with_cx(f: fn(&mut Cx<'_>)) {
    for stress in [false, true] {
        on_big_stack(move || {
            let mut iso = isolate(config(Dispatch::DEFAULT, stress));
            {
                let iso: &mut Isolate = &mut iso;
                f(&mut Cx::new(&mut iso.cx));
            }
            iso.collect_garbage();
            iso.verify_heap().unwrap();
        });
    }
}

/// The closure data's item 0.
fn first<'s>(cx: &mut Cx<'s>, _: Local<'s>, args: Args<'s>, _: Local<'s>) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    cx.get_v(data, "0")
}

/// An object with the prototype of the new.target and the field `made`.
fn construct<'s>(
    cx: &mut Cx<'s>,
    _: Local<'s>,
    _: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(target) = new_target.as_object() else {
        return Err(cx.throw_type_error("no new"));
    };
    let proto = cx.get_prototype_from_constructor(target, IntrinsicId::ObjectPrototype)?;
    let o = cx.new_object_with_proto(proto);
    cx.create_data_property_or_throw(o, "made", Local::int32(1))?;
    Ok(o.into())
}

/// The constructor of a child class: the parent's object with one more field.
fn construct_child<'s>(
    cx: &mut Cx<'s>,
    _: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(class) = args.callee().as_object() else {
        return Err(cx.throw_type_error("no callee"));
    };
    let o = cx.construct_super(class, &[args.get(0)], new_target)?;
    cx.create_data_property_or_throw(o, "child", Local::int32(2))?;
    Ok(o.into())
}

const WE: PropAttrs = PropAttrs {
    writable: true,
    enumerable: true,
    configurable: false,
};

fn parent(t: &mut HostTable) {
    // (Inside of the function: the golden of the public names reads each type of a file.)
    /// The form of `item`: the closure data's item 0 for an int32 receiver only.
    struct Item;
    impl HostForm for Item {
        fn answer<'s>(
            cx: &mut Cx<'s>,
            this: Local<'s>,
            data: Local<'s>,
            _: Local<'s>,
        ) -> Option<Local<'s>> {
            this.as_int32()?;
            cx.dense_element(data.as_object()?, 0)
        }
    }

    t.class("Parent", 1, construct);
    t.method("run", 2, first).enumerable();
    t.getter("item", first).short_getter::<Item>();
    t.accessor("both", first, first).enumerable();
    t.method(HostKey::For("host.table"), 0, first);
    t.method(WellKnownSymbol::ITERATOR, 0, first);
    t.method(HostKey::Item(1), 0, first).named("hidden");
    t.same("again", "run").attrs(WE);
    t.text(WellKnownSymbol::TO_STRING_TAG, "Parent");
    t.item("value", 0);
    t.on_class();
    t.number("ONE", 1.0).enumerable();
    t.boolean("yes", true);
    t.method("make", 0, first);
    t.on_prototype();
    t.method("last", 0, first).constructs();
}

fn child(t: &mut HostTable) {
    t.class("Child", 0, construct_child);
}

fn old(t: &mut HostTable) {
    t.function_class("Old", 0, construct);
    t.getter("x", first).named("").constructs();
    t.constructor();
}

fn module(t: &mut HostTable) {
    t.method("open", 3, first).enumerable();
    t.item("Class", 0).enumerable();
}

/// A record with the text "zero" and a symbol.
fn data<'s>(cx: &mut Cx<'s>) -> Local<'s> {
    let text = cx.new_string("sym").unwrap();
    let symbol = cx.new_symbol(text).unwrap();
    let zero = cx.new_string("zero").unwrap();
    cx.new_record(&[zero.into(), symbol.into()]).into()
}

/// "key:attributes=value" of each own key of `o`; a function gives its name and length.
fn shape_of<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> Vec<String> {
    let mut out = Vec::new();
    let keys = cx.own_property_keys(o).unwrap();
    for i in 0..cx.array_length(keys).unwrap() {
        let key = cx.dense_element(keys, i).unwrap();
        let key = cx.to_property_key(key).unwrap();
        let d = cx.get_own_property(o, key).unwrap().unwrap();
        let mark = |on: Option<bool>, c: char| if on == Some(true) { c } else { '-' };
        let attrs: String = [
            mark(d.writable, 'w'),
            mark(d.enumerable, 'e'),
            mark(d.configurable, 'c'),
        ]
        .iter()
        .collect();
        let mut show = |v: Option<Local<'s>>| match v {
            Some(v) if v.is_callable() => {
                let (name, length) = (cx.get_v(v, "name").unwrap(), cx.get_v(v, "length").unwrap());
                format!("{}/{}", cx.display(name), cx.display(length))
            }
            Some(v) => cx.display(v),
            None => String::new(),
        };
        let v = match d.value {
            Some(v) => show(Some(v)),
            None => format!("{}+{}", show(d.get), show(d.set)),
        };
        out.push(format!("{}:{attrs}={v}", cx.display(key.value())));
    }
    out
}

/// Each kind of member has its key, name, length, attributes and place.
#[test]
fn a_table_gives_each_member() {
    with_cx(|cx| {
        let data = data(cx);
        let class = cx.new_host_class(parent, data, None).unwrap();
        let proto = cx.get(class, "prototype").unwrap().as_object().unwrap();
        assert_eq!(
            shape_of(cx, proto),
            [
                "constructor:w-c=Parent/1",
                "run:wec=run/2",
                "item:--c=get item/0+undefined",
                "both:-ec=get both/0+set both/1",
                "again:we-=run/2",
                "value:w-c=zero",
                "last:w-c=last/0",
                "Symbol(host.table):w-c=[host.table]/0",
                "Symbol(Symbol.iterator):w-c=[Symbol.iterator]/0",
                "Symbol(sym):w-c=hidden/0",
                "Symbol(Symbol.toStringTag):--c=Parent",
            ]
        );
        assert_eq!(
            shape_of(cx, class.into()),
            [
                "length:--c=1",
                "name:--c=Parent",
                "prototype:---=object",
                "ONE:-e-=1",
                "yes:---=true",
                "make:w-c=make/0",
            ]
        );
        let text = cx.function_source_text(class).unwrap().unwrap();
        assert_eq!(
            cx.to_rust_string(text).unwrap(),
            "class Parent { [native code] }"
        );
        // A refused write names the object, as in JS code.
        cx.put(class, "own", Local::int32(1)).unwrap();
        let t = cx.put(class, "ONE", Local::int32(2)).unwrap_err();
        let e = cx.catch_exception(t).unwrap();
        let text = cx.get_v(e, "message").unwrap();
        assert_eq!(
            cx.display(text),
            "Cannot assign to read only property 'ONE' of object 'class Parent { [native code] }'"
        );
        let last = cx.get(proto, "last").unwrap();
        assert!(cx.is_constructor(last) && cx.function_source_text(last).unwrap().is_none());
        let run = cx.get(proto, "run").unwrap();
        assert!(!cx.is_constructor(run));
        let v = cx.call(run, Local::undefined(), &[]).unwrap();
        assert_eq!(cx.display(v), "zero");
        // The form answers one receiver, the host function the others.
        for this in [Local::int32(1), Local::null()] {
            let d = cx.get_own_property(proto, "item").unwrap().unwrap();
            let v = cx.call(d.get.unwrap(), this, &[]).unwrap();
            assert_eq!(cx.display(v), "zero");
        }
        let v = cx.get(proto, "item").unwrap();
        assert_eq!(cx.display(v), "zero");
    });
}

/// `extends`: both chains, and the constructor of the child calls the parent that it has now.
#[test]
fn a_child_class_makes_the_object_of_its_parent() {
    with_cx(|cx| {
        let data = data(cx);
        let up = cx.new_host_class(parent, data, None).unwrap();
        let down = cx.new_host_class(child, data, Some(up)).unwrap();
        assert!(cx.get_prototype_of(down).unwrap().is_same_bits(&up));
        let o = cx.construct(down, &[], down).unwrap();
        assert_eq!(shape_of(cx, o), ["made:wec=1", "child:wec=2"]);
        let run = cx.get(o, "run").unwrap();
        assert!(run.is_callable());
        cx.set_prototype_of(down, Local::null()).unwrap();
        let t = cx.construct(down, &[], down).unwrap_err();
        let e = cx.catch_exception(t).unwrap();
        let text = cx.get_v(e, "message").unwrap();
        assert_eq!(
            cx.display(text),
            "Super constructor null is not a constructor"
        );
    });
}

/// A function of the old kind, and members on an object that exists. A second use of a table takes the
/// same infos.
#[test]
fn an_old_function_and_a_module() {
    with_cx(|cx| {
        let data = data(cx);
        for _ in 0..2 {
            let f = cx.new_host_class(old, data, None).unwrap();
            assert_eq!(
                shape_of(cx, f.into()),
                ["length:--c=0", "name:--c=Old", "prototype:w--=object"]
            );
            assert!(cx.function_source_text(f).unwrap().is_none());
            let proto = cx.get(f, "prototype").unwrap().as_object().unwrap();
            assert_eq!(
                shape_of(cx, proto),
                ["x:--c=/0+undefined", "constructor:w-c=Old/0"]
            );
            let exports = cx.new_object();
            cx.define_host_members(exports, module, data).unwrap();
            assert_eq!(shape_of(cx, exports), ["open:wec=open/3", "Class:wec=zero"]);
        }
        assert_eq!(cx.rt().host_tables.0.borrow().len(), 2);
        let none = cx.new_host_class(module, data, None);
        assert!(none.is_err());
        let t = none.unwrap_err();
        cx.catch_exception(t).unwrap();
    });
}

/// `HostMember::short_getter_gc` and `HostMember::short_with_data` (0, 1 and 2 arguments), plain and
/// under `--gc-stress`: hit, decline, bare call, cross-realm, setter-only, and getter installed as a setter.
#[test]
fn short_getter_gc_and_short_with_data() {
    with_cx(|cx| {
        fn full_get<'s>(
            cx: &mut Cx<'s>,
            this: Local<'s>,
            args: Args<'s>,
            _: Local<'s>,
        ) -> JsResult<Local<'s>> {
            let data = cx.closure_data(args.callee());
            if !args.is_empty() {
                // When installed as a setter, record the assigned argument in `this.seen`.
                if let Some(o) = this.as_object() {
                    cx.put(o, "seen", args.get(0))?;
                }
                return Ok(Local::undefined());
            }
            let tag = cx.get_v(data, "0")?;
            let id = cx.get_v(this, "id")?;
            let mid = cx.to_string(tag)?;
            let sep = cx.new_string(":")?;
            let tail = cx.to_string(id)?;
            Ok(cx.concat_all(&[mid, sep, tail])?.into())
        }
        fn full_call<'s>(
            cx: &mut Cx<'s>,
            this: Local<'s>,
            args: Args<'s>,
            _: Local<'s>,
        ) -> JsResult<Local<'s>> {
            let tag = cx.get_v(cx.closure_data(args.callee()), "0")?;
            let kind = if this.is_undefined() { "bare" } else { "recv" };
            let parts = [
                cx.new_string(kind)?,
                cx.new_string(":")?,
                cx.to_string(tag)?,
                cx.new_string(":")?,
                cx.to_string(args.get(0))?,
                cx.new_string(":")?,
                cx.to_string(args.get(1))?,
            ];
            Ok(cx.concat_all(&parts)?.into())
        }
        fn noop_set<'s>(
            _: &mut Cx<'s>,
            _: Local<'s>,
            _: Args<'s>,
            _: Local<'s>,
        ) -> JsResult<Local<'s>> {
            Ok(Local::undefined())
        }

        thread_local! {
            static GET_HITS: core::cell::Cell<usize> = const { core::cell::Cell::new(0) };
        }
        struct AllocGet;
        impl HostForm for AllocGet {
            fn answer<'s>(
                cx: &mut Cx<'s>,
                this: Local<'s>,
                data: Local<'s>,
                _: Local<'s>,
            ) -> Option<Local<'s>> {
                GET_HITS.with(|h| h.set(h.get() + 1));
                let id_key = cx.as_key(cx.dense_element(data.as_object()?, 1)?)?;
                let n = cx.stored_prop(this, id_key)?.as_int32()?;
                let tag = cx.dense_element(data.as_object()?, 0)?.as_string()?;
                let tail = cx.new_string(&format!(":{n}")).ok()?;
                cx.string_concat(tag, tail).ok().map(Into::into)
            }
        }
        struct Data0;
        impl HostDataForm for Data0 {
            fn answer<'s>(
                cx: &mut Cx<'s>,
                data: Local<'s>,
                this: Local<'s>,
                a: Local<'s>,
                b: Local<'s>,
            ) -> Option<Local<'s>> {
                if !a.is_undefined() || !b.is_undefined() {
                    return None;
                }
                let kind = if this.is_undefined() { "bare" } else { "recv" };
                let tag = cx.dense_element(data.as_object()?, 0)?.as_string()?;
                let head = cx.new_string(&format!("{kind}:")).ok()?;
                let tail = cx.new_string(":undefined:undefined").ok()?;
                cx.concat_all(&[head, tag, tail]).ok().map(Into::into)
            }
        }
        struct Data1;
        impl HostDataForm for Data1 {
            fn answer<'s>(
                cx: &mut Cx<'s>,
                data: Local<'s>,
                this: Local<'s>,
                a: Local<'s>,
                b: Local<'s>,
            ) -> Option<Local<'s>> {
                if !b.is_undefined() {
                    return None;
                }
                let x = a.as_int32()?;
                let kind = if this.is_undefined() { "bare" } else { "recv" };
                let tag = cx.dense_element(data.as_object()?, 0)?.as_string()?;
                let head = cx.new_string(&format!("{kind}:")).ok()?;
                let tail = cx.new_string(&format!(":{x}:undefined")).ok()?;
                cx.concat_all(&[head, tag, tail]).ok().map(Into::into)
            }
        }
        struct Data2;
        impl HostDataForm for Data2 {
            fn answer<'s>(
                cx: &mut Cx<'s>,
                data: Local<'s>,
                this: Local<'s>,
                a: Local<'s>,
                b: Local<'s>,
            ) -> Option<Local<'s>> {
                let (x, y) = (a.as_int32()?, b.as_int32()?);
                let kind = if this.is_undefined() { "bare" } else { "recv" };
                let tag = cx.dense_element(data.as_object()?, 0)?.as_string()?;
                let head = cx.new_string(&format!("{kind}:")).ok()?;
                let tail = cx.new_string(&format!(":{x}:{y}")).ok()?;
                cx.concat_all(&[head, tag, tail]).ok().map(Into::into)
            }
        }

        fn table(t: &mut HostTable) {
            t.class("LeafData", 0, construct);
            t.getter("g", full_get).short_getter_gc::<AllocGet>();
            t.method("m0", 0, full_call).short_with_data::<Data0>(0);
            t.method("m1", 1, full_call).short_with_data::<Data1>(1);
            t.method("m2", 2, full_call).short_with_data::<Data2>(2);
        }

        let zero = cx.new_string("zero").unwrap();
        let id_str = cx.key("id").value();
        let d = cx.new_record(&[zero.into(), id_str]);
        let class = cx.new_host_class(table, d, None).unwrap();
        let proto = cx.get(class, "prototype").unwrap().as_object().unwrap();
        let setter = cx.new_builtin_closure(noop_set, "set onlySet", 1, d);
        assert!(
            cx.define_own_property(
                proto,
                "onlySet",
                crate::PropertyDescriptor {
                    set: Some(setter.into()),
                    configurable: Some(true),
                    ..crate::PropertyDescriptor::default()
                },
            )
            .unwrap()
        );

        // Getter hit (through property read -> call_accessor -> getter_form) and decline.
        let hit_obj = cx.new_object_with_proto(proto);
        cx.put(hit_obj, "id", Local::int32(7)).unwrap();
        GET_HITS.with(|h| h.set(0));
        let v = cx.get(hit_obj, "g").unwrap();
        assert_eq!(cx.display(v), "zero:7");
        assert_eq!(GET_HITS.with(|h| h.get()), 1);

        let miss_obj = cx.new_object_with_proto(proto);
        let text = cx.new_string("str").unwrap();
        cx.put(miss_obj, "id", text).unwrap();
        GET_HITS.with(|h| h.set(0));
        let v = cx.get(miss_obj, "g").unwrap();
        assert_eq!(cx.display(v), "zero:str");
        assert_eq!(GET_HITS.with(|h| h.get()), 1);
        assert!(cx.get(hit_obj, "onlySet").unwrap().is_undefined());

        // Installing a `short_getter_gc` function as a setter must NOT bypass the setter call.
        let g = cx
            .get_own_property(proto, "g")
            .unwrap()
            .unwrap()
            .get
            .unwrap();
        assert!(
            cx.define_own_property(
                hit_obj,
                "asSetter",
                crate::PropertyDescriptor {
                    set: Some(g),
                    configurable: Some(true),
                    ..crate::PropertyDescriptor::default()
                },
            )
            .unwrap()
        );
        GET_HITS.with(|h| h.set(0));
        cx.put(hit_obj, "asSetter", Local::int32(42)).unwrap();
        assert_eq!(GET_HITS.with(|h| h.get()), 0);
        let seen = cx.get(hit_obj, "seen").unwrap();
        assert_eq!(seen.as_int32(), Some(42));

        // `short_with_data` 0, 1, 2 args: verify leaf keys and full host behaviour.
        let m0 = cx.get(proto, "m0").unwrap();
        let m1 = cx.get(proto, "m1").unwrap();
        let m2 = cx.get(proto, "m2").unwrap();
        assert_eq!(
            object::function_info(m0.bits()).leaf_key,
            crate::leaf::key(0) | crate::leaf::GC_BIT
        );
        assert_eq!(
            object::function_info(m1.bits()).leaf_key,
            crate::leaf::DATA1
        );
        assert_eq!(
            object::function_info(m2.bits()).leaf_key,
            crate::leaf::DATA2
        );
        assert_eq!(
            object::function_info(g.bits()).leaf_key,
            crate::leaf::GETTER_GC
        );

        let v = cx.call(m0, Local::undefined(), &[]).unwrap();
        assert_eq!(cx.display(v), "bare:zero:undefined:undefined");
        let v = cx.call(m1, Local::undefined(), &[Local::int32(4)]).unwrap();
        assert_eq!(cx.display(v), "bare:zero:4:undefined");
        let v = cx.call(m1, proto, &[Local::int32(5)]).unwrap();
        assert_eq!(cx.display(v), "recv:zero:5:undefined");
        let v = cx
            .call(m2, Local::undefined(), &[Local::int32(8), Local::int32(9)])
            .unwrap();
        assert_eq!(cx.display(v), "bare:zero:8:9");
        let v = cx
            .call(m2, proto, &[Local::int32(1), Local::int32(2)])
            .unwrap();
        assert_eq!(cx.display(v), "recv:zero:1:2");

        // Cross-realm: reading `g` on `hit_obj` from realm B must not run `GETTER_GC` in wrong realm.
        let other = cx.create_realm().unwrap();
        cx.with_realm(other, |cx| {
            GET_HITS.with(|h| h.set(0));
            let v = cx.get(hit_obj, "g")?;
            assert_eq!(cx.display(v), "zero:7");
            assert_eq!(GET_HITS.with(|h| h.get()), 0);
            let v = cx.call(m1, Local::undefined(), &[Local::int32(6)])?;
            assert_eq!(cx.display(v), "bare:zero:6:undefined");
            Ok(())
        })
        .unwrap();
    });
}

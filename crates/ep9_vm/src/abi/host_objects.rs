//! Objects of one form for the runtime crate `ep9_rt` (H20 part 2; H40 hook HH-10, "host fast forms"):
//! a host function makes the same kind of object many times (a `Timeout`, an `Immediate`) and reads
//! and writes its fields. The first object is made once, field by field; each further one is a copy
//! of its shape with other values, in one allocation, and a field is one load or store behind one
//! test of the shape. None of these runs JS.
//!
//! ```text
//! Cx::new_template(proto, fields)      the first object: the data properties and private fields, in order
//! Cx::new_object_from(like, values)    another one with the shape of `like`
//! Cx::field_key(like, i)               the key of field i: for the [[Get]] and [[Set]] of the slow way
//! Cx::field_of(o, like, i)             o[key i], if `o` still has the shape of `like`
//! Cx::set_field_of(o, like, i, v)      o[key i] = v, if `o` still has the shape of `like`
//! Cx::private_set(o, name, v)          o.#x = v for any shape of `o`
//! ```
//!
//! JS code can change each of these objects, and `like` too where it reaches it. So nothing here
//! trusts a shape that it only knows by name:
//!
//! | Guard | Why |
//! |---|---|
//! | `o` is an object with the same shape cell as `like` | the same keys, attributes and prototype in the same places; an added, removed or redefined property, a freeze, another prototype or use as a prototype gives `o` another shape |
//! | kind OBJECT, a fast shape that is not unique | the fields are in the object; a unique shape belongs to one object |
//! | the field is no accessor, and for a store it is writable | a `[[Get]]` or `[[Set]]` is a load or a store, with no code |
//! | the value is no HOLE | a lazy value |
//!
//! `None` or false says nothing about the property: the caller takes the steps (`Cx::get`, `Cx::set`
//! with [`Cx::field_key`]).

use super::{Cx, JsKey, JsObject, Local};
use crate::frame::HOLE;
use crate::ic::private;
use crate::object::{self, attr};
use crate::{key, kinds, props, shape, symbol};

/// The shape of `like` if it is an ordinary object with all its fields in the object and a shape that
/// other objects can have.
#[inline]
fn form_of(like: u64) -> Option<u64> {
    let s = shape::shape_of(like);
    (kinds::cell_kind(like) == kinds::OBJECT.get()
        && shape::flags(s) & (shape::flag::DICTIONARY | shape::flag::UNIQUE) == 0
        && shape::is_extensible(s)
        && shape::count(s) <= usize::from(shape::capacity(s)))
    .then_some(s)
}

/// The shape of `o` if it is the one of `like` ([`form_of`]) and has the plain data field `i` with
/// the attributes `need`.
#[inline]
fn field_form(o: u64, like: u64, i: usize, need: i32) -> Option<u64> {
    if !kinds::is_object(o) {
        return None;
    }
    let s = form_of(like)?;
    if shape::shape_of(o) != s || i >= shape::count(s) {
        return None;
    }
    let attrs = shape::details_at(s, i).attrs();
    (attrs & (attr::ACCESSOR | need) == need).then_some(s)
}

impl<'s> Cx<'s> {
    /// A new object with the prototype `proto` and the fields `fields`, in this order: a data property
    /// {writable, enumerable, configurable} for a string or a symbol, a private field for a private
    /// name ([`Cx::new_private_name`]). It has room for all of them in the object, so
    /// [`Cx::new_object_from`] can take it. Panics for an array index and for a key that comes twice
    /// (a bug in the host). GC point.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig, Local};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let (proto, x, y) = (cx.new_object(), cx.key("x"), cx.key("y"));
    ///     let slot = cx.new_private_name("#slot");
    ///     let (one, null) = (Local::int32(1), Local::null());
    ///     let like = cx.new_template(proto, &[(x, one), (y, null), (slot, null)]);
    ///     let o = cx.new_object_from(like, &[Local::int32(5), proto.into(), one]).unwrap();
    ///     assert_eq!(cx.get(o, "x")?.as_int32(), Some(5));
    ///     assert_eq!(cx.field_of(o, like, 0).and_then(|v| v.as_int32()), Some(5));
    ///     assert!(cx.set_field_of(o, like, 1, null) && cx.get(o, "y")?.is_null());
    ///     assert!(cx.private_set(o, slot, null) && !cx.private_set(proto, slot, null));
    ///     cx.set(o, "z", one, true)?;
    ///     assert!(cx.field_of(o, like, 0).is_none() && !cx.set_field_of(o, like, 0, null));
    ///     assert!(cx.field_key(like, 0).is_some_and(|k| k.is_same_bits(&x)));
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    pub fn new_template(
        &mut self,
        proto: impl Into<Local<'s, JsObject>>,
        fields: &[(Local<'s, JsKey>, Local<'s>)],
    ) -> Local<'s, JsObject> {
        let (rt, proto) = (self.rt(), proto.into().bits());
        // GC points from here on: `proto`, `o` and the fields live in Rust locals (CSS).
        let o = object::new_object_with_capacity(rt, proto, fields.len());
        for (name, v) in fields {
            let (k, v) = (name.bits(), v.bits());
            assert!(
                key::array_index_of(k).is_none() && props::own_get(o, k).is_none(),
                "a field key is no array index and comes once"
            );
            let attrs = match symbol::is_private_key(k) {
                true => attr::WRITABLE,
                false => attr::DEFAULT,
            };
            props::own_add(rt, o, k, v, attrs);
        }
        Self::local(o)
    }

    /// A new object with the shape of `like` and `values` in its fields, in order: what the steps that
    /// made `like` give with other values. `None`, and no object, if `like` is not of that form any
    /// more (module docs) or has another count of fields. GC point.
    pub fn new_object_from(
        &mut self,
        like: impl Into<Local<'s, JsObject>>,
        values: &[Local<'s>],
    ) -> Option<Local<'s, JsObject>> {
        let (rt, s) = (self.rt(), form_of(like.into().bits())?);
        let plain = |i| shape::details_at(s, i).attrs() & attr::ACCESSOR == 0;
        if shape::count(s) != values.len() || !(0..values.len()).all(plain) {
            return None;
        }
        // GC point: `s` and the values live in Rust locals (CSS).
        let o = object::alloc_from_shape(rt, kinds::OBJECT, s)
            .to_value()
            .to_bits();
        for (i, v) in values.iter().enumerate() {
            props::field_init(rt, o, s, i, v.bits());
        }
        Some(Self::local(o))
    }

    /// The key of field `i` of `like`, or `None` if it has no such field (or no fast shape any more).
    /// Not a GC point.
    pub fn field_key(
        &self,
        like: impl Into<Local<'s, JsObject>>,
        i: usize,
    ) -> Option<Local<'s, JsKey>> {
        let s = form_of(like.into().bits())?;
        (i < shape::count(s)).then(|| Self::local(shape::key_at(s, i)))
    }

    /// The value of field `i` of `o`, if `o` (any value) has the shape of `like`; `None` says nothing
    /// (module docs). Not a GC point.
    #[inline]
    pub fn field_of(
        &self,
        o: impl Into<Local<'s>>,
        like: impl Into<Local<'s, JsObject>>,
        i: usize,
    ) -> Option<Local<'s>> {
        let o = o.into().bits();
        let s = field_form(o, like.into().bits(), i, 0)?;
        let v = props::field_get(o, s, i);
        (v != HOLE).then(|| Self::local(v))
    }

    /// Writes `v` to field `i` of `o`, if `o` (any value) has the shape of `like`. False, and nothing
    /// changed, for another object and for a field that is not writable. Not a GC point.
    #[inline]
    pub fn set_field_of(
        &mut self,
        o: impl Into<Local<'s>>,
        like: impl Into<Local<'s, JsObject>>,
        i: usize,
        v: impl Into<Local<'s>>,
    ) -> bool {
        let (o, v) = (o.into().bits(), v.into().bits());
        let Some(s) = field_form(o, like.into().bits(), i, attr::WRITABLE) else {
            return false;
        };
        props::field_set(self.rt(), o, s, i, v);
        true
    }

    /// `o.#x = v` for the private name `name` of a field: false, and nothing changed, when `o` (any
    /// value) has no such field; PrivateSet (sec-privateset) throws a TypeError there. No JS runs. Not
    /// a GC point.
    pub fn private_set(
        &mut self,
        o: impl Into<Local<'s>>,
        name: Local<'s, JsKey>,
        v: impl Into<Local<'s>>,
    ) -> bool {
        let (rt, o, k, v) = (self.rt(), o.into().bits(), name.bits(), v.into().bits());
        if !kinds::is_object(o) || !symbol::is_private_key(k) {
            return false;
        }
        private::store(rt, o, k, v) || props::own_replace(rt, o, k, v)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Cx, JsKey, JsObject, Local};
    use crate::tests::{config, isolate, on_big_stack};
    use crate::{Dispatch, Isolate, PropertyDescriptor};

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

    const N: usize = 6;

    struct SixFields<'s> {
        like: Local<'s, JsObject>,
        keys: [Local<'s, JsKey>; N],
        slot: Local<'s, JsKey>,
    }

    /// `class { a = 1; b = null; [s1] = true; c = 1.5; d = undefined; #slot = -1 }`
    fn form<'s>(cx: &mut Cx<'s>) -> SixFields<'s> {
        let proto = cx.new_object();
        let s1 = cx.new_symbol(Local::undefined()).unwrap();
        let slot = cx.new_private_name("#slot");
        let keys = [
            cx.key("a"),
            cx.key("b"),
            s1.into(),
            cx.key("c"),
            cx.key("d"),
            slot,
        ];
        let values = [
            Local::int32(1),
            Local::null(),
            Local::boolean(true),
            Local::number(1.5),
            Local::undefined(),
            Local::int32(-1),
        ];
        let mut fields = [(slot, Local::undefined()); N];
        for (f, (k, v)) in fields.iter_mut().zip(keys.into_iter().zip(values)) {
            *f = (k, v);
        }
        let like = cx.new_template(proto, &fields);
        SixFields { like, keys, slot }
    }

    fn six<'s>(v: impl Into<Local<'s>>) -> [Local<'s>; N] {
        [v.into(); N]
    }

    /// A copy has the keys, the order, the attributes and the prototype of the first object, and its
    /// own values, also ones of another kind than each value before.
    #[test]
    fn a_copy_is_the_object_that_the_steps_make() {
        with_cx(|cx| {
            let f = form(cx);
            let text = cx.new_string("text").unwrap();
            let list = cx.new_array();
            for (i, v) in [
                text.into(),
                list.into(),
                Local::number(0.5),
                Local::int32(7),
            ]
            .into_iter()
            .enumerate()
            {
                let mut values = six(Local::null());
                values[i] = v;
                let o = cx.new_object_from(f.like, &values).unwrap();
                for (j, &k) in f.keys.iter().enumerate().take(N - 1) {
                    let got = cx.get_own_property(o, k).unwrap().unwrap();
                    assert!(got.value.unwrap().is_same_bits(&values[j]));
                    let all = (got.writable, got.enumerable, got.configurable);
                    assert_eq!(all, (Some(true), Some(true), Some(true)));
                    assert!(cx.field_of(o, f.like, j).unwrap().is_same_bits(&values[j]));
                    assert!(cx.field_key(f.like, j).unwrap().is_same_bits(&k));
                }
                assert!(cx.private_get(o, f.slot).unwrap().is_null());
                let keys = cx.own_property_keys(o).unwrap();
                assert_eq!(cx.array_length(keys), Some(N as u64 - 1), "no private name");
                let (a, b) = (cx.get_prototype_of(o), cx.get_prototype_of(f.like));
                assert!(a.unwrap().is_same_bits(&b.unwrap()));
            }
            assert!(cx.new_object_from(f.like, &[Local::null()]).is_none());
            assert!(cx.field_key(f.like, N).is_none());
            assert!(cx.field_of(f.like, f.like, N).is_none());
        });
    }

    /// Each change of an object ends its fast form: no read, no write, and the steps still work.
    #[test]
    fn a_changed_object_has_no_fast_field() {
        with_cx(|cx| {
            type Change = for<'s> fn(&mut Cx<'s>, Local<'s, JsObject>);
            let changes: [(&str, Change); 7] = [
                ("add", |cx, o| {
                    assert!(cx.set(o, "z", Local::null(), true).unwrap());
                }),
                ("delete", |cx, o| assert!(cx.delete(o, "b").unwrap())),
                ("freeze", |cx, o| {
                    let d = PropertyDescriptor {
                        writable: Some(false),
                        ..PropertyDescriptor::default()
                    };
                    cx.define_property_or_throw(o, "a", d).unwrap();
                }),
                ("getter", |cx, o| {
                    let d = PropertyDescriptor {
                        get: Some(Local::undefined()),
                        ..PropertyDescriptor::default()
                    };
                    cx.define_property_or_throw(o, "a", d).unwrap();
                }),
                ("another prototype", |cx, o| {
                    assert!(cx.set_prototype_of(o, Local::null()).unwrap());
                }),
                ("not extensible", |cx, o| {
                    assert!(cx.prevent_extensions(o).unwrap());
                }),
                ("a prototype", |cx, o| {
                    let _ = cx.new_object_with_proto(o);
                }),
            ];
            for (name, change) in changes {
                let f = form(cx);
                let values = six(Local::int32(3));
                let o = cx.new_object_from(f.like, &values).unwrap();
                assert!(cx.set_field_of(o, f.like, 0, Local::int32(4)));
                change(cx, o);
                assert!(cx.field_of(o, f.like, 0).is_none(), "{name}");
                assert!(!cx.set_field_of(o, f.like, 0, Local::null()), "{name}");
                assert!(cx.private_set(o, f.slot, Local::int32(9)), "{name}");
                let slot = cx.private_get(o, f.slot).unwrap();
                assert_eq!(slot.as_int32(), Some(9), "{name}");
                // The first object after the same change gives no copy with a wrong field. The
                // changes that keep the form of a plain object give a right one.
                change(cx, f.like);
                if let Some(o) = cx.new_object_from(f.like, &values) {
                    assert_eq!(cx.get(o, "a").unwrap().as_int32(), Some(3), "{name}");
                }
                let read = cx.field_of(f.like, f.like, 0);
                assert!(name != "getter" || read.is_none());
                assert!(name != "freeze" || !cx.set_field_of(f.like, f.like, 0, Local::null()));
            }
        });
    }

    /// Any value can come as `o`: none of them has a field.
    #[test]
    fn other_values_have_no_field() {
        with_cx(|cx| {
            let f = form(cx);
            let text = cx.new_string("text").unwrap();
            let (list, target) = (cx.new_array(), cx.new_object());
            let proxy = cx.proxy_create(f.like, target).unwrap();
            let values: [Local<'_>; 7] = [
                Local::undefined(),
                Local::null(),
                Local::int32(1),
                Local::boolean(true),
                text.into(),
                list.into(),
                proxy.into(),
            ];
            for v in values {
                assert!(cx.field_of(v, f.like, 0).is_none());
                assert!(!cx.set_field_of(v, f.like, 0, Local::null()));
                assert!(!cx.private_set(v, f.slot, Local::null()));
            }
            let a = cx.key("a");
            assert!(!cx.private_set(f.like, a, Local::null()), "no private name");
        });
    }
}

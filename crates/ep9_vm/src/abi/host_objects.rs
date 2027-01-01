//! Objects of one form for the runtime crate `ep9_rt` (H20 part 2; H40 hook HH-10, "host fast forms"):
//! a host function makes the same kind of object many times (a `Timeout`, an `Immediate`) and reads
//! and writes its fields. The first object is made once, field by field; each further one is a copy
//! of its shape with other values, in one allocation, and a field is one load or store behind one
//! test of the shape. None of these runs JS.
//!
//! ```text
//! Cx::new_template(proto, fields)      the first object: the data properties and private fields, in order
//! Cx::new_object_from(like, values)    another one with the shape of `like`
//! Cx::new_object_below(proto, like, values)    the same with another prototype (a subclass)
//! Cx::field_key(like, i)               the key of field i: for the [[Get]] and [[Set]] of the slow way
//! Cx::field_of(o, like, i)             o[key i], if `o` still has the shape of `like`
//! Cx::set_field_of(o, like, i, v)      o[key i] = v, if `o` still has the shape of `like`
//! Cx::field_at(o, key, i)              o[key], if it is field i of `o`: for an object that has the fields of
//!                                      a model and then more, or another prototype (a subclass)
//! Cx::private_set(o, name, v)          o.#x = v for any shape of `o`
//! Cx::private_define(o, name, v)       the new field o.#x with the value v, on any object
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
use crate::frame::{HOLE, NULL};
use crate::ic::private;
use crate::object::{self, attr};
use crate::{key, kinds, props, shape, symbol};

/// The shape of `like` if it is an ordinary object with all its fields in the object and a shape that
/// other objects can have.
#[inline]
pub(super) fn form_of(like: u64) -> Option<u64> {
    let s = shape::shape_of(like);
    (kinds::cell_kind(like) == kinds::OBJECT.get()
        && shape::flags(s) & (shape::flag::DICTIONARY | shape::flag::UNIQUE) == 0
        && shape::is_extensible(s)
        && shape::count(s) <= usize::from(shape::capacity(s)))
    .then_some(s)
}

/// [`form_of`] if it has one plain data field for each of `values`.
#[inline(always)]
fn form_for(like: u64, values: &[Local<'_>]) -> Option<u64> {
    let s = form_of(like)?;
    let plain = |i| shape::details_at(s, i).attrs() & attr::ACCESSOR == 0;
    (shape::count(s) == values.len() && (0..values.len()).all(plain)).then_some(s)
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
        let s = form_for(like.into().bits(), values)?;
        Some(self.fill_form(s, values))
    }

    /// [`Cx::new_object_from`] with the prototype `proto` (an object or null) in place of the one of
    /// `like`: an instance of a subclass, or the first object of a form with no prototype. GC point.
    pub fn new_object_below(
        &mut self,
        proto: impl Into<Local<'s>>,
        like: impl Into<Local<'s, JsObject>>,
        values: &[Local<'s>],
    ) -> Option<Local<'s, JsObject>> {
        let (rt, proto) = (self.rt(), proto.into().bits());
        assert!(
            proto == NULL || kinds::is_object(proto),
            "a prototype is an object or null"
        );
        let s = form_for(like.into().bits(), values)?;
        // GC points from here on: `proto`, `s` and the values live in Rust locals (CSS).
        let s = shape::below_proto(rt, s, proto)?;
        Some(self.fill_form(s, values))
    }

    /// A new object with the shape `s` and the values of its fields, of which there are as many. GC point.
    #[inline(always)]
    fn fill_form(&mut self, s: u64, values: &[Local<'s>]) -> Local<'s, JsObject> {
        let rt = self.rt();
        // GC point: `s` and the values live in Rust locals (CSS).
        let o = object::alloc_from_shape(rt, kinds::OBJECT, s)
            .to_value()
            .to_bits();
        for (i, v) in values.iter().enumerate() {
            props::field_init(rt, o, s, i, v.bits());
        }
        Self::local(o)
    }

    /// The key of field `i` of `like`, or `None` if it has no such field. It is there for a `like` with no fast
    /// shape too: a program with more than `shape::MAX_TRANSITIONS` first keys on objects of one size gives the
    /// next model a table. Not a GC point.
    pub fn field_key(
        &self,
        like: impl Into<Local<'s, JsObject>>,
        i: usize,
    ) -> Option<Local<'s, JsKey>> {
        let like = like.into().bits();
        match form_of(like) {
            Some(s) => (i < shape::count(s)).then(|| Self::local(shape::key_at(s, i))),
            None => (i < props::own_count(like)).then(|| Self::local(props::own_entry(like, i).0)),
        }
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

    /// [`Cx::field_of`] of the fields `at`, with one test of the shape. Not a GC point.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig, Local};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let (proto, x, y) = (cx.new_object(), cx.key("x"), cx.key("y"));
    ///     let like = cx.new_template(proto, &[(x, Local::int32(1)), (y, Local::null())]);
    ///     let [y, x] = cx.fields_of(like, like, [1, 0]).unwrap();
    ///     assert!(y.is_null() && x.as_int32() == Some(1));
    ///     assert!(cx.fields_of(proto, like, [0]).is_none() && cx.fields_of(like, like, [2]).is_none());
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    // (in line always: the values stay in registers)
    #[inline(always)]
    pub fn fields_of<const N: usize>(
        &self,
        o: impl Into<Local<'s>>,
        like: impl Into<Local<'s, JsObject>>,
        at: [usize; N],
    ) -> Option<[Local<'s>; N]> {
        let o = o.into().bits();
        let s = form_of(like.into().bits())?;
        if !kinds::is_object(o) || shape::shape_of(o) != s {
            return None;
        }
        let mut values = [Self::local(HOLE); N];
        // (`at.map` is a call that writes the values into memory)
        for (value, &i) in values.iter_mut().zip(&at) {
            if i >= shape::count(s) || shape::details_at(s, i).attrs() & attr::ACCESSOR != 0 {
                return None;
            }
            let v = props::field_get(o, s, i);
            if v == HOLE {
                return None;
            }
            *value = Self::local(v);
        }
        Some(values)
    }

    /// The value of the own data property `key` of `o` (any value), if `o` is an ordinary object with a fast
    /// shape and `key` is its field `i`; `None` says nothing (module docs). Not a GC point.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig, Local};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let (proto, x, y) = (cx.new_object(), cx.key("x"), cx.key("y"));
    ///     let o = cx.new_object_with_proto(proto);
    ///     cx.set(o, x, Local::int32(1), true)?;
    ///     cx.set(o, y, Local::int32(2), true)?;
    ///     assert_eq!(cx.field_at(o, y, 1).and_then(|v| v.as_int32()), Some(2));
    ///     assert!(cx.field_at(o, y, 0).is_none() && cx.field_at(o, y, 2).is_none());
    ///     assert!(cx.field_at(Local::null(), y, 1).is_none());
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    #[inline]
    pub fn field_at(
        &self,
        o: impl Into<Local<'s>>,
        key: Local<'s, JsKey>,
        i: usize,
    ) -> Option<Local<'s>> {
        let o = o.into().bits();
        if !kinds::is_object(o) || kinds::cell_kind(o) != kinds::OBJECT.get() {
            return None;
        }
        let s = shape::shape_of(o);
        // (a dictionary shape has a count of 0)
        if i >= shape::count(s)
            || shape::key_at(s, i) != key.bits()
            || shape::details_at(s, i).attrs() & attr::ACCESSOR != 0
        {
            return None;
        }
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

    /// [`Cx::set_field_of`] of the fields `at`, with one test of the shape: all of them, or none. Not a GC point.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig, Local};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let (proto, x, y) = (cx.new_object(), cx.key("x"), cx.key("y"));
    ///     let (one, null) = (Local::int32(1), Local::null());
    ///     let o = cx.new_template(proto, &[(x, null), (y, null)]);
    ///     let itself: Local<'_> = o.into();
    ///     assert!(cx.set_fields_of(o, o, [(1, one), (0, itself)]));
    ///     assert!(!cx.set_fields_of(o, o, [(0, null), (2, null)]) && !cx.set_fields_of(proto, o, [(0, null)]));
    ///     let [x, y] = cx.fields_of(o, o, [0, 1]).unwrap();
    ///     assert!(x.is_same_bits(&itself) && y.as_int32() == Some(1));
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    #[inline]
    pub fn set_fields_of<const N: usize>(
        &mut self,
        o: impl Into<Local<'s>>,
        like: impl Into<Local<'s, JsObject>>,
        at: [(usize, Local<'s>); N],
    ) -> bool {
        let o = o.into().bits();
        let Some(s) = form_of(like.into().bits()) else {
            return false;
        };
        let plain = |i| {
            let attrs = |i| shape::details_at(s, i).attrs();
            i < shape::count(s) && attrs(i) & (attr::ACCESSOR | attr::WRITABLE) == attr::WRITABLE
        };
        if !kinds::is_object(o) || shape::shape_of(o) != s || !at.iter().all(|&(i, _)| plain(i)) {
            return false;
        }
        for (i, v) in at {
            props::field_set(self.rt(), o, s, i, v.bits());
        }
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

    /// Gives the object `o` the new private field `name` with the value `v`: false, and nothing
    /// changed, when `o` is no object or has the field. For a host that keeps something of its own on
    /// an object of someone else (Node-API: a wrap), so it differs from PrivateFieldAdd
    /// (sec-privatefieldadd) in one point: an object that is not extensible gets the field too. No JS
    /// runs, also for a proxy. GC point.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig, Local};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let (name, o) = (cx.new_private_name("#x"), cx.new_object());
    ///     cx.prevent_extensions(o)?;
    ///     assert!(cx.private_define(o, name, Local::int32(1)));
    ///     assert!(!cx.private_define(o, name, Local::int32(2)));
    ///     assert_eq!(cx.private_get(o, name).and_then(|v| v.as_int32()), Some(1));
    ///     assert!(!cx.private_define(Local::null(), name, Local::int32(1)));
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    pub fn private_define(
        &mut self,
        o: impl Into<Local<'s>>,
        name: Local<'s, JsKey>,
        v: impl Into<Local<'s>>,
    ) -> bool {
        let (rt, o, k, v) = (self.rt(), o.into().bits(), name.bits(), v.into().bits());
        if !kinds::is_object(o) || !symbol::is_private_key(k) {
            return false;
        }
        // GC points from here on: `o`, `k`, `v` and `from` live in Rust locals (CSS).
        if private::define(rt, o, k, v) {
            return true;
        }
        if props::own_get(o, k).is_some() {
            return false;
        }
        let from = shape::shape_of(o);
        props::own_add(rt, o, k, v, attr::WRITABLE);
        // (The cache has no add for a locked shape: `ic/private.rs`, "No entry".)
        if shape::is_extensible(from) {
            private::fill_define(rt, o, k, from);
        }
        true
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

    /// A model whose first key is one too many for the shape of an empty object: no fast form, but it still knows
    /// its keys, so that the slow way makes the whole object.
    #[test]
    fn a_model_with_no_fast_shape_has_its_keys() {
        with_cx(|cx| {
            let proto = cx.new_object();
            // (a shape dies with its last object, so the models stay on the stack)
            let held: [_; crate::shape::MAX_TRANSITIONS] = core::array::from_fn(|i| {
                let (first, b) = (cx.key(&format!("first{i}")), cx.key("b"));
                cx.new_template(proto, &[(first, Local::null()), (b, Local::null())])
            });
            let (a, b) = (cx.key("a"), cx.key("b"));
            let like = cx.new_template(proto, &[(a, Local::null()), (b, Local::null())]);
            assert!(
                cx.new_object_from(like, &[Local::null(), Local::null()])
                    .is_none()
            );
            assert!(cx.field_key(like, 0).unwrap().is_same_bits(&a));
            assert!(cx.field_key(like, 1).unwrap().is_same_bits(&b));
            assert!(cx.field_key(like, 2).is_none());
            assert!(held.iter().all(|o| cx.field_key(*o, 1).is_some()));
        });
    }

    /// The same with another prototype: also null, one that is a prototype already, and one with the same
    /// keys. The object is the one that the steps make, with their shape.
    #[test]
    fn a_copy_below_another_prototype() {
        with_cx(|cx| {
            let f = form(cx);
            let (first, second) = (cx.new_object(), cx.new_object());
            let heir = cx.new_object_with_proto(first);
            // (not `like` itself: a prototype has a shape of its own)
            let twin = cx.new_object_from(f.like, &six(Local::null())).unwrap();
            let above: [Local<'_>; 5] = [
                Local::null(),
                first.into(),
                second.into(),
                heir.into(),
                twin.into(),
            ];
            for proto in above.into_iter().chain(above) {
                let text = cx.new_string("text").unwrap();
                let mut values = six(Local::number(0.5));
                values[2] = text.into();
                let o = cx.new_object_below(proto, f.like, &values).unwrap();
                assert!(cx.get_prototype_of(o).unwrap().is_same_bits(&proto));
                for (j, &k) in f.keys.iter().enumerate().take(N - 1) {
                    let got = cx.get_own_property(o, k).unwrap().unwrap();
                    assert!(got.value.unwrap().is_same_bits(&values[j]));
                    let all = (got.writable, got.enumerable, got.configurable);
                    assert_eq!(all, (Some(true), Some(true), Some(true)));
                }
                let slot = cx.private_get(o, f.slot).unwrap();
                assert!(slot.is_same_bits(&values[N - 1]));
                assert!(
                    cx.field_of(o, f.like, 0).is_none(),
                    "not the shape of `like`"
                );
                let mut fields = [(f.slot, Local::undefined()); N];
                for (slot, (&k, &v)) in fields.iter_mut().zip(f.keys.iter().zip(&values)) {
                    *slot = (k, v);
                }
                if let Some(proto) = proto.as_object() {
                    let steps = cx.new_template(proto, &fields);
                    assert!(cx.field_of(steps, o, 0).is_some(), "the shape of the steps");
                }
                let next = cx.new_object_from(o, &values).unwrap();
                assert!(
                    cx.field_of(next, o, 0).is_some(),
                    "a model of the same form"
                );
            }
            assert!(cx.new_object_below(first, f.like, &[]).is_none());
            assert!(cx.set(f.like, "a", Local::null(), true).unwrap());
            cx.delete(f.like, "b").unwrap();
            // The model has one field less now: a copy needs one value less.
            assert!(
                cx.new_object_below(first, f.like, &six(Local::null()))
                    .is_none()
            );
            let five = [Local::int32(5); N - 1];
            let o = cx.new_object_below(first, f.like, &five).unwrap();
            assert!(cx.get_own_property(o, "b").unwrap().is_none());
            assert_eq!(cx.get(o, "c").unwrap().as_int32(), Some(5));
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
                let proto = cx.new_object();
                if let Some(o) = cx.new_object_below(proto, f.like, &values) {
                    assert_eq!(cx.get(o, "a").unwrap().as_int32(), Some(3), "{name}");
                    assert!(cx.set(o, "z", Local::null(), true).unwrap(), "{name}");
                    // (a locked object has a fast shape too: no form)
                    assert!(!matches!(name, "not extensible" | "getter"), "{name}");
                }
                let read = cx.field_of(f.like, f.like, 0);
                assert!(name != "getter" || read.is_none());
                assert!(name != "freeze" || !cx.set_field_of(f.like, f.like, 0, Local::null()));
            }
        });
    }

    /// `field_at` gives the value of the own data property, or nothing: for each key, at each place, after each
    /// change of an object.
    #[test]
    fn a_field_in_its_place_is_the_own_data_property() {
        with_cx(|cx| {
            type Change = for<'s> fn(&mut Cx<'s>, Local<'s, JsObject>);
            // (with the places that must still answer, one bit each)
            let changes: [(&str, u32, Change); 7] = [
                ("nothing", 0b11_1111, |_, _| {}),
                ("many more", 0b11_1111, |cx, o| {
                    for i in 0..20 {
                        let key = format!("more{i}");
                        assert!(cx.set(o, key.as_str(), Local::int32(i), true).unwrap());
                    }
                }),
                ("freeze", 0b11_1111, |cx, o| {
                    let d = PropertyDescriptor {
                        writable: Some(false),
                        ..PropertyDescriptor::default()
                    };
                    cx.define_property_or_throw(o, "a", d).unwrap();
                    assert!(cx.prevent_extensions(o).unwrap());
                }),
                ("another prototype", 0b11_1111, |cx, o| {
                    assert!(cx.set_prototype_of(o, Local::null()).unwrap());
                }),
                ("getter", 0b11_1110, |cx, o| {
                    let d = PropertyDescriptor {
                        get: Some(Local::undefined()),
                        ..PropertyDescriptor::default()
                    };
                    cx.define_property_or_throw(o, "a", d).unwrap();
                }),
                ("a prototype", 0, |cx, o| {
                    let _ = cx.new_object_with_proto(o);
                }),
                ("delete", 0, |cx, o| {
                    assert!(cx.delete(o, "b").unwrap());
                    assert!(cx.set(o, "b", Local::int32(8), true).unwrap());
                }),
            ];
            for (name, places, change) in changes {
                let f = form(cx);
                let values: [Local<'_>; N] = core::array::from_fn(|i| Local::int32(10 + i as i32));
                let o = cx.new_object_from(f.like, &values).unwrap();
                change(cx, o);
                for (j, &key) in f.keys.iter().enumerate() {
                    let own = match j == N - 1 {
                        true => cx.private_get(o, key),
                        false => cx.get_own_property(o, key).unwrap().and_then(|d| d.value),
                    };
                    for i in 0..N + 2 {
                        let got = cx.field_at(o, key, i);
                        assert!(
                            got.is_some() || i != j || places & 1 << j == 0,
                            "{name} {j}"
                        );
                        if let Some(v) = got {
                            assert!(v.is_same_bits(&own.unwrap()), "{name} {j} {i}");
                        }
                    }
                }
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
                assert!(cx.field_at(v, f.keys[0], 0).is_none());
                assert!(!cx.set_field_of(v, f.like, 0, Local::null()));
                assert!(!cx.private_set(v, f.slot, Local::null()));
            }
            let a = cx.key("a");
            assert!(!cx.private_set(f.like, a, Local::null()), "no private name");
        });
    }
}

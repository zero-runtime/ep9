//! `base[key]` and `base[key] = v` for library code in Rust that reads and writes the properties of the
//! objects of a program (an EventEmitter, an options bag). JS code has an inline cache at each place; a host
//! function has none, so these two go through the shape lookup cache (`shape_cache.rs`), which knows for a
//! shape and a key where the property is, or that it is not there.
//!
//! ```text
//!  read_prop   o ─► its prototypes: the stored property of each                  (property::stored_get)
//!  write_prop  own writable data property ─► the field
//!              no own property            ─► no prototype refuses the key ─► the shape after the add
//!              all else                   ─► [[Set]]                             (property::set)
//! ```
//!
//! | Guard of the short add | Why |
//! |---|---|
//! | the shape of `o` is a fast one that other objects share | extensible, no prototype object, no dictionary |
//! | `o` and each object above it: no kind with steps of its own for the key | a proxy, a view, `length`, a lazy `prototype` |
//! | the key is no array index | an index can go to the elements |
//! | the first property of that key above `o` is a writable data property, or there is none | §10.1.9.2 steps 2-3: no setter runs, and the add does not fail |
//!
//! An answer about one object comes from its shape at each call; what the objects above have is kept for as long
//! as no prototype has a structural change, so no realm and no GC can make an answer old.
//!
//! A class whose constructor always sets the same fields has two more forms. `like` is an object of
//! [`Cx::new_template`] that no program reaches: it only names the keys.
//!
//! ```text
//!  fields_like  o begins with the fields of `like` ─► Fields, then one load or store behind one shape test
//!  plan_puts    o has none of the keys of `like`, and no prototype refuses one: one walk over the prototypes
//!               finds what `o[key i]` reads now and the shape that `o` has after all the puts
//!               ─► Puts: above(i), then run(values) stores all fields and one shape
//! ```
//!
//! The facts of a plan are kept for the pair (shape of `like`, shape of `o`) up to the next structural change
//! of a prototype or GC (`Ready::puts`), and so is the place of a read (`Ready::read`). A pair that is not kept costs
//! the walk, about the time that the puts of JS code with inline caches take, so a program with more classes than
//! places loses little.
//!
//! With the human fast paths off all of them take, or leave the caller, the steps of the specification; only the
//! look into the shape lookup cache stays, as it stays in those steps.

use super::host_objects::form_of;
use super::iter::is_vm_function;
use super::ready::{self, IN_TABLE, MOST_PUT, PutFacts};
use super::{Cx, JsArray, JsFunction, JsKey, JsObject, JsResult, Local};
use crate::atoms::Atom;
use crate::external_ref::ExternalRef;
use crate::frame::{HOLE, NULL, UNDEFINED};
use crate::function_info::FunctionInfo;
use crate::key::{self, Probe};
use crate::object::{attr, elems, fun, obj};
use crate::runtime::{Root, Runtime};
use crate::shape::{self, Added, flag};
use crate::symbol::{self, WellKnownSymbol};
use crate::{
    accessor, call, exotic, field_rep, interp, kinds, natives, object, property, props,
    shape_cache, slack,
};

/// The value of the property `key` of the object `o` or of the first object above it that has it, by the
/// storage alone, or the call of its getter. `None`: the steps of `[[Get]]` have to tell.
#[inline(always)]
fn stored(cx: &mut interp::Cx, o: u64, key: u64) -> Option<crate::conv::Res<u64>> {
    if !kinds::is_object(o) || key::probe(key) != Probe::Bits || !call::human_fast_paths(cx.rt()) {
        return None;
    }
    let (v, attrs) = property::stored_get(cx.rt(), o, key)?;
    if attrs & attr::ACCESSOR != 0 {
        return Some(accessor::call_getter(cx, v, o));
    }
    Some(Ok(v))
}

/// What the shape lookup cache tells about an own property.
enum Own {
    /// The value of a data property.
    Value(u64),
    /// The object does not have the key: its prototype (or null).
    None(u64),
    /// Nothing.
    Unknown,
}

/// The own property `key` of `o` (any value), with one look into the shape lookup cache. Not a GC point.
#[inline(always)]
fn own_held(rt: &Runtime, o: u64, key: u64) -> Own {
    if !kinds::is_object(o) {
        return Own::Unknown;
    }
    let (k, s) = (kinds::cell_kind(o), shape::shape_of(o));
    match shape_cache::held(rt, s, key) {
        Some(Some(found)) if !exotic::is_hooked(k) && !found.details.is_accessor() => {
            match props::field_get(o, s, found.index) {
                HOLE => Own::Unknown,
                v => Own::Value(v),
            }
        }
        // (an index of the elements and a lazy key are in no shape)
        Some(None) if !exotic::is_hooked(k) && !property::may_be_exotic(rt, k, o, key) => {
            Own::None(shape::proto(s))
        }
        _ => Own::Unknown,
    }
}

/// [`own_held`] for a shape and a key that the shape lookup cache does not hold: the look puts them there. Not a GC
/// point.
#[inline(never)]
fn find_own(rt: &Runtime, o: u64, key: u64) -> Option<u64> {
    if !kinds::is_object(o) || key::probe(key) != Probe::Bits || !call::human_fast_paths(rt) {
        return None;
    }
    let s = shape::shape_of(o);
    if shape::is_dictionary(s) {
        return None;
    }
    shape_cache::lookup(rt, s, key, Probe::Bits)?;
    match own_held(rt, o, key) {
        Own::Value(v) => Some(v),
        Own::None(_) | Own::Unknown => None,
    }
}

/// The value of the data property `key` of the first object from the prototype `p` (or null) up that has it, or
/// undefined if none has: where it is, is kept up to the next structural change of a prototype. `None` says nothing.
/// Not a GC point.
#[inline(always)]
fn from_above(rt: &Runtime, p: u64, key: u64) -> Option<u64> {
    if p == NULL {
        return Some(UNDEFINED);
    }
    match ready::of(rt).read(rt, p, key) {
        Some(v) => Some(v),
        None => find_holder(rt, p, key),
    }
}

/// [`from_above`] for `o` (any value) if it is a prototype: such a shape is often in no lookup cache.
#[inline(always)]
fn from_prototype(rt: &Runtime, o: u64, key: u64) -> Option<u64> {
    match kinds::is_object(o) && shape::is_prototype_object(o) {
        true => from_above(rt, o, key),
        false => None,
    }
}

/// The value of the data property `key` of `first` or of the first object above it that has it, or undefined, and
/// keeps where it is. `None`: a step of JS, or a shape that does not tell. Not a GC point.
#[inline(never)]
fn find_holder(rt: &Runtime, first: u64, key: u64) -> Option<u64> {
    if key::probe(key) != Probe::Bits || key::is_index_key(key) || !call::human_fast_paths(rt) {
        return None;
    }
    let mut o = first;
    while o != NULL {
        let (k, s) = (kinds::cell_kind(o), shape::shape_of(o));
        let in_table = shape::is_dictionary(s);
        // (a kind with steps of its own; a dictionary that shares its shape with others)
        if exotic::is_hooked(k) || !shape::is_prototype_object(o) && (in_table || o != first) {
            return None;
        }
        let found = if in_table {
            props::own_get_with(rt, o, key, Probe::Bits).map(|(v, a)| (v, a, IN_TABLE))
        } else {
            shape_cache::lookup(rt, s, key, Probe::Bits).map(|found| {
                let (slots, off) = props::field_place(s, found.index);
                let place = (off as u32) << 1 | u32::from(slots);
                let v = props::field_get(o, s, found.index);
                (v, found.details.attrs(), place)
            })
        };
        let Some((v, attrs, place)) = found else {
            // (`prototype` of a function that has none yet, `length` of an Array)
            if property::may_be_exotic(rt, k, o, key) {
                return None;
            }
            o = shape::proto(s);
            // (many classes with one class above them: its answer is theirs)
            if o != NULL
                && let Some(v) = ready::of(rt).read_for(rt, first, o, key)
            {
                return Some(v);
            }
            continue;
        };
        if attrs & attr::ACCESSOR != 0 || v == HOLE {
            return None;
        }
        ready::of(rt).keep_read(rt, first, key, o, place);
        return Some(v);
    }
    ready::of(rt).keep_read(rt, first, key, 0, 0);
    Some(UNDEFINED)
}

/// True if no object from the prototype `p` up has `key`, or the first one that has it takes the add of an object
/// below ([`lets_add`]). Not a GC point.
#[inline(always)]
fn none_above(rt: &Runtime, p: u64, key: u64) -> bool {
    ready::of(rt).has_none(rt, p, key) || {
        // (keeps that there is none)
        find_holder(rt, p, key);
        lets_add(rt, p, key)
    }
}

/// The store of `v` into the own writable data property `key` of the object `o`, if the shape lookup cache holds
/// its place. False says nothing, and nothing is done. Not a GC point.
#[inline(always)]
fn store_held(rt: &Runtime, o: u64, key: u64, v: u64) -> bool {
    if !kinds::is_object(o) || exotic::is_hooked(kinds::cell_kind(o)) {
        return false;
    }
    let s = shape::shape_of(o);
    match shape_cache::held(rt, s, key) {
        Some(Some(found)) if takes_store(found.details.attrs()) => {
            props::field_set(rt, o, s, found.index, v);
            true
        }
        _ => false,
    }
}

/// True if no object from `p` up refuses a new property `key` on an object below: the first one that has the
/// key has it as a writable data property (an accessor has no WRITABLE bit). Not a GC point.
#[inline(always)]
fn lets_add(rt: &Runtime, mut p: u64, key: u64) -> bool {
    while p != NULL {
        let k = kinds::cell_kind(p);
        if exotic::is_hooked(k) || property::may_be_exotic(rt, k, p, key) {
            return false;
        }
        match props::own_value_or_proto(rt, p, key, Probe::Bits) {
            Ok((_, attrs)) => return attrs & attr::WRITABLE != 0,
            Err(above) => p = above,
        }
    }
    true
}

/// `o[key] = v` if it is a store into an own data property, or an add that the module docs allow. False: nothing
/// is done. GC point (an add): `o`, `key` and `v` live in Rust locals (CSS).
#[inline(always)]
fn put(rt: &Runtime, o: u64, key: u64, v: u64) -> bool {
    if !kinds::is_object(o) || key::probe(key) != Probe::Bits || !call::human_fast_paths(rt) {
        return false;
    }
    let (k, s) = (kinds::cell_kind(o), shape::shape_of(o));
    if exotic::is_hooked(k) || property::may_be_exotic(rt, k, o, key) {
        return false;
    }
    if let Some(done) = props::own_store_if_writable(rt, o, key, Probe::Bits, v) {
        return done;
    }
    if shape::flags(s) & (flag::DICTIONARY | flag::UNIQUE) != 0
        || !shape::is_extensible(s)
        || key::is_index_key(key)
        || !lets_add(rt, shape::proto(s), key)
    {
        return false;
    }
    // (a function can have a `prototype` that is not made yet and is older than the new key: `own_add` knows)
    match ready::of(rt).child(s, key) {
        Some(child) if !kinds::is_function(o) => props::own_add_on(rt, o, child, v),
        _ => props::own_add(rt, o, key, v, attr::DEFAULT),
    }
    true
}

/// The fields of a function of [`Cx::closure_model`], all in the object.
const CLOSURE_FIELDS: u8 = 4;

/// A function of `info` in the current realm with the shape `s` of [`Cx::closure_model`]. GC point: the values live
/// in Rust locals (CSS).
fn new_closure(rt: &Runtime, info: &FunctionInfo, s: u64, data: u64, fields: &[u64; 4]) -> u64 {
    let f = object::alloc_from_shape(rt, kinds::FUNCTION, s);
    object::init(
        f,
        fun::INFO,
        ExternalRef::new(core::ptr::from_ref(info)).to_word(),
    );
    object::init(f, fun::CONTEXT, data);
    object::init(f, fun::REALM, rt.root(Root::Realm));
    let (_, first) = props::field_place(s, 0);
    for (i, &v) in fields.iter().enumerate() {
        object::init(f, first + 8 * i, v);
    }
    f.to_value().to_bits()
}

/// A read `base.text` in library code that has an inline cache of its own: the place of the property for the last shape
/// of `base` ([`Cx::read_site`]). It is a `static`, whose `index` no other site of the program has: two sites with one
/// index are no error, but each one puts the other out.
#[derive(Debug)]
pub struct ReadSite {
    index: u8,
    text: &'static str,
}

impl ReadSite {
    /// The site number `index` (below 32) for the key `text`.
    pub const fn new(index: u8, text: &'static str) -> ReadSite {
        assert!((index as usize) < ready::SITES, "the number of a read site");
        ReadSite { index, text }
    }
}

/// The first fields of an object, as [`Cx::fields_like`] found them. Good for as long as the object has the
/// shape that it had then: each access looks.
#[derive(Clone, Copy, Debug)]
pub struct Fields<'s> {
    o: Local<'s, JsObject>,
    shape: u64,
    count: usize,
}

/// What [`Cx::plan_puts`] found for an object: the puts of the fields of a model that can run no JS and not
/// fail. Good up to the next change of the object or of a prototype: [`Cx::run_puts`] looks.
#[derive(Clone, Copy, Debug)]
pub struct Puts<'s> {
    o: Local<'s, JsObject>,
    /// The shape of `o` then.
    shape: u64,
    facts: PutFacts,
    /// The keys of the model, and how many of them the object has.
    count: usize,
    own: usize,
}

impl<'s> Puts<'s> {
    /// True if the object has the shape of the plan, and no prototype had a structural change since.
    #[inline(always)]
    fn holds(&self, rt: &Runtime) -> bool {
        let now = rt.shapes.proto_epoch.get();
        shape::shape_of(self.o.bits()) == self.shape
            && now == self.facts.epoch
            && now != shape::EPOCH_SATURATED
    }

    /// The object above that has some of the keys: the values of [`Cx::above`] are its own properties.
    #[inline(always)]
    pub fn holder(&self) -> Option<Local<'s, JsObject>> {
        (self.facts.holder != 0).then(|| Cx::local(self.facts.holder))
    }
}

/// True if the first properties of the fast shape `s` are the ones of the shape `l`, with the same keys,
/// attributes and fields, all in the object. Not a GC point.
#[inline(never)]
fn begins_with(s: u64, l: u64) -> bool {
    let n = shape::count(l);
    shape::flags(s) & (flag::DICTIONARY | flag::UNIQUE) == 0
        && n <= shape::count(s)
        && n <= usize::from(shape::capacity(s))
        && shape::same_first(s, l, n)
}

/// True if an own data property with these attributes takes a store. (An accessor has no WRITABLE bit.)
#[inline(always)]
fn takes_store(attrs: i32) -> bool {
    attrs & (attr::WRITABLE | attr::ACCESSOR) == attr::WRITABLE
}

/// The facts of [`Cx::plan_puts`] for a model of the shape `s` and an object of the shape `t` with no elements that
/// has the first `own` keys; `None` if one of the puts could run JS or fail, or is no add. GC point (a shape that
/// no object had yet): the shapes live in Rust locals (CSS).
#[inline(never)]
fn facts_of(rt: &Runtime, s: u64, t: u64, own: usize) -> Option<PutFacts> {
    let n = shape::count(s);
    let key = |i| shape::key_at(s, i);
    let plain = shape::flags(t) & (flag::DICTIONARY | flag::UNIQUE) == 0 && shape::is_extensible(t);
    if !plain || own >= n || n > MOST_PUT {
        return None;
    }
    // The way of an object before this one: a child that adds a key says that its parent does not have it.
    let (mut end, mut next) = (t, own);
    while next < n
        && let Some(child) = shape::find_transition(end, key(next), attr::DEFAULT, Probe::Bits)
    {
        (end, next) = (child, next + 1);
    }
    let has = |i| shape::count(t) != 0 && shape::lookup_with(t, key(i), Probe::Bits).is_some();
    if !(0..own).all(has) || next < n && (next..n).any(has) {
        let none = PutFacts {
            end: 0,
            holder: 0,
            above: [u8::MAX; MOST_PUT],
            epoch: rt.shapes.proto_epoch.get(),
        };
        ready::of(rt).keep_puts(s, t, &none);
        return None;
    }
    let mut facts = facts_above(rt, s, shape::proto(t), own)?;
    for i in next..n {
        end = match shape::add(rt, end, key(i), attr::DEFAULT) {
            Added::Shape(child) => child,
            Added::Dictionary => return None,
        };
    }
    // Each value goes in with no look at the field (`Cx::run_puts`).
    let fields = shape::count(end);
    for f in fields - (n - own)..fields {
        field_rep::widen(rt, end, f);
    }
    facts.end = end;
    ready::of(rt).keep_puts(s, t, &facts);
    Some(facts)
}

/// The part of [`facts_of`] about the objects from the prototype `p` (or null) up. It is kept at the first one that
/// has a key: the classes of a program have one library class above them. Not a GC point.
fn facts_above(rt: &Runtime, s: u64, mut p: u64, own: usize) -> Option<PutFacts> {
    let n = shape::count(s);
    let key = |i| shape::key_at(s, i);
    let mut facts = PutFacts {
        end: 0,
        holder: 0,
        above: [u8::MAX; MOST_PUT],
        epoch: rt.shapes.proto_epoch.get(),
    };
    // (no model has this word for its shape)
    let above = !s;
    // The keys that no object up to `p` has, one bit for each.
    let mut open = (1_u32 << n) - 1;
    let mut first = 0;
    while p != NULL && open != 0 {
        let ps = shape::shape_of(p);
        if facts.holder == 0
            && let Some(kept) = ready::of(rt).puts(rt, above, ps)
        {
            return Some(kept);
        }
        // (a kind with steps of its own for some keys: the caller does the puts)
        if kinds::cell_kind(p) != kinds::OBJECT.get() || object::has_elements_cell(p) {
            return None;
        }
        // A dictionary can have none of the keys: the place of an entry is not kept.
        if shape::is_dictionary(ps) {
            let has = |i| props::own_get_with(rt, p, key(i), Probe::Bits).is_some();
            if (0..n).any(|i| open & (1 << i) != 0 && has(i)) {
                return None;
            }
            p = object::proto_of(p);
            continue;
        }
        for i in 0..n {
            if open & (1 << i) == 0 {
                continue;
            }
            // (a small shape is scanned: the prototypes of many classes would fill the lookup cache)
            let found = match shape::count(ps) <= shape::LINEAR_MAX {
                true => shape::lookup_with(ps, key(i), Probe::Bits),
                false => shape_cache::lookup(rt, ps, key(i), Probe::Bits),
            };
            let Some(found) = found else { continue };
            let field = u8::try_from(found.index).ok().filter(|&f| f != u8::MAX)?;
            let is_plain = match i < own {
                true => !found.details.is_accessor(),
                false => takes_store(found.details.attrs()),
            };
            if !is_plain || facts.holder != 0 && facts.holder != p {
                return None;
            }
            (facts.holder, facts.above[i], first) = (p, field, ps);
            open &= !(1 << i);
        }
        p = shape::proto(ps);
    }
    if first != 0 {
        ready::of(rt).keep_puts(above, first, &facts);
    }
    Some(facts)
}

impl<'s> Cx<'s> {
    /// The fields of `o` (any value) if `o` is an ordinary object whose first properties are those of `like`
    /// ([`Cx::new_template`]): the same keys in the same order, writable data properties. Later properties and
    /// another prototype are no difference, so one `like` is good for each subclass. `None` says nothing. Not a
    /// GC point.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig, Local};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let (above, o) = (cx.new_object(), cx.new_object());
    ///     let (x, y, z) = (cx.key("x"), cx.key("y"), cx.key("z"));
    ///     let like = cx.new_template(above, &[(x, Local::null())]);
    ///     assert!(cx.fields_like(o.into(), like).is_none());
    ///     cx.write_prop(o.into(), x, Local::int32(1))?;
    ///     cx.write_prop(o.into(), y, Local::int32(2))?;
    ///     let f = cx.fields_like(o.into(), like).unwrap();
    ///     assert_eq!(cx.field(&f, 0).and_then(|v| v.as_int32()), Some(1));
    ///     assert!(cx.field(&f, 1).is_none());
    ///     assert!(cx.set_field(&f, 0, Local::int32(3)));
    ///     assert_eq!(cx.get(o, "x")?.as_int32(), Some(3));
    ///     cx.write_prop(o.into(), z, Local::int32(4))?;
    ///     assert!(cx.field(&f, 0).is_none() && !cx.set_field(&f, 0, Local::int32(5)));
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    #[inline]
    pub fn fields_like(&self, o: Local<'s>, like: Local<'s, JsObject>) -> Option<Fields<'s>> {
        let object = o.as_object()?;
        let (s, l) = (shape::shape_of(o.bits()), form_of(like.bits())?);
        let count = shape::count(l);
        if kinds::cell_kind(o.bits()) != kinds::OBJECT.get()
            || !(s == l || begins_with(s, l))
            || !call::human_fast_paths(self.rt())
        {
            return None;
        }
        Some(Fields {
            o: object,
            shape: s,
            count,
        })
    }

    /// The value of field `i` of `f`, or `None` if the object has another shape now. Not a GC point.
    #[inline(always)]
    pub fn field(&self, f: &Fields<'s>, i: usize) -> Option<Local<'s>> {
        let o = f.o.bits();
        if shape::shape_of(o) != f.shape || i >= f.count {
            return None;
        }
        let v = props::field_get(o, f.shape, i);
        (v != HOLE).then(|| Self::local(v))
    }

    /// Writes `v` to field `i` of `f`. False, and nothing changed, if the object has another shape now. Not a
    /// GC point.
    #[inline(always)]
    pub fn set_field(&mut self, f: &Fields<'s>, i: usize, v: Local<'s>) -> bool {
        let o = f.o.bits();
        if shape::shape_of(o) != f.shape || i >= f.count {
            return false;
        }
        props::field_set(self.rt(), o, f.shape, i, v.bits());
        true
    }

    /// The puts `o[key i] = ..` (strict) for each field i of `like` ([`Cx::new_template`]; at most 8), in order,
    /// when `o` (any value) is an ordinary object with none of the keys, and no put runs JS or fails. `None`
    /// says nothing: the caller does the puts ([`Cx::write_prop`]). GC point; runs no JS.
    ///
    /// `own`: the first keys of `like` that `o` must have itself. They get no put; [`Cx::above`] tells what the
    /// objects above have for them, too. Each `like` goes with one number.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig, Local};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let (above, x, y) = (cx.new_object(), cx.key("x"), cx.key("y"));
    ///     let null = Local::null();
    ///     let like = cx.new_template(above, &[(x, null), (y, null)]);
    ///     cx.write_prop(above.into(), x, Local::int32(7))?;
    ///     let o = cx.new_instance(above.into());
    ///     let puts = cx.plan_puts(o.into(), like, 0).unwrap();
    ///     assert_eq!(cx.above(&puts, 0).and_then(|v| v.as_int32()), Some(7));
    ///     assert!(cx.above(&puts, 1).is_some_and(|v| v.is_undefined()));
    ///     assert!(puts.holder().is_some_and(|h| h.is_same_bits(&above)));
    ///     assert!(cx.run_puts(&puts, &[Local::int32(1), Local::int32(2)]));
    ///     assert_eq!(cx.get(o, "y")?.as_int32(), Some(2));
    ///     assert!(!cx.run_puts(&puts, &[null, null]) && cx.plan_puts(o.into(), like, 0).is_none());
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    #[inline]
    pub fn plan_puts(
        &mut self,
        o: Local<'s>,
        like: Local<'s, JsObject>,
        own: usize,
    ) -> Option<Puts<'s>> {
        let (rt, b) = (self.rt(), o.bits());
        let (object, s) = (o.as_object()?, form_of(like.bits())?);
        if kinds::cell_kind(b) != kinds::OBJECT.get()
            || object::has_elements_cell(b)
            || !call::human_fast_paths(rt)
        {
            return None;
        }
        let t = shape::shape_of(b);
        let facts = match ready::of(rt).puts(rt, s, t) {
            Some(PutFacts { end: 0, .. }) => return None,
            Some(facts) => facts,
            None => facts_of(rt, s, t, own)?,
        };
        Some(Puts {
            o: object,
            shape: t,
            facts,
            count: shape::count(s),
            own,
        })
    }

    /// What the objects above `o` have for key i now: a value or undefined. It is what `o[key i]` reads before the
    /// puts of `p`, if key i is not one of the object's own.
    /// `None` after a change of the object or of a prototype. Not a GC point.
    #[inline(always)]
    pub fn above(&self, p: &Puts<'s>, i: usize) -> Option<Local<'s>> {
        if !p.holds(self.rt()) || i >= p.count {
            return None;
        }
        let (holder, field) = (p.facts.holder, p.facts.above[i]);
        if field == u8::MAX {
            return Some(Local::undefined());
        }
        let v = props::field_get(holder, shape::shape_of(holder), usize::from(field));
        (v != HOLE).then(|| Self::local(v))
    }

    /// Does the puts of `p` with `values`, one for each key that the object does not have. False, and nothing is done, after a change of the
    /// object or of a prototype, and for another count of values. GC point; runs no JS.
    #[inline]
    pub fn run_puts(&mut self, p: &Puts<'s>, values: &[Local<'s>]) -> bool {
        let rt = self.rt();
        let news = p.count - p.own;
        if !p.holds(rt) || values.len() != news {
            return false;
        }
        let (o, end) = (p.o.bits(), p.facts.end);
        let have = shape::count(end) - news;
        if shape::count(end) <= usize::from(shape::capacity(end)) {
            // All of them are in the object, and any Value fits (`facts_of` widened the fields).
            let (_, first) = props::field_place(end, have);
            let cell = object::cell(o);
            for (i, v) in values.iter().enumerate() {
                object::wr(&rt.heap, cell, first + 8 * i, v.bits());
            }
        } else {
            // GC point (a SLOTS cell): the object, the shapes and the values live in Rust locals (CSS).
            props::reserve_field(rt, o, end, have + news - 1);
            for (i, v) in values.iter().enumerate() {
                props::field_init(rt, o, end, have + i, v.bits());
            }
        }
        shape::install(rt, o, end);
        true
    }

    /// OrdinaryObjectCreate(`proto`) (§10.1.12), as [`Cx::new_object_with_proto`], for a constructor that runs
    /// often: the first shape is kept for the prototype. `proto` is an object or null. GC point.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig, Local};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let above = cx.new_object();
    ///     let (o, bare) = (cx.new_instance(above.into()), cx.new_instance(Local::null()));
    ///     assert!(cx.get_prototype_of(o)?.is_same_bits(&above));
    ///     assert!(cx.get_prototype_of(bare)?.is_null());
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    pub fn new_instance(&mut self, proto: Local<'s>) -> Local<'s, JsObject> {
        let (rt, p) = (self.rt(), proto.bits());
        assert!(
            p == NULL || kinds::is_object(p),
            "a prototype is an object or null"
        );
        // GC points: the shape lives in a Rust local (CSS).
        let s = ready::of(rt).root_shape(rt, p, kinds::OBJECT, slack::GENEROUS);
        let o = object::alloc_from_shape(rt, kinds::OBJECT, s);
        Self::local(o.to_value().to_bits())
    }

    /// The model of [`Cx::new_closure_like`]: a function with the steps, the `name` and the `length` of `f`, a host
    /// function of the old kind (`HostMember::constructs`), with the own properties of
    /// `function name() {}; name[key] = ..`: `length`, `name`, `prototype` and `key`, in this order. No program
    /// must reach it. GC point.
    pub fn closure_model(
        &mut self,
        f: Local<'s, JsFunction>,
        key: Local<'s, JsKey>,
    ) -> Option<Local<'s, JsFunction>> {
        let (rt, f, key) = (self.rt(), f.bits(), key.bits());
        let info = object::function_info(f);
        if info.host.is_none() || !info.is_constructor() || key::probe(key) != Probe::Bits {
            return None;
        }
        // GC points: all values live in Rust locals (CSS).
        let prototype = exotic::function_prototype(rt, f);
        let name = props::own_get_with(rt, f, rt.atom(Atom::Name), Probe::Bits)?.0;
        let mut s = shape::initial_shape(rt, object::proto_of(f), kinds::FUNCTION, CLOSURE_FIELDS);
        for (key, attrs) in [
            (rt.atom(Atom::Length), attr::CONFIGURABLE),
            (rt.atom(Atom::Name), attr::CONFIGURABLE),
            (rt.atom(Atom::Prototype), attr::WRITABLE),
            (key, attr::DEFAULT),
        ] {
            let Added::Shape(child) = shape::add(rt, s, key, attrs) else {
                return None;
            };
            s = child;
        }
        // Each value goes in with no look at the field.
        field_rep::widen_all(rt, s);
        field_rep::widen_all(rt, shape::shape_of(prototype));
        let length = crate::conv::num(f64::from(info.length));
        let fields = [length, name, prototype, UNDEFINED];
        Some(Self::local(new_closure(rt, info, s, UNDEFINED, &fields)))
    }

    /// Another function like `model`, a function of [`Cx::closure_model`], as `function name() {}; name[key] = last`
    /// makes one: with the closure data `data` and a new `prototype`. The last step is the `[[Set]]` of strict code,
    /// so a setter `key` above a function runs. GC point.
    ///
    /// ```
    /// # use ep9_vm::{HostTable, Isolate, IsolateConfig, Local};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     fn table(t: &mut HostTable) {
    ///         t.method("f", 2, |cx, _, args, _| Ok(cx.closure_data(args.callee()))).constructs();
    ///     }
    ///     let (o, x) = (cx.new_object(), cx.key("x"));
    ///     cx.define_host_members(o, table, Local::null())?;
    ///     let f = cx.get(o, "f")?.as_function().unwrap();
    ///     let model = cx.closure_model(f, x).unwrap();
    ///     let g = cx.new_closure_like(model, Local::int32(5), Local::int32(6))?;
    ///     assert_eq!(cx.call(g, Local::undefined(), &[])?.as_int32(), Some(5));
    ///     assert_eq!(cx.get(g, x)?.as_int32(), Some(6));
    ///     let p = cx.get(g, "prototype")?;
    ///     assert!(cx.get_v(p, "constructor")?.is_same_bits(&g));
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    pub fn new_closure_like(
        &mut self,
        model: Local<'s, JsFunction>,
        data: Local<'s>,
        last: Local<'s>,
    ) -> JsResult<Local<'s, JsFunction>> {
        let (rt, m) = (self.rt(), model.bits());
        let s = shape::shape_of(m);
        assert!(
            shape::count(s) == usize::from(CLOSURE_FIELDS) && shape::capacity(s) == CLOSURE_FIELDS,
            "a function of closure_model"
        );
        let like = props::field_get(m, s, 2);
        // GC points: all values live in Rust locals (CSS).
        let p = object::alloc_from_shape(rt, kinds::OBJECT, shape::shape_of(like));
        let prototype = p.to_value().to_bits();
        let key = shape::key_at(s, usize::from(CLOSURE_FIELDS) - 1);
        let is_add = call::human_fast_paths(rt) && none_above(rt, shape::proto(s), key);
        let fields = [
            props::field_get(m, s, 0),
            props::field_get(m, s, 1),
            prototype,
            if is_add { last.bits() } else { UNDEFINED },
        ];
        let first = if is_add { s } else { shape::remove_last(s) };
        let f = new_closure(rt, object::function_info(m), first, data.bits(), &fields);
        let (_, constructor) = props::field_place(shape::shape_of(prototype), 0);
        object::wr(&rt.heap, p, constructor, f);
        if !is_add {
            property::set(self.cx, f, key, last.bits(), true)?;
        }
        Ok(Self::local(f))
    }

    /// `base[text of the site]`, as [`Cx::stored_prop`]: `None` if a getter, a proxy or another object with steps of its
    /// own has to tell. For a read that a library function makes at each call, mostly from objects of one shape: a class,
    /// a listener, the options. GC point; runs no JS.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig, Local, ReadSite};
    /// static X: ReadSite = ReadSite::new(31, "x");
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let above = cx.new_object();
    ///     let o = cx.new_object_with_proto(above);
    ///     for i in 0..3 {
    ///         cx.put(above, "x", Local::int32(i))?;
    ///         assert_eq!(cx.read_site(&X, o.into()).and_then(|v| v.as_int32()), Some(i));
    ///     }
    ///     cx.put(o, "x", Local::int32(7))?;
    ///     assert_eq!(cx.read_site(&X, o.into()).and_then(|v| v.as_int32()), Some(7));
    ///     assert!(cx.read_site(&X, Local::null()).is_none());
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    #[inline(always)]
    pub fn read_site(&mut self, site: &'static ReadSite, base: Local<'s>) -> Option<Local<'s>> {
        let rt = self.rt();
        let mark = core::ptr::from_ref(site).addr();
        if base.is_object()
            && let Some(v) = ready::of(rt).read_at(rt, usize::from(site.index), mark, base.bits())
        {
            return Some(Self::local(v));
        }
        self.find_site(site, base)
    }

    /// The part of [`Cx::read_site`] for a shape that is not kept: the second time in a row keeps it.
    #[inline(never)]
    fn find_site(&mut self, site: &'static ReadSite, base: Local<'s>) -> Option<Local<'s>> {
        let (i, mark) = (usize::from(site.index), core::ptr::from_ref(site).addr());
        let key = match ready::of(self.rt()).key_at(i, mark) {
            Some(key) => Self::local(key),
            None => {
                let key = self.key(site.text);
                ready::of(self.rt()).keep_key_at(i, mark, key.bits());
                key
            }
        };
        if !base.is_object() || !ready::of(self.rt()).missed_again(i, base.bits()) {
            return self.stored_prop(base, key);
        }
        let v = self.kept_prop(base, key);
        let rt = self.rt();
        ready::of(rt).keep_at(rt, i, mark, base.bits(), key.bits());
        v
    }

    /// True if `for (const x of list)` over a new Array runs no JS now: nobody replaced the method or `next`. False also
    /// before the first iteration of an Array, which makes the two functions. Not a GC point.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig, Local, WellKnownSymbol};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let list = cx.new_array();
    ///     cx.get_iterator(list)?;
    ///     assert!(cx.array_steps_are_known());
    ///     let above = cx.get_prototype_of(list)?.as_object().unwrap();
    ///     let iterator = cx.well_known_symbol(WellKnownSymbol::ITERATOR);
    ///     cx.put(above, iterator, Local::null())?;
    ///     assert!(!cx.array_steps_are_known());
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    pub fn array_steps_are_known(&self) -> bool {
        let rt = self.rt();
        let method = symbol::well_known(rt, WellKnownSymbol::Iterator);
        let values = from_prototype(rt, rt.root(Root::ArrayPrototype), method);
        let proto = rt.root(Root::ArrayIteratorPrototype);
        let next = from_prototype(rt, proto, rt.atom(Atom::Next));
        call::human_fast_paths(rt)
            && values.is_some_and(|f| is_vm_function(rt, f, natives::vm::ARRAY_VALUES))
            && next.is_some_and(|f| is_vm_function(rt, f, natives::vm::ITERATOR_NEXT))
    }

    /// `base[key]` (GetV, §7.3.3) for any value `base`, as [`Cx::get_v`]: for a property that library code
    /// reads at each call from objects of many shapes. GC point; a getter and a proxy run JS.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig, Local};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let (o, x, y) = (cx.new_object(), cx.key("x"), cx.key("y"));
    ///     cx.write_prop(o.into(), x, Local::int32(1))?;
    ///     assert_eq!(cx.read_prop(o.into(), x)?.as_int32(), Some(1));
    ///     assert!(cx.read_prop(o.into(), y)?.is_undefined());
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    #[inline(never)]
    pub fn read_prop(&mut self, base: Local<'s>, key: Local<'s, JsKey>) -> JsResult<Local<'s>> {
        self.read_prop_here(base, key)
    }

    /// [`Cx::read_prop`] with its first look in the code of the caller: for the one or two reads that decide how
    /// long a short function takes. GC point; a getter and a proxy run JS.
    #[inline(always)]
    pub fn read_prop_here(
        &mut self,
        base: Local<'s>,
        key: Local<'s, JsKey>,
    ) -> JsResult<Local<'s>> {
        let (o, k) = (base.bits(), key.bits());
        match own_held(self.rt(), o, k) {
            Own::Value(v) => Ok(Self::local(v)),
            Own::None(NULL) => Ok(Local::undefined()),
            Own::None(p) => self.read_above(o, p, k),
            Own::Unknown => self.read_above(o, o, k),
        }
    }

    /// The part of [`Cx::read_prop`] for a property that is not the object's own (`p`: the prototype), or not in
    /// the lookup cache (`p`: `o`).
    #[inline(never)]
    fn read_above(&mut self, o: u64, p: u64, k: u64) -> JsResult<Local<'s>> {
        if let Some(v) = from_prototype(self.rt(), p, k) {
            return Ok(Self::local(v));
        }
        let v = match stored(self.cx, o, k) {
            Some(v) => v?,
            None => property::get(self.cx, o, k)?,
        };
        Ok(Self::local(v))
    }

    /// `base[key]` if it is known with no code run: the value of a stored data property of `base` or of the first
    /// object above it that has the key, or undefined if none has it. `None`: a getter, a proxy or another object
    /// with steps of its own, or a primitive. Not a GC point.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig, Local};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let (above, x) = (cx.new_object(), cx.key("x"));
    ///     let o = cx.new_object_with_proto(above);
    ///     cx.write_prop(above.into(), x, Local::int32(1))?;
    ///     assert_eq!(cx.stored_prop(o.into(), x).and_then(|v| v.as_int32()), Some(1));
    ///     assert!(cx.stored_prop(Local::null(), x).is_none());
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    #[inline(never)]
    pub fn stored_prop(&self, base: Local<'s>, key: Local<'s, JsKey>) -> Option<Local<'s>> {
        let (rt, o, k) = (self.rt(), base.bits(), key.bits());
        let v = match own_held(rt, o, k) {
            Own::Value(v) => Some(v),
            Own::None(p) => from_above(rt, p, k),
            Own::Unknown => from_prototype(rt, o, k),
        };
        if let Some(v) = v {
            return Some(Self::local(v));
        }
        if !kinds::is_object(o) || key::probe(k) != Probe::Bits || !call::human_fast_paths(rt) {
            return None;
        }
        let (v, attrs) = property::stored_get(rt, o, k)?;
        (attrs & attr::ACCESSOR == 0).then(|| Self::local(v))
    }

    /// The value of the own data property `key` of `base`, if its shape tells. `None` says nothing: for a caller that has
    /// another way. Not a GC point.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig, Local};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let (above, x) = (cx.new_object(), cx.key("x"));
    ///     let o = cx.new_object_with_proto(above);
    ///     cx.write_prop(above.into(), x, Local::int32(1))?;
    ///     assert!(cx.own_prop(o.into(), x).is_none());
    ///     cx.write_prop(o.into(), x, Local::int32(2))?;
    ///     assert_eq!(cx.own_prop(o.into(), x).and_then(|v| v.as_int32()), Some(2));
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    #[inline(always)]
    pub fn own_prop(&self, base: Local<'s>, key: Local<'s, JsKey>) -> Option<Local<'s>> {
        let (rt, o, k) = (self.rt(), base.bits(), key.bits());
        match own_held(rt, o, k) {
            Own::Value(v) => Some(Self::local(v)),
            Own::None(_) => None,
            Own::Unknown => find_own(rt, o, k).map(Self::local),
        }
    }

    /// [`Cx::stored_prop`] with the place of the property kept for the shape of `base`: for an object with a shape that
    /// comes again and again, as a class, a listener, `{}`. Not a GC point.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig, Local};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let (above, x) = (cx.new_object(), cx.key("x"));
    ///     let o = cx.new_object_with_proto(above);
    ///     cx.write_prop(above.into(), x, Local::int32(1))?;
    ///     assert_eq!(cx.kept_prop(o.into(), x).and_then(|v| v.as_int32()), Some(1));
    ///     cx.write_prop(o.into(), x, Local::int32(2))?;
    ///     assert_eq!(cx.kept_prop(o.into(), x).and_then(|v| v.as_int32()), Some(2));
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    #[inline(always)]
    pub fn kept_prop(&self, base: Local<'s>, key: Local<'s, JsKey>) -> Option<Local<'s>> {
        let rt = self.rt();
        if base.is_object()
            && let Some(v) = ready::of(rt).read(rt, base.bits(), key.bits())
        {
            return Some(Self::local(v));
        }
        self.find_prop(base, key)
    }

    /// The part of [`Cx::kept_prop`] with nothing kept.
    #[inline(never)]
    fn find_prop(&self, base: Local<'s>, key: Local<'s, JsKey>) -> Option<Local<'s>> {
        if base.is_object()
            && let Some(v) = find_holder(self.rt(), base.bits(), key.bits())
        {
            return Some(Self::local(v));
        }
        self.stored_prop(base, key)
    }

    /// `base[key] = v` of strict JS code (PutValue, §6.2.5.6) for any value `base`, as [`Cx::put`]: for a
    /// property that library code writes at each call. GC point; a setter and a proxy run JS.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig, Local};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let (above, x) = (cx.new_object(), cx.key("x"));
    ///     let o = cx.new_object_with_proto(above);
    ///     cx.write_prop(o.into(), x, Local::int32(1))?;
    ///     cx.write_prop(o.into(), x, Local::int32(2))?;
    ///     assert_eq!(cx.get(o, x)?.as_int32(), Some(2));
    ///     assert!(cx.get(above, x)?.is_undefined());
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    #[inline(never)]
    pub fn write_prop(
        &mut self,
        base: Local<'s>,
        key: Local<'s, JsKey>,
        v: Local<'s>,
    ) -> JsResult<()> {
        let (o, k, v) = (base.bits(), key.bits(), v.bits());
        if store_held(self.rt(), o, k, v) {
            return Ok(());
        }
        self.write_new(o, k, v)
    }

    /// The part of [`Cx::write_prop`] for a new property, or for one that is not in the lookup cache.
    #[inline(never)]
    fn write_new(&mut self, o: u64, k: u64, v: u64) -> JsResult<()> {
        if put(self.rt(), o, k, v) {
            return Ok(());
        }
        property::set(self.cx, o, k, v, true)
    }

    /// Item `i` of an Array of [`Cx::new_record`], as [`Cx::dense_element`] in fewer steps: for the record that a
    /// host function reads at each call. `None` for a hole and for an Array of another form. Not a GC point.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig, Local};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let a = cx.new_record(&[Local::int32(1), Local::null()]);
    ///     assert!(cx.record_item(a, 1).is_some_and(|v| v.is_null()) && cx.record_item(a, 2).is_none());
    ///     let empty = cx.new_array();
    ///     assert!(cx.record_item(empty, 0).is_none());
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    #[inline(always)]
    pub fn record_item(&self, a: Local<'s, JsArray>, i: usize) -> Option<Local<'s>> {
        let e = object::rd(object::cell(a.bits()), obj::ELEMENTS);
        if e == UNDEFINED || kinds::cell_kind(e) != kinds::ELEMENTS.get() {
            return None;
        }
        let c = object::cell(e);
        if i >= object::rd_i32(c, elems::CAPACITY) as usize {
            return None;
        }
        let v = object::rd(c, elems::DATA + 8 * i);
        (v != HOLE).then(|| Self::local(v))
    }
}

#[cfg(test)]
mod tests;

//! Facts that the builtins need again and again, kept up to the next GC (READY): the atoms of a
//! few names, the shapes of the objects that some builtins make at each call, and the field in
//! which the objects of a shape keep their identity hash.
//!
//! ```text
//!  Ready::name(rt, Name::Value)        the atom "value", with no hash of its text
//!  Ready::shape(rt, Form::DataDesc, p) the shape { value, writable, enumerable, configurable }
//!                                      under the prototype p, with no transition walk
//!  Ready::hash_field(o)                the identity hash of o in one load (ordered_table.rs)
//!  Ready::array_shape(rt, kind)        the shape of a new Array of a packed kind
//!  Ready::builtin(rt, b, id)           the function object of a builtin of the first realm
//!  descriptor_fields(rt, o)            the 6 fields of a descriptor object with no JS run
//!  new_descriptor(rt, data, v)         FromPropertyDescriptor (§6.2.6.4) of a full descriptor
//! ```
//!
//! | Rule | Why |
//! |---|---|
//! | emptied at every GC (with the trap cache, `proxy.rs`, in the shape lookup cache) | an atom or a shape in it is no root, and a dead shape's id can name a new shape |
//! | a shape is one that the spec steps reach too: the initial shape of the same object, then the same adds in the same order | the object is the one that the spec steps make |
//! | its fields are ANY (`field_rep::widen_all`) | each Value can go in with no field hook |
//! | the prototype is part of the entry | a later realm has other prototypes |
//! | with no free place in the shape tree there is no shape until the next GC | the caller takes the spec steps |

use core::cell::Cell;

use ep9_heap::KindId;

use crate::builtins::{self, BuiltinId};
use crate::frame::{HOLE, NULL};
use crate::key::Probe;
use crate::kinds;
use crate::object::{self, attr, obj};
use crate::runtime::{Root, Runtime};
use crate::shape::{self, Added};
use crate::{call, conv, elements, field_rep, props, shape_cache};

/// The names that [`Ready::name`] keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Name {
    Value,
    Writable,
    Get,
    Set,
    Enumerable,
    Configurable,
    /// The adder of a Set (`Name::Set` is the one of a Map).
    Add,
    /// The text before the name of a bound function (§20.2.3.2 step 9).
    BoundSpace,
}

impl Name {
    const COUNT: usize = 8;
    /// The fields of a property descriptor.
    const FIELDS: [Name; 6] = [
        Name::Value,
        Name::Writable,
        Name::Get,
        Name::Set,
        Name::Enumerable,
        Name::Configurable,
    ];

    /// The text of the name.
    pub(crate) const fn text(self) -> &'static str {
        match self {
            Name::Value => "value",
            Name::Writable => "writable",
            Name::Get => "get",
            Name::Set => "set",
            Name::Enumerable => "enumerable",
            Name::Configurable => "configurable",
            Name::Add => "add",
            Name::BoundSpace => "bound ",
        }
    }
}

/// The objects whose shape [`Ready::shape`] keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Form {
    /// { value, writable, enumerable, configurable } (OBJECT).
    DataDesc,
    /// { get, set, enumerable, configurable } (OBJECT).
    AccessorDesc,
    /// A bound function with `length` and `name`, both {c} (BOUND_FUNCTION).
    Bound,
}

impl Form {
    const COUNT: usize = 3;

    /// The kind, the in-object slots (those of the object of the spec steps) and the
    /// attributes of each property.
    const fn layout(self) -> (KindId, u8, i32) {
        match self {
            Form::DataDesc | Form::AccessorDesc => (kinds::OBJECT, 4, attr::DEFAULT),
            Form::Bound => (kinds::BOUND_FUNCTION, 2, attr::CONFIGURABLE),
        }
    }
}

/// The builtin functions that [`Ready::builtin`] keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Builtin {
    ArrayValues,
    ArrayNext,
    IteratorIterator,
    SetValues,
    SetNext,
    SetAdd,
    MapEntries,
    MapNext,
    MapSet,
    /// `get Array [ @@species ]`.
    ArraySpecies,
}

impl Builtin {
    const COUNT: usize = 10;
}

/// The collection classes of [`Ready::collection_shape`].
const COLLECTIONS: usize = 4;

/// The places of [`Ready::hash_field`].
const HASH_FIELDS: usize = 64;

/// The field of the identity hash in the objects of one ShapeId (0: empty).
#[derive(Default)]
struct HashField {
    shape: Cell<u32>,
    /// Twice the byte offset, plus 1 for a field of the SLOTS cell.
    place: Cell<u32>,
}

/// A kept shape (0: none), its prototype, and whether the last try found no free place.
#[derive(Default)]
struct Kept {
    proto: Cell<u64>,
    shape: Cell<u64>,
    refused: Cell<bool>,
}

/// The cache (the module docs). One per isolate, inside the shape lookup cache.
pub(crate) struct Ready {
    used: Cell<bool>,
    hashes: [HashField; HASH_FIELDS],
    names: [Cell<u64>; Name::COUNT],
    shapes: [Kept; Form::COUNT],
    /// The first shape of the objects of each collection class.
    collections: [Kept; COLLECTIONS],
    /// The shape of an Array with no own property, of the kinds PACKED_INT32 and
    /// PACKED_ELEMENTS.
    arrays: [Kept; 2],
    /// The builtin functions of the realm `realm` (0: none is kept).
    builtins: [Cell<u64>; Builtin::COUNT],
    realm: Cell<u64>,
    /// The last prototype that [`no_field_above`] found clear, and the count of
    /// `ShapeState::proto_epoch` then.
    clear: (Cell<u64>, Cell<u32>),
    /// The same for [`no_spreadable_above`].
    unspread: (Cell<u64>, Cell<u32>),
}

impl Default for Ready {
    fn default() -> Ready {
        Ready {
            used: Cell::new(false),
            hashes: [const {
                HashField {
                    shape: Cell::new(0),
                    place: Cell::new(0),
                }
            }; HASH_FIELDS],
            names: Default::default(),
            shapes: Default::default(),
            collections: Default::default(),
            arrays: Default::default(),
            builtins: Default::default(),
            realm: Cell::new(0),
            clear: Default::default(),
            unspread: Default::default(),
        }
    }
}

impl Ready {
    /// Empties the cache (every GC). Not a GC point.
    pub(crate) fn flush(&self) {
        if !self.used.replace(false) {
            return;
        }
        for h in &self.hashes {
            h.shape.set(0);
        }
        for n in &self.names {
            n.set(0);
        }
        let kept = self.shapes.iter().chain(&self.collections);
        for k in kept.chain(&self.arrays) {
            k.shape.set(0);
            k.refused.set(false);
        }
        self.drop_builtins(0);
        self.clear.0.set(0);
        self.unspread.0.set(0);
    }

    /// Forgets the builtins, for the realm `realm` from now on.
    fn drop_builtins(&self, realm: u64) {
        for b in &self.builtins {
            b.set(0);
        }
        self.realm.set(realm);
    }

    /// `builtins::existing_function(rt, id)`: the function object of the builtin `b`, whose id is
    /// `id`, in the current realm; `None` in a realm after the first. Not a GC point.
    #[inline(always)]
    pub(crate) fn builtin(&self, rt: &Runtime, b: Builtin, id: BuiltinId) -> Option<u64> {
        let kept = self.builtins[b as usize].get();
        if kept != 0 && self.realm.get() == rt.root(Root::Realm) {
            return Some(kept);
        }
        self.find_builtin(rt, b, id)
    }

    #[cold]
    #[inline(never)]
    fn find_builtin(&self, rt: &Runtime, b: Builtin, id: BuiltinId) -> Option<u64> {
        let f = builtins::existing_function(rt, id)?;
        let realm = rt.root(Root::Realm);
        if self.realm.get() != realm {
            self.drop_builtins(realm);
        }
        self.builtins[b as usize].set(f);
        self.used.set(true);
        Some(f)
    }

    /// The first shape of a SLOT_OBJECT with no property under the prototype `proto` (an
    /// object), kept for the collection class number `class` (0-3). GC point only when it is not
    /// kept.
    #[inline(always)]
    pub(crate) fn collection_shape(&self, rt: &Runtime, class: usize, proto: u64) -> u64 {
        let kept = &self.collections[class];
        if kept.shape.get() != 0 && kept.proto.get() == proto {
            return kept.shape.get();
        }
        // GC point first: `proto` lives in a Rust local (CSS).
        let s = shape::initial_shape(rt, proto, kinds::SLOT_OBJECT, 0);
        kept.proto.set(proto);
        kept.shape.set(s);
        self.used.set(true);
        s
    }

    /// The shape of an Array of the current realm with no own property and the packed elements
    /// kind `ek`, whose store holds Values. GC point only when it is not kept.
    #[inline(always)]
    pub(crate) fn array_shape(&self, rt: &Runtime, ek: u8) -> u64 {
        let kept = &self.arrays[usize::from(ek == elements::kind::PACKED_ELEMENTS)];
        let proto = rt.root(Root::ArrayPrototype);
        if kept.shape.get() != 0 && kept.proto.get() == proto {
            return kept.shape.get();
        }
        self.find_array_shape(rt, ek, proto)
    }

    #[cold]
    #[inline(never)]
    fn find_array_shape(&self, rt: &Runtime, ek: u8, proto: u64) -> u64 {
        use elements::kind::{PACKED_ELEMENTS, PACKED_INT32};
        assert!(ek == PACKED_INT32 || ek == PACKED_ELEMENTS);
        // GC points first: `proto` and `s` live in Rust locals (CSS).
        let s = shape::initial_shape(rt, proto, kinds::ARRAY, 0);
        let s = shape::with_elements_kind(rt, s, ek).expect("a shape with no property");
        let kept = &self.arrays[usize::from(ek == PACKED_ELEMENTS)];
        kept.proto.set(proto);
        kept.shape.set(s);
        self.used.set(true);
        s
    }

    /// The atom of `n`. GC point only when it is not kept.
    #[inline(always)]
    pub(crate) fn name(&self, rt: &Runtime, n: Name) -> u64 {
        match self.names[n as usize].get() {
            0 => self.find_name(rt, n),
            a => a,
        }
    }

    #[cold]
    #[inline(never)]
    fn find_name(&self, rt: &Runtime, n: Name) -> u64 {
        // GC point first: the GC empties the cache, then the atom goes in.
        let a = crate::atoms::intern_str(rt, n.text());
        self.names[n as usize].set(a);
        self.used.set(true);
        a
    }

    /// The shape of `form` for an object with the prototype `proto` (an object); `None` if the
    /// shape tree has no free place for it. GC point only when it is not kept.
    #[inline(always)]
    pub(crate) fn shape(&self, rt: &Runtime, form: Form, proto: u64) -> Option<u64> {
        let kept = &self.shapes[form as usize];
        if kept.shape.get() != 0 && kept.proto.get() == proto {
            return Some(kept.shape.get());
        }
        self.find_shape(rt, form, proto)
    }

    #[cold]
    #[inline(never)]
    fn find_shape(&self, rt: &Runtime, form: Form, proto: u64) -> Option<u64> {
        let kept = &self.shapes[form as usize];
        if kept.refused.get() {
            return None;
        }
        // GC points first (a GC empties the cache): `proto`, the names and `s` live in Rust
        // locals (CSS).
        let names = match form {
            Form::DataDesc => [
                Name::Value,
                Name::Writable,
                Name::Enumerable,
                Name::Configurable,
            ]
            .map(|n| self.name(rt, n))
            .to_vec(),
            Form::AccessorDesc => [Name::Get, Name::Set, Name::Enumerable, Name::Configurable]
                .map(|n| self.name(rt, n))
                .to_vec(),
            Form::Bound => {
                use crate::runtime::Atom;
                vec![rt.atom(Atom::Length), rt.atom(Atom::Name)]
            }
        };
        let (kind, capacity, attrs) = form.layout();
        let mut s = shape::initial_shape(rt, proto, kind, capacity);
        for &k in &names {
            match shape::add(rt, s, k, attrs) {
                Added::Shape(next) => s = next,
                Added::Dictionary => {
                    kept.refused.set(true);
                    self.used.set(true);
                    return None;
                }
            }
        }
        field_rep::widen_all(rt, s);
        kept.proto.set(proto);
        kept.shape.set(s);
        self.used.set(true);
        Some(s)
    }

    /// The Value in the field where the objects of `o`'s shape keep their identity hash;
    /// `None` if the field of that shape is not known. Not a GC point.
    #[inline(always)]
    pub(crate) fn hash_field(&self, o: u64) -> Option<u64> {
        let id = shape::shape_of(o) as u32;
        let e = self.hash_place(id);
        if e.shape.get() != id {
            return None;
        }
        let place = e.place.get();
        let c = object::cell(o);
        let holder = if place & 1 == 0 {
            c
        } else {
            object::cell(object::rd(c, obj::SLOTS))
        };
        Some(object::rd(holder, (place >> 1) as usize))
    }

    #[inline(always)]
    fn hash_place(&self, id: u32) -> &HashField {
        // A SHAPE cell has 64 bytes.
        &self.hashes[(id >> 6) as usize & (HASH_FIELDS - 1)]
    }

    /// Notes where `o` keeps its own data property `key`, the identity hash, if its shape tells
    /// it (a fast shape: another set of properties is another shape). Not a GC point.
    pub(crate) fn note_hash(&self, rt: &Runtime, o: u64, key: u64) {
        let s = shape::shape_of(o);
        if shape::is_dictionary(s) {
            return;
        }
        if let Some(f) = shape_cache::lookup(rt, s, key, Probe::Bits) {
            let (slots, off) = props::field_place(s, f.index);
            let e = self.hash_place(s as u32);
            e.shape.set(s as u32);
            e.place.set(((off as u32) << 1) | u32::from(slots));
            self.used.set(true);
        }
    }
}

/// The cache of `rt`'s isolate.
#[inline(always)]
pub(crate) fn of(rt: &Runtime) -> &Ready {
    rt.shape_cache.traps().ready()
}

// ---- property descriptors ------------------------------------------------------------------

/// The fields of a descriptor object ([`descriptor_fields`]); HOLE for one that it does not have.
pub(crate) struct Fields([u64; 6]);

impl Fields {
    /// The value of the field `n`, if the object has it.
    #[inline(always)]
    pub(crate) fn get(&self, n: Name) -> Option<u64> {
        let v = self.0[n as usize];
        (v != HOLE).then_some(v)
    }
}

/// The 6 pairs HasProperty(o, name), Get(o, name) of ToPropertyDescriptor (§6.2.6.5) with no JS
/// run, or `None` if a step could run JS or needs a longer walk. The common descriptor is an
/// object literal: an ordinary object with a fast shape, whose fields are own data properties,
/// under an %Object.prototype% that has none of the 6 names. The reads change nothing, so their
/// order cannot be seen. GC point (the atoms).
pub(crate) fn descriptor_fields(rt: &Runtime, o: u64) -> Option<Fields> {
    if !call::human_fast_paths(rt) || kinds::cell_kind(o) != kinds::OBJECT.get() {
        return None;
    }
    let ready = of(rt);
    // GC points: `o` lives in a Rust local (CSS). Its shape is read after them.
    let names = Name::FIELDS.map(|n| ready.name(rt, n));
    let s = shape::shape_of(o);
    if shape::is_dictionary(s) || !no_field_above(rt, shape::proto(s), &names) {
        return None;
    }
    let mut out = [HOLE; 6];
    for i in 0..shape::count(s) {
        let k = shape::key_at(s, i);
        let Some(n) = names.iter().position(|&a| a == k) else {
            continue;
        };
        let d = shape::details_at(s, i);
        let v = props::field_get(o, s, usize::from(d.field()));
        // An accessor runs JS. HOLE: a lazy key, whose Get makes its value.
        if d.is_accessor() || v == HOLE {
            return None;
        }
        out[n] = v;
    }
    Some(Fields(out))
}

/// True if no object from `proto` on has one of `names`: `proto` is null, or the
/// %Object.prototype% of the realm with a null prototype and none of them (asked again after
/// each structural change of a prototype: `ShapeState::proto_epoch`). Not a GC point.
#[inline(always)]
fn no_field_above(rt: &Runtime, proto: u64, names: &[u64; 6]) -> bool {
    if proto == NULL {
        return true;
    }
    let (clear, epoch) = &of(rt).clear;
    let now = rt.shapes.proto_epoch.get();
    if clear.get() == proto && epoch.get() == now && now != shape::EPOCH_SATURATED {
        return true;
    }
    if proto != rt.root(Root::ObjectPrototype)
        || kinds::cell_kind(proto) != kinds::OBJECT.get()
        || object::proto_of(proto) != NULL
        || names
            .iter()
            .any(|&n| props::own_get_with(rt, proto, n, Probe::Bits).is_some())
    {
        return false;
    }
    clear.set(proto);
    epoch.set(now);
    of(rt).used.set(true);
    true
}

/// True if neither the %Array.prototype% `proto` of the current realm nor an object above it has
/// the property `key`, the symbol `Symbol.isConcatSpreadable` (asked again after each structural
/// change of a prototype, as [`no_field_above`]). Not a GC point.
#[inline(always)]
pub(crate) fn no_spreadable_above(rt: &Runtime, proto: u64, key: u64) -> bool {
    let (clear, epoch) = &of(rt).unspread;
    let now = rt.shapes.proto_epoch.get();
    if clear.get() == proto && epoch.get() == now && now != shape::EPOCH_SATURATED {
        return true;
    }
    let above = object::proto_of(proto);
    if kinds::cell_kind(proto) != kinds::ARRAY.get()
        || above != rt.root(Root::ObjectPrototype)
        || kinds::cell_kind(above) != kinds::OBJECT.get()
        || object::proto_of(above) != NULL
        || [proto, above]
            .iter()
            .any(|&o| props::own_get_with(rt, o, key, Probe::Bits).is_some())
    {
        return false;
    }
    clear.set(proto);
    epoch.set(now);
    of(rt).used.set(true);
    true
}

/// FromPropertyDescriptor (§6.2.6.4) of a full descriptor: the object { value: `v[0]`, writable,
/// enumerable, configurable } for `data`, else { get: `v[0]`, set: `v[1]`, enumerable,
/// configurable }, with the 4 Values `v`. `None` with the human fast paths off, or if there is
/// no shape for it: the caller takes the spec steps. GC point: `v` lives in the caller's frame.
pub(crate) fn new_descriptor(rt: &Runtime, data: bool, v: [u64; 4]) -> Option<u64> {
    if !call::human_fast_paths(rt) {
        return None;
    }
    let form = if data {
        Form::DataDesc
    } else {
        Form::AccessorDesc
    };
    let s = of(rt).shape(rt, form, rt.root(Root::ObjectPrototype))?;
    // The last GC point: `s` and `v` live in Rust locals (CSS).
    let o = object::alloc_from_shape(rt, kinds::OBJECT, s);
    // E2: `o` is new. The fields are ANY: no field hook.
    for (i, v) in v.into_iter().enumerate() {
        object::init(o, obj::FIXED + 8 * i, v);
    }
    Some(o.to_value().to_bits())
}

/// [`new_descriptor`] of the fields of a descriptor (HOLE-free Values): `None` if it is not a
/// full data or accessor descriptor. GC point.
pub(crate) fn from_fields(
    rt: &Runtime,
    value: (Option<u64>, Option<bool>),
    accessors: (Option<u64>, Option<u64>),
    (enumerable, configurable): (Option<bool>, Option<bool>),
) -> Option<u64> {
    let (e, c) = (conv::boolean(enumerable?), conv::boolean(configurable?));
    match (value, accessors) {
        ((Some(v), Some(w)), (None, None)) => new_descriptor(rt, true, [v, conv::boolean(w), e, c]),
        ((None, None), (Some(g), Some(s))) => new_descriptor(rt, false, [g, s, e, c]),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::UNDEFINED;
    use crate::tests::{config, isolate};
    use crate::{Cx, Dispatch, Isolate, JsObject, Local, PropertyDescriptor};

    /// The short form answers for the common descriptor in both directions, before and after a GC
    /// that emptied the cache; and not for a getter, a changed %Object.prototype% or with the
    /// human fast paths off. (JS cannot see which form ran: a guard that always fails would only
    /// be slow.)
    #[test]
    fn a_plain_descriptor_takes_the_short_form() {
        let mut iso = isolate(config(Dispatch::DEFAULT, false));
        let iso: &mut Isolate = &mut iso;
        let mut cx = Cx::new(&mut iso.cx);
        let rt: &Runtime = &iso.rt;
        let one = Local::int32(1);
        let (yes, no) = (conv::boolean(true), conv::boolean(false));
        for _ in 0..2 {
            for data in [true, false] {
                assert!(new_descriptor(rt, data, [UNDEFINED, UNDEFINED, yes, no]).is_some());
            }
            let o = cx.new_object();
            cx.set(o, "value", one, true).unwrap();
            let f = descriptor_fields(rt, o.bits()).expect("a plain object");
            assert_eq!(f.get(Name::Value), Some(one.bits()));
            assert_eq!(f.get(Name::Writable), None);
            cx.collect_garbage();
        }
        let o = cx.new_object();
        cx.set(o, "value", one, true).unwrap();
        cx.set_human_fast_paths(false);
        assert!(descriptor_fields(rt, o.bits()).is_none());
        assert!(new_descriptor(rt, true, [UNDEFINED; 4]).is_none());
        cx.set_human_fast_paths(true);
        let getter = cx.new_object();
        let g = PropertyDescriptor {
            get: Some(Local::undefined()),
            ..PropertyDescriptor::default()
        };
        let key = cx.key("get");
        assert!(cx.define_own_property(getter, key, g).unwrap());
        assert!(descriptor_fields(rt, getter.bits()).is_none());
        // A field name on %Object.prototype%, then away again.
        let top: Local<'_, JsObject> = Local::from_bits(rt.root(Root::ObjectPrototype));
        cx.set(top, "writable", one, true).unwrap();
        assert!(descriptor_fields(rt, o.bits()).is_none());
        let key = cx.key("writable");
        assert!(cx.delete(top, key).unwrap());
        assert!(descriptor_fields(rt, o.bits()).is_some());
    }
}

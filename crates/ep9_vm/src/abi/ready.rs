//! Facts that the builtins need again and again, kept up to the next GC (READY): the atoms of a
//! few names, the shapes of the objects that some builtins make at each call, and the field in
//! which the objects of a shape keep their identity hash.
//!
//! ```text
//!  Ready::name(rt, Name::Value)        the atom "value", with no hash of its text
//!  Ready::shape(rt, Form::DataDesc, p) the shape { value, writable, enumerable, configurable }
//!                                      under the prototype p, with no transition walk
//!  Ready::hash_field(o)                the identity hash of o in one load (ordered_table.rs)
//!  Ready::array_shape(rt, kind)        the shape of a new Array of an elements kind 0-5
//!  Ready::own(rt, At::X, o, key)       the own property `key` of a well-known object `o`, by the
//!                                      field where it was the last time
//!  Ready::iterator_above(rt, o)        Get(o, @@iterator) that a prototype of `o` answers
//!  Ready::open_join, close_join        the arrays that a `join` on the stack runs on (kept over a
//!                                      GC: no cache)
//!  Ready::builtin(rt, b, id)           the function object of a builtin of the first realm
//!  Ready::in_later_realm(rt)           true: `builtin` knows none in the current realm
//!  Ready::own_is_proved, prove         the function that a caller tested as the value of such a
//!                                      property, in any realm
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

use core::cell::{Cell, RefCell};

use ep9_heap::KindId;

use crate::builtins::{self, BuiltinId};
use crate::frame::{HOLE, NULL};
use crate::key::Probe;
use crate::kinds;
use crate::object::{self, attr, obj};
use crate::runtime::{Root, Runtime};
use crate::shape::{self, Added};
use crate::symbol::{self, WellKnownSymbol};
use crate::{call, conv, elements, field_rep, natives, props, shape_cache};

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

/// The own properties of well-known objects whose field [`Ready::own`] keeps: what a builtin
/// reads before it takes a short path of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum At {
    /// `%Array.prototype%.constructor`.
    ArrayConstructor,
    /// `%Array%[@@species]`.
    ArraySpecies,
    /// `%Array.prototype%[@@iterator]`.
    ArrayIterator,
    /// `%ArrayIteratorPrototype%.next`.
    ArrayNext,
    /// `%Set.prototype%[@@iterator]`.
    SetIterator,
    /// `%SetIteratorPrototype%.next`.
    SetNext,
    /// `%Map.prototype%[@@iterator]`.
    MapIterator,
    /// `%MapIteratorPrototype%.next`.
    MapNext,
    /// `%IteratorPrototype%[@@iterator]`.
    IteratorIterator,
}

impl At {
    const COUNT: usize = 9;
}

/// The field of an own property in the object of one fast shape (0: empty). The shape says
/// which keys its objects have, where, and with which attributes, so the shape is the whole test.
#[derive(Default)]
struct Field {
    shape: Cell<u64>,
    /// 4 times the byte offset, plus 1 for a field of the SLOTS cell, plus 2 for an accessor.
    place: Cell<u32>,
}

/// The places of [`Ready::iterator_above`] (a power of 2).
const ITERATORS: usize = 32;

/// Which prototype of the objects of one ShapeId (0: empty) has the data property `@@iterator`,
/// and where. The shape says which own keys an object has, and its prototype. The count
/// `ShapeState::proto_epoch` says that no prototype changed its keys, attributes or prototype
/// since. A write of the value alone changes neither, so the value is read at each call.
#[derive(Default)]
struct Above {
    shape: Cell<u32>,
    epoch: Cell<u32>,
    holder: Cell<u64>,
    /// Twice the byte offset, plus 1 for a field of the SLOTS cell.
    place: Cell<u32>,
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
    /// The shape of a new Array of each elements kind 0-5.
    arrays: [Kept; elements::kind::DICTIONARY as usize],
    /// The fields of [`Ready::own`].
    fields: [Field; At::COUNT],
    /// The places of [`Ready::iterator_above`].
    iterators: [Above; ITERATORS],
    /// The objects that a running `join` or `toLocaleString` of a realm reads, as (realm, object).
    /// Both are Values that a frame of the native stack holds too, up to [`Ready::close_join`]: no
    /// root, and a GC does not empty the list.
    joins: RefCell<Vec<(u64, u64)>>,
    /// The builtin functions of the realm `realm` (0: none is kept).
    builtins: [Cell<u64>; Builtin::COUNT],
    realm: Cell<u64>,
    /// A realm for which [`Ready::in_later_realm`] is false, and one for which it is true (0: not
    /// known).
    first_realm: Cell<u64>,
    later_realm: Cell<u64>,
    /// The function that [`Ready::prove`] noted for each place (0: none), and their realm.
    proved: [Cell<u64>; At::COUNT],
    proved_realm: Cell<u64>,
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
            fields: Default::default(),
            iterators: Default::default(),
            joins: RefCell::default(),
            builtins: Default::default(),
            realm: Cell::new(0),
            first_realm: Cell::new(0),
            later_realm: Cell::new(0),
            proved: Default::default(),
            proved_realm: Cell::new(0),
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
        for f in &self.fields {
            f.shape.set(0);
        }
        for a in &self.iterators {
            a.shape.set(0);
        }
        self.drop_builtins(0);
        self.drop_proved(0);
        self.first_realm.set(0);
        self.later_realm.set(0);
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
        if self.in_later_realm(rt) {
            return None;
        }
        let f = builtins::existing_function(rt, id)?;
        let realm = rt.root(Root::Realm);
        if self.realm.get() != realm {
            self.drop_builtins(realm);
        }
        self.builtins[b as usize].set(f);
        self.used.set(true);
        Some(f)
    }

    /// True if the current realm is not the first one, so [`Ready::builtin`] gives `None` for each
    /// builtin: a short path that needs one can go to its spec steps at once. Not a GC point.
    #[inline(always)]
    pub(crate) fn in_later_realm(&self, rt: &Runtime) -> bool {
        let realm = rt.root(Root::Realm);
        self.first_realm.get() != realm
            && (self.later_realm.get() == realm || self.find_later_realm(rt, realm))
    }

    #[cold]
    #[inline(never)]
    fn find_later_realm(&self, rt: &Runtime, realm: u64) -> bool {
        // A function that each realm has from its start.
        let values = BuiltinId::new(natives::VM_BLOCK, natives::vm::ARRAY_VALUES);
        let later = builtins::existing_function(rt, values).is_none();
        let kept = if later {
            &self.later_realm
        } else {
            &self.first_realm
        };
        kept.set(realm);
        self.used.set(true);
        later
    }

    /// True if the own property `key` of the well-known object `o` ([`Ready::own`]) is a data
    /// property whose value is the function that [`Ready::prove`] noted for `at` in the current
    /// realm. False: not known, the caller makes its test. Not a GC point.
    #[inline(always)]
    pub(crate) fn own_is_proved(&self, rt: &Runtime, at: At, o: u64, key: u64) -> bool {
        let f = self.proved[at as usize].get();
        f != 0
            && self.proved_realm.get() == rt.root(Root::Realm)
            && self.own(rt, at, o, key) == Some((f, false))
    }

    /// Notes that the function `f` passed the test that the caller makes for the value at `at`: a
    /// test with the same answer for `f` as long as the current realm is the same. Not a GC point.
    pub(crate) fn prove(&self, rt: &Runtime, at: At, f: u64) {
        let realm = rt.root(Root::Realm);
        if self.proved_realm.get() != realm {
            self.drop_proved(realm);
        }
        self.proved[at as usize].set(f);
        self.used.set(true);
    }

    /// Forgets the functions of [`Ready::prove`], for the realm `realm` from now on.
    fn drop_proved(&self, realm: u64) {
        for f in &self.proved {
            f.set(0);
        }
        self.proved_realm.set(realm);
    }

    /// Get(`o`, `Symbol.iterator`) for the object `o` when a prototype of `o` has it as a data
    /// property: the value. `None`: not known (an own property, an accessor, none at all, an
    /// object whose keys are not all in its shape). Not a GC point; runs no JS.
    #[inline(always)]
    pub(crate) fn iterator_above(&self, rt: &Runtime, o: u64) -> Option<u64> {
        let id = shape::shape_of(o) as u32;
        // A SHAPE cell has 64 bytes.
        let e = &self.iterators[(id >> 6) as usize & (ITERATORS - 1)];
        let now = rt.shapes.proto_epoch.get();
        if e.shape.get() != id || e.epoch.get() != now {
            return self.find_iterator(rt, o, e);
        }
        let (c, place) = (object::cell(e.holder.get()), e.place.get());
        let holder = if place & 1 == 0 {
            c
        } else {
            object::cell(object::rd(c, obj::SLOTS))
        };
        // HOLE: a lazy key, whose Get makes its value.
        Some(object::rd(holder, (place >> 1) as usize)).filter(|&v| v != HOLE)
    }

    #[cold]
    #[inline(never)]
    fn find_iterator(&self, rt: &Runtime, o: u64, e: &Above) -> Option<u64> {
        let key = symbol::well_known(rt, WellKnownSymbol::Iterator);
        let now = rt.shapes.proto_epoch.get();
        let own = shape::shape_of(o);
        if now == shape::EPOCH_SATURATED
            || shape::is_dictionary(own)
            || crate::exotic::is_routed(kinds::cell_kind(o))
            || shape_cache::lookup(rt, own, key, Probe::Bits).is_some()
        {
            return None;
        }
        let mut p = shape::proto(own);
        while p != NULL {
            let s = shape::shape_of(p);
            if shape::is_dictionary(s) || crate::exotic::is_routed(kinds::cell_kind(p)) {
                return None;
            }
            if let Some(found) = shape_cache::lookup(rt, s, key, Probe::Bits) {
                if found.details.is_accessor() {
                    return None;
                }
                let (slots, off) = props::field_place(s, found.index);
                e.epoch.set(now);
                e.holder.set(p);
                e.place.set(((off as u32) << 1) | u32::from(slots));
                e.shape.set(own as u32);
                self.used.set(true);
                return Some(props::field_get(p, s, found.index)).filter(|&v| v != HOLE);
            }
            p = shape::proto(s);
        }
        None
    }

    /// True if a `join` or `toLocaleString` of the current realm runs on `o`.
    #[inline(always)]
    pub(crate) fn join_is_open(&self, rt: &Runtime, o: u64) -> bool {
        let joins = self.joins.borrow();
        !joins.is_empty() && joins.contains(&(rt.root(Root::Realm), o))
    }

    /// A `join` or `toLocaleString` of the current realm starts on `o`: the caller calls
    /// [`Ready::close_join`] when it ends, also with a throw, and holds `o` up to then.
    pub(crate) fn open_join(&self, rt: &Runtime, o: u64) {
        self.joins.borrow_mut().push((rt.root(Root::Realm), o));
    }

    /// The last open one ends.
    pub(crate) fn close_join(&self) {
        let last = self.joins.borrow_mut().pop();
        debug_assert!(last.is_some(), "a join that did not start");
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

    /// The shape of a new Array of the current realm with the elements kind `ek` (0-5):
    /// `shape::new_array_shape`, kept. GC point only when it is not kept.
    #[inline(always)]
    pub(crate) fn array_shape(&self, rt: &Runtime, ek: u8) -> u64 {
        let kept = &self.arrays[usize::from(ek)];
        let proto = rt.root(Root::ArrayPrototype);
        if kept.shape.get() != 0 && kept.proto.get() == proto {
            return kept.shape.get();
        }
        self.find_array_shape(rt, ek, proto)
    }

    /// True if `s` is the kept [`Ready::array_shape`] of the kind `ek`. Not a GC point.
    #[inline(always)]
    pub(crate) fn is_array_shape(&self, rt: &Runtime, s: u64, ek: u8) -> bool {
        self.arrays
            .get(usize::from(ek))
            .is_some_and(|k| k.shape.get() == s && k.proto.get() == rt.root(Root::ArrayPrototype))
    }

    #[cold]
    #[inline(never)]
    fn find_array_shape(&self, rt: &Runtime, ek: u8, proto: u64) -> u64 {
        // GC point first: `proto` lives in a Rust local (CSS), and the GC empties the cache.
        let s = shape::new_array_shape(rt, ek);
        let kept = &self.arrays[usize::from(ek)];
        kept.proto.set(proto);
        kept.shape.set(s);
        self.used.set(true);
        s
    }

    /// The value of the own property `key` (an atom or a symbol: bits compare) of `o`, and
    /// whether it is an accessor (then the value is its pair cell); `None` if `o` has none.
    /// `at` names the pair of `o` and `key`. A write of the value alone changes no shape, so
    /// the value is read at each call. Not a GC point; runs no JS.
    #[inline(always)]
    pub(crate) fn own(&self, rt: &Runtime, at: At, o: u64, key: u64) -> Option<(u64, bool)> {
        let f = &self.fields[at as usize];
        if f.shape.get() != shape::shape_of(o) {
            return self.find_own(rt, at, o, key);
        }
        let place = f.place.get();
        let c = object::cell(o);
        let holder = if place & 1 == 0 {
            c
        } else {
            object::cell(object::rd(c, obj::SLOTS))
        };
        Some((object::rd(holder, (place >> 2) as usize), place & 2 != 0))
    }

    #[cold]
    #[inline(never)]
    fn find_own(&self, rt: &Runtime, at: At, o: u64, key: u64) -> Option<(u64, bool)> {
        let s = shape::shape_of(o);
        if !shape::is_dictionary(s)
            && let Some(found) = shape_cache::lookup(rt, s, key, Probe::Bits)
        {
            let (slots, off) = props::field_place(s, found.index);
            let accessor = found.details.is_accessor();
            let f = &self.fields[at as usize];
            f.shape.set(s);
            f.place
                .set(((off as u32) << 2) | (u32::from(accessor) << 1) | u32::from(slots));
            self.used.set(true);
        }
        props::own_get_with(rt, o, key, Probe::Bits).map(|(v, a)| (v, a & attr::ACCESSOR != 0))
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

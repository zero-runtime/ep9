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
//!  Ready::keys(s)                      the list of the enumerable string keys of the shape `s`
//!  Ready::assigns(rt, s, t)            where Object.assign puts the fields of an object of the shape `s`
//!                                      in one of the shape `t` (`own.rs`)
//!  Ready::puts(s, t)                   the plan of `Cx::plan_puts` for a model of the shape `s` and an
//!                                      object of the shape `t` (`host_props.rs`)
//!  Ready::child(s, key)                the shape after an add of `key` to an object of the fast shape `s`
//!  Ready::above(rt, p, key)            which object from the prototype `p` up has the data property `key`
//!  Ready::open_join, close_join        the arrays that a `join` on the stack runs on (kept over a
//!                                      GC: no cache)
//!  Ready::builtin(rt, b, id)           the function object of a builtin of the first realm
//!  Ready::in_later_realm(rt)           true: `builtin` knows none in the current realm
//!  Ready::index_list(rt, n)            the Array ["0", "1", ...] of the first n index keys
//!  Ready::atom_of(s)                   the atom of the long flat string `s` that is none (`atoms.rs`)
//!  Ready::prototype_of(f)              the constant `prototype` of the constructor `f`
//!  Ready::slot_shape(rt, p)            the shape of a new SLOT_OBJECT under the prototype `p`
//!  Ready::root_shape(rt, p, k, n)      the shape of a new object of the kind `k` with `n` slots under `p`
//!  get(cx, o, key)                     o.[[Get]](key, o): where the property is, or that no object has it
//!  Ready::atom_of_text(rt, text)       the atom of a name in the code of a builtin
//!  Ready::view_shape(t, p, make)       the shape of a new TypedArray of the type `t` with a fixed length
//!  Ready::on_primitive(p, key)         the value of the data property `key` of `p`, the prototype of a
//!                                      number or a boolean, by the field where it was the last time
//!  Ready::own_is_proved, prove         the function that a caller tested as the value of such a
//!                                      property, in any realm
//!  quiet_above(rt, p)                  true: a for-in gets no key from the prototype p and above
//!  untagged(rt, p)                     true: no `@@toStringTag` on the prototype p and above
//!  is_plain_view_shape(rt, s)          true: `length`, `byteLength`, `byteOffset` and `buffer` of a TypedArray of the
//!                                      shape s are read by the getters of the engine
//!  plain_views(rt, p)                  the same for a TypedArray with no property of its own under the prototype p
//!  are_plain_views(rt, list)           the same for each TypedArray and each prototype of one in the list
//!  nowhere(rt, name)                   true: `typeof name` found no global of that name the last time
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
use crate::frame::{HOLE, NULL, UNDEFINED};
use crate::instance_ic::LastClass;
use crate::key::Probe;
use crate::kinds;
use crate::object::{self, attr, obj};
use crate::runtime::{Root, Runtime};
use crate::shape::{self, Added};
use crate::symbol::{self, WellKnownSymbol};
use crate::{
    accessor, call, conv, elements, field_rep, natives, property, props, shape_cache, string,
};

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
    /// `Set.prototype.has`, `keys` and `size` (`set_ops.rs`).
    Has,
    Keys,
    Size,
    /// The texts of Object.prototype.toString (`tag.rs`).
    TagUndefined,
    TagNull,
    TagObject,
    TagError,
    TagArray,
    TagFunction,
    TagDate,
    TagRegExp,
    TagNumber,
    TagString,
    TagBoolean,
    /// The members of a TypedArray that [`plain_views`] looks at.
    Length,
    ByteLength,
    ByteOffset,
    Buffer,
}

impl Name {
    const COUNT: usize = 26;
    /// The fields of a property descriptor.
    const FIELDS: [Name; 6] = [
        Name::Value,
        Name::Writable,
        Name::Get,
        Name::Set,
        Name::Enumerable,
        Name::Configurable,
    ];

    /// The members that [`plain_views`] looks at, in the order of `leaf::is_view_getter`.
    const OF_VIEWS: [Name; 4] = [
        Name::Length,
        Name::ByteLength,
        Name::ByteOffset,
        Name::Buffer,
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
            Name::Has => "has",
            Name::Keys => "keys",
            Name::Size => "size",
            Name::BoundSpace => "bound ",
            Name::TagUndefined => "[object Undefined]",
            Name::TagNull => "[object Null]",
            Name::TagObject => "[object Object]",
            Name::TagError => "[object Error]",
            Name::TagArray => "[object Array]",
            Name::TagFunction => "[object Function]",
            Name::TagDate => "[object Date]",
            Name::TagRegExp => "[object RegExp]",
            Name::TagNumber => "[object Number]",
            Name::TagString => "[object String]",
            Name::TagBoolean => "[object Boolean]",
            Name::Length => "length",
            Name::ByteLength => "byteLength",
            Name::ByteOffset => "byteOffset",
            Name::Buffer => "buffer",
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
    /// `get %TypedArray% [ @@species ]`.
    TypedSpecies,
    /// `String.prototype[@@iterator]`, and `next` of its iterators.
    StringIterator,
    StringNext,
    /// `Set.prototype.has` and `get Set.prototype.size`.
    SetHas,
    SetSize,
    /// `Date.prototype[@@toPrimitive]` and `Date.prototype.valueOf` (`date_value.rs`).
    DateToPrimitive,
    DateValueOf,
}

impl Builtin {
    const COUNT: usize = 17;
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
    /// `constructor` of the prototype of a TypedArray type (the last type that was asked for).
    TypedConstructor,
    /// `@@species` on a TypedArray constructor (usually absent: the last type that was asked for).
    TypedCtorSpecies,
    /// `%TypedArray%[@@species]`.
    TypedSpecies,
    /// `%TypedArray.prototype%[@@iterator]`.
    TypedIterator,
    /// `%String.prototype%[@@iterator]`.
    StringIterator,
    /// `%StringIteratorPrototype%.next`.
    StringNext,
    /// `%Set.prototype%.has`, `.keys` and `.size`.
    SetHas,
    SetKeys,
    SetSize,
    /// `%Date.prototype%[@@toPrimitive]` and `.valueOf`.
    DateToPrimitive,
    DateValueOf,
}

impl At {
    const COUNT: usize = 20;
}

/// Sentinel [`Field::place`] when the key is known absent on the fast shape `shape`.
const FIELD_ABSENT: u32 = u32::MAX;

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

/// The places of [`Ready::on_primitive`] (a power of 2).
const ON_PRIMITIVES: usize = 32;

/// The field of the data property `key` in the objects of one ShapeId (0: empty).
#[derive(Default)]
struct OnPrimitive {
    key: Cell<u64>,
    shape: Cell<u32>,
    /// Twice the byte offset, plus 1 for a field of the SLOTS cell.
    place: Cell<u32>,
}

/// The places of [`Ready::slot_shape`] (a power of 2).
const SLOT_SHAPES: usize = 16;

/// The places of [`get`] (a power of 2).
const LOADS: usize = 64;
/// The most entries between two GCs ([`Ready::primitives_made`]).
const MOST_ON_PRIMITIVES: u32 = 32 * ON_PRIMITIVES as u32;
/// The most reads with no answer ([`Ready::load_misses`]).
const MOST_MISSES: u32 = 4 * LOADS as u32;

/// A read of [`get`]: the property `key` of the objects of the shape `shape` (0: none).
#[derive(Default)]
struct Load {
    shape: Cell<u64>,
    key: Cell<u64>,
    /// The object that has it: 0 for none, [`OWN`] for the receiver itself, [`REFUSED`], else an object above it.
    holder: Cell<u64>,
    /// The place as in [`Ready::own`].
    place: Cell<u32>,
    /// `ShapeState::proto_epoch` at that time: no prototype had a structural change since.
    epoch: Cell<u32>,
    /// The mark of the last read that found no entry here. (Bits to compare and no reference: a GC leaves it.)
    missed: Cell<u32>,
}

/// In [`Load::holder`]: the receiver.
const OWN: u64 = 1;
/// In [`Load::holder`]: this read cannot be kept (a dictionary, a kind with steps of its own): no new try for it.
const REFUSED: u64 = 2;

/// The places of [`Ready::atom_of_text`] (a power of 2), and the most bytes of a text there.
const TEXTS: usize = 256;
const TEXT_LEN: usize = 32;

/// The places of [`Ready::root_shape`] (a power of 2).
const ROOTS: usize = 16;
/// The most entries between two GCs ([`Ready::roots_made`]).
const MOST_ROOTS: u32 = 32 * ROOTS as u32;

/// The first shape (0: none) of the objects of one kind and slot count under a prototype.
#[derive(Default)]
struct RootShape {
    proto: Cell<u64>,
    shape: Cell<u64>,
    /// The kind, and the slot count above it.
    what: Cell<u32>,
}

/// The places of [`Ready::index_list`] (a power of 2), and the most keys of a list.
const INDEX_LISTS: usize = 8;
const MOST_INDICES: u32 = 1024;

/// The places of [`Ready::atom_of`] (a power of 2).
const ATOMS: usize = 32;

/// The constructors of [`Ready::prototype_of`] (a power of 2).
const CONSTRUCTORS: usize = 16;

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

/// The places of [`Ready::keys`] and of [`Ready::assigns`] (each a power of 2).
const KEY_LISTS: usize = 64;
const ASSIGNS: usize = 8;
/// The sets of [`Ready::puts`] (a power of 2) and the places of a set: 16 KB. (With 64 single places and 64 classes in
/// turn, two thirds of them lost their entry each time, and a constructor took 1.2 times as long as in JS.)
const PUTS: usize = 128;
const PUT_WAYS: usize = 4;
/// The places of [`Ready::child`] (a power of 2).
const CHILDREN: usize = 64;
/// The places of [`Ready::read`] (a power of 2): 20 KB. (A request of `node:http` reads some hundred names from the
/// prototypes of its objects. With 64 places they put each other out, and the walks took 12% of its time.)
const READS: usize = 512;

/// The most properties of the source of a kept assign.
pub(crate) const MOST_ASSIGNED: usize = 24;

/// The keys of the shape with the ShapeId `shape` (0: none) in a private Array (0: the shape came once). `plain`:
/// they are all its keys, and key `i` is a data property in field `i`.
struct KeyList {
    shape: Cell<u32>,
    plain: Cell<bool>,
    array: Cell<u64>,
}

/// The assign from an object of the shape `from` (0: none) to one of the shape `to`, which then has the shape
/// `end` (0: the pair came once, or it cannot be kept): property `i` of the source goes to field `places[i]`.
#[derive(Default)]
struct Assign {
    from: Cell<u64>,
    to: Cell<u64>,
    end: Cell<u64>,
    epoch: Cell<u32>,
    places: Cell<[u8; MOST_ASSIGNED]>,
}

/// The most fields of a model of `Cx::plan_puts`.
pub(crate) const MOST_PUT: usize = 8;

/// The facts of `Cx::plan_puts` (`host_props.rs`) for a pair of shapes.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PutFacts {
    /// The shape of the object after the puts: its new fields come last, in the order of the model. 0: an
    /// object of this shape has one of the keys, so it has no plan.
    pub end: u64,
    /// The one object above that has some of the keys (0: none has one).
    pub holder: u64,
    /// The field of key i in `holder`, or `u8::MAX`: no object has the key.
    pub above: [u8; MOST_PUT],
    /// `ShapeState::proto_epoch` then: no prototype had a structural change since.
    pub epoch: u32,
}

/// [`PutFacts`] for a model of the shape `like` (0: none) and an object of the shape `of`. A shape is its ShapeId,
/// the low half of its word (`shape::shape_of` makes the word from it in the same way); `holder` is an object, which
/// can be anywhere in the 64 GB of a cage, so it is a whole word.
#[derive(Default)]
#[repr(C, align(32))]
struct Put {
    like: Cell<u32>,
    of: Cell<u32>,
    end: Cell<u32>,
    epoch: Cell<u32>,
    holder: Cell<u64>,
    above: Cell<[u8; MOST_PUT]>,
}

const _: () = assert!(size_of::<Put>() == 32);

impl Put {
    fn set_to(&self, other: &Put) {
        self.like.set(other.like.get());
        self.of.set(other.of.get());
        self.end.set(other.end.get());
        self.epoch.set(other.epoch.get());
        self.holder.set(other.holder.get());
        self.above.set(other.above.get());
    }
}

/// A set of entries in two cache lines: the last one that came is the first.
#[derive(Default)]
#[repr(align(64))]
struct PutSet([Put; PUT_WAYS]);

/// Where the data property `key` is for the objects of the shape `of` (0: none): in the object itself or in the first
/// object above that has it. As [`Load`], for `Cx::kept_prop` and the reads of `host_props.rs`: it knows a prototype
/// that is a dictionary, and it has no limit after which the reads of the whole program do without it.
#[derive(Default)]
struct KeptRead {
    of: Cell<u64>,
    key: Cell<u64>,
    /// 0 for none (the value is undefined), [`OWN`], else an object above.
    holder: Cell<u64>,
    /// Twice the byte offset, plus 1 for a field of the SLOTS cell; [`IN_TABLE`].
    place: Cell<u32>,
    epoch: Cell<u32>,
}

/// [`KeptRead`] of one `ReadSite`: with the address of the site in place of the key.
#[derive(Default)]
struct SiteRead {
    /// The ShapeId (0: none).
    of: Cell<u32>,
    epoch: Cell<u32>,
    site: Cell<usize>,
    holder: Cell<u64>,
    place: Cell<u32>,
    /// The ShapeId of the last read that was not kept here.
    missed: Cell<u32>,
    /// The site that `key` is of (0: none).
    named: Cell<usize>,
    key: Cell<u64>,
}

/// The number of read sites.
pub(crate) const SITES: usize = 32;

/// In [`KeptRead::place`]: the holder is a dictionary.
pub(crate) const IN_TABLE: u32 = u32::MAX;

/// The shape `child` of an object of the shape `of` (0: none) after an add of `key`.
#[derive(Default)]
struct Child {
    of: Cell<u64>,
    key: Cell<u64>,
    child: Cell<u64>,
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
    /// The same for [`no_spreadable_above`], and for [`quiet_above`].
    unspread: (Cell<u64>, Cell<u32>),
    quiet: (Cell<u64>, Cell<u32>),
    /// The same for [`untagged`], for some prototypes.
    untagged: [(Cell<u64>, Cell<u32>); UNTAGGED],
    /// So many of the next questions to [`find_untagged`] get no answer ([`TAG_WAIT`]).
    tag_wait: Cell<u8>,
    /// The same for the shapes of [`plain_view`], the prototypes of [`plain_views`] and the objects that
    /// [`plain_under`] walks from.
    plain_view: [(Cell<u64>, Cell<u32>); PLAIN_VIEWS],
    plain_views: [(Cell<u64>, Cell<u32>); PLAIN_VIEWS],
    plain_above: [(Cell<u64>, Cell<u32>); PLAIN_VIEWS],
    /// The name of [`nowhere`], with the shapes of the lexical record and of the global object then.
    nowhere: ([Cell<u64>; 3], Cell<u32>),
    /// The lists of [`Ready::index_list`] (0: none).
    indices: [Cell<u64>; INDEX_LISTS],
    keys: [KeyList; KEY_LISTS],
    assigns: [Assign; ASSIGNS],
    puts: [PutSet; PUTS],
    children: [Child; CHILDREN],
    reads: [KeptRead; READS],
    sites: [SiteRead; SITES],
    /// The shapes of [`Ready::view_shape`] and [`Ready::slot_shape`].
    views: [Kept; kinds::VIEW_KINDS as usize],
    slots: [Kept; SLOT_SHAPES],
    /// The shape of [`Ready::iterator_shape`].
    iterator: Kept,
    /// The strings (0: none) of [`Ready::atom_of`], each with its atom.
    atoms: [(Cell<u64>, Cell<u64>); ATOMS],
    /// The constructors (0: none) of [`Ready::prototype_of`], each with its `prototype`.
    constructors: [(Cell<u64>, Cell<u64>); CONSTRUCTORS],
    /// The places of [`Ready::on_primitive`].
    on_primitives: [OnPrimitive; ON_PRIMITIVES],
    /// The places of [`Ready::root_shape`].
    roots: [RootShape; ROOTS],
    /// The entries made in [`Ready::roots`]: from [`MOST_ROOTS`] on the program uses more prototypes than places,
    /// and the entries stay as they are until the next GC.
    roots_made: Cell<u32>,
    /// The places of [`get`].
    loads: [Load; LOADS],
    /// The class of the last `instance_ic::known`.
    class: LastClass,
    /// The reads with no answer, and the entries that put another one out, since the last time that an empty place was
    /// filled. From [`MOST_MISSES`] on the program has more shapes than places (or its reads are refused, or it changes
    /// its prototypes all the time), and no read looks here until the next GC.
    load_misses: Cell<u32>,
    /// The entries made in [`Ready::on_primitives`]: from [`MOST_ON_PRIMITIVES`] on the program uses more names than
    /// places, and the entries stay as they are until the next GC.
    primitives_made: Cell<u32>,
    /// The atoms of [`Ready::atom_of_text`] (0: none).
    texts: [Cell<u64>; TEXTS],
    /// Each one-character string of ASCII is there ([`Ready::make_ascii_chars`]). They are roots: a GC does not
    /// change this.
    ascii_chars: Cell<bool>,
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
            quiet: Default::default(),
            untagged: Default::default(),
            tag_wait: Cell::new(0),
            plain_view: Default::default(),
            plain_views: Default::default(),
            plain_above: Default::default(),
            nowhere: Default::default(),
            indices: Default::default(),
            keys: [const {
                KeyList {
                    shape: Cell::new(0),
                    plain: Cell::new(false),
                    array: Cell::new(0),
                }
            }; KEY_LISTS],
            assigns: Default::default(),
            puts: core::array::from_fn(|_| PutSet::default()),
            children: core::array::from_fn(|_| Child::default()),
            reads: core::array::from_fn(|_| KeptRead::default()),
            sites: core::array::from_fn(|_| SiteRead::default()),
            views: Default::default(),
            slots: Default::default(),
            iterator: Default::default(),
            constructors: Default::default(),
            atoms: Default::default(),
            on_primitives: Default::default(),
            roots: Default::default(),
            loads: core::array::from_fn(|_| Load::default()),
            class: Default::default(),
            roots_made: Cell::new(0),
            load_misses: Cell::new(0),
            primitives_made: Cell::new(0),
            texts: [const { Cell::new(0) }; TEXTS],
            ascii_chars: Cell::new(false),
        }
    }
}

impl Load {
    /// The value of the property for the receiver `o`. `None` for a lazy key, whose Get makes its value.
    #[inline(always)]
    fn read(&self, o: u64) -> Option<(u64, bool)> {
        let holder = match self.holder.get() {
            0 => return Some((UNDEFINED, false)),
            OWN => o,
            REFUSED => return None,
            above => above,
        };
        let place = self.place.get();
        let c = object::cell(holder);
        let from = if place & 1 == 0 {
            c
        } else {
            object::cell(object::rd(c, obj::SLOTS))
        };
        let v = object::rd(from, (place >> 2) as usize);
        (v != HOLE).then_some((v, place & 2 != 0))
    }
}

/// `v.[[Get]](key, v)` (§7.3.3 GetV), `property::get`: a read of a builtin or of a conversion, which has no inline
/// cache. For an object the place of the property is kept for its shape. GC point (a getter, a lazy key).
#[inline(always)]
pub(crate) fn get(cx: &mut crate::interp::Cx, v: u64, key: u64) -> crate::conv::Res<u64> {
    // (a program with too many shapes pays for this test only)
    if of(cx.rt()).load_misses.get() < MOST_MISSES {
        return kept_get(cx, v, key);
    }
    property::get(cx, v, key)
}

/// [`get`] with a look at the kept places.
#[inline(never)]
fn kept_get(cx: &mut crate::interp::Cx, v: u64, key: u64) -> crate::conv::Res<u64> {
    let rt = cx.rt();
    if kinds::is_object(v)
        && crate::call::human_fast_paths(rt)
        && let Some((found, accessor)) = of(rt).load(rt, v, key)
    {
        if accessor {
            return crate::accessor::call_getter(cx, found, v);
        }
        return Ok(found);
    }
    property::get(cx, v, key)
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
        for k in kept
            .chain(&self.arrays)
            .chain(&self.views)
            .chain(&self.slots)
            .chain([&self.iterator])
        {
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
        self.quiet.0.set(0);
        self.untagged.iter().for_each(|u| u.0.set(0));
        let views = self.plain_view.iter().chain(&self.plain_views);
        views.chain(&self.plain_above).for_each(|p| p.0.set(0));
        self.nowhere.0[0].set(0);
        self.indices.iter().for_each(|a| a.set(0));
        self.keys.iter().for_each(|k| k.shape.set(0));
        self.assigns.iter().for_each(|a| a.from.set(0));
        for PutSet(ways) in &self.puts {
            ways.iter().for_each(|p| p.like.set(0));
        }
        self.children.iter().for_each(|c| c.of.set(0));
        self.reads.iter().for_each(|a| a.of.set(0));
        for a in &self.sites {
            a.of.set(0);
            a.missed.set(0);
            a.named.set(0);
        }
        self.constructors.iter().for_each(|c| c.0.set(0));
        self.atoms.iter().for_each(|a| a.0.set(0));
        self.on_primitives.iter().for_each(|e| e.shape.set(0));
        self.roots.iter().for_each(|r| r.shape.set(0));
        self.roots_made.set(0);
        self.loads.iter().for_each(|l| l.shape.set(0));
        self.class.shape.set(0);
        self.load_misses.set(0);
        self.primitives_made.set(0);
        self.texts.iter().for_each(|t| t.set(0));
    }

    /// How many entries [`Ready::on_primitive`], [`Ready::root_shape`], [`get`] and [`Ready::atom_of_text`] have (tests).
    #[cfg(test)]
    pub(crate) fn kept(&self) -> [usize; 4] {
        [
            self.on_primitives
                .iter()
                .filter(|e| e.shape.get() != 0)
                .count(),
            self.roots.iter().filter(|r| r.shape.get() != 0).count(),
            self.loads.iter().filter(|l| l.shape.get() != 0).count(),
            self.texts.iter().filter(|t| t.get() != 0).count(),
        ]
    }

    /// Makes the string of each ASCII character that is not there yet (`Runtime::single_char`). GC point the first
    /// time.
    #[inline]
    pub(crate) fn make_ascii_chars(&self, rt: &Runtime) {
        if !self.ascii_chars.get() {
            (0..0x80).for_each(|c| _ = string::single_char(rt, c));
            self.ascii_chars.set(true);
        }
    }

    /// The atom of `text`, which is ASCII: the name of a property in the code of a builtin. GC point only when it
    /// is not kept.
    #[inline(always)]
    pub(crate) fn atom_of_text(&self, rt: &Runtime, text: &str) -> u64 {
        let b = text.as_bytes();
        let n = b.len();
        if n == 0 || n > TEXT_LEN {
            return crate::atoms::intern_str(rt, text);
        }
        // (the address of the text is another one in each process: no part of the place)
        let mix =
            n as u64 | u64::from(b[0]) << 8 | u64::from(b[n / 2]) << 16 | u64::from(b[n - 1]) << 24;
        let t = &self.texts[Self::place(mix, TEXTS)];
        let a = t.get();
        if a != 0 && string::is_latin1_text(a, b) {
            return a;
        }
        // GC point first: the GC empties the cache, then the atom goes in.
        let a = crate::atoms::intern_str(rt, text);
        if string::is_latin1_text(a, b) {
            t.set(a);
            self.used.set(true);
        }
        a
    }

    /// The property `key` of the object `o` or of the first object above it that has it, and whether it is an
    /// accessor (then the value is its pair cell); undefined if none has it. `None`: not kept. As
    /// `property::stored_get`: not a GC point, no JS. The caller asks only below [`MOST_MISSES`].
    #[inline(always)]
    fn load(&self, rt: &Runtime, o: u64, key: u64) -> Option<(u64, bool)> {
        let misses = self.load_misses.get();
        let s = shape::shape_of(o);
        let l = &self.loads[Self::place(s ^ (key >> 3), LOADS)];
        let now = rt.shapes.proto_epoch.get();
        if l.shape.get() != s || l.key.get() != key || l.epoch.get() != now {
            // (a saturated epoch tells no change)
            if now == shape::EPOCH_SATURATED {
                self.load_misses.set(MOST_MISSES);
                self.used.set(true);
                return None;
            }
            // The second time in a row that this read is not here makes the entry, so reads that take turns on one
            // place cost no more than this look.
            let mark = (s as u32).rotate_left(16) ^ (key as u32) | 1;
            if l.missed.replace(mark) != mark {
                self.load_misses.set(misses + 1);
                self.used.set(true);
                return None;
            }
            return self.note_load(rt, l, o, key);
        }
        let found = l.read(o);
        if found.is_none() {
            self.load_misses.set(misses + 1);
        }
        debug_assert!(found.is_none_or(|(v, accessor)| {
            property::stored_get(rt, o, key)
                .is_some_and(|(w, a)| w == v && accessor == (a & attr::ACCESSOR != 0))
        }));
        found
    }

    /// Keeps the read of `key` from `o` in `l`. `None` if it is refused: `property::get` finds the property.
    #[inline(never)]
    fn note_load(&self, rt: &Runtime, l: &Load, o: u64, key: u64) -> Option<(u64, bool)> {
        let (holder, place) = Self::find_load(rt, o, key).unwrap_or((REFUSED, 0));
        self.used.set(true);
        // Two reads that take turns on one place put each other out at each second look, and a program that changes
        // its prototypes makes each entry again: both count as misses, so that the cache ends for them.
        let first = holder != REFUSED && l.shape.get() == 0;
        let misses = self.load_misses.get();
        self.load_misses.set(if first { 0 } else { misses + 1 });
        l.shape.set(shape::shape_of(o));
        l.key.set(key);
        l.holder.set(holder);
        l.place.set(place);
        l.epoch.set(rt.shapes.proto_epoch.get());
        l.read(o)
    }

    /// The holder and the place of `key` for [`Load`]. `None` if an object up to the holder has steps of its own for
    /// the key, or a shape that a new property does not change.
    fn find_load(rt: &Runtime, o: u64, key: u64) -> Option<(u64, u32)> {
        if crate::key::probe(key) != Probe::Bits || crate::key::array_index_of(key).is_some() {
            return None;
        }
        let mut p = o;
        loop {
            let (k, s) = (kinds::cell_kind(p), shape::shape_of(p));
            if crate::exotic::is_routed(k)
                || (crate::exotic::is_hooked(k)
                    && kinds::is_string(key)
                    && crate::typed_array::canonical_numeric(key).is_some())
                || shape::is_dictionary(s)
            {
                return None;
            }
            if let Some(found) = shape_cache::lookup(rt, s, key, Probe::Bits) {
                let (slots, off) = props::field_place(s, found.index);
                let accessor = found.details.is_accessor();
                let place = ((off as u32) << 2) | (u32::from(accessor) << 1) | u32::from(slots);
                return Some((if p == o { OWN } else { p }, place));
            }
            // (the key is no index: only the kind of `p` counts, which its shape tells)
            if property::may_be_exotic(rt, k, p, key) {
                return None;
            }
            match object::proto_of(p) {
                NULL => return Some((0, 0)),
                above => p = above,
            }
        }
    }

    /// `shape::initial_shape(rt, proto, kind, capacity)`, kept. GC point only when it is not kept.
    #[inline(always)]
    pub(crate) fn root_shape(&self, rt: &Runtime, proto: u64, kind: KindId, capacity: u8) -> u64 {
        let what = u32::from(kind.get()) | u32::from(capacity) << 8;
        let r = &self.roots[Self::place(proto ^ u64::from(what), ROOTS)];
        if r.shape.get() != 0 && r.proto.get() == proto && r.what.get() == what {
            return r.shape.get();
        }
        self.make_root(rt, r, proto, kind, capacity)
    }

    /// The part of [`Ready::root_shape`] with no entry.
    #[inline(never)]
    fn make_root(
        &self,
        rt: &Runtime,
        r: &RootShape,
        proto: u64,
        kind: KindId,
        capacity: u8,
    ) -> u64 {
        // GC point first: `proto` lives in a Rust local (CSS), and the GC empties the cache.
        let s = shape::initial_shape(rt, proto, kind, capacity);
        let made = self.roots_made.get();
        if made < MOST_ROOTS {
            self.roots_made.set(made + 1);
            r.proto.set(proto);
            r.what.set(u32::from(kind.get()) | u32::from(capacity) << 8);
            r.shape.set(s);
            self.used.set(true);
        }
        s
    }

    /// The value of the own data property `key` (an atom or a symbol: bits compare) of `p`, the prototype of
    /// the primitives of a type, if [`Ready::find_on_primitive`] kept its field for the shape that `p` has now.
    /// A write of the value alone changes no shape, so the value is read at each call. Not a GC point; runs
    /// no JS.
    #[inline(always)]
    pub(crate) fn on_primitive(&self, p: u64, key: u64) -> Option<u64> {
        let e = &self.on_primitives[Self::place(key, ON_PRIMITIVES)];
        if e.key.get() != key || e.shape.get() != shape::shape_of(p) as u32 {
            return None;
        }
        let (c, place) = (object::cell(p), e.place.get());
        let holder = if place & 1 == 0 {
            c
        } else {
            object::cell(object::rd(c, obj::SLOTS))
        };
        // HOLE: a lazy key, whose Get makes its value.
        Some(object::rd(holder, (place >> 1) as usize)).filter(|&v| v != HOLE)
    }

    /// `property::stored_get(rt, p, key)` for `p`, the prototype of numbers or booleans; the field of an own data
    /// property is kept for [`Ready::on_primitive`]. Not a GC point; runs no JS.
    #[inline(always)]
    pub(crate) fn find_on_primitive(&self, rt: &Runtime, p: u64, key: u64) -> Option<(u64, i32)> {
        let s = shape::shape_of(p);
        if shape::is_dictionary(s) || crate::exotic::is_hooked(kinds::cell_kind(p)) {
            return property::stored_get(rt, p, key);
        }
        let Some(found) = shape_cache::lookup(rt, s, key, Probe::Bits) else {
            return property::stored_get_above(rt, p, key);
        };
        let (v, a) = (props::field_get(p, s, found.index), found.details.attrs());
        if found.details.is_accessor() {
            return Some((v, a));
        }
        if v == HOLE {
            return None;
        }
        let made = self.primitives_made.get();
        if made >= MOST_ON_PRIMITIVES {
            return Some((v, a));
        }
        self.primitives_made.set(made + 1);
        let (slots, off) = props::field_place(s, found.index);
        let e = &self.on_primitives[Self::place(key, ON_PRIMITIVES)];
        e.key.set(key);
        e.place.set(((off as u32) << 1) | u32::from(slots));
        e.shape.set(s as u32);
        self.used.set(true);
        Some((v, a))
    }

    /// The atom of the string `s` if [`Ready::keep_atom_of`] kept it. Not a GC point.
    #[inline(always)]
    pub(crate) fn atom_of(&self, s: u64) -> Option<u64> {
        let a = &self.atoms[Self::place(s, ATOMS)];
        (a.0.get() == s).then(|| a.1.get())
    }

    /// Keeps the atom `a` of the string `s`, whose text never changes. Not a GC point.
    pub(crate) fn keep_atom_of(&self, s: u64, a: u64) {
        let kept = &self.atoms[Self::place(s, ATOMS)];
        kept.1.set(a);
        kept.0.set(s);
        self.used.set(true);
    }

    /// The value of the own property `prototype` of the FUNCTION `f` if it is a constant (a data property with
    /// an object, neither writable nor configurable: a builtin constructor or a class): no step can change it
    /// while `f` lives, and its Get is no step that can be seen. `None`: the caller does the Get. Not a GC
    /// point.
    #[inline(always)]
    pub(crate) fn prototype_of(&self, rt: &Runtime, f: u64) -> Option<u64> {
        let c = &self.constructors[Self::place(f, CONSTRUCTORS)];
        if c.0.get() == f {
            return Some(c.1.get());
        }
        self.find_prototype_of(rt, f)
    }

    #[inline(never)]
    fn find_prototype_of(&self, rt: &Runtime, f: u64) -> Option<u64> {
        if !kinds::is_function(f) {
            return None;
        }
        let key = rt.atom(crate::runtime::Atom::Prototype);
        let (p, a) = props::own_get_with(rt, f, key, Probe::Bits)?;
        if a & (attr::ACCESSOR | attr::WRITABLE | attr::CONFIGURABLE) != 0 || !kinds::is_object(p) {
            return None;
        }
        let c = &self.constructors[Self::place(f, CONSTRUCTORS)];
        c.1.set(p);
        c.0.set(f);
        self.used.set(true);
        Some(p)
    }

    /// An Array of the first `n` index keys, as atoms; `None` for a long one. No script has it: a caller that
    /// gives it to one makes a copy. GC point only when it is not kept.
    #[inline]
    pub(crate) fn index_list(&self, rt: &Runtime, n: u32) -> Option<u64> {
        let kept = &self.indices[n as usize & (INDEX_LISTS - 1)];
        let a = kept.get();
        if a != 0 && object::array_len(a) == n {
            return Some(a);
        }
        self.find_index_list(rt, n)
    }

    #[inline(never)]
    fn find_index_list(&self, rt: &Runtime, n: u32) -> Option<u64> {
        if n > MOST_INDICES {
            return None;
        }
        // GC points first (a GC empties the cache): the Array lives in a Rust local (CSS).
        let a = object::new_array(rt, n as usize);
        for i in 0..n {
            object::array_set(rt, a, i, crate::key::index_key(rt, i));
        }
        self.indices[n as usize & (INDEX_LISTS - 1)].set(a);
        self.used.set(true);
        Some(a)
    }

    /// `kept` if it is of the prototype `proto` (an object or null), else the shape that `make` gives (a GC
    /// point), which it then keeps.
    #[inline(always)]
    fn kept_shape(&self, kept: &Kept, proto: u64, make: impl FnOnce() -> u64) -> u64 {
        if kept.shape.get() != 0 && kept.proto.get() == proto {
            return kept.shape.get();
        }
        // GC point first: `proto` lives in a Rust local (CSS), and the GC empties the cache.
        let s = make();
        kept.proto.set(proto);
        kept.shape.set(s);
        self.used.set(true);
        s
    }

    /// The shape of a new view of a fixed length of the element type `t` (a Table 71 row).
    #[inline(always)]
    pub(crate) fn view_shape(&self, t: u8, proto: u64, make: impl FnOnce() -> u64) -> u64 {
        self.kept_shape(&self.views[usize::from(t)], proto, make)
    }

    /// The first shape of a SLOT_OBJECT with no property under the prototype `proto` (an object or null).
    #[inline(always)]
    pub(crate) fn slot_shape(&self, rt: &Runtime, proto: u64) -> u64 {
        let kept = &self.slots[Self::place(proto, SLOT_SHAPES)];
        self.kept_shape(kept, proto, || {
            shape::initial_shape(rt, proto, kinds::SLOT_OBJECT, 0)
        })
    }

    /// The first shape of an ITERATOR cell under the prototype `proto`, that of the iterators of the Arrays.
    #[inline(always)]
    pub(crate) fn iterator_shape(&self, rt: &Runtime, proto: u64) -> u64 {
        self.kept_shape(&self.iterator, proto, || {
            shape::initial_shape(rt, proto, kinds::ITERATOR, 0)
        })
    }

    /// The place of a cell, or of a pair of cells, among `n`: a mix of the bits below 2^32, the place of the cell
    /// in the heap. The bits above it are another number in each process: with them two processes would lose
    /// other entries, so they would allocate, collect and count the calls of a site at other times (the facts
    /// of two runs are the same, `profile::budget_after_poll`).
    #[inline(always)]
    fn place(x: u64, n: usize) -> usize {
        ((x as u32).wrapping_mul(0x9E37_79B9) >> 16) as usize & (n - 1)
    }

    /// The place of the shape `s`, whose low half is its ShapeId (`shape::shape_of`).
    #[inline(always)]
    fn key_list(&self, s: u64) -> &KeyList {
        &self.keys[Self::place(s, KEY_LISTS)]
    }

    /// The Array of the enumerable string keys of the shape `s`, if it is kept: no script has it, and the
    /// caller gives out a copy. Not a GC point.
    #[inline(always)]
    pub(crate) fn keys(&self, s: u64) -> Option<u64> {
        let k = self.key_list(s);
        (k.shape.get() == s as u32 && k.array.get() != 0).then(|| k.array.get())
    }

    /// [`Ready::keys`] if the value of key `i` is the one of field `i` of an object of the shape `s`, for each
    /// key, and there is no other property. Not a GC point.
    #[inline(always)]
    pub(crate) fn plain_keys(&self, s: u64) -> Option<u64> {
        let k = self.key_list(s);
        (k.shape.get() == s as u32 && k.plain.get()).then(|| k.array.get())
    }

    /// Keeps `a`, the new Array of the keys of the shape `s`, if `s` came before: true, and the caller gives
    /// out a copy. Not a GC point.
    pub(crate) fn keep_keys(&self, s: u64, a: u64) -> bool {
        let k = self.key_list(s);
        self.used.set(true);
        let again = k.shape.replace(s as u32) == s as u32;
        k.array.set(if again { a } else { 0 });
        let n = shape::count(s);
        let plain = |i: usize| {
            let d = shape::details_at(s, i);
            usize::from(d.field()) == i && !d.is_accessor()
        };
        k.plain
            .set(again && object::array_len(a) as usize == n && (0..n).all(plain));
        again
    }

    /// True if the shape `s` came last at its place of [`Ready::keys`]: its keys are worth a list. Not a GC
    /// point.
    pub(crate) fn keys_came(&self, s: u64) -> bool {
        let k = self.key_list(s);
        self.used.set(true);
        let again = k.shape.replace(s as u32) == s as u32;
        if !again {
            k.array.set(0);
            k.plain.set(false);
        }
        again
    }

    #[inline(always)]
    fn assign(&self, s: u64, t: u64) -> &Assign {
        &self.assigns[Self::place(s ^ t.rotate_left(13), ASSIGNS)]
    }

    /// The end shape and the fields of the kept assign from the shape `s` to the shape `t`; `None` also after
    /// a structural change of a prototype. Not a GC point.
    #[inline(always)]
    pub(crate) fn assigns(
        &self,
        rt: &Runtime,
        s: u64,
        t: u64,
    ) -> Option<(u64, [u8; MOST_ASSIGNED])> {
        let a = self.assign(s, t);
        let now = rt.shapes.proto_epoch.get();
        (a.from.get() == s
            && a.to.get() == t
            && a.end.get() != 0
            && a.epoch.get() == now
            && now != shape::EPOCH_SATURATED)
            .then(|| (a.end.get(), a.places.get()))
    }

    /// Notes the pair of shapes: true if it is the one that came last at its place, and it is not known that it
    /// cannot be kept. Not a GC point.
    pub(crate) fn assigned_before(&self, rt: &Runtime, s: u64, t: u64) -> bool {
        let a = self.assign(s, t);
        let now = rt.shapes.proto_epoch.get();
        let again = a.from.get() == s && a.to.get() == t && a.epoch.get() == now;
        // (tried once for an epoch: `end` stays 0 when the pair cannot be kept)
        if again && a.places.get()[0] == u8::MAX && a.end.get() == 0 {
            return false;
        }
        self.used.set(true);
        a.from.set(s);
        a.to.set(t);
        a.end.set(0);
        a.epoch.set(now);
        a.places
            .set([if again { u8::MAX } else { 0 }; MOST_ASSIGNED]);
        again
    }

    /// Keeps the assign from the shape `s` to the shape `t` of `pair`. Not a GC point.
    pub(crate) fn keep_assign(
        &self,
        rt: &Runtime,
        (s, t): (u64, u64),
        end: u64,
        places: [u8; MOST_ASSIGNED],
    ) {
        let a = self.assign(s, t);
        debug_assert!(a.from.get() == s && a.to.get() == t);
        a.epoch.set(rt.shapes.proto_epoch.get());
        a.places.set(places);
        a.end.set(end);
    }

    /// `shape::find_transition(s, key, attr::DEFAULT)` for an atom or a symbol `key`, kept: a shape with many
    /// children (the empty one with no prototype) is searched once for a name. Not a GC point.
    #[inline(always)]
    pub(crate) fn child(&self, s: u64, key: u64) -> Option<u64> {
        let c = &self.children[Self::place(s ^ (key >> 3), CHILDREN)];
        if c.of.get() == s && c.key.get() == key {
            return Some(c.child.get());
        }
        self.find_child(c, s, key)
    }

    /// The part of [`Ready::child`] with no entry.
    #[inline(never)]
    fn find_child(&self, c: &Child, s: u64, key: u64) -> Option<u64> {
        let child = shape::find_transition(s, key, attr::DEFAULT, Probe::Bits)?;
        self.used.set(true);
        c.of.set(s);
        c.key.set(key);
        c.child.set(child);
        Some(child)
    }

    /// The value of the data property `key` of the object `o` or of the first object above that has it, or undefined,
    /// if [`Ready::keep_read`] kept the place for the shape of `o`. Not a GC point.
    #[inline(always)]
    pub(crate) fn read(&self, rt: &Runtime, o: u64, key: u64) -> Option<u64> {
        let s = shape::shape_of(o);
        let a = &self.reads[Self::place(s ^ (key >> 3), READS)];
        if a.of.get() != s || a.key.get() != key || a.epoch.get() != rt.shapes.proto_epoch.get() {
            return None;
        }
        let (holder, place) = (a.holder.get(), a.place.get());
        if place == IN_TABLE {
            return Self::read_table(rt, if holder == OWN { o } else { holder }, key);
        }
        Self::read_place(o, holder, place)
    }

    /// [`Ready::read`] for the object `o` above `first`, which has no `key`: the answer is also kept for `first`. Not a
    /// GC point.
    pub(crate) fn read_for(&self, rt: &Runtime, first: u64, o: u64, key: u64) -> Option<u64> {
        let v = self.read(rt, o, key)?;
        let a = &self.reads[Self::place(shape::shape_of(o) ^ (key >> 3), READS)];
        let holder = match a.holder.get() {
            OWN => o,
            above => above,
        };
        self.keep_read(rt, first, key, holder, a.place.get());
        Some(v)
    }

    /// The value at `place` of `holder`, as [`KeptRead`] has them for `o`: no dictionary. `None` for a hole.
    #[inline(always)]
    fn read_place(o: u64, holder: u64, place: u32) -> Option<u64> {
        let holder = match holder {
            0 => return Some(UNDEFINED),
            OWN => o,
            above => above,
        };
        let c = object::cell(holder);
        let from = if place & 1 == 0 {
            c
        } else {
            object::cell(object::rd(c, obj::SLOTS))
        };
        Some(object::rd(from, (place >> 1) as usize)).filter(|&v| v != HOLE)
    }

    /// [`Ready::read`] for the site number `i`, whose address is `site`. Not a GC point.
    #[inline(always)]
    pub(crate) fn read_at(&self, rt: &Runtime, i: usize, site: usize, o: u64) -> Option<u64> {
        let a = &self.sites[i];
        if a.of.get() != shape::shape_of(o) as u32
            || a.site.get() != site
            || a.epoch.get() != rt.shapes.proto_epoch.get()
        {
            return None;
        }
        Self::read_place(o, a.holder.get(), a.place.get())
    }

    /// The key of the site number `i`, whose address is `site`, if it is kept. Not a GC point.
    pub(crate) fn key_at(&self, i: usize, site: usize) -> Option<u64> {
        let a = &self.sites[i];
        (a.named.get() == site).then(|| a.key.get())
    }

    /// Keeps the key of a site for [`Ready::key_at`] up to the next collection. Not a GC point.
    pub(crate) fn keep_key_at(&self, i: usize, site: usize, key: u64) {
        let a = &self.sites[i];
        self.used.set(true);
        a.named.set(site);
        a.key.set(key);
    }

    /// True if this is the second read in a row of an object of this shape that is not kept at the site number `i`: the
    /// caller keeps it. So reads that take turns cost no more than the look. Not a GC point.
    pub(crate) fn missed_again(&self, i: usize, o: u64) -> bool {
        let s = shape::shape_of(o) as u32;
        self.used.set(true);
        self.sites[i].missed.replace(s) == s
    }

    /// Keeps for the site number `i`, whose address is `site`, what [`Ready::keep_read`] kept for `o` and `key`. (A
    /// dictionary stays with [`Ready::read`].) Not a GC point.
    pub(crate) fn keep_at(&self, rt: &Runtime, i: usize, site: usize, o: u64, key: u64) {
        let s = shape::shape_of(o);
        let kept = &self.reads[Self::place(s ^ (key >> 3), READS)];
        if kept.of.get() != s
            || kept.key.get() != key
            || kept.epoch.get() != rt.shapes.proto_epoch.get()
            || kept.place.get() == IN_TABLE
        {
            return;
        }
        let a = &self.sites[i];
        self.used.set(true);
        a.of.set(s as u32);
        a.epoch.set(kept.epoch.get());
        a.site.set(site);
        a.holder.set(kept.holder.get());
        a.place.set(kept.place.get());
    }

    /// True if [`Ready::keep_read`] kept that neither the object `o` nor one above it has `key`. Not a GC point.
    #[inline(always)]
    pub(crate) fn has_none(&self, rt: &Runtime, o: u64, key: u64) -> bool {
        let s = shape::shape_of(o);
        let a = &self.reads[Self::place(s ^ (key >> 3), READS)];
        a.of.get() == s
            && a.key.get() == key
            && a.epoch.get() == rt.shapes.proto_epoch.get()
            && a.holder.get() == 0
    }

    /// The part of [`Ready::read`] for a dictionary: the place of an entry is not kept.
    #[inline(never)]
    fn read_table(rt: &Runtime, holder: u64, key: u64) -> Option<u64> {
        let (v, _) = props::own_get_with(rt, holder, key, Probe::Bits)?;
        (v != HOLE).then_some(v)
    }

    /// Keeps for the shape of `o` that `key` is a data property of `holder` (`o` itself, an object above it, or 0 for
    /// none) at `place`. Not a GC point.
    pub(crate) fn keep_read(&self, rt: &Runtime, o: u64, key: u64, holder: u64, place: u32) {
        let (s, now) = (shape::shape_of(o), rt.shapes.proto_epoch.get());
        // (a saturated epoch tells no change)
        if now == shape::EPOCH_SATURATED {
            return;
        }
        let a = &self.reads[Self::place(s ^ (key >> 3), READS)];
        self.used.set(true);
        a.of.set(s);
        a.key.set(key);
        a.holder.set(if holder == o { OWN } else { holder });
        a.place.set(place);
        a.epoch.set(now);
    }

    /// The places of the pair of a model of the shape `s` and an object of the shape `t`. (The ShapeIds of a few
    /// classes differ in bits 6 to 12, which have to reach the bits that [`Ready::place`] takes.)
    #[inline(always)]
    fn put(&self, s: u64, t: u64) -> &[Put; PUT_WAYS] {
        &self.puts[Self::place(t ^ s.rotate_left(1), PUTS)].0
    }

    /// The kept facts of the pair; `None` also after a structural change of a prototype. Not a GC point.
    #[inline(always)]
    pub(crate) fn puts(&self, rt: &Runtime, s: u64, t: u64) -> Option<PutFacts> {
        let now = rt.shapes.proto_epoch.get();
        let is = |p: &&Put| p.like.get() == s as u32 && p.of.get() == t as u32;
        let p = self.put(s, t).iter().find(is)?;
        if p.epoch.get() != now || now == shape::EPOCH_SATURATED {
            return None;
        }
        Some(PutFacts {
            end: match p.end.get() {
                0 => 0,
                id => t & !u64::from(u32::MAX) | u64::from(id),
            },
            holder: p.holder.get(),
            above: p.above.get(),
            epoch: now,
        })
    }

    /// Keeps `facts` for the pair. Not a GC point.
    pub(crate) fn keep_puts(&self, s: u64, t: u64, facts: &PutFacts) {
        let ways = self.put(s, t);
        self.used.set(true);
        // The others move on, up to an old entry of the same pair.
        let same = |p: &Put| p.like.get() == s as u32 && p.of.get() == t as u32;
        let last = ways.iter().position(same).unwrap_or(PUT_WAYS - 1);
        for i in (0..last).rev() {
            ways[i + 1].set_to(&ways[i]);
        }
        let first = &ways[0];
        first.like.set(s as u32);
        first.of.set(t as u32);
        first.end.set(facts.end as u32);
        first.holder.set(facts.holder);
        first.above.set(facts.above);
        first.epoch.set(facts.epoch);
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

    /// [`Ready::is_array_shape`], and the shape is found first when none is kept (after a GC): a GC point only then.
    #[inline(always)]
    pub(crate) fn is_first_array_shape(&self, rt: &Runtime, s: u64, ek: u8) -> bool {
        let Some(kept) = self.arrays.get(usize::from(ek)) else {
            return false;
        };
        let proto = rt.root(Root::ArrayPrototype);
        if kept.shape.get() == 0 {
            // GC point: `s` lives in a Rust local (CSS).
            return self.find_array_shape(rt, ek, proto) == s;
        }
        kept.shape.get() == s && kept.proto.get() == proto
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
        if place == FIELD_ABSENT {
            return None;
        }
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
        if !shape::is_dictionary(s) {
            let f = &self.fields[at as usize];
            match shape_cache::lookup(rt, s, key, Probe::Bits) {
                Some(found) => {
                    let (slots, off) = props::field_place(s, found.index);
                    let accessor = found.details.is_accessor();
                    f.shape.set(s);
                    f.place
                        .set(((off as u32) << 2) | (u32::from(accessor) << 1) | u32::from(slots));
                    self.used.set(true);
                    return Some((props::field_get(o, s, found.index), accessor));
                }
                None => {
                    f.shape.set(s);
                    f.place.set(FIELD_ABSENT);
                    self.used.set(true);
                    return None;
                }
            }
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

    /// The class that `instance_ic::known` looks at.
    #[inline(always)]
    pub(crate) fn last_class(&self) -> &LastClass {
        &self.class
    }

    /// The same, to note another class in it.
    pub(crate) fn note_class(&self) -> &LastClass {
        self.used.set(true);
        &self.class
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

/// True if a for-in over an object with the prototype `proto` and no index key on its chain gets no key from
/// `proto` and above: plain objects and Arrays with no enumerable string key (asked again after each
/// structural change of a prototype, as [`no_field_above`]). Not a GC point.
#[inline(always)]
fn quiet_above(rt: &Runtime, proto: u64) -> bool {
    let (clear, epoch) = &of(rt).quiet;
    let now = rt.shapes.proto_epoch.get();
    (clear.get() == proto && epoch.get() == now && now != shape::EPOCH_SATURATED)
        || find_quiet(rt, proto, now)
}

#[inline(never)]
fn find_quiet(rt: &Runtime, proto: u64, now: u32) -> bool {
    let mut p = proto;
    while p != NULL {
        let kind = kinds::cell_kind(p);
        if kind != kinds::OBJECT.get() && kind != kinds::ARRAY.get() {
            return false;
        }
        let heard = (0..object::own_count(p)).any(|i| {
            let (k, _, a) = object::own_entry(p, i);
            a & attr::ENUMERABLE != 0 && !kinds::is_symbol(k)
        });
        if heard {
            return false;
        }
        p = object::proto_of(p);
    }
    let (clear, epoch) = &of(rt).quiet;
    clear.set(proto);
    epoch.set(now);
    of(rt).used.set(true);
    true
}

/// The prototypes that [`untagged`] keeps.
const UNTAGGED: usize = 8;

/// The bit of a kept prototype of [`untagged`] that says: there is a `@@toStringTag`. No cell address has it.
const TAGGED: u64 = 1;

/// The questions about prototypes that are not kept that get no answer after a tag was found: a look that finds
/// one is paid on top of the spec steps, and tagged prototypes in turn, more than places, would each pay it.
const TAG_WAIT: u8 = 63;

/// True if neither `proto` (an object or null) nor an object above it has the property `@@toStringTag` (asked
/// again after each structural change of a prototype, as [`no_field_above`]). False can also mean: not known.
/// Not a GC point.
#[inline(always)]
pub(crate) fn untagged(rt: &Runtime, proto: u64) -> bool {
    let (kept, epoch) = &of(rt).untagged[Ready::place(proto, UNTAGGED)];
    let now = rt.shapes.proto_epoch.get();
    if proto == NULL {
        return true;
    }
    if epoch.get() == now && now != shape::EPOCH_SATURATED && kept.get() & !TAGGED == proto {
        return kept.get() == proto;
    }
    find_untagged(rt, proto, now)
}

/// [`untagged`] for a prototype that is not kept. False also while [`TAG_WAIT`] runs.
#[inline(never)]
fn find_untagged(rt: &Runtime, proto: u64, now: u32) -> bool {
    let wait = &of(rt).tag_wait;
    if let Some(left) = wait.get().checked_sub(1) {
        wait.set(left);
        return false;
    }
    let key = symbol::well_known(rt, WellKnownSymbol::ToStringTag);
    let mut p = proto;
    let mut tag = 0;
    while p != NULL {
        if crate::exotic::is_routed(kinds::cell_kind(p))
            || props::own_get_with(rt, p, key, Probe::Bits).is_some()
        {
            // (an old answer of this kind costs time only: the steps read the tag)
            tag = TAGGED;
            wait.set(TAG_WAIT);
            break;
        }
        p = object::proto_of(p);
    }
    let (kept, epoch) = &of(rt).untagged[Ready::place(proto, UNTAGGED)];
    kept.set(proto | tag);
    epoch.set(now);
    of(rt).used.set(true);
    tag == 0
}

/// The places for the shapes of [`plain_view`], for the prototypes of [`plain_views`], and for the objects that
/// [`plain_under`] walks from.
const PLAIN_VIEWS: usize = 4;

/// The most prototypes that [`plain_under`] looks at.
const PLAIN_DEPTH: usize = 64;

/// The members of an object that [`can_have_one`] compares one by one.
const FEW_MEMBERS: usize = 8;

/// True if [`plain_view`] of a TypedArray of the shape `s` is kept and true.
#[inline(always)]
pub(crate) fn is_plain_view_shape(rt: &Runtime, s: u64) -> bool {
    let (kept, epoch) = &of(rt).plain_view[Ready::place(s, PLAIN_VIEWS)];
    // (nothing is kept with a saturated epoch)
    kept.get() == s && epoch.get() == rt.shapes.proto_epoch.get()
}

/// Whether [`plain_view`] of each value of `all` that is a TypedArray and [`plain_views`] of each other value is true.
/// GC point.
#[inline(never)]
pub(crate) fn are_plain_views(rt: &Runtime, all: &[u64]) -> bool {
    all.iter().all(|&o| {
        if !kinds::is_view(o) {
            return plain_views(rt, o);
        }
        let s = shape::shape_of(o);
        is_plain_view_shape(rt, s) || plain_view(rt, o, s)
    })
}

/// True if a read of `length`, `byteLength`, `byteOffset` or `buffer` of the TypedArray `v` of the shape `s` runs the
/// getter of the engine: no code of a program, and the value is the one of the view. The shape says which properties
/// `v` has and its prototype, so the answer is kept for the shape until a prototype has a structural change, as
/// [`no_field_above`] (a new getter for the same property is one). The caller asks [`is_plain_view_shape`] first. GC
/// point.
fn plain_view(rt: &Runtime, v: u64, s: u64) -> bool {
    let (kept, epoch) = &of(rt).plain_view[Ready::place(s, PLAIN_VIEWS)];
    let now = rt.shapes.proto_epoch.get();
    if kept.get() == s | TAGGED && epoch.get() == now {
        return false;
    }
    // GC points first: the GC empties the cache. `v` and `s` live in Rust locals (CSS).
    let plain = !has_own_view_member(rt, v, s) && plain_under(rt, shape::proto(s));
    // (the shape of a dictionary or of a prototype stays the same when a property comes)
    if now != shape::EPOCH_SATURATED && !shape::is_dictionary(s) && !shape::is_prototype_object(v) {
        kept.set(if plain { s } else { s | TAGGED });
        epoch.set(now);
        of(rt).used.set(true);
    }
    plain
}

/// [`plain_view`] for a TypedArray with no property of its own under the prototype `proto`. False for a value that is
/// no prototype. GC point.
#[inline(always)]
pub(crate) fn plain_views(rt: &Runtime, proto: u64) -> bool {
    let (kept, epoch) = &of(rt).plain_views[Ready::place(proto, PLAIN_VIEWS)];
    kept.get() == proto && epoch.get() == rt.shapes.proto_epoch.get() || find_plain_views(rt, proto)
}

/// [`plain_views`] for a prototype that is not kept as a plain one.
#[inline(never)]
fn find_plain_views(rt: &Runtime, proto: u64) -> bool {
    let (kept, epoch) = &of(rt).plain_views[Ready::place(proto, PLAIN_VIEWS)];
    let now = rt.shapes.proto_epoch.get();
    // (a change of an object that is no prototype is not counted)
    if kept.get() == proto | TAGGED && epoch.get() == now
        || !kinds::is_object(proto)
        || !shape::is_prototype_object(proto)
    {
        return false;
    }
    // GC point first: the GC empties the cache. `proto` lives in Rust locals (CSS).
    let plain = plain_under(rt, proto);
    if now != shape::EPOCH_SATURATED {
        kept.set(if plain { proto } else { proto | TAGGED });
        epoch.set(now);
        of(rt).used.set(true);
    }
    plain
}

/// The atoms of [`Name::OF_VIEWS`]. GC point.
#[inline(always)]
fn view_names(rt: &Runtime) -> [u64; 4] {
    Name::OF_VIEWS.map(|n| of(rt).name(rt, n))
}

/// Whether the TypedArray `v` of the shape `s` has one of [`Name::OF_VIEWS`] as a property of its own. GC point.
#[inline(always)]
fn has_own_view_member(rt: &Runtime, v: u64, s: u64) -> bool {
    can_have_one(rt, s) && {
        let has = |name| props::own_get_with(rt, v, name, Probe::Bits).is_some();
        view_names(rt).into_iter().any(has)
    }
}

/// Whether each of [`Name::OF_VIEWS`] that the prototype `proto` (an object or null) or one above it has is the getter
/// of the engine, and each is there. False also under a chain of more than [`PLAIN_DEPTH`]. GC point.
///
/// ```text
///  proto ─► its own members: is one of the 4 names there?  (a class has few members: one look at each key)
///    │        no: the next prototype. Its answer is kept, so with more classes than places only this level is read
///    ▼        yes: it must be the getter of the engine
///  .. up to the object that has the last of the 4 names
/// ```
#[inline(always)]
fn plain_under(rt: &Runtime, proto: u64) -> bool {
    if has_other_members(rt, proto) {
        return false;
    }
    // The answer is kept for the first object that can have one of the names.
    let s = shape::shape_of(proto);
    let first = if can_have_one(rt, s) {
        proto
    } else {
        shape::proto(s)
    };
    let (kept, epoch) = &of(rt).plain_above[Ready::place(first, PLAIN_VIEWS)];
    let now = rt.shapes.proto_epoch.get();
    if kept.get() == first && epoch.get() == now {
        return true;
    }
    let plain = walk_plain(rt, first);
    if plain && now != shape::EPOCH_SATURATED {
        kept.set(first);
        epoch.set(now);
        of(rt).used.set(true);
    }
    plain
}

/// Whether the prototype `p` is null, or an object with members that are no stored properties: a Proxy and its like,
/// and an Array or a String object, whose `length` the shape does not say. Not a GC point.
#[inline(always)]
fn has_other_members(rt: &Runtime, p: u64) -> bool {
    p == NULL
        || crate::exotic::is_routed(kinds::cell_kind(p))
        || crate::exotic::virtual_length_key(rt, p).is_some()
}

/// The walk of [`plain_under`] from the object `p` on. GC point.
#[inline(never)]
fn walk_plain(rt: &Runtime, mut p: u64) -> bool {
    let names = view_names(rt);
    let mut open = [true; 4];
    for _ in 0..PLAIN_DEPTH {
        if has_other_members(rt, p) {
            return false;
        }
        for (i, name) in names.iter().enumerate() {
            if open[i]
                && let Some((v, attrs)) = props::own_get_with(rt, p, *name, Probe::Bits)
            {
                open[i] = false;
                if attrs & attr::ACCESSOR == 0
                    || !crate::leaf::is_view_getter(accessor::getter(v), i)
                {
                    return false;
                }
            }
        }
        if open == [false; 4] {
            return true;
        }
        p = object::proto_of(p);
    }
    false
}

/// False if an object of the shape `s` has none of [`Name::OF_VIEWS`] as a property of its own: it has few properties,
/// and none is one of them. GC point.
#[inline(always)]
fn can_have_one(rt: &Runtime, s: u64) -> bool {
    if shape::is_dictionary(s) {
        return true;
    }
    let count = shape::count(s);
    count != 0 && (count > FEW_MEMBERS || one_of_few(rt, s, count))
}

#[inline(never)]
fn one_of_few(rt: &Runtime, s: u64, count: usize) -> bool {
    let names = view_names(rt);
    (0..count).any(|i| names.contains(&shape::key_at(s, i)))
}

/// What the answer that a global `name` is in neither record depends on, but for the prototypes.
#[inline(always)]
fn records(rt: &Runtime, name: u64) -> [u64; 3] {
    let shape = |r: Root| shape::shape_of(rt.root(r));
    [name, shape(Root::Lexical), shape::shape_of(rt.global())]
}

/// True if [`note_nowhere`] kept `name` and nothing changed since: no binding of either record came or went, and
/// no prototype had a structural change. Not a GC point.
#[inline(always)]
pub(crate) fn nowhere(rt: &Runtime, name: u64) -> bool {
    let (kept, epoch) = &of(rt).nowhere;
    let now = rt.shapes.proto_epoch.get();
    kept[0].get() == name
        && epoch.get() == now
        && now != shape::EPOCH_SATURATED
        && records(rt, name) == [name, kept[1].get(), kept[2].get()]
}

/// Keeps the atom `name`, a binding of neither global record, for [`nowhere`], if no object above the global one
/// has the property. (A dictionary keeps its shape when a property comes.) Not a GC point.
#[inline(never)]
pub(crate) fn note_nowhere(rt: &Runtime, name: u64) {
    let now = records(rt, name);
    if shape::is_dictionary(now[1]) || shape::is_dictionary(now[2]) {
        return;
    }
    let mut p = object::proto_of(rt.global());
    while p != NULL {
        if crate::exotic::is_routed(kinds::cell_kind(p))
            || props::own_get_with(rt, p, name, Probe::Bits).is_some()
        {
            return;
        }
        p = object::proto_of(p);
    }
    let (kept, epoch) = &of(rt).nowhere;
    kept.iter().zip(now).for_each(|(k, v)| k.set(v));
    epoch.set(rt.shapes.proto_epoch.get());
    of(rt).used.set(true);
}

/// The keys of a for-in over `o` (§14.7.5.9 EnumerateObjectProperties) if it is an Array with a packed store
/// and no other key, and no prototype adds one: its indices, in a list that other loops read too. `None`: the
/// caller walks the chain. GC point: `o` lives in the caller's frame.
#[inline]
pub(crate) fn for_in_indices(rt: &Runtime, o: u64) -> Option<u64> {
    if !kinds::is_array(o) || !call::human_fast_paths(rt) {
        return None;
    }
    let s = shape::shape_of(o);
    let ek = elements::kind_of(o);
    if ek >= elements::kind::DICTIONARY
        || ek & elements::kind::HOLEY_BIT != 0
        || shape::is_dictionary(s)
        || shape::count(s) != 0
        || shape::proto_index_keys(rt)
        || !quiet_above(rt, shape::proto(s))
    {
        return None;
    }
    of(rt).index_list(rt, object::array_len(o))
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

    /// After a look that found a tag, the next [`TAG_WAIT`] questions about prototypes that are not kept look at
    /// nothing; the kept answers stay, and the question after them looks again.
    #[test]
    fn a_found_tag_lets_the_next_looks_wait() {
        let mut iso = isolate(config(Dispatch::DEFAULT, false));
        let iso: &mut Isolate = &mut iso;
        let mut cx = Cx::new(&mut iso.cx);
        let rt: &Runtime = &iso.rt;
        let (tagged, plain) = (cx.new_object(), cx.new_object());
        let key = cx.well_known_symbol(crate::WellKnownSymbol::TO_STRING_TAG);
        cx.set(tagged, key, Local::int32(1), true).unwrap();
        for round in 0..2 {
            assert!(untagged(rt, NULL));
            for _ in 0..3 {
                assert!(!untagged(rt, tagged.bits()));
                assert_eq!(of(rt).tag_wait.get(), TAG_WAIT, "{round}");
            }
            for _ in 0..TAG_WAIT {
                assert!(!untagged(rt, plain.bits()));
            }
            assert!(untagged(rt, plain.bits()), "{round}");
            assert!(untagged(rt, plain.bits()), "{round}");
            cx.collect_garbage();
        }
    }
}

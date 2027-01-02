//! Map and Set storage on the builtin ABI (owner M3-P1 B-COLLECTIONS; V8-C3): the `Cx`
//! methods over ORDERED_TABLE cells (`ordered_table.rs`) that `ep9_builtins` collections.rs
//! calls. A builtin never sees a table: it names the collection object and its class.
//!
//! ```text
//! cx.new_collection(proto, ObjectClass::Map)      SLOT_OBJECT, slot 0 = an empty table
//! cx.collection_set(map, ObjectClass::Map, k, v)  RequireInternalSlot, then the table op
//! cx.collection_cursor(map, class) + collection_next(&mut cursor)    forEach, Set methods
//! cx.new_collection_iterator(map, class, k, v)    a Map Iterator / Set Iterator object
//! cx.collection_iterator_next(it, class)          one step of %MapIteratorPrototype%.next
//! ```
//!
//! | Method | Spec | Errors |
//! |---|---|---|
//! | `new_collection(proto, class)` | OrdinaryObjectCreate(proto, « `[[MapData]]` ») and the others, with an empty List | none; panics for a class that is not Map, Set, WeakMap or WeakSet |
//! | `collection_get`, `collection_has`, `collection_set`, `collection_delete`, `collection_clear`, `collection_size` | RequireInternalSlot (§10.1.15), then the List step of §24.1-§24.4: SameValueZero keys, -0 stored as +0 | TypeError for another receiver; `collection_set`: RangeError past 2^24 entries |
//! | `collection_copy(to, from, class)` | the entries of a Map or Set into a new one: the loop of its constructor, "a copy of O.`[[SetData]]`" (§24.2.4) | none; the termination of the isolate |
//! | `collection_cursor`, `collection_next` | the index walks of `forEach` (§24.1.3.5, §24.2.4.8) and the Set methods (§24.2.4): entries added during the walk are seen, deleted ones skipped | `collection_cursor`: TypeError for another receiver |
//! | `new_collection_iterator(o, class, keys, values)` | CreateMapIterator (§24.1.5.1), CreateSetIterator (§24.2.6.1) | TypeError for another receiver |
//! | `collection_iterator_next(it, class)` | %MapIteratorPrototype%.next (§24.1.5.2.1), %SetIteratorPrototype%.next (§24.2.6.2.1): GeneratorResume of the closure | TypeError if `it` is not an iterator of `class` |
//! | `can_be_held_weakly(v)` | CanBeHeldWeakly (§9.13) | none |
//!
//! A key is compared by SameValueZero and hashed without an address (H12; the identity hash
//! of an object is H12-Q1, `ordered_table::identity_hash`). A cursor holds a table in a
//! [`Local`], so it is stack-only (H20 R2), like an `IteratorRecord`.

use ep9_value::{JsResult, Throw};

use super::dense::{new_array_of, new_array_of_numbers};
use super::{Cx, JsArray, JsObject, Local, ObjectClass, ready};
use crate::builtins::IntrinsicId;
use crate::frame::{HOLE, UNDEFINED, int32_bits, int32_of};
use crate::object;
use crate::ordered_table::{self as table, Class, SET_WIDTH};
use crate::runtime::Runtime;
use crate::{call, elements, interp, kinds, symbol};

/// The `kind` of a Map or Set iterator (CreateMapIterator, §24.1.5.1), as stored in its
/// slot: the key, the value, or `[key, value]`.
mod iter_kind {
    pub const KEYS: i32 = 0;
    pub const VALUES: i32 = 1;
    pub const ENTRIES: i32 = 2;
}

/// The internal slots of a Map Iterator or Set Iterator object: the table it walks
/// (undefined once it is done), the next entry index and the kind.
mod iter_slot {
    pub const TABLE: usize = 0;
    pub const INDEX: usize = 1;
    pub const KIND: usize = 2;
    pub const COUNT: usize = 3;
}

/// The part of an entry that an iterator of a Map or Set gives ([`Cx::collection_iterator_rest`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IteratorPart {
    Key,
    Item,
    /// The Array of both.
    Entry,
}

/// A walk over the entries of a Map or Set ([`Cx::collection_cursor`]): it sees the entries
/// added during the walk and skips the deleted ones, also across a rehash or a `clear`.
/// Stack-only (H20 R2): keep it in a Rust local, never in Rust heap memory.
#[derive(Debug)]
pub struct CollectionCursor<'s> {
    table: Local<'s>,
    index: usize,
}

/// What a new Array takes of each entry ([`Cx::array_of_entries`]).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Keys,
    /// The values of a Map.
    Values,
    /// `[key, value]` (`[key, key]` for a Set).
    Pairs,
}

/// The tables of `class`. Panics for a class that is not a collection (a bug in the builtin).
#[inline(always)]
fn table_kind(class: ObjectClass) -> Class {
    match class {
        ObjectClass::Map => Class::MAP,
        ObjectClass::Set => Class::SET,
        ObjectClass::WeakMap => Class::WEAK_MAP,
        ObjectClass::WeakSet => Class::WEAK_SET,
        _ => panic!("{} is not a collection class", class.name()),
    }
}

impl<'s> Cx<'s> {
    /// The object `o` if it is a collection object of `class` (RequireInternalSlot), else a
    /// TypeError.
    fn collection(&mut self, o: Local<'s>, class: ObjectClass) -> JsResult<u64> {
        table_kind(class);
        let b = o.bits();
        if object::slot_class(b) == Some(class.id()) {
            return Ok(b);
        }
        Err(self.throw_incompatible_receiver(class.name(), o))
    }

    /// OrdinaryObjectCreate(proto, « `[[MapData]]` ») (or `[[SetData]]`, `[[WeakMapData]]`,
    /// `[[WeakSetData]]`) for a collection of `class` (Map, Set, WeakMap or WeakSet), with an
    /// empty List. For a constructor, `proto` comes from
    /// [`Cx::get_prototype_from_constructor`]. Panics for another class or if `proto` is not
    /// an object or null.
    pub fn new_collection(
        &mut self,
        proto: impl Into<Local<'s>>,
        class: ObjectClass,
    ) -> Local<'s, JsObject> {
        const { assert!(table::TABLE_SLOT == 0) }
        let Class { width, weak, .. } = table_kind(class);
        let (rt, p) = (self.rt(), proto.into().bits());
        if !kinds::is_object(p) || !call::human_fast_paths(rt) {
            let proto: Local<'s> = Self::local(p);
            let o = self.new_object_with_slots(proto, class, 1).bits();
            // GC point: `o` lives in a Rust local (CSS).
            let t = table::new_empty(rt, width, weak);
            object::slot_set(rt, o, table::TABLE_SLOT, t);
            return Self::local(o);
        }
        // The same object: its first shape is kept (`ready.rs`), and the table is in its slot
        // from the start. GC points: `p`, `s` and `t` live in Rust locals (CSS).
        let n = match class {
            ObjectClass::Map => 0,
            ObjectClass::Set => 1,
            ObjectClass::WeakMap => 2,
            _ => 3,
        };
        let s = ready::of(rt).collection_shape(rt, n, p);
        let t = table::new_empty(rt, width, weak);
        Self::local(object::new_slot_object_from(rt, s, class.id(), [t]))
    }

    /// The value of the entry with key `key` (SameValueZero) of the collection `o` of `class`
    /// (Map or WeakMap), or `None`: Map.prototype.get (§24.1.3.6) step 4. A TypeError if `o`
    /// is not a collection of `class`.
    pub fn collection_get(
        &mut self,
        o: impl Into<Local<'s>>,
        class: ObjectClass,
        key: impl Into<Local<'s>>,
    ) -> JsResult<Option<Local<'s>>> {
        let (t, e) = self.collection_entry(o.into(), class, key.into())?;
        Ok((e != table::NONE).then(|| Self::local(table::value_in(t, e))))
    }

    /// True if the collection `o` of `class` has an entry with key `key` (SameValueZero):
    /// Map.prototype.has (§24.1.3.7) and the others. A TypeError if `o` is not a collection
    /// of `class`.
    pub fn collection_has(
        &mut self,
        o: impl Into<Local<'s>>,
        class: ObjectClass,
        key: impl Into<Local<'s>>,
    ) -> JsResult<bool> {
        Ok(self.collection_entry(o.into(), class, key.into())?.1 != table::NONE)
    }

    /// Sets the value of `key` to `value` in the collection `o` of `class`, or appends the
    /// entry (a -0 key is stored as +0): Map.prototype.set (§24.1.3.9) steps 3-6 and
    /// Set.prototype.add (§24.2.4.1) (the value is ignored for a Set or WeakSet). A weak
    /// collection takes only a key for which [`Cx::can_be_held_weakly`] holds (the caller
    /// checks it; this panics otherwise). A TypeError if `o` is not a collection of `class`,
    /// a RangeError past 2^24 entries.
    pub fn collection_set(
        &mut self,
        o: impl Into<Local<'s>>,
        class: ObjectClass,
        key: impl Into<Local<'s>>,
        value: impl Into<Local<'s>>,
    ) -> JsResult<()> {
        let (o, key, value) = (o.into(), key.into(), value.into());
        // The receiver comes first: a wrong one is the TypeError, whatever the key is.
        assert!(
            !table_kind(class).weak
                || object::slot_class(o.bits()) != Some(class.id())
                || self.can_be_held_weakly(key),
            "a weak collection key must be an object or a symbol that is not registered"
        );
        // GC point: `o`, `key` and `value` live in Rust locals (CSS).
        let (k, v) = (key.bits(), value.bits());
        let done = match table::put(self.rt(), o.bits(), table_kind(class), k, v) {
            Some(done) => done,
            None => {
                let o = self.collection(o, class)?;
                table::set(self.rt(), o, k, v)
            }
        };
        match done {
            Ok(()) => Ok(()),
            Err(table::TableFull) => Err(self.collection_full(class)),
        }
    }

    /// The RangeError of an insert past 2^24 entries.
    #[cold]
    #[inline(never)]
    fn collection_full(&mut self, class: ObjectClass) -> Throw {
        let msg = format!("{} maximum size exceeded", class.name());
        self.throw_range_error(&msg)
    }

    /// The entry of `key` in the collection `o` of `class`: (its table, its offset or `NONE`). A
    /// TypeError if `o` is not a collection of `class`.
    #[inline(always)]
    fn collection_entry(
        &mut self,
        o: Local<'s>,
        class: ObjectClass,
        key: Local<'s>,
    ) -> JsResult<(u64, usize)> {
        let found = table::entry_of(self.rt(), o.bits(), table_kind(class), key.bits());
        if found.0 != 0 {
            return Ok(found);
        }
        self.collection_entry_checked(o, class, key)
    }

    /// [`Cx::collection_entry`] with one check per step: the TypeError for another receiver, a
    /// panic for a slot that holds no live table.
    #[cold]
    #[inline(never)]
    fn collection_entry_checked(
        &mut self,
        o: Local<'s>,
        class: ObjectClass,
        key: Local<'s>,
    ) -> JsResult<(u64, usize)> {
        let o = self.collection(o, class)?;
        let t = table::table_of(o);
        Ok((t, table::entry_in(self.rt(), t, key.bits())))
    }

    /// Deletes the entry with key `key` (SameValueZero) of the collection `o` of `class`:
    /// true if there was one. Map.prototype.delete (§24.1.3.3) and the others. A TypeError if
    /// `o` is not a collection of `class`.
    pub fn collection_delete(
        &mut self,
        o: impl Into<Local<'s>>,
        class: ObjectClass,
        key: impl Into<Local<'s>>,
    ) -> JsResult<bool> {
        let (o, k) = (o.into(), key.into().bits());
        match table::remove(self.rt(), o.bits(), table_kind(class), k) {
            Some(gone) => Ok(gone),
            None => {
                let o = self.collection(o, class)?;
                Ok(table::delete(self.rt(), o, k))
            }
        }
    }

    /// Deletes every entry of the collection `o` of `class`: Map.prototype.clear
    /// (§24.1.3.1), Set.prototype.clear (§24.2.4.2). A TypeError if `o` is not a collection of
    /// `class`.
    pub fn collection_clear(
        &mut self,
        o: impl Into<Local<'s>>,
        class: ObjectClass,
    ) -> JsResult<()> {
        let o = self.collection(o.into(), class)?;
        // GC point: `o` lives in a Rust local.
        table::clear(self.rt(), o);
        Ok(())
    }

    /// The entry count of the collection `o` of `class` (Map or Set): `get size` (§24.1.3.10,
    /// §24.2.4.14), SetDataSize. A TypeError if `o` is not a collection of `class`.
    pub fn collection_size(
        &mut self,
        o: impl Into<Local<'s>>,
        class: ObjectClass,
    ) -> JsResult<usize> {
        let o = o.into();
        match table::size_of(o.bits(), table_kind(class)) {
            Some(n) => Ok(n),
            None => {
                let o = self.collection(o, class)?;
                Ok(table::live_count(table::table_of(o)))
            }
        }
    }

    /// Gives the new, empty collection `to` of `class` (Map or Set) the entries of the collection
    /// `from` of the same class, in order: [`Cx::collection_set`] of each one, with no key hashed
    /// or compared again. False (nothing done) if `to` or `from` is no such collection, if `to` had
    /// an entry before, or with the human fast paths off: the caller then sets one after the other.
    /// One interrupt budget unit per entry and one for the end, as the steps ([`Cx::walk_next`]),
    /// with one poll after the copy if the budget ends in it: a stop waits for one copy at most.
    /// `Err(Throw)` if the isolate must stop. GC point; runs no JS.
    pub fn collection_copy(
        &mut self,
        to: impl Into<Local<'s, JsObject>>,
        from: impl Into<Local<'s>>,
        class: ObjectClass,
    ) -> JsResult<bool> {
        let (rt, to, from) = (self.rt(), to.into().bits(), from.into().bits());
        if !call::human_fast_paths(rt) {
            return Ok(false);
        }
        let Some(n) = table::copy_into(rt, to, from, table_kind(class)) else {
            return Ok(false);
        };
        self.cx.budget -= n as i64 + 1;
        if self.cx.budget <= 0 && interp::slow::interrupt(self.cx, core::ptr::null_mut()) == 0 {
            return Err(Throw);
        }
        Ok(true)
    }

    /// A cursor at the first entry of the collection `o` of `class` (Map or Set). A TypeError
    /// if `o` is not a collection of `class`.
    pub fn collection_cursor(
        &mut self,
        o: impl Into<Local<'s>>,
        class: ObjectClass,
    ) -> JsResult<CollectionCursor<'s>> {
        let o = self.collection(o.into(), class)?;
        Ok(Self::cursor_of(o, table_kind(class).width == SET_WIDTH))
    }

    /// A cursor at the first entry of the Set (`set`) or Map `o`.
    pub(super) fn cursor_of(o: u64, set: bool) -> CollectionCursor<'s> {
        let t = table::table_of(o);
        debug_assert_eq!(set, !table::has_values(t));
        CollectionCursor {
            table: Self::local(t),
            index: 0,
        }
    }

    /// The Map Iterator (`map`: of `entries()`) or Set Iterator (of `values()`) over `o` that
    /// has given the entries before the cursor `c`. GC point.
    pub(super) fn iterator_at(
        &mut self,
        o: Local<'s, JsObject>,
        map: bool,
        c: CollectionCursor<'s>,
    ) -> Local<'s, JsObject> {
        let class = if map {
            ObjectClass::Map
        } else {
            ObjectClass::Set
        };
        let it = self
            .new_collection_iterator(o, class, map, true)
            .expect("a collection of its class");
        let rt = self.rt();
        object::slot_set(rt, it.bits(), iter_slot::TABLE, c.table.bits());
        object::slot_set(rt, it.bits(), iter_slot::INDEX, int32_bits(c.index as i32));
        it
    }

    /// The next entry of the cursor `c` as (key, value) (a Set gives its key twice), or
    /// `None` at the end. The cursor stays at the end, so a later call sees an entry added
    /// since. Allocates nothing.
    pub fn collection_next(
        &mut self,
        c: &mut CollectionCursor<'s>,
    ) -> Option<(Local<'s>, Local<'s>)> {
        let mut t = c.table.bits();
        let found = table::next_entry(&mut t, &mut c.index);
        c.table = Self::local(t);
        found.map(|(k, v)| (Self::local(k), Self::local(v)))
    }

    /// CreateMapIterator(map, kind) (§24.1.5.1) for a Map `o`, CreateSetIterator(set, kind)
    /// (§24.2.6.1) for a Set: a Map Iterator or Set Iterator object with the realm's
    /// `%MapIteratorPrototype%` or `%SetIteratorPrototype%`. A TypeError if `o` is not a
    /// collection of `class`; panics for a weak class. The kind: `keys` alone gives the keys
    /// (`keys()`), `values` alone the values (`values()`), both `[key, value]` arrays
    /// (`entries()`); a Set's value is its key.
    pub fn new_collection_iterator(
        &mut self,
        o: impl Into<Local<'s>>,
        class: ObjectClass,
        keys: bool,
        values: bool,
    ) -> JsResult<Local<'s, JsObject>> {
        let o = self.collection(o.into(), class)?;
        Ok(self.new_iterator_of(o, class, keys, values))
    }

    /// A new Map Iterator or Set Iterator over the collection object `o` of `class`, whose class the
    /// caller checked. GC point.
    pub(crate) fn new_iterator_of(
        &mut self,
        o: u64,
        class: ObjectClass,
        keys: bool,
        values: bool,
    ) -> Local<'s, JsObject> {
        let kind = match (keys, values) {
            (true, false) => iter_kind::KEYS,
            (false, true) => iter_kind::VALUES,
            _ => iter_kind::ENTRIES,
        };
        let (it_class, proto) = match class {
            ObjectClass::Map => (ObjectClass::MapIterator, IntrinsicId::MapIteratorPrototype),
            ObjectClass::Set => (ObjectClass::SetIterator, IntrinsicId::SetIteratorPrototype),
            _ => panic!("{} has no iterator", class.name()),
        };
        let proto = self.intrinsic(proto).bits();
        let rt = self.rt();
        // The slots of [`iter_slot`], in their order.
        const { assert!(iter_slot::TABLE == 0 && iter_slot::INDEX == 1 && iter_slot::KIND == 2) }
        let slots: [u64; iter_slot::COUNT] = [table::table_of(o), int32_bits(0), int32_bits(kind)];
        // GC points: `o`, `s` and `slots` live in Rust locals (CSS). No JS runs, so the table stays
        // the one of `o`.
        let s = ready::of(rt).slot_shape(rt, proto);
        Self::local(object::new_slot_object_from(rt, s, it_class.id(), slots))
    }

    /// One step of a Map Iterator or Set Iterator `it` of `class` (`MapIterator` or
    /// `SetIterator`): %MapIteratorPrototype%.next (§24.1.5.2.1) and
    /// %SetIteratorPrototype%.next (§24.2.6.2.1), GeneratorResume of the CreateMapIterator
    /// closure. `Some(result value)`: the key, the value, or a new `[key, value]` Array
    /// (`[value, value]` for a Set); `None` once the iterator is done, for good. A TypeError
    /// if `it` is not an iterator of `class` (GeneratorValidate with the brand).
    pub fn collection_iterator_next(
        &mut self,
        it: impl Into<Local<'s>>,
        class: ObjectClass,
    ) -> JsResult<Option<Local<'s>>> {
        let receiver = it.into();
        let it = receiver.bits();
        if object::slot_class(it) != Some(class.id())
            || !matches!(class, ObjectClass::MapIterator | ObjectClass::SetIterator)
        {
            let class = match class {
                ObjectClass::MapIterator => "Map Iterator",
                _ => "Set Iterator",
            };
            return Err(self.throw_incompatible_receiver(class, receiver));
        }
        self.iterator_step(it)
    }

    /// The step of the Map Iterator or Set Iterator `it`, whose class the caller checked.
    #[inline(always)]
    pub(crate) fn iterator_step(&mut self, it: u64) -> JsResult<Option<Local<'s>>> {
        let rt = self.rt();
        // One check of the slots cell for the reads below (`object::slot_get` has it for each).
        let n = object::slot_count(it);
        assert!(n >= iter_slot::COUNT, "an iterator with {n} slots");
        let slots = object::cell(object::rd(object::cell(it), object::slot_obj::SLOTS));
        let at_slot = |i: usize| object::elems::DATA + 8 * i;
        let at = object::rd(slots, at_slot(iter_slot::TABLE));
        if at == UNDEFINED {
            return Ok(None);
        }
        // Safe code can write this slot (`Cx::set_slot`): a release check (SAFE-COLL-FORGE).
        let mut t = table::checked(at);
        let mut i = int32_of(object::rd(slots, at_slot(iter_slot::INDEX))) as usize;
        let Some((k, v)) = table::next_entry(&mut t, &mut i) else {
            object::slot_set(rt, it, iter_slot::TABLE, UNDEFINED);
            return Ok(None);
        };
        if t != at {
            object::slot_set(rt, it, iter_slot::TABLE, t);
        }
        // E1: an int32 is no cell.
        object::init(slots, at_slot(iter_slot::INDEX), int32_bits(i as i32));
        let kind = int32_of(object::rd(slots, at_slot(iter_slot::KIND)));
        Ok(Some(match kind {
            iter_kind::KEYS => Self::local(k),
            iter_kind::VALUES => Self::local(v),
            // GC point: `k` and `v` live in Rust locals.
            _ => self.entry_array(k, v),
        }))
    }

    /// The Array « `k`, `v` » of an entry: [`Cx::create_array_from_list`] of two values that are not
    /// the hole. GC point: `k` and `v` live in Rust locals.
    #[inline(always)]
    pub(crate) fn entry_array(&mut self, k: u64, v: u64) -> Local<'s> {
        Self::local(pair(self.rt(), k, v))
    }

    /// What the cursor `c` of a Set (its keys) or a Map (`pairs`: its entries) has left, as a new Array
    /// ([`Cx::array_of_entries`]).
    pub(crate) fn array_of_cursor(
        &mut self,
        c: &CollectionCursor<'s>,
        pairs: bool,
    ) -> JsResult<Option<Local<'s, JsArray>>> {
        let what = if pairs { Part::Pairs } else { Part::Keys };
        let (t, from) = (c.table.bits(), c.index);
        self.array_of_entries(what, |_| Some((t, from)))
    }

    /// What the Map or Set Iterator `it` of `class` has left, as a new Array; `it` is then done.
    /// `None` (nothing done) if it is done already.
    pub(crate) fn array_of_iterator(
        &mut self,
        it: Local<'s, JsObject>,
        class: ObjectClass,
    ) -> JsResult<Option<Local<'s, JsArray>>> {
        let it = it.bits();
        let what = match int32_of(object::slot_get(it, iter_slot::KIND)) {
            iter_kind::KEYS => Part::Keys,
            // (a Set has no value words)
            iter_kind::VALUES if class == ObjectClass::SetIterator => Part::Keys,
            iter_kind::VALUES => Part::Values,
            _ => Part::Pairs,
        };
        let a = self.array_of_entries(what, |_| place_of_iterator(it))?;
        if a.is_some() {
            object::slot_set(self.rt(), it, iter_slot::TABLE, UNDEFINED);
        }
        Ok(a)
    }

    /// A walk over what the Map or Set Iterator `it` has left, which does not move `it`, and the part of an entry
    /// that `it` gives (what a debugger shows of an iterator). `None` for another value. Not a GC point.
    pub fn collection_iterator_rest(
        &self,
        it: Local<'s, JsObject>,
    ) -> Option<(IteratorPart, Option<CollectionCursor<'s>>)> {
        let it = it.bits();
        let class = object::slot_class(it)?;
        let of = |c: ObjectClass| class == c.id();
        if !of(ObjectClass::MapIterator) && !of(ObjectClass::SetIterator) {
            return None;
        }
        let part = match int32_of(object::slot_get(it, iter_slot::KIND)) {
            iter_kind::KEYS => IteratorPart::Key,
            // (a Set has no value words)
            iter_kind::VALUES if of(ObjectClass::SetIterator) => IteratorPart::Key,
            iter_kind::VALUES => IteratorPart::Item,
            _ => IteratorPart::Entry,
        };
        let cursor = place_of_iterator(it).map(|(table, index)| CollectionCursor {
            table: Self::local(table),
            index,
        });
        Some((part, cursor))
    }

    /// How many entries the Map or Set Iterator `it` has left. Not a GC point.
    pub(crate) fn left_of_iterator(&self, it: Local<'s, JsObject>) -> usize {
        let Some((mut t, mut from)) = place_of_iterator(it.bits()) else {
            return 0;
        };
        table::settle(&mut t, &mut from);
        table::live_from(t, from)
    }

    /// The part `what` of each live entry from the place `at` (a table and an index in it) on, as a new
    /// Array.
    ///
    /// ```text
    ///  1. the count of the entries; their interrupt units, one for each and one for the end as the steps
    ///     take them, with the polls that are due (`Cx::take_units`)
    ///  2. after a poll: `at` and the count again, since nothing was read before it
    ///  3. two passes over the table with no JS between them: the elements kind, then the copy
    /// ```
    ///
    /// `None` (nothing done) if `at` has no place. `Err` if the isolate must stop. GC point; runs no JS.
    fn array_of_entries(
        &mut self,
        what: Part,
        at: impl Fn(&Cx<'s>) -> Option<(u64, usize)>,
    ) -> JsResult<Option<Local<'s, JsArray>>> {
        let place = |cx: &Cx<'s>| {
            let (mut t, mut from) = at(cx)?;
            table::settle(&mut t, &mut from);
            let n = table::live_from(t, from);
            Some((t, from, n))
        };
        let Some(mut p) = place(self) else {
            return Ok(None);
        };
        let units = p.2 as u64 + 1;
        if self.has_units(units) {
            self.cx.budget -= units as i64;
        } else {
            self.take_units(units)?;
            let Some(now) = place(self) else {
                return Ok(None);
            };
            p = now;
        }
        let (t, from, n) = p;
        // GC points below: `t` lives in a Rust local (CSS). No JS runs, so it stays as it is.
        if what == Part::Pairs {
            return Ok(Some(Self::local(self.array_of_pairs(t, from, n))));
        }
        let values = what == Part::Values;
        Ok(Some(Self::local(
            match table::whole_words(t, from, values) {
                Some(words) => {
                    // (the bits of `NUMBER_TAG`: all of them in an int32, some of them in a double, none in
                    // any other value)
                    const TAG: u64 = ep9_value::encoding::NUMBER_TAG;
                    let kind = if words.clone().fold(TAG, |all, v| all & v) == TAG {
                        elements::kind::PACKED_INT32
                    } else if words.clone().all(|v| v & TAG != 0) {
                        elements::kind::PACKED_DOUBLE
                    } else {
                        elements::kind::PACKED_ELEMENTS
                    };
                    array_of_words(self.rt(), n, kind, words)
                }
                None => {
                    let words = table::live_words(t, from, values);
                    let kind = words.clone().fold(elements::kind::PACKED_INT32, |kind, v| {
                        elements::join(kind, elements::value_kind(v))
                    });
                    array_of_words(self.rt(), n, kind, words)
                }
            },
        )))
    }

    /// The [`Cx::entry_array`] of each of the `n` live entries of the table `t` from entry `from` on, in a
    /// new Array: what CreateMapIterator and CreateSetIterator give for the kind key+value. GC point.
    fn array_of_pairs(&mut self, mut t: u64, mut from: usize, n: usize) -> u64 {
        let rt = self.rt();
        if n == 0 {
            return object::new_array(rt, 0);
        }
        // GC points: `c`, `t` and the two words of an entry live in Rust locals (CSS). Each word of a new cell is
        // undefined, so the GC can read `c` before its last element is in it.
        let at = |i: usize| object::elems::DATA + 8 * i;
        let c = rt.alloc(kinds::ELEMENTS, at(n));
        object::init(c, object::elems::CAPACITY, int32_bits(n as i32));
        for i in 0..n {
            let (k, v) = table::next_entry(&mut t, &mut from).expect("as many entries as counted");
            let p = pair(rt, k, v);
            object::wr(&rt.heap, c, at(i), p);
        }
        let s = ready::of(rt).array_shape(rt, elements::kind::PACKED_ELEMENTS);
        let a = object::alloc_from_shape(rt, kinds::ARRAY, s);
        // E2: `a` is new, and no GC point follows.
        object::init(a, object::obj::ELEMENTS, c.to_value().to_bits());
        object::init(a, object::arr::LENGTH, int32_bits(n as i32));
        a.to_value().to_bits()
    }

    /// CanBeHeldWeakly(v) (§9.13): an object, or a symbol that `Symbol.for` did not make
    /// (KeyForSymbol is undefined). A WeakMap key, a WeakSet value.
    pub fn can_be_held_weakly(&self, v: impl Into<Local<'s>>) -> bool {
        let v = v.into();
        v.is_object() || (v.is_symbol() && !symbol::is_registered(v.bits()))
    }
}

/// The table of the Map or Set Iterator `it` and its next index there; `None` if it is done. Not a GC point.
#[inline(always)]
fn place_of_iterator(it: u64) -> Option<(u64, usize)> {
    let t = object::slot_get(it, iter_slot::TABLE);
    if t == UNDEFINED {
        return None;
    }
    let from = int32_of(object::slot_get(it, iter_slot::INDEX)) as usize;
    Some((table::checked(t), from))
}

/// The new Array « `k`, `v` » of the current realm, for two values that are not the hole. GC point: both live
/// in Rust locals (CSS).
#[inline(always)]
fn pair(rt: &Runtime, k: u64, v: u64) -> u64 {
    debug_assert!(k != HOLE && v != HOLE);
    let kind = elements::join(elements::value_kind(k), elements::value_kind(v));
    array_of_words(rt, 2, kind, [k, v].into_iter())
}

/// The new Array of the `n` values `words`, whose common elements kind is `kind` (a packed one). GC point:
/// what `words` reads lives in Rust locals of the caller (CSS).
#[inline(always)]
fn array_of_words(rt: &Runtime, n: usize, kind: u8, words: impl Iterator<Item = u64>) -> u64 {
    if elements::storage(kind) == Some(elements::Storage::Doubles) {
        new_array_of_numbers(rt, kind, n as u32, words)
    } else {
        new_array_of(rt, kind, n as u32, words)
    }
}

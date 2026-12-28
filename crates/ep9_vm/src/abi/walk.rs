//! A walk over an iterable with no iterator object (WALK): `Array.from(x)`, `new Set(x)` and
//! `new Map(x)` over an Array, a TypedArray, a String, a Set, a Map, or a Set or Map Iterator.
//!
//! ```text
//!  cx.walk(x, ids)       GetIterator(x): Some(walk) if each of its steps is the realm's own
//!  cx.walk_next(&mut w)  IteratorStepValue
//!  cx.walk_close(w, e)   IteratorClose of a throw: makes the iterator object now, for its `return`
//! ```
//!
//! What GetIterator(x) reads, and what a walk needs of it ([`Cx::walk`]). Each read is of an own
//! data property, so no JS runs; the steps below give the same objects as the spec's.
//!
//! | x | its `[[Prototype]]` | `x[@@iterator]` | `next` |
//! |---|---|---|---|
//! | an Array with no own `@@iterator` | %Array.prototype% | the realm's `values` there | the realm's `next` in %ArrayIteratorPrototype% |
//! | a TypedArray in bounds with no own `@@iterator` | the prototype of its type, with no own `@@iterator`, whose `[[Prototype]]` is %TypedArray.prototype% | the realm's `values` there | the realm's `next` in %ArrayIteratorPrototype% |
//! | a String value | %String.prototype% | the realm's function there | the realm's `next` in %StringIteratorPrototype% |
//! | a Set with no own `@@iterator` | %Set.prototype% | the realm's `values` there | the realm's `next` in %SetIteratorPrototype% |
//! | a Map with no own `@@iterator` | %Map.prototype% | the realm's `entries` there | the realm's `next` in %MapIteratorPrototype% |
//! | a Set or Map Iterator with no own property | its iterator prototype, with no own `@@iterator` | the realm's function in %IteratorPrototype% (it gives x) | as above |
//!
//! The record of an iterator keeps `next`, and nothing else is read before the end of the
//! walk, so JS that changes one of these properties during the walk changes nothing of it, as in
//! the spec's steps. The walk sees what the iterator would see: an Array's `length` and elements
//! are read at each step (a hole through `[[Get]]`), a Set or a Map gives the entries added
//! during the walk and leaves out the deleted ones, and an Iterator object is stepped itself.
//! No step makes a result object `{ value, done }`: only the walk could see it.
//!
//! The functions of the current realm are known only in the first realm of an isolate
//! (`builtins::existing_function`), so a later realm takes the spec steps, and so does an isolate
//! with the human fast paths off. One interrupt budget unit per step, as
//! `Cx::iterator_step_value`.

use ep9_value::{JsResult, Throw};

use super::dense::first_room;
use super::ready::{self, At, Builtin, Name};
use super::{ArrayIterKind, CollectionCursor, Cx, JsArray, JsObject, JsString, Local, ObjectClass};
use crate::builtins::{self, BuiltinId, IntrinsicId};
use crate::frame::UNDEFINED;
use crate::key::Probe;
use crate::natives::{VM_BLOCK, vm};
use crate::ordered_table::{self, Class};
use crate::runtime::{Atom, Root, Runtime};
use crate::symbol::{self, WellKnownSymbol};
use crate::{call, conv, elements, interp, kinds, object, property, props, shape, string};

/// The builtins of Map and Set that a walk stands for (they live in the table of the builtin
/// crate): the module that owns them names them.
#[derive(Clone, Copy, Debug)]
pub struct WalkIds {
    /// `Set.prototype.values`.
    pub set_values: BuiltinId,
    /// `%SetIteratorPrototype%.next`.
    pub set_next: BuiltinId,
    /// `Map.prototype.entries`.
    pub map_entries: BuiltinId,
    /// `%MapIteratorPrototype%.next`.
    pub map_next: BuiltinId,
}

/// The builtins of Map and Set of the builtin crate, for the VM's own iteration (`[...set]`). Ids
/// are append-only; the crate that owns them checks at compile time that these are its own.
pub const COLLECTION_IDS: WalkIds = {
    const BLOCK: u8 = 13;
    WalkIds {
        set_values: BuiltinId::new(BLOCK, 30),
        set_next: BuiltinId::new(BLOCK, 31),
        map_entries: BuiltinId::new(BLOCK, 8),
        map_next: BuiltinId::new(BLOCK, 13),
    }
};

/// IterableToList(`v`) (§7.4.15, with GetIterator) of a Set, a Map, or a Set or Map Iterator as a
/// new Array, when [`Cx::walk`] stands for its iteration; `None` (nothing ran) for any other value.
/// GC point; runs no JS.
pub(crate) fn collection_to_array(cx: &mut interp::Cx, v: u64) -> JsResult<Option<u64>> {
    // Every Map and Set, and their iterators, are SLOT_OBJECTs.
    if !kinds::is_object(v) || kinds::cell_kind(v) != kinds::SLOT_OBJECT.get() {
        return Ok(None);
    }
    if ready::of(cx.rt()).in_later_realm(cx.rt()) {
        // (`walk` would find no builtin)
        return Ok(None);
    }
    let mut cx = Cx::new(cx);
    match cx.walk(Local::<JsObject>::from_bits(v), &COLLECTION_IDS) {
        Some(w) => cx.walk_to_array(w).map(|a| Some(a.bits())),
        None => Ok(None),
    }
}

/// The most entries that [`Cx::walk_reserve`] makes room for when some values can have the same
/// key: many programs make a Set to drop the duplicates of a long Array. A longer walk grows the
/// table by doubling.
const FIRST_ROOM: usize = 256;

/// What a [`Walk`] steps over.
#[derive(Debug)]
enum Source<'s> {
    /// The Array, and the next index.
    Array(Local<'s, JsObject>, u32),
    /// The TypedArray, and the next index.
    Typed(Local<'s, JsObject>, u32),
    /// The String, and the next code unit.
    Text(Local<'s, JsString>, u32),
    /// The Set or Map (true), and its cursor.
    Collection(Local<'s, JsObject>, bool, CollectionCursor<'s>),
    /// A Set Iterator or a Map Iterator.
    Iterator(Local<'s, JsObject>, ObjectClass),
}

/// A walk ([`Cx::walk`]). Stack-only (H20 R2): it holds `Local`s.
#[derive(Debug)]
pub struct Walk<'s>(Source<'s>);

impl<'s> Walk<'s> {
    /// How many values the walk gives if nothing changes: for the size of a new store. 0 when it
    /// is not known.
    fn guess(&self) -> usize {
        match &self.0 {
            Source::Array(a, _) => object::array_len(a.bits()) as usize,
            Source::Typed(a, _) => crate::typed_array::fixed_length(a.bits()).unwrap_or(0) as usize,
            Source::Text(s, _) => string::str_len(s.bits()),
            Source::Collection(o, _, _) => {
                ordered_table::live_count(ordered_table::table_of(o.bits()))
            }
            Source::Iterator(..) => 0,
        }
    }
}

/// The own data property `key` of `o` is the function `f` (`None`: not known). An accessor's
/// value is its pair cell, which is no function. Not a GC point.
#[inline(always)]
fn own_is(rt: &Runtime, o: u64, key: u64, f: Option<u64>) -> bool {
    match (props::own_get_with(rt, o, key, Probe::Bits), f) {
        (Some((v, _)), Some(f)) => v == f,
        _ => false,
    }
}

/// [`own_is`] for a well-known object `o`: `ready.rs` keeps the field of `key`.
#[inline(always)]
fn known_is(rt: &Runtime, at: At, o: u64, key: u64, f: Option<u64>) -> bool {
    f.is_some_and(|f| ready::of(rt).own(rt, at, o, key) == Some((f, false)))
}

/// `o` has the `[[Prototype]]` `proto` and no own property `key`. Not a GC point.
#[inline(always)]
fn inherits(rt: &Runtime, o: u64, proto: u64, key: u64) -> bool {
    let s = shape::shape_of(o);
    shape::proto(s) == proto
        && ((!shape::is_dictionary(s) && shape::count(s) == 0)
            || props::own_get_with(rt, o, key, Probe::Bits).is_none())
}

impl<'s> Cx<'s> {
    /// GetIterator(`x`, sync) (§7.4.4) as a [`Walk`], if it is one of the 6 rows of the module
    /// docs; `None` (nothing ran) for any other iterable: the caller takes the spec steps. Not
    /// a GC point.
    pub fn walk(&self, x: impl Into<Local<'s>>, ids: &WalkIds) -> Option<Walk<'s>> {
        let (rt, x) = (self.rt(), x.into());
        if !call::human_fast_paths(rt) {
            return None;
        }
        if let Some(s) = x.as_string() {
            return Self::text_is_plain(rt).then_some(Walk(Source::Text(s, 0)));
        }
        let o = x.as_object()?;
        let b = o.bits();
        let ready = ready::of(rt);
        // Atoms and symbols compare by bits (`key::probe`).
        let (key, next) = (
            symbol::well_known(rt, WellKnownSymbol::Iterator),
            rt.atom(Atom::Next),
        );
        let vm = |i: u16| BuiltinId::new(VM_BLOCK, i);
        if kinds::is_array(b) {
            let ok = Self::array_is_plain(rt, b);
            return ok.then_some(Walk(Source::Array(o, 0)));
        }
        if kinds::is_view(b) {
            // `values` throws for a view that is out of bounds; an index past a u32 has no walk.
            let fits = crate::typed_array::length(rt, b).is_some_and(|n| n < u64::from(u32::MAX));
            let own = object::proto_of(b);
            let base = builtins::intrinsic(rt, IntrinsicId::TypedArrayPrototype);
            let values = builtins::intrinsic(rt, IntrinsicId::TypedArrayPrototypeValues);
            let ok = fits
                && kinds::is_object(own)
                && inherits(rt, b, own, key)
                && !crate::proxy::is_proxy(own)
                && object::proto_of(own) == base
                && props::own_get_with(rt, own, key, Probe::Bits).is_none()
                && known_is(rt, At::TypedIterator, base, key, Some(values))
                && known_is(
                    rt,
                    At::ArrayNext,
                    rt.root(Root::ArrayIteratorPrototype),
                    next,
                    ready.builtin(rt, Builtin::ArrayNext, vm(vm::ITERATOR_NEXT)),
                );
            return ok.then_some(Walk(Source::Typed(o, 0)));
        }
        let class = ObjectClass::from_id(object::slot_class(b)?)?;
        let known = |id| builtins::intrinsic(rt, id);
        let step = |map: bool| {
            let (at, proto, f) = if map {
                (
                    At::MapNext,
                    known(IntrinsicId::MapIteratorPrototype),
                    ready.builtin(rt, Builtin::MapNext, ids.map_next),
                )
            } else {
                (
                    At::SetNext,
                    known(IntrinsicId::SetIteratorPrototype),
                    ready.builtin(rt, Builtin::SetNext, ids.set_next),
                )
            };
            known_is(rt, at, proto, next, f).then_some(proto)
        };
        match class {
            ObjectClass::Set | ObjectClass::Map => {
                let map = class == ObjectClass::Map;
                let (at, proto, f) = if map {
                    (
                        At::MapIterator,
                        known(IntrinsicId::MapPrototype),
                        ready.builtin(rt, Builtin::MapEntries, ids.map_entries),
                    )
                } else {
                    (
                        At::SetIterator,
                        known(IntrinsicId::SetPrototype),
                        ready.builtin(rt, Builtin::SetValues, ids.set_values),
                    )
                };
                if !inherits(rt, b, proto, key) || !known_is(rt, at, proto, key, f) {
                    return None;
                }
                step(map)?;
                Some(Walk(Source::Collection(o, map, Self::cursor_of(b, !map))))
            }
            ObjectClass::SetIterator | ObjectClass::MapIterator => {
                let proto = step(class == ObjectClass::MapIterator)?;
                let s = shape::shape_of(b);
                let top = known(IntrinsicId::IteratorPrototype);
                let ok = shape::proto(s) == proto
                    && !shape::is_dictionary(s)
                    && shape::count(s) == 0
                    && inherits(rt, proto, top, key)
                    && known_is(
                        rt,
                        At::IteratorIterator,
                        top,
                        key,
                        ready.builtin(rt, Builtin::IteratorIterator, vm(vm::ITERATOR_ITERATOR)),
                    );
                ok.then_some(Walk(Source::Iterator(o, class)))
            }
            _ => None,
        }
    }

    /// The row of an Array of the module docs, for the Array `a`.
    #[inline(always)]
    fn array_is_plain(rt: &Runtime, a: u64) -> bool {
        let ready = ready::of(rt);
        let vm = |i: u16| BuiltinId::new(VM_BLOCK, i);
        let proto = rt.root(Root::ArrayPrototype);
        let key = symbol::well_known(rt, WellKnownSymbol::Iterator);
        inherits(rt, a, proto, key)
            && known_is(
                rt,
                At::ArrayIterator,
                proto,
                key,
                ready.builtin(rt, Builtin::ArrayValues, vm(vm::ARRAY_VALUES)),
            )
            && known_is(
                rt,
                At::ArrayNext,
                rt.root(Root::ArrayIteratorPrototype),
                rt.atom(Atom::Next),
                ready.builtin(rt, Builtin::ArrayNext, vm(vm::ITERATOR_NEXT)),
            )
    }

    /// True if `v` is an Array that [`Cx::walk`] takes. Not a GC point.
    pub fn iterates_as_made(&self, v: impl Into<Local<'s>>) -> bool {
        let (rt, v) = (self.rt(), v.into().bits());
        call::human_fast_paths(rt) && kinds::is_array(v) && Self::array_is_plain(rt, v)
    }

    /// GetIterator of a String value gives the realm's own iterator (the module docs).
    fn text_is_plain(rt: &Runtime) -> bool {
        let ready = ready::of(rt);
        let vm = |i: u16| BuiltinId::new(VM_BLOCK, i);
        known_is(
            rt,
            At::StringIterator,
            builtins::intrinsic(rt, IntrinsicId::StringPrototype),
            symbol::well_known(rt, WellKnownSymbol::Iterator),
            ready.builtin(rt, Builtin::StringIterator, vm(vm::STRING_ITERATOR)),
        ) && known_is(
            rt,
            At::StringNext,
            builtins::intrinsic(rt, IntrinsicId::StringIteratorPrototype),
            rt.atom(Atom::Next),
            ready.builtin(rt, Builtin::StringNext, vm(vm::STRING_ITERATOR_NEXT)),
        )
    }

    /// IteratorStepValue (§7.4.10) of the walk `w`: the next value, or `None` at the end. `Err`
    /// if a getter of an Array's hole throws, or the isolate must stop: the caller must not close
    /// the walk then. GC point; runs JS only for a hole.
    pub fn walk_next(&mut self, w: &mut Walk<'s>) -> JsResult<Option<Local<'s>>> {
        self.walk_poll()?;
        match &mut w.0 {
            Source::Array(a, at) => {
                // %ArrayIteratorPrototype%.next: the length, then the element, at each step.
                let (o, i) = (a.bits(), *at);
                if i >= object::array_len(o) {
                    return Ok(None);
                }
                *at += 1;
                let v = match object::array_get(o, i) {
                    Some(v) => v,
                    None => property::get_keyed(self.cx, o, conv::num(f64::from(i)))?,
                };
                Ok(Some(Self::local(v)))
            }
            Source::Typed(a, at) => {
                // The length again at each step: JS of the caller can detach or resize the buffer.
                let Some(len) = crate::typed_array::length(self.cx.rt(), a.bits()) else {
                    return Err(self.throw_type_error(
                        "Cannot perform this operation on a detached or out-of-bounds TypedArray",
                    ));
                };
                if u64::from(*at) >= len {
                    return Ok(None);
                }
                *at += 1;
                Ok(Some(self.typed_element(*a, u64::from(*at) - 1)))
            }
            Source::Text(s, at) => {
                let step = crate::natives::code_point_string(self.cx, s.bits(), *at as usize);
                Ok(step.map(|(c, n)| {
                    *at += n as u32;
                    Self::local(c)
                }))
            }
            Source::Collection(_, map, cursor) => {
                let Some((k, v)) = self.collection_next(cursor) else {
                    return Ok(None);
                };
                if !*map {
                    return Ok(Some(k));
                }
                // CreateMapIterator with key+value: a new Array [key, value].
                Ok(Some(self.entry_array(k.bits(), v.bits())))
            }
            Source::Iterator(it, class) => self.collection_iterator_next(*it, *class),
        }
    }

    /// The steps of the walk `w` over an Array, each with an insert of its value into the Set `o`, whose adder is
    /// its own ([`Cx::has_builtin_adder`]), as long as no step runs JS or throws and no poll is due. Nothing for
    /// another walk. The caller goes on from there with [`Cx::walk_next`]: a hole that a prototype may fill, a full
    /// table, the next poll, the end. One interrupt unit per value. GC point.
    pub fn walk_into_set(&mut self, w: &mut Walk<'s>, o: impl Into<Local<'s, JsObject>>) {
        let Source::Array(a, at) = &mut w.0 else {
            return;
        };
        let (rt, a, o) = (self.cx.rt(), a.bits(), o.into().bits());
        while self.cx.budget > 1 && *at < object::array_len(a) {
            let v = match object::array_get(a, *at) {
                Some(v) => v,
                None if elements::kind_of(a) < elements::kind::DICTIONARY
                    && !shape::proto_index_keys(rt) =>
                {
                    UNDEFINED
                }
                None => return,
            };
            // GC point in the second form: `a`, `o` and `v` live in Rust locals (CSS).
            if !ordered_table::put_in_place(rt, o, Class::SET, v, UNDEFINED)
                && ordered_table::put(rt, o, Class::SET, v, UNDEFINED).is_none_or(|r| r.is_err())
            {
                return;
            }
            *at += 1;
            self.cx.budget -= 1;
        }
    }

    /// The next (key, value) of a walk over a Map, with no Array made for the pair; `None` at
    /// the end, and `None` for `w` of another source ([`Cx::walk_is_map`]).
    pub fn walk_next_entry(
        &mut self,
        w: &mut Walk<'s>,
    ) -> JsResult<Option<(Local<'s>, Local<'s>)>> {
        self.walk_poll()?;
        Ok(match &mut w.0 {
            Source::Collection(_, true, cursor) => self.collection_next(cursor),
            _ => None,
        })
    }

    /// How many values the new walk `w` gives if no JS runs. Not a GC point.
    pub fn walk_count(&self, w: &Walk<'s>) -> u64 {
        (match &w.0 {
            Source::Iterator(it, _) => self.left_of_iterator(*it),
            _ => w.guess(),
        }) as u64
    }

    /// True if `w` walks over a Map.
    pub fn walk_is_map(&self, w: &Walk<'s>) -> bool {
        matches!(w.0, Source::Collection(_, true, _))
    }

    /// IteratorClose(iteratorRecord, ThrowCompletion) (§7.4.11) for the walk `w`: the throw
    /// `throw`, whose exception is pending, wins over anything that `return` does. The iterator
    /// object that the spec steps made at the start is made here, at the place that the walk
    /// reached: its `return` method can see it (a program can add one to an iterator
    /// prototype). While the isolate terminates, `return` does not run. GC point; may run JS.
    #[cold]
    #[inline(never)]
    pub fn walk_close<T>(&mut self, w: Walk<'s>, throw: Throw) -> JsResult<T> {
        let rt = self.rt();
        if rt.terminating.get() {
            return Err(throw);
        }
        // The pending exception waits in a Rust local (a root by the stack scan).
        let saved = rt.take_pending();
        // An error of these steps (`return` throws, or is no function) goes away.
        if self.walk_return(w).is_err() {
            rt.take_pending();
        }
        rt.throw_value(saved);
        Err(throw)
    }

    /// GetMethod(iterator, "return"), then its call, for the iterator object of the walk `w`.
    fn walk_return(&mut self, w: Walk<'s>) -> JsResult<()> {
        let iterator = match w.0 {
            Source::Array(a, at) => {
                let it = self.create_array_iterator(a, ArrayIterKind::Values);
                object::set_iterator_state(self.rt(), it.bits(), a.bits(), at);
                it
            }
            Source::Typed(a, at) => {
                let it = self.create_array_iterator(a, ArrayIterKind::Values);
                object::set_iterator_state(self.rt(), it.bits(), a.bits(), at);
                it
            }
            Source::Text(s, at) => {
                let it = crate::natives::new_string_iterator(self.rt(), s.bits());
                object::set_iterator_state(self.rt(), it, s.bits(), at);
                Self::local(it)
            }
            Source::Collection(o, map, cursor) => self.iterator_at(o, map, cursor),
            Source::Iterator(it, _) => it,
        };
        let key = self.atom(Atom::Return);
        let method = self.get(iterator, key)?;
        if method.is_callable() {
            self.call(method, iterator, &[])?;
        }
        Ok(())
    }

    /// One interrupt budget unit, with its poll (`Cx::iterator_step_value`).
    #[inline(always)]
    fn walk_poll(&mut self) -> JsResult<()> {
        self.cx.budget -= 1;
        if self.cx.budget <= 0 && interp::slow::interrupt(self.cx, core::ptr::null_mut()) == 0 {
            return Err(Throw);
        }
        Ok(())
    }

    /// The values that are left of the walk `w`, as a new Array (the steps 5.d-5.e of Array.from
    /// §23.1.2.1 with no mapper and %Array% as the constructor). GC point.
    pub fn walk_to_array(&mut self, mut w: Walk<'s>) -> JsResult<Local<'s, JsArray>> {
        let copied = match &w.0 {
            Source::Collection(_, pairs, cursor) => self.array_of_cursor(cursor, *pairs)?,
            Source::Iterator(it, class) => self.array_of_iterator(*it, *class)?,
            Source::Typed(a, 0) => self.typed_to_array(*a),
            Source::Array(a, 0) => {
                let (a, n) = (*a, u64::from(object::array_len(a.bits())));
                self.dense_rebuild(a, n, core::iter::empty(), (0, 0), false)?
            }
            // (with no surrogate each code point is one code unit)
            Source::Text(s, 0) if string::str_len(s.bits()) <= 1 << 16 => {
                let (s, n) = (*s, string::str_len(s.bits()));
                let flat = string::flatten(self.cx, s.bits());
                if string::steps::has_surrogate(string::view(self.cx, flat)) {
                    None
                } else {
                    self.single_units(s, n)
                }
            }
            _ => None,
        };
        if let Some(a) = copied {
            return Ok(a);
        }
        // GC points below: `a`, `w` and each value live in Rust locals (CSS). JS (a getter at a
        // hole) cannot reach `a`.
        let a = object::new_array(self.rt(), 0);
        let room = w.guess().min(1 << 16) as u32;
        let mut n = 0u32;
        if let Source::Array(src, at) = &mut w.0 {
            let (o, len) = (src.bits(), object::array_len(src.bits()));
            n = super::copy_elements(self.cx, a, 0, (o, 0), u64::from(len), 0)? as u32;
            *at = n;
        }
        while let Some(v) = self.walk_next(&mut w)? {
            // A walk gives at most 2^32 - 1 values: an Array has no more elements, and a table
            // no more than 2^24 entries.
            if n == 0 && room > 1 {
                first_room(self.rt(), a, v.bits(), room);
            }
            object::array_set(self.rt(), a, n, v.bits());
            n += 1;
        }
        Ok(Self::local(a))
    }

    /// True if IsConcatSpreadable(`o`) (§23.1.3.2.1) is true with no JS run: `o` is an Array with
    /// the current realm's %Array.prototype%, and neither it nor its prototypes have a property
    /// `Symbol.isConcatSpreadable`. False with the human fast paths off. Not a GC point.
    pub fn is_plain_spreadable(&self, o: impl Into<Local<'s, JsObject>>) -> bool {
        let (rt, o) = (self.rt(), o.into().bits());
        if !kinds::is_array(o) || !call::human_fast_paths(rt) {
            return false;
        }
        let proto = rt.root(Root::ArrayPrototype);
        let key = symbol::well_known(rt, WellKnownSymbol::IsConcatSpreadable);
        inherits(rt, o, proto, key) && ready::no_spreadable_above(rt, proto, key)
    }

    /// Starts the elements loop of a `toLocaleString` on `o`: false if a `join` or `toLocaleString`
    /// of this realm runs on `o` already, further out on the stack (`natives::join`): the result
    /// is then the empty string. After true, the caller calls [`Cx::close_join`] at the end of
    /// its loop, also when a step throws, and holds `o` up to then. Not a GC point.
    pub fn open_join(&mut self, o: impl Into<Local<'s, JsObject>>) -> bool {
        let (rt, o) = (self.rt(), o.into().bits());
        let ready = ready::of(rt);
        let free = !ready.join_is_open(rt, o);
        if free {
            ready.open_join(rt, o);
        }
        free
    }

    /// The end of the loop that the last [`Cx::open_join`] with the answer true started.
    pub fn close_join(&mut self) {
        ready::of(self.rt()).close_join();
    }

    /// An index in `from..=len`: `Get(o, i)` of each `i` before it, from `from` on, gives undefined and
    /// runs no JS. It is the next index with an element, its own or one of its prototype chain, or
    /// `len`, or where the search ended. `None`: not known. `empty` is the run of the caller, the
    /// indices in a row with no element, also those that it left out: it bounds what the search reads.
    /// In both cases the caller goes on index by index, and asks again when the run is twice as long.
    /// It takes one interrupt budget unit for each index that it leaves out
    /// ([`Cx::poll_interrupts`]), after the search, which does not poll. Not a GC point.
    pub fn next_element(
        &self,
        o: impl Into<Local<'s, JsObject>>,
        from: u32,
        len: u32,
        empty: u32,
    ) -> Option<u32> {
        crate::natives::next_element(self.rt(), o.into().bits(), from, len, empty)
    }

    /// [`Cx::next_element`] the other way: an index in `0..=to`, where `HasProperty(o, i)` of each `i` from it
    /// up to `to` (not included) is false and runs no JS. The same rules. Not a GC point.
    pub fn previous_element(
        &self,
        o: impl Into<Local<'s, JsObject>>,
        to: u32,
        empty: u32,
    ) -> Option<u32> {
        crate::natives::previous_element(self.rt(), o.into().bits(), to, empty)
    }

    /// True if `v` is an Array where `Get` of each index runs no JS: no element of its own is an accessor, and no
    /// prototype has an index key. Then [`Cx::quiet_element`] gives what that `Get` gives, until JS runs. Reads each
    /// entry of a sparse Array. Not a GC point.
    pub fn is_quiet_array(&self, v: impl Into<Local<'s>>) -> bool {
        let (rt, v) = (self.rt(), v.into().bits());
        call::human_fast_paths(rt)
            && kinds::is_array(v)
            && !shape::proto_index_keys(rt)
            && elements::dict_of(v).is_none_or(|d| {
                elements::dict_entries(d)
                    .iter()
                    .all(|&(_, attrs)| attrs & object::attr::ACCESSOR == 0)
            })
    }

    /// `Get(a, i)` for an Array that [`Cx::is_quiet_array`]: its element, or undefined. Panics if `a` is not an Array.
    /// Not a GC point.
    #[inline]
    pub fn quiet_element(&self, a: impl Into<Local<'s, JsObject>>, i: u64) -> Local<'s> {
        let a = a.into().bits();
        assert!(kinds::is_array(a), "an Array");
        let own = u32::try_from(i)
            .ok()
            .and_then(|i| match elements::dict_of(a) {
                Some(d) => elements::dict_get(d, i).map(|(v, _)| v),
                None => object::array_get(a, i),
            });
        Self::local(own.unwrap_or(UNDEFINED))
    }

    /// How many values `w` gives if nothing changes; 0 when it is not known.
    pub fn walk_guess(&self, w: &Walk<'s>) -> u64 {
        w.guess() as u64
    }

    /// True if `v` is the intrinsic `id` of the current realm. Makes nothing (an intrinsic of a
    /// lazy group that is not installed is no Value yet). Not a GC point.
    #[inline]
    pub fn is_intrinsic(&self, v: impl Into<Local<'s>>, id: IntrinsicId) -> bool {
        let v = v.into().bits();
        kinds::is_object(v) && builtins::intrinsic(self.rt(), id) == v
    }

    /// Room for the values of `w` in the new, empty collection `o` (`ordered_table::reserve`):
    /// for each one if their keys are distinct (a Set into a Set, a Map into a Map), else for at
    /// most 256 (`FIRST_ROOM`). The caller calls [`Cx::walk_fit`] at the end of the walk. GC point.
    pub fn walk_reserve(&mut self, o: impl Into<Local<'s, JsObject>>, w: &Walk<'s>) {
        let o = o.into().bits();
        let distinct = matches!(&w.0, Source::Collection(from, ..)
            if object::slot_class(from.bits()) == object::slot_class(o));
        let room = if distinct {
            w.guess()
        } else {
            w.guess().min(FIRST_ROOM)
        };
        ordered_table::reserve(self.rt(), o, room);
    }

    /// The end of a walk into the collection `o`: takes back the room of [`Cx::walk_reserve`]
    /// that no entry uses, so `o` keeps the table that one insert after the other would have
    /// made. GC point.
    pub fn walk_fit(&mut self, o: impl Into<Local<'s, JsObject>>) {
        ordered_table::fit(self.rt(), o.into().bits());
    }

    /// True if the adder of the new collection `o` of `class` (`Get(o, "add")` for a Set,
    /// `Get(o, "set")` for a Map) is the builtin `id`, the `add` or `set` of
    /// that class: `o` inherits it from the prototype of the class in the current realm, as a
    /// data property, so the Get runs no JS. A call of it on `o` is then
    /// [`Cx::collection_set`]. False with the human fast paths off. GC point (the name).
    pub fn has_builtin_adder(
        &mut self,
        o: impl Into<Local<'s, JsObject>>,
        class: ObjectClass,
        id: BuiltinId,
    ) -> bool {
        let (rt, o) = (self.rt(), o.into().bits());
        let (proto, name, b) = match class {
            ObjectClass::Set => (IntrinsicId::SetPrototype, Name::Add, Builtin::SetAdd),
            ObjectClass::Map => (IntrinsicId::MapPrototype, Name::Set, Builtin::MapSet),
            _ => return false,
        };
        let ready = ready::of(rt);
        // GC point: `o` lives in a Rust local (CSS).
        let key = ready.name(rt, name);
        let p = builtins::intrinsic(rt, proto);
        call::human_fast_paths(rt)
            && p != UNDEFINED
            && inherits(rt, o, p, key)
            && own_is(rt, p, key, ready.builtin(rt, b, id))
    }

    /// GetPrototypeFromConstructor(`nt`) (§10.1.14) when it runs no JS and always gives this object: the
    /// `prototype` of a builtin constructor or a class, which no step can change. `None`: the caller does the
    /// steps. Not a GC point.
    #[inline]
    pub fn constant_prototype(&self, nt: Local<'s, JsObject>) -> Option<Local<'s, JsObject>> {
        ready::of(self.rt())
            .prototype_of(self.rt(), nt.bits())
            .map(Self::local)
    }

    /// GetPrototypeFromConstructor(`nt`, `default`) (§10.1.14) when `nt` is the constructor
    /// `ctor` of the current realm, whose `prototype` is a constant ({w: false, e: false, c:
    /// false}): the intrinsic `default`. Any other `nt` takes the steps
    /// ([`Cx::get_prototype_from_constructor`]).
    #[inline]
    pub fn prototype_of_new(
        &mut self,
        nt: Local<'s, JsObject>,
        ctor: IntrinsicId,
        default: IntrinsicId,
    ) -> JsResult<Local<'s, JsObject>> {
        let rt = self.rt();
        let p = builtins::intrinsic(rt, default);
        if builtins::intrinsic(rt, ctor) == nt.bits() && kinds::is_object(p) {
            return Ok(Self::local(p));
        }
        self.get_prototype_from_constructor(nt, default)
    }
}

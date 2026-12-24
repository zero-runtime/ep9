//! The lookup cache: where a name that is looked up by its text was found (`interp/slow/lookup.rs`,
//! route NAME-LOOKUP-CACHE).
//!
//! Code of a direct eval cannot know the scopes around it when it is compiled, so each free name
//! in it (`Object`, a variable of the caller) is a `LdaLookupSlot` that walks every context out to
//! the global environment and compares the name with every slot. A big library in an eval has
//! hundreds of slots on that way. This table keeps the answer of a walk:
//!
//! ```text
//! key     (scope record of the context where the walk starts, name atom)
//! answer  Slot      n contexts out, slot i, its mode     (a declarative binding)
//!         Global    no context binds the name            (then the place of the global, below)
//!         Implicit  no context binds the implicit name   (`this` of global code and the like)
//!         + ext     bit k: context k on the way can hold a `.eval_ext` object
//! hit     go n contexts out; at each ext bit, the name must not be a var of a sloppy eval there
//! ```
//!
//! Why the key gives one chain. A context's scope record (`unit::ContextScope`) is one scope of one
//! loaded unit, and the scopes around it are fixed by the code: static code reads an outer variable
//! by (depth, slot) alone, so every context of one scope has the same scopes, with the same slots,
//! around it. (Only a unit that no compiler made can break this. Then a hit is still safe: it looks
//! at each cell before it reads it, and takes a slot only from a context of the kept scope.) The one
//! place where a chain leaves its code is function 0 of direct eval code, and
//! each direct eval loads a unit of its own (`eval_cache.rs`), whose function 0 runs once, in one
//! context. So all that can change the answer of a walk is what scopes do not say:
//!
//! | Event | What keeps a hit right |
//! |---|---|
//! | a `with` scope on the way | the walk is not kept (its object can get or lose the name at any time, and the test runs JS) |
//! | a sloppy direct eval adds a var to a function on the way, or `delete` takes it away | the ext bit: the hit looks into the `.eval_ext` object that is there now |
//! | the name is a var of a sloppy eval | not kept |
//! | a module cell binds the name | not kept |
//! | a private name `#x` | not kept (`resolve_private`) |
//! | a binding in its TDZ | the hit reads the slot, and the hole is a miss (the walk throws) |
//! | a script adds a global `let`, `const` or `class` | `Global` says only that no context binds the name. The place below holds the ShapeId of the lexical record, which the new binding changes |
//! | a global property is added, deleted, or turned into an accessor | the ShapeId of the global object changes, or it has a dictionary shape, which has no place |
//! | another realm is current | the 2 records are the ones of the current realm, and the ShapeIds say where the name is in them |
//! | a generator or an async function goes on | its context is the start of the walk, as in every frame |
//! | a GC frees an atom, a shape or (one day) a unit, and a new one takes the address | every collection empties the table |
//!
//! The place of a global. For `Global`, the entry also keeps where the last read found the value,
//! as the global inline caches do (`ic::global_case`): the ShapeIds of the global object and of the
//! lexical record, and the field. A read whose 2 ShapeIds are equal is a load; the hole (a TDZ, or
//! a namespace that is not made yet) is a miss. An accessor, an inherited or a missing name has no
//! place, and a global object in dictionary mode has none for any name: `lookup.rs` reads them the
//! long way. The entry keeps that too, so a read does not search for a place again until one of the
//! 2 ShapeIds changes.
//!
//! One probe. Each lookup by name asks the table once ([`LookupCache::find`]), and every later step
//! gets the entry, or "none", from the caller. So a name that is never kept (each name in a `with`
//! body) costs one probe more than its walk.
//!
//! Rules: the table is Rust memory, made at the first entry (a program with no such lookup pays
//! nothing). It holds no live Value: the words are compared, never followed. A probe and an insert
//! are no GC point. Debug builds compare each hit with a new walk (`lookup.rs` `check_hit`).

use core::cell::{Cell, OnceCell};
use std::rc::Rc;

use ep9_bytecode::VariableMode;
use ep9_heap::Heap;

use crate::external_ref::ExternalRef;
use crate::frame::{HOLE, UNDEFINED, int32_of};
use crate::ic::{self, Handler, smi};
use crate::kinds::{self, is_cell_bits};
use crate::object::{cell, ctxf, is_context, obj, rd};
use crate::runtime::{Root, Runtime};
use crate::shape;
use crate::unit::ContextScope;

#[cfg(test)]
thread_local! {
    /// Tests: the walks of `lookup.rs` `resolve` on this thread (a hit makes none).
    pub(crate) static WALKS: Cell<u32> = const { Cell::new(0) };
    /// Tests: the probes of the table ([`LookupCache::find`]).
    pub(crate) static PROBES: Cell<u32> = const { Cell::new(0) };
    /// Tests: the searches of [`Entry::find_global`] for the place of a global.
    pub(crate) static SEARCHES: Cell<u32> = const { Cell::new(0) };
}

/// The number of entries (a power of two): 64 bytes each, 64 KiB.
pub(crate) const ENTRIES: usize = 1024;

/// The most contexts of a walk that is kept: one ext bit for each.
pub(crate) const MAX_HOPS: u32 = 64;

/// The start key of code with no context around it (global code). A scope word is an address with
/// an offset (`external_ref.rs`), so it is never 1.
const NO_CONTEXT: u64 = 1;

/// What a walk found, without the contexts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    /// Slot `index` of the last context of the way.
    Slot { index: u32, mode: VariableMode },
    /// The global environment (no context binds the name).
    Global,
    /// An implicit name that no context binds.
    Implicit,
}

/// Where the value of a global is (the field `place`). Not searched for yet.
const UNKNOWN: u8 = 0;
/// Searched for: under the 2 ShapeIds of the entry, the name has no place.
const NO_PLACE: u8 = 1;
const GLOBAL_OBJECT: u8 = 2;
const LEXICAL: u8 = 3;

/// One entry. Empty: `name` is 0, which no atom has.
#[repr(C, align(16))]
pub(crate) struct Entry {
    name: Cell<u64>,
    start: Cell<u64>,
    /// Bit k: context k of the way has a slot for a `.eval_ext` object.
    pub ext: Cell<u64>,
    /// For a slot: the scope record of the context that has it (the hit looks for this one there).
    end: Cell<u64>,
    /// The contexts to go out from the start: to the one with the slot, or past the last ext bit.
    pub hops: Cell<u32>,
    pub what: Cell<Place>,
    /// For a slot: a store outside the TDZ writes the slot and does nothing else (no `const`, no own
    /// name of a function expression, no implicit name).
    pub plain_store: Cell<bool>,
    place: Cell<u8>,
    /// The ShapeIds of the global object and the lexical record, and the field (a smi handler of
    /// a plain field, `ic::smi`).
    global: Cell<u32>,
    lexical: Cell<u32>,
    location: Cell<i32>,
}

const _: () = assert!(size_of::<Entry>() == 64);

#[derive(Default)]
struct Table {
    /// Made at the first insert.
    entries: OnceCell<Box<[Entry; ENTRIES]>>,
    /// True if an entry was inserted since the last flush.
    used: Cell<bool>,
}

/// The isolate's lookup cache (`Runtime::lookup_cache`). The heap's weak source shares the table.
pub(crate) struct LookupCache(Rc<Table>);

impl LookupCache {
    /// The empty cache of a new isolate; registers the flush with `heap` (a weak source, which runs
    /// in every collection). Not a GC point.
    pub(crate) fn new(heap: &Heap) -> LookupCache {
        let table = Rc::new(Table::default());
        let t = Rc::clone(&table);
        heap.add_weak_source(move |_| {
            if t.used.replace(false)
                && let Some(entries) = t.entries.get()
            {
                entries.iter().for_each(|e| e.name.set(0));
            }
        });
        LookupCache(table)
    }

    /// The entry of the walk for `name` from the context `start` of a frame. The caller goes the way
    /// of the entry (`lookup.rs` `go_out`) before it trusts the answer.
    #[inline(always)]
    pub(crate) fn find(&self, start: u64, name: u64) -> Option<&Entry> {
        #[cfg(test)]
        PROBES.with(|n| n.set(n.get() + 1));
        // First: most programs have no table.
        let entries = self.0.entries.get()?;
        let key = start_key(start)?;
        let e = &entries[index(key, name)];
        (e.name.get() == name && e.start.get() == key).then_some(e)
    }

    /// Keeps the answer of the walk for the atom `name` from `start` that ended at `end` (for a
    /// slot: the context that has it): `hops`, `ext` and `what` as the fields of [`Entry`]. Gives the
    /// new entry, or `None` if this start has no key. Not a GC point.
    pub(crate) fn insert(
        &self,
        (start, end): (u64, u64),
        name: u64,
        hops: u32,
        ext: u64,
        what: Place,
    ) -> Option<&Entry> {
        let key = start_key(start)?;
        debug_assert!(kinds::is_string(name) && crate::string::is_atom(name));
        let e = &self.0.entries.get_or_init(new_entries)[index(key, name)];
        e.name.set(name);
        e.start.set(key);
        e.ext.set(ext);
        e.end.set(scope_word(end).unwrap_or(0));
        e.hops.set(hops);
        e.what.set(what);
        e.plain_store.set(false);
        e.place.set(UNKNOWN);
        self.0.used.set(true);
        Some(e)
    }

    /// The number of entries in use (tests).
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        let all = self.0.entries.get();
        all.map_or(0, |t| t.iter().filter(|e| e.name.get() != 0).count())
    }
}

fn new_entries() -> Box<[Entry; ENTRIES]> {
    let all: Box<[Entry]> = (0..ENTRIES)
        .map(|_| Entry {
            name: Cell::new(0),
            start: Cell::new(0),
            ext: Cell::new(0),
            end: Cell::new(0),
            hops: Cell::new(0),
            what: Cell::new(Place::Global),
            plain_store: Cell::new(false),
            place: Cell::new(UNKNOWN),
            global: Cell::new(0),
            lexical: Cell::new(0),
            location: Cell::new(0),
        })
        .collect();
    let Ok(all) = all.try_into() else {
        unreachable!("ENTRIES entries")
    };
    all
}

/// The key half of the context `start` of a frame: the word of its scope record, or
/// [`NO_CONTEXT`]. `None` for a MODULE record (its cells are looked up each time).
#[inline(always)]
fn start_key(start: u64) -> Option<u64> {
    scope_word(start).or((start == UNDEFINED).then_some(NO_CONTEXT))
}

/// The word of the scope record of `c`, if it is a context.
#[inline(always)]
fn scope_word(c: u64) -> Option<u64> {
    is_context(c)
        .then(|| ExternalRef::<ContextScope>::from_word(rd(cell(c), ctxf::SCOPE)).to_word())
}

/// The entry index of (`key`, `name`): scope records are 16 bytes each, names are cells.
#[inline(always)]
fn index(key: u64, name: u64) -> usize {
    let h = (key >> 4) ^ name.wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(29);
    h as usize & (ENTRIES - 1)
}

impl Entry {
    /// `c` is a context of the scope that has the slot of this `Slot` entry.
    #[inline(always)]
    pub(crate) fn ends_at(&self, c: u64) -> bool {
        scope_word(c) == Some(self.end.get())
    }

    /// The value of the global `name` of a `Global` entry, if the entry has its place and the 2
    /// records still have the shapes that the place was found under. Not a GC point.
    #[inline(always)]
    pub(crate) fn global_value(&self, rt: &Runtime) -> Option<u64> {
        let place = self.place.get();
        let lexical = rt.root(Root::Lexical);
        if place <= NO_PLACE || shape::shape_of(lexical) as u32 != self.lexical.get() {
            return None;
        }
        let holder = if place == LEXICAL {
            lexical
        } else {
            let global = rt.global();
            if shape::shape_of(global) as u32 != self.global.get() {
                return None;
            }
            global
        };
        let location = self.location.get();
        let fields = if location & smi::KIND_MASK == smi::FIELD_IN_OBJECT {
            holder
        } else {
            rd(cell(holder), obj::SLOTS)
        };
        if !is_cell_bits(fields) {
            return None;
        }
        let v = rd(cell(fields), (location >> smi::SHIFT) as usize);
        (v != HOLE).then_some(v)
    }

    /// Finds the place of the global `name` of this `Global` entry, keeps it, and gives the value.
    /// `None`: no own data property, or the hole (the caller reads the long way). That a name has no
    /// place is kept too: it holds as long as both records keep their shapes. The hole is not a fact
    /// of a shape, so it keeps the place. Not a GC point.
    pub(crate) fn find_global(&self, rt: &Runtime, name: u64) -> Option<u64> {
        let global = shape::shape_of(rt.global()) as u32;
        let lexical = shape::shape_of(rt.root(Root::Lexical)) as u32;
        if self.place.get() == NO_PLACE
            && self.global.get() == global
            && self.lexical.get() == lexical
        {
            return None;
        }
        #[cfg(test)]
        SEARCHES.with(|n| n.set(n.get() + 1));
        let case = ic::global_case(rt, name, false);
        let (place, location) = match case.as_ref().map(|c| c.handler) {
            Some(Handler::Global { location, .. }) => (GLOBAL_OBJECT, location),
            Some(Handler::Smi(h)) if h != ic::SLOW => (LEXICAL, int32_of(h)),
            _ => (NO_PLACE, 0),
        };
        self.global.set(global);
        self.lexical.set(lexical);
        self.location.set(location);
        self.place.set(place);
        ic::global_case_value(rt, &case?)
    }
}

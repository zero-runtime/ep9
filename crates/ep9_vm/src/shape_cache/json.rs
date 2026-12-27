//! The JSON table of a shape (route JSON-KEY-FAST): what `JSON.stringify` needs of each object
//! of one shape, made once per shape and kept until the next collection. A side table of the
//! shape lookup cache, keyed by ShapeId as its entries are.
//!
//! ```text
//!  Cx::json_shape_members ──► text_of(rt, S)
//!                              slot of S's ShapeId (512 slots, 4 probes, no eviction)
//!                                first sight of S ─► note it, None      (a shape used once pays a probe)
//!                                second sight     ─► build, Some(text)
//!                                later            ─► Some(text)         (debug build: == a new build)
//!                                past a bound     ─► None, until the next collection
//!  Cx::json_lacks_to_json ──► lacks_to_json(rt, S)
//!                              the same slot
//!                                first sight of S ─► note it, false
//!                                second sight     ─► walk the chain; absent: keep its validity cell
//!                                cell still valid ─► true               (debug build: == a new walk)
//!                                found, hooked, too deep, or the 5th walk ─► false, until the next collection
//!  every GC (the weak source of `ShapeCache::new`) ─► flush: every slot empty
//! ```
//!
//! **The text** ([`ShapeText`]) is K, the enumerable string keys of S in shape order, and for
//! each key the finished bytes `,"key":` (QuoteJSONString, §25.5.2.3), the field index and
//! whether it is an accessor. V8 13.8 keeps one bit per map for the same facts (no key needs an
//! escape, all enumerable, all fields) and copies the key text.
//!
//! **Why an entry is right while it lives.** The ShapeId names S until a collection frees S's
//! cell, and every collection empties the table before the sweep (the rule of the shape lookup
//! cache). The keys, attributes and field indices of a fast shape never change below its count
//! (`shape.rs`, the prefix rule); the representation and const bits can change in place, and
//! the text holds neither. So S, a live fast shape, has the keys of its entry. A walk that runs
//! user code keeps its own reference to the text, so a collection in the middle takes nothing
//! from it.
//!
//! **No toJSON** (GetV(O, "toJSON") is undefined and runs no user code) is a fact of S and of its
//! prototype chain: S has no own key "toJSON", no object on the chain has one, and no kind on it
//! answers keys through hooks. The VALIDITY_CELL of S's prototype guards the chain
//! (`validity.rs`): a change of any prototype on it (a key, an attribute, a prototype) clears
//! the cell, as for an IC case of an absent name. Another prototype of O is another shape.
//!
//! **The texts of doubles** are beside the slots: the last double of each of 256 places with its
//! Number::toString text ([`push_double`]), since the digits of a double cost much more than a
//! copy and prices repeat. A text is a function of the bits alone, so a collection keeps it.
//!
//! **The buffer of the last text** ([`take_text`], [`keep_text`]) is the room of the next one: a text
//! that grows from nothing copies itself again and again, and each new large buffer has to be
//! mapped and cleared by the system first. It is empty between two calls, takes at most [`MAX_ROOM`], and
//! a collection drops it when no text since the one before had a quarter of the longest one in it. (Not
//! of its size: a long text gets much more room than it writes, and room that nobody wrote takes no
//! memory: LONG-ROOM, `string/json_quote.rs`.)
//!
//! It is Rust memory of one isolate: no Value is in it across a collection, no root slot, no
//! export, no execution mode. The table is made at the first `JSON.stringify` of an object.

use core::cell::{Cell, OnceCell};
use std::rc::Rc;

use crate::abi::json_object::Parses;
use crate::frame::NULL;
use crate::object::{self, attr};
use crate::runtime::Runtime;
use crate::string::json_quote::{Kernel, OWN_ROOM, Repr};
use crate::string::{self, JsonText};
use crate::{atoms, exotic, kinds, numconv, shape, symbol, validity};

/// log2 of the number of slots.
const BITS: u32 = 9;
/// The number of slots.
const SLOTS: usize = 1 << BITS;
/// The slots a ShapeId can be in: its index and the ones after it.
const PROBES: usize = 4;
/// The most slots in use between two collections.
pub(crate) const MAX_SHAPES: u32 = 384;
/// The most keys of a shape with a text.
pub(crate) const MAX_KEYS: usize = 256;
/// The most bytes in the text of one shape.
pub(crate) const MAX_SHAPE_BYTES: usize = 8 << 10;
/// The most bytes in all texts between two collections. The [`Key`] records are not in it:
/// `MAX_SHAPES` shapes of `MAX_KEYS` keys have 960 KiB of them, the most there can be.
pub(crate) const MAX_BYTES: usize = 256 << 10;
/// The most walks of a shape's prototype chain between two collections: a program that changes
/// a prototype again and again pays no more of them.
pub(crate) const MAX_CHAIN_WALKS: u8 = 4;

/// A key of K (module docs).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Key {
    /// The descriptor index in S.
    pub(crate) index: u16,
    /// The field of a data property.
    pub(crate) field: u16,
    /// Where the text of the key starts in [`ShapeText::bytes`].
    at: u16,
    /// The bytes of `,"key":`; 0 if the quoted key has a unit above 0xFF (it has no one-byte
    /// text, and the caller quotes it).
    len: u16,
    pub(crate) accessor: bool,
}

const _: () = assert!(MAX_SHAPES as usize * MAX_KEYS * core::mem::size_of::<Key>() == 960 << 10);

/// The text of a shape (module docs).
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ShapeText {
    /// The keys that EnumerableOwnProperties step 3 polls for: each own key of
    /// `[[OwnPropertyKeys]]`, so every key of the shape but the private names.
    pub(crate) polls: u32,
    pub(crate) keys: Box<[Key]>,
    bytes: Box<[u8]>,
}

impl ShapeText {
    /// `,"key":` of `k`, a key of this text.
    #[inline]
    pub(crate) fn of(&self, k: &Key) -> Option<&[u8]> {
        let at = usize::from(k.at);
        (k.len != 0).then(|| &self.bytes[at..at + usize::from(k.len)])
    }

    /// The text of the fast shape `s`; `None` if it is past a bound. Not a GC point: the keys
    /// are atoms, so they are flat, and the quote makes no cell.
    fn build(s: u64) -> Option<ShapeText> {
        let n = shape::count(s);
        if n > MAX_KEYS {
            return None;
        }
        let (kernel, mut text) = (Kernel::detect(), JsonText::new());
        let (mut polls, mut keys) = (0, Vec::with_capacity(n));
        for i in 0..n {
            let k = shape::key_at(s, i);
            polls += u32::from(!symbol::is_private_key(k));
            let d = shape::details_at(s, i);
            if !kinds::is_string(k) || d.attrs() & attr::ENUMERABLE == 0 {
                continue;
            }
            let at = text.len();
            if at + string::str_len(k) > MAX_SHAPE_BYTES {
                return None;
            }
            text.push_ascii(b",");
            string::json_quote(kernel, k, &mut text);
            text.push_ascii(b":");
            let one_byte = match &text.repr {
                Repr::One(_) => None,
                // This key widened the text: what is before it is one-byte, and stays.
                Repr::Two(v) => Some(v[..at].iter().map(|&u| u as u8).collect()),
            };
            if let Some(v) = one_byte {
                text.repr = Repr::One(v);
            }
            if text.len() > MAX_SHAPE_BYTES {
                return None;
            }
            // All of these are at most MAX_KEYS or MAX_SHAPE_BYTES, but the field: it is a u16.
            keys.push(Key {
                index: i as u16,
                field: d.field(),
                at: at as u16,
                len: (text.len() - at) as u16,
                accessor: d.is_accessor(),
            });
        }
        let Repr::One(bytes) = text.repr else {
            unreachable!("a key that widens the text is taken out")
        };
        Some(ShapeText {
            polls,
            keys: keys.into(),
            bytes: bytes.into(),
        })
    }
}

/// What a slot knows of the text of its shape.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum TextState {
    /// No walk of the shape yet.
    #[default]
    New,
    /// One walk: the next one builds.
    Seen,
    /// [`Slot::text`] is the text.
    Built,
    /// Past a bound: no text before the next collection.
    Refused,
}

/// What a slot knows of `toJSON` on the objects of its shape.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ToJson {
    /// No object of the shape yet.
    #[default]
    New,
    /// One object: the next one walks the chain.
    Seen,
    /// The object and its chain have none while [`Slot::chain`] is valid.
    Absent,
    /// The value has to take GetV until the next collection.
    Refused,
}

/// The facts of one shape. An empty slot has id 0, which no shape has.
#[derive(Default)]
struct Slot {
    id: Cell<u32>,
    text_state: Cell<TextState>,
    to_json: Cell<ToJson>,
    /// The walks of the chain since the last collection.
    chain_walks: Cell<u8>,
    /// The VALIDITY_CELL of the prototype, for [`ToJson::Absent`] (never read after a
    /// collection: the flush comes before the sweep).
    chain: Cell<u64>,
    text: Cell<Option<Rc<ShapeText>>>,
}

impl Slot {
    /// The text, with the slot's own reference left in place.
    #[inline]
    fn text(&self) -> Option<Rc<ShapeText>> {
        let t = self.text.take();
        let r = t.clone();
        self.text.set(t);
        r
    }
}

/// The JSON table of an isolate (`ShapeCache::side`).
#[derive(Default)]
pub(crate) struct JsonShapes {
    /// Made at the first use.
    slots: OnceCell<Box<[Slot; SLOTS]>>,
    /// The slots in use.
    used: Cell<u32>,
    /// The bytes of the texts.
    bytes: Cell<usize>,
    /// Made at the first double.
    doubles: OnceCell<Box<[Cell<DoubleText>; DOUBLES]>>,
    /// The keys, shapes and strings of the last JSON.parse calls (`abi/json_object.rs`).
    parses: Parses,
    /// The buffer of the last text (`Cx::json_text_end`), for the next one: empty, with its room.
    room: Cell<Vec<u8>>,
    /// The longest text since the last collection.
    longest: Cell<usize>,
    /// The longest text that the largest buffer had, up to the last collection. `room` has that buffer, or
    /// a text that is open. If it went with its text (too long, or an error), the next long buffer may go one
    /// collection early.
    written: Cell<usize>,
}

/// The largest buffer that stays for the next text. One of LONG-ROOM ([`OWN_ROOM`]) stays if at most this
/// much was written in it.
pub(crate) const MAX_ROOM: usize = 16 << 20;

/// The bytes of the kept buffer (tests).
#[cfg(test)]
pub(crate) fn room(rt: &Runtime) -> usize {
    let table = &rt.shape_cache.side.json;
    let v = table.room.take();
    let n = v.capacity();
    table.room.set(v);
    n
}

/// An empty text, with the room of the last one.
#[inline]
pub(crate) fn take_text(rt: &Runtime) -> JsonText {
    JsonText {
        repr: Repr::One(rt.shape_cache.side.json.room.take()),
    }
}

/// Keeps the buffer of a text that nobody needs any more, up to [`MAX_ROOM`]. A collection drops
/// it when only short texts came since the one before ([`JsonShapes::flush`]).
#[inline]
pub(crate) fn keep_text(rt: &Runtime, text: JsonText) {
    let Repr::One(mut v) = text.repr else {
        return;
    };
    let table = &rt.shape_cache.side.json;
    let old = table.room.take();
    let fits = v.capacity() <= MAX_ROOM || (v.capacity() == OWN_ROOM && v.len() <= MAX_ROOM);
    if fits && v.capacity() >= old.capacity() {
        table.longest.set(table.longest.get().max(v.len()));
        v.clear();
        table.room.set(v);
    } else {
        table.room.set(old);
    }
}

/// What the isolate keeps between two JSON.parse calls, empty after every collection.
#[inline(always)]
pub(crate) fn parses(rt: &Runtime) -> &Parses {
    &rt.shape_cache.side.json.parses
}

/// The places of the double texts.
const DOUBLES: usize = 256;

/// A double and its text; `len` 0: an empty place. A longer text than 23 bytes is not kept.
#[derive(Clone, Copy, Default)]
struct DoubleText {
    bits: u64,
    len: u8,
    text: [u8; 23],
}

const _: () = assert!(core::mem::size_of::<DoubleText>() == 32);

#[cold]
fn new_doubles() -> Box<[Cell<DoubleText>; DOUBLES]> {
    Box::new(
        [const {
            Cell::new(DoubleText {
                bits: 0,
                len: 0,
                text: [0; 23],
            })
        }; DOUBLES],
    )
}

/// Appends Number::toString of `d` to `out`, from its place or by the digits (then the place
/// has it). Not a GC point.
pub(crate) fn push_double(rt: &Runtime, d: f64, out: &mut JsonText) {
    let bits = d.to_bits();
    let h = bits ^ (bits >> 32);
    let i = (h ^ (h >> 17)) as usize & (DOUBLES - 1);
    let place = &rt.shape_cache.side.json.doubles.get_or_init(new_doubles)[i];
    let kept = place.get();
    if kept.bits == bits && kept.len != 0 {
        out.push_ascii(&kept.text[..usize::from(kept.len)]);
        return;
    }
    let mut buf = [0u8; numconv::NUMBER_TEXT_CAP];
    let digits = numconv::number_to_ascii(d, &mut buf).as_bytes();
    out.push_ascii(digits);
    let mut text = [0; 23];
    if let Some(to) = text.get_mut(..digits.len()) {
        to.copy_from_slice(digits);
        let len = digits.len() as u8;
        place.set(DoubleText { bits, len, text });
    }
}

impl JsonShapes {
    /// The slot of the ShapeId `id`, a new one if it has none; `None` if the table or the
    /// places of `id` are full.
    #[inline]
    fn slot(&self, id: u32) -> Option<&Slot> {
        let slots = self.slots.get_or_init(new_slots);
        // ShapeIds are 64-byte aligned offsets.
        let first = ((id >> 6).wrapping_mul(0x9E37_79B1) >> (32 - BITS)) as usize;
        let slot = &slots[first];
        if slot.id.get() == id {
            return Some(slot);
        }
        self.slot_from(slots, first, id)
    }

    /// [`JsonShapes::slot`], past a first place that is not the one of `id`.
    #[inline(never)]
    fn slot_from<'a>(&self, slots: &'a [Slot; SLOTS], first: usize, id: u32) -> Option<&'a Slot> {
        for i in 0..PROBES {
            let slot = &slots[(first + i) & (SLOTS - 1)];
            match slot.id.get() {
                x if x == id => return Some(slot),
                0 => return self.take_slot(slot, id),
                _ => {}
            }
        }
        None
    }

    #[cold]
    fn take_slot<'a>(&self, slot: &'a Slot, id: u32) -> Option<&'a Slot> {
        debug_assert!(id != 0);
        if self.used.get() == MAX_SHAPES {
            return None;
        }
        self.used.set(self.used.get() + 1);
        slot.id.set(id);
        Some(slot)
    }

    /// Empties the table: every collection calls it, before the sweep frees a cell.
    pub(super) fn flush(&self) {
        self.parses.flush();
        let (room, longest) = (self.room.take(), self.longest.replace(0));
        let written = self.written.get().max(longest);
        // No text of `room` was longer than its size. So a small buffer goes by its size, and `written` stays
        // for the large one, which an open text has.
        let had = written.min(room.capacity());
        self.written.set(written);
        if had / 4 <= longest {
            self.room.set(room);
        } else if had == written {
            self.written.set(0);
        }
        if self.used.replace(0) == 0 {
            return;
        }
        self.bytes.set(0);
        for slot in self.slots.get().into_iter().flat_map(|s| s.iter()) {
            if slot.id.get() != 0 {
                slot.id.set(0);
                slot.text_state.set(TextState::New);
                slot.text.set(None);
                slot.to_json.set(ToJson::New);
                slot.chain_walks.set(0);
            }
        }
    }

    /// The text of `slot` at its second sight or later.
    #[cold]
    fn build_text(&self, slot: &Slot, s: u64) -> Option<Rc<ShapeText>> {
        let text = ShapeText::build(s).filter(|t| self.bytes.get() + t.bytes.len() <= MAX_BYTES);
        let Some(text) = text else {
            slot.text_state.set(TextState::Refused);
            return None;
        };
        self.bytes.set(self.bytes.get() + text.bytes.len());
        let text = Rc::new(text);
        slot.text.set(Some(Rc::clone(&text)));
        slot.text_state.set(TextState::Built);
        Some(text)
    }

    /// The kept texts of doubles (tests).
    #[cfg(test)]
    pub(crate) fn doubles(&self) -> usize {
        let places = self.doubles.get().into_iter().flat_map(|d| d.iter());
        places.filter(|p| p.get().len != 0).count()
    }

    /// The slots in use and the bytes of the texts (tests).
    #[cfg(test)]
    pub(crate) fn size(&self) -> (u32, usize) {
        let slots = self.slots.get().into_iter().flat_map(|s| s.iter());
        let (mut used, mut bytes) = (0, 0);
        for s in slots.filter(|s| s.id.get() != 0) {
            used += 1;
            bytes += s.text().map_or(0, |t| t.bytes.len());
        }
        assert_eq!((used, bytes), (self.used.get(), self.bytes.get()));
        (used, bytes)
    }
}

#[cold]
fn new_slots() -> Box<[Slot; SLOTS]> {
    let slots: Box<[Slot]> = (0..SLOTS).map(|_| Slot::default()).collect();
    let Ok(slots) = slots.try_into() else {
        unreachable!("SLOTS slots")
    };
    slots
}

/// The text of the fast shape `s` (of an object of the kind OBJECT), from its second sight
/// after a collection on (module docs). Not a GC point.
#[inline]
pub(crate) fn text_of(rt: &Runtime, s: u64) -> Option<Rc<ShapeText>> {
    debug_assert!(!shape::is_dictionary(s));
    let table = &rt.shape_cache.side.json;
    let slot = table.slot(s as u32)?;
    match slot.text_state.get() {
        TextState::Built => {
            let text = slot.text();
            // The shadow test: the entry is what a build gives now.
            debug_assert!(text.as_deref() == ShapeText::build(s).as_ref(), "{s:#x}");
            text
        }
        TextState::New => {
            slot.text_state.set(TextState::Seen);
            None
        }
        TextState::Seen => table.build_text(slot, s),
        TextState::Refused => None,
    }
}

/// True if GetV(O, "toJSON") is undefined, with no user code run, for each object O with the
/// shape `s`, of a kind OBJECT or ARRAY object that the caller holds (module docs). `false`
/// says nothing. GC point (the walk of the chain; a hit is none).
#[inline]
pub(crate) fn lacks_to_json(rt: &Runtime, s: u64) -> bool {
    // A dictionary shape is of one object, and its keys change in place.
    if shape::is_dictionary(s) {
        return false;
    }
    let Some(slot) = rt.shape_cache.side.json.slot(s as u32) else {
        return false;
    };
    match slot.to_json.get() {
        ToJson::Absent if validity::valid_cell(slot.chain.get()) => {
            // The shadow test. The name is an atom since the walk, and a collection empties
            // the table, so this makes none.
            debug_assert!(walk_lacks(rt, s, atoms::intern_str(rt, TO_JSON)), "{s:#x}");
            true
        }
        ToJson::Refused => false,
        ToJson::New => {
            slot.to_json.set(ToJson::Seen);
            false
        }
        ToJson::Seen | ToJson::Absent => walk_chain(rt, s),
    }
}

const TO_JSON: &str = "toJSON";

/// Walks the chain of `s` and notes the answer in its slot. GC point.
#[cold]
#[inline(never)]
fn walk_chain(rt: &Runtime, s: u64) -> bool {
    // The GC points first, with `s` and `name` in Rust locals (CSS): a collection empties the
    // table, so the slot is looked up after them. A collection runs no JS, so the walk sees
    // the chain that the cell guards.
    let name = atoms::intern_str(rt, TO_JSON);
    let cell = validity::cell_for(rt, shape::proto(s));
    let Some(slot) = rt.shape_cache.side.json.slot(s as u32) else {
        return false;
    };
    let walks = slot.chain_walks.get() + 1;
    slot.chain_walks.set(walks);
    match cell {
        Some(c) if walks <= MAX_CHAIN_WALKS && walk_lacks(rt, s, name) => {
            slot.chain.set(c);
            slot.to_json.set(ToJson::Absent);
            true
        }
        _ => {
            slot.to_json.set(ToJson::Refused);
            false
        }
    }
}

/// True if neither the fast shape `s` nor an object on its prototype chain has the key `name`
/// (an atom that is no exotic name of any kind), and no kind on the chain answers keys through
/// hooks (a proxy, a module namespace, an arguments object, a TypedArray). The walk of
/// `ic.rs` for an absent name. Not a GC point.
fn walk_lacks(rt: &Runtime, s: u64, name: u64) -> bool {
    if shape::lookup(rt, s, name).is_some() {
        return false;
    }
    let mut p = shape::proto(s);
    while p != NULL {
        let s = shape::shape_of(p);
        if exotic::is_hooked(shape::object_kind(s)) || object::own_get(p, name).is_some() {
            return false;
        }
        p = shape::proto(s);
    }
    true
}

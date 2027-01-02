//! The small T0 of `common/t0.rs` behind the machine code: its cells are in the arena, in the form of the
//! VM layout, and each table call runs its instruction in it.
//!
//! ```text
//!  T0 cells ──push──> arena: shape id, kind, fields, elements, IC entries, constants
//!                        │ the machine code runs ; a store writes an element
//!            <──pull─────┘
//!  a table call:  pull ; the frame as Values of T0 ; one instruction ; push ; the frame as addresses
//! ```
//!
//! A cell never moves. A cell of elements or of fields goes to a new place when it is too small or gets the
//! other form; the old one is filled with a bad word, so that code which still reads it gives a wrong
//! result.

use std::collections::BTreeMap;

use ep9_bytecode::{Constant, FeedbackSlotKind};
use ep9_facts::ElementsKind;
use ep9_opt::ir::eval::{Host, POISON, Slots, T0 as Did};

use super::world::{LAYOUT, THRESHOLD, World};
use super::{Arena, Code, Ran, run};
use crate::common::V;
use crate::common::object::{Hold, Key, Shape};
use crate::common::t0::{CAPACITY, Cell, Out, T0};

/// The end of the cells: the bytecode is above.
const END: usize = super::BYTES;
/// The Value of cell 0 of [`T0::heap`].
const FIRST: u64 = 0x1010;
/// The validity cells: 16 bytes each.
const VALID: usize = 0x1_6000;
/// The REALM cell.
const REALM: usize = 0x1_7f00;
/// The room for the new objects of the code, in a page of its own.
const ROOM: usize = 0xa_0000;
/// The bytes of one of them.
const NEW: usize = 48;

/// The elements or the fields of a cell.
#[derive(Clone, Copy)]
struct Data {
    at: usize,
    capacity: usize,
    doubles: bool,
}

/// T0 and the places of its cells.
pub struct Mirror<'a> {
    pub t: T0<'a>,
    /// By the number of the cell: its place, and its elements or fields.
    cells: Vec<(usize, Option<Data>)>,
    /// The cell of each place.
    by_place: BTreeMap<usize, usize>,
    /// The shapes that are in the arena.
    shapes: usize,
    /// The end of the last new object of the code that T0 knows.
    news: usize,
    /// The constants of the function as Values of T0.
    consts: Vec<u64>,
    used: usize,
}

/// The state byte of a cell: some stores need the barrier.
fn state(i: usize) -> u8 {
    [9, 0, THRESHOLD, THRESHOLD + 1][i % 4]
}

fn is_double(kind: ElementsKind) -> bool {
    matches!(kind, ElementsKind::PackedDouble | ElementsKind::HoleyDouble)
}

/// The bytes of a string cell before the one of a part, which is in the same place.
const TEXT: usize = 32;

/// Writes the string cell at `at`, in one of the forms that a string has: 8-bit units, 16-bit units, a rope whose
/// first part has all of them, a rope whose first part has one half, and a slice.
fn text(arena: &Arena, at: usize, units: &[u16], form: usize) {
    let o = &LAYOUT.object;
    let flat = |at: usize, units: &[u16]| {
        let narrow = units.iter().all(|&u| u < 256) && form != 1;
        let kind = if narrow {
            o.string_wide - 1
        } else {
            o.string_wide
        };
        arena.set_byte(at + o.kind as usize, kind);
        arena.set_half(at + o.string_length as usize, units.len() as u32);
        for (k, u) in units.iter().enumerate() {
            let (data, [low, high]) = (at + o.string_data as usize, u.to_le_bytes());
            if narrow {
                arena.set_byte(data + k, low);
            } else {
                arena.set_byte(data + 2 * k, low);
                arena.set_byte(data + 2 * k + 1, high);
            }
        }
    };
    if form < 2 {
        return flat(at, units);
    }
    let part = at + TEXT;
    flat(
        part,
        if form == 2 {
            units
        } else {
            &units[..units.len() / 2]
        },
    );
    let kind = if form == 4 {
        o.string_slice
    } else {
        o.string_wide + 1
    };
    arena.set_byte(at + o.kind as usize, kind);
    arena.set_half(at + o.string_length as usize, units.len() as u32);
    arena.set_word(at + o.string_first as usize, arena.base() + part as u64);
}

impl<'a> Mirror<'a> {
    pub fn new(mut t: T0<'a>) -> Mirror<'a> {
        let consts = (0..t.f.constants.len())
            .map(|i| match t.f.constants[i] {
                Constant::Number(_) | Constant::String(_) => t.constant(i as u32),
                _ => V.undefined,
            })
            .collect();
        Mirror {
            t,
            cells: Vec::new(),
            by_place: BTreeMap::new(),
            shapes: 0,
            news: ROOM,
            consts,
            used: 0,
        }
    }

    // ---- Values ----

    /// The Value of T0 as the code sees it.
    fn out(&self, arena: &Arena, v: u64) -> u64 {
        if !V.is_cell(v) || v == POISON {
            return v;
        }
        arena.base() + self.cells[((v - FIRST) / 16) as usize].0 as u64
    }

    /// A Value of the code in T0. An address that is no cell is a word that nobody may read.
    fn back(&self, arena: &Arena, v: u64) -> u64 {
        if !V.is_cell(v) || v == POISON {
            return v;
        }
        let cell = self.by_place.get(&arena.offset(v));
        cell.map_or(POISON, |&i| FIRST + 16 * i as u64)
    }

    fn slots(slots: &Slots, f: impl Fn(u64) -> u64) -> Slots {
        let all = |list: &[u64]| list.iter().map(|&v| f(v)).collect();
        Slots {
            receiver: f(slots.receiver),
            params: all(&slots.params),
            locals: all(&slots.locals),
        }
    }

    // ---- cells ----

    fn place(&mut self, arena: &Arena, bytes: usize, kind: u8, state: u8) -> usize {
        let at = Arena::CELLS + self.used;
        self.used += bytes.next_multiple_of(16);
        assert!(Arena::CELLS + self.used <= END, "the cells do not fit");
        let o = &LAYOUT.object;
        arena.set_half(at + o.shape_id as usize, 0);
        arena.set_byte(at + o.kind as usize, kind);
        arena.set_byte(at + o.gc_state as usize, state);
        at
    }

    /// Writes the new shapes. A shape id is an offset in the arena.
    fn write_shapes(&mut self, arena: &Arena) {
        for (i, shape) in self.t.tables.shapes.iter().enumerate().skip(self.shapes) {
            let at = Arena::SHAPES + 128 * (i + 1);
            assert!(at + 128 <= Arena::CELLS, "the shapes do not fit");
            let o = &LAYOUT.object;
            let (kind, frozen) = match *shape {
                Shape::Array(kind, frozen) => (kind, frozen),
                Shape::Object { closed, .. } => (ElementsKind::PackedInt32, closed),
            };
            let counts = (kind as u32) << o.shape_kind_shift | 0x5;
            arena.set_half(at + o.shape_counts as usize, counts);
            let flags = if frozen { o.frozen as u32 } else { 0 };
            arena.set_half(at + o.shape_flags as usize, flags | 1);
        }
        self.shapes = self.t.tables.shapes.len();
    }

    /// The addresses of the cells of `t`, the same in every run: they are among the cells that every
    /// world has.
    pub fn cells_of(arena: &Arena, t: &T0<'a>) -> Vec<u64> {
        let mut m = Mirror::new(t.fresh());
        m.push(arena);
        let place = |h: &Hold| match *h {
            Hold::Object(v) => m.out(arena, v),
            Hold::Valid(k) => arena.base() + (VALID + 16 * k) as u64,
        };
        t.facts().holds.iter().map(place).collect()
    }

    /// The place for `count` words of cell `i`: the one that is there, if it fits.
    fn data(&mut self, arena: &Arena, i: usize, count: usize, doubles: bool, kind: u8) -> Data {
        let head = LAYOUT.array.data as usize;
        if let Some(d) = self.cells[i].1 {
            if d.capacity >= count && d.doubles == doubles {
                return d;
            }
            for k in 0..d.capacity {
                arena.set_word(d.at + head + 8 * k, POISON);
            }
        }
        // Some cells have room, and some stores need the barrier.
        let capacity = count + i % 3;
        let at = self.place(arena, head + 8 * capacity, kind, state(i));
        let words = V.int32(capacity as i32);
        arena.set_word(at + LAYOUT.array.capacity as usize, words);
        let d = Data {
            at,
            capacity,
            doubles,
        };
        self.cells[i].1 = Some(d);
        d
    }

    /// Writes every cell of T0 to the arena.
    pub fn push(&mut self, arena: &Arena) {
        let (o, e, c) = (&LAYOUT.object, &LAYOUT.array, &LAYOUT.context);
        for (k, v) in self.t.tables.valid.iter().enumerate() {
            let at = VALID + 16 * k;
            assert!(at + 16 <= REALM, "the validity cells do not fit");
            let state = if v.ok { o.validity_valid } else { V.int32(0) };
            arena.set_word(at + o.validity_state as usize, state);
        }
        for i in self.cells.len()..self.t.heap.len() {
            let (bytes, kind) = match &self.t.heap[i] {
                Cell::Array { .. } => (48, e.kind),
                Cell::Object(_) => (o.fields as usize + 8 * usize::from(CAPACITY), 20),
                Cell::Context { slots, .. } => (c.slots as usize + 8 * slots.len(), c.kind),
                Cell::Text(s) => (TEXT + 32 + 2 * s.len(), 2),
                Cell::Function(_) => (o.function_context as usize + 8, 13),
                Cell::Native(_) | Cell::Pair(_) => (16, 13),
                Cell::Symbol => (16, 5),
                Cell::Big(_) => (16, o.bigint),
            };
            let state = match self.t.heap[i] {
                Cell::Object(_) => state(i / 2),
                Cell::Context { .. } => state(i),
                _ => 0,
            };
            let at = self.place(arena, bytes, kind, state);
            self.by_place.insert(at, i);
            self.cells.push((at, None));
        }
        for i in 0..self.t.heap.len() {
            let at = self.cells[i].0;
            let value = FIRST + 16 * i as u64;
            match self.t.heap[i].clone() {
                Cell::Array {
                    kind,
                    frozen,
                    items,
                } => {
                    let id = self.t.id_of(Shape::Array(kind, frozen));
                    arena.set_half(at + o.shape_id as usize, id);
                    let length = V.int32(items.len() as i32);
                    arena.set_word(at + e.length as usize, length);
                    let elements = at + e.elements as usize;
                    if items.is_empty() && self.cells[i].1.is_none() {
                        arena.set_word(elements, V.undefined);
                        continue;
                    }
                    let doubles = is_double(kind);
                    let form = if doubles {
                        e.kind_doubles
                    } else {
                        e.kind_values
                    };
                    let d = self.data(arena, i, items.len(), doubles, form);
                    arena.set_word(elements, arena.base() + d.at as u64);
                    for k in 0..d.capacity {
                        let bits = match items.get(k).copied().flatten() {
                            None if doubles => e.double_hole,
                            None => V.hole,
                            Some(v) if doubles => match V.as_number(v).expect("a number") {
                                n if n.is_nan() => V.nan - V.double_offset,
                                n => n.to_bits(),
                            },
                            Some(v) => self.out(arena, v),
                        };
                        arena.set_word(d.at + e.data as usize + 8 * k, bits);
                    }
                }
                Cell::Object(object) => {
                    let id = self.t.shape_id(value).expect("an object");
                    arena.set_half(at + o.shape_id as usize, id);
                    let inside = usize::from(CAPACITY);
                    let more = object.values.len().saturating_sub(inside);
                    // Some objects have no SLOTS cell yet.
                    let slots = if more == 0 && self.cells[i].1.is_none() && i % 2 == 0 {
                        None
                    } else {
                        Some(self.data(arena, i, more, false, 12))
                    };
                    let word = slots.map_or(V.undefined, |d| arena.base() + d.at as u64);
                    arena.set_word(at + o.slots as usize, word);
                    let outside = slots.map_or(0, |d| d.capacity);
                    for k in 0..inside + outside {
                        // The fields of a dictionary are at no place that a check of a shape names.
                        let v = match object.values.get(k) {
                            Some(&v) if !object.dictionary => self.out(arena, v),
                            _ => POISON,
                        };
                        arena.set_word(self.field(i, k), v);
                    }
                }
                Cell::Context { previous, slots } => {
                    let previous = match previous {
                        0 => V.null,
                        v => self.out(arena, v),
                    };
                    arena.set_word(at + c.previous as usize, previous);
                    arena.set_half(at + c.length as usize, slots.len() as u32);
                    for (k, v) in slots.iter().enumerate() {
                        arena.set_word(at + c.slots as usize + 8 * k, self.out(arena, *v));
                    }
                }
                Cell::Text(s) => {
                    let units: Vec<u16> = s.encode_utf16().collect();
                    text(arena, at, &units, i % 5);
                }
                Cell::Function(_) => {
                    let context = self.t.context_of(value).expect("a context");
                    let to = at + o.function_context as usize;
                    arena.set_word(to, self.out(arena, context));
                    let proto = self.t.prototypes.get(&value).copied();
                    let slots = proto.map(|p| {
                        let d = self.data(arena, i, 1, false, 12);
                        let kind = if self.t.slow.contains(&value) { 11 } else { 12 };
                        arena.set_byte(d.at + o.kind as usize, kind);
                        arena.set_word(d.at + o.slots_data as usize, self.out(arena, p));
                        arena.base() + d.at as u64
                    });
                    arena.set_word(at + o.slots as usize, slots.unwrap_or(V.undefined));
                }
                Cell::Big(digits) => arena.set_half(at + o.bigint_length as usize, digits),
                Cell::Native(_) | Cell::Pair(_) | Cell::Symbol => {}
            }
        }
        // The IC entries: 1 shape, or the mark of a site with none or with more.
        for slot in 0..self.t.f.feedback_slots.len() as u32 {
            if self.t.f.feedback_slots[slot as usize] != FeedbackSlotKind::LoadNamed {
                continue;
            }
            let (key, value) = match self.t.entry(slot)[..] {
                // The high half is other bits of the cell.
                [(id, Some(handler))] => (0x7654 << 32 | u64::from(id), handler),
                [] => (V.undefined, V.int32(0)),
                _ => (V.hole, V.int32(1)),
            };
            arena.set_word(Arena::feedback(2 * slot), key);
            arena.set_word(Arena::feedback(2 * slot + 1), value);
        }
        for (i, &v) in self.consts.iter().enumerate() {
            arena.set_word(Arena::constant(i as u32), self.out(arena, v));
        }
        let context = self.out(arena, self.t.context);
        arena.set_frame(LAYOUT.frame.context, context);
        let record = self.out(arena, self.t.record);
        arena.set_word(REALM + o.realm_lexical as usize, record);
        arena.set_cx(LAYOUT.cx.realm, arena.base() + REALM as u64);
        super::world::set_roots(arena, true);
        arena.set_cx(LAYOUT.cx.global_this, self.out(arena, self.t.global));
        self.write_shapes(arena);
    }

    /// The place of field `k` of cell `i`.
    fn field(&self, i: usize, k: usize) -> usize {
        let (at, data) = self.cells[i];
        let o = &LAYOUT.object;
        match (k.checked_sub(usize::from(CAPACITY)), data) {
            (None, _) => at + o.fields as usize + 8 * k,
            (Some(k), Some(d)) => d.at + o.slots_data as usize + 8 * k,
            (Some(_), None) => panic!("no SLOTS cell for field {k} of cell {i}"),
        }
    }

    /// Takes the fields and the shape that the code stored in the object `i`.
    fn pull_object(&mut self, arena: &Arena, i: usize) {
        let o = &LAYOUT.object;
        let value = FIRST + 16 * i as u64;
        let (at, data) = self.cells[i];
        let low = |at: usize| arena.byte(at + o.gc_state as usize) <= THRESHOLD;
        let id = self.t.shape_id(value).expect("an object");
        let now = arena.half(at + o.shape_id as usize);
        if now != id {
            // The code added fields.
            assert!(!low(at), "a new shape in cell {i} with no barrier");
            let object = self.t.object_at(value).expect("an object");
            let have = object.keys.len();
            let Shape::Object { keys, .. } = self.t.shape_at(now).clone() else {
                panic!("the shape of an array in cell {i}");
            };
            assert!(keys.len() > have, "cell {i}");
            let object = self.t.object_mut(value).expect("an object");
            for Key { name, how } in &keys[have..] {
                object.push(name, *how, V.undefined);
            }
            assert_eq!(self.t.shape_id(value), Some(now), "the shape of cell {i}");
        }
        let object = self.t.object_at(value).expect("an object").clone();
        if object.dictionary {
            return;
        }
        let room = usize::from(CAPACITY) + data.map_or(0, |d| d.capacity);
        assert!(object.values.len() <= room, "no room in cell {i}");
        for (k, &old) in object.values.iter().enumerate() {
            let bits = arena.word(self.field(i, k));
            let v = self.back(arena, bits);
            assert!(v != POISON, "a bad value in field {k} of cell {i}");
            if v == old {
                continue;
            }
            let host = match k.checked_sub(usize::from(CAPACITY)) {
                None => at,
                Some(_) => data.expect("a SLOTS cell").at,
            };
            let barrier = V.is_cell(v) && low(host);
            assert!(!barrier, "field {k} of cell {i} is new, with no barrier");
            self.t.object_mut(value).expect("an object").values[k] = v;
        }
        assert!(
            self.t.fits(value),
            "a value in cell {i} that its field does not take"
        );
    }

    /// Takes the slots that the code stored in the context `i`.
    fn pull_context(&mut self, arena: &Arena, i: usize) {
        let at = self.cells[i].0;
        let low = arena.byte(at + LAYOUT.object.gc_state as usize) <= THRESHOLD;
        let Cell::Context { slots, .. } = self.t.heap[i].clone() else {
            unreachable!()
        };
        for (k, &old) in slots.iter().enumerate() {
            let bits = arena.word(at + LAYOUT.context.slots as usize + 8 * k);
            let v = self.back(arena, bits);
            if v == old {
                continue;
            }
            assert!(v != POISON, "a bad value in slot {k} of cell {i}");
            let barrier = V.is_cell(v) && low;
            assert!(!barrier, "slot {k} of cell {i} is new, with no barrier");
            let Cell::Context { slots, .. } = &mut self.t.heap[i] else {
                unreachable!()
            };
            slots[k] = v;
        }
    }

    /// The room for the new objects: `count` of them.
    pub fn room(arena: &Arena, heap: usize, count: usize) {
        let l = &LAYOUT.tlab;
        for at in (ROOM..ROOM + 16 * NEW).step_by(8) {
            arena.set_word(at, V.undefined);
            arena.set_word(Self::bit(at).0, 0);
        }
        arena.set_word(heap + l.cursor as usize, arena.base() + ROOM as u64);
        let end = ROOM + count * NEW + 8;
        arena.set_word(heap + l.limit as usize, arena.base() + end as u64);
    }

    /// The word and the bit that say that a cell is at `at`.
    fn bit(at: usize) -> (usize, usize) {
        let page = 1 << LAYOUT.tlab.page;
        let word = at % page / 512;
        let to = at - at % page + LAYOUT.tlab.bits as usize + 8 * word;
        (to, at / 8 % 64)
    }

    /// Takes the new objects of the code.
    fn pull_new(&mut self, arena: &Arena, heap: usize) {
        let o = &LAYOUT.object;
        let cursor = arena.word(heap + LAYOUT.tlab.cursor as usize);
        let end = arena.offset(cursor);
        while self.news < end {
            let at = self.news;
            self.news += NEW;
            let (word, bit) = Self::bit(at);
            assert_eq!(arena.word(word) >> bit & 0x3f, 1, "the bit of the cell");
            assert_eq!(arena.byte(at + o.kind as usize), 20);
            assert_eq!(arena.byte(at + 6), CAPACITY as u8);
            assert!(arena.byte(at + o.gc_state as usize) > THRESHOLD);
            assert_eq!(arena.word(at + o.slots as usize), V.undefined);
            let id = arena.half(at + o.shape_id as usize);
            let v = self.t.new_object(id, CAPACITY).expect("a good shape");
            let i = self.t.heap.len() - 1;
            assert_eq!(v, FIRST + 16 * i as u64);
            self.by_place.insert(at, i);
            self.cells.push((at, None));
        }
        assert_eq!(self.news, end);
    }

    /// The runtime makes a new object of the shape `id`.
    pub fn new_object(&mut self, arena: &Arena, id: u32) -> u64 {
        self.pull(arena);
        let v = self.t.new_object(id, CAPACITY).expect("a good shape");
        self.push(arena);
        let v = self.out(arena, v);
        // A new cell needs no barrier.
        let state = arena.offset(v) + LAYOUT.object.gc_state as usize;
        arena.set_byte(state, THRESHOLD + 1);
        v
    }

    /// What the VM reads from the string at `v`.
    pub fn code_unit(&mut self, arena: &Arena, v: u64, index: i32) -> u16 {
        let text = self.back(arena, v);
        let unit = self.t.code_unit(text, index).expect("a string");
        unit.expect("an index in the string")
    }

    /// Takes the elements and the fields that the code stored. An array that has room may be longer, each new
    /// element with a value ([`GrowElement`](ep9_opt::ir::Op::GrowElement)). The code writes no other word of a
    /// cell.
    pub fn pull(&mut self, arena: &Arena) {
        self.pull_new(arena, super::HEAP);
        let e = &LAYOUT.array;
        for i in 0..self.cells.len() {
            if let Cell::Object(_) = self.t.heap[i] {
                self.pull_object(arena, i);
                continue;
            }
            if let Cell::Context { .. } = self.t.heap[i] {
                self.pull_context(arena, i);
                continue;
            }
            let (at, data) = self.cells[i];
            let (Cell::Array { items, frozen, .. }, Some(d)) = (&self.t.heap[i], data) else {
                continue;
            };
            let word = arena.word(at + e.length as usize);
            let (length, old) = (word as u32 as usize, items.len());
            let most = if *frozen { old } else { old.max(d.capacity) };
            assert!(
                V.is_int32(word) && (old..=most).contains(&length),
                "the length {length} of cell {i}, which had {old}"
            );
            let read = |k: usize| {
                let bits = arena.word(d.at + e.data as usize + 8 * k);
                if d.doubles {
                    (bits != e.double_hole).then(|| V.number(f64::from_bits(bits)))
                } else {
                    (bits != V.hole).then(|| self.back(arena, bits))
                }
            };
            let now: Vec<Option<u64>> = (0..length).map(read).collect();
            assert!(!now.contains(&Some(POISON)), "a bad element in cell {i}");
            assert!(!now[old..].contains(&None), "a new hole in cell {i}");
            let Cell::Array { items, .. } = &mut self.t.heap[i] else {
                unreachable!()
            };
            *items = now;
        }
    }

    // ---- the table calls ----

    /// T0 runs the instruction at `bc` of the frame.
    pub fn t0(&mut self, arena: &Arena, bc: u32, acc: u64, frame: &mut Slots) -> Did {
        self.pull(arena);
        let mut slots = Self::slots(frame, |v| self.back(arena, v));
        let acc = self.back(arena, acc);
        let did = self.t.step(bc, Some(acc), &mut slots).expect("an answer");
        self.push(arena);
        *frame = Self::slots(&slots, |v| self.out(arena, v));
        match did {
            Did::Next(v) => Did::Next(self.out(arena, v)),
            Did::At { bc, acc } => Did::At {
                bc,
                acc: self.out(arena, acc),
            },
            Did::Gone => Did::Gone,
        }
    }

    /// A poll of the loop with the feedback slot `slot`: the collector reads every slot of the frame.
    pub fn poll(&self, arena: &Arena, slot: u64, frame: &Slots) {
        let kind = self.t.f.feedback_slots.get(slot as usize);
        assert_eq!(kind, Some(&FeedbackSlotKind::JumpLoop), "slot {slot}");
        let all = frame.params.iter().chain(&frame.locals);
        for &v in all.chain([&frame.receiver]) {
            let good = v == POISON || self.back(arena, v) != POISON;
            assert!(good, "{v:#x} in the frame is no Value");
        }
    }
}

/// The way out of the code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// It gave the result.
    Return,
    /// An exception ended the frame.
    Throw,
    /// The guard with this number failed, and T0 went on.
    Exit(u32),
    /// T0 went on after something else.
    Leave,
}

/// Runs `code`, the code of the function of `t`, on `args`. Where the code leaves, T0 goes on.
pub fn call<'a>(w: &mut World<'a>, code: &Code, t: &mut T0<'a>, args: &[u64]) -> (Out, Way) {
    w.clear();
    let mut m = Mirror::new(t.clone());
    let frame = Slots {
        receiver: V.undefined,
        params: m.t.params(args),
        locals: vec![V.undefined; m.t.f.register_count as usize],
    };
    w.arena.set_header();
    Mirror::room(&w.arena, super::HEAP, w.room);
    m.push(&w.arena);
    w.set_slots(&Mirror::slots(&frame, |v| m.out(&w.arena, v)));
    w.mirror = Some(m);
    let ran = run(code, w);
    let mut m = w.mirror.take().expect("the mirror");
    m.pull(&w.arena);
    let out = match (ran, w.left.take()) {
        (Ran::Return(v), None) => (Out::Return(m.t.show(m.back(&w.arena, v))), Way::Return),
        (Ran::Left, Some((None, ..))) => {
            let v = m.t.thrown.expect("an exception");
            (Out::Throw(m.t.show(v)), Way::Throw)
        }
        (Ran::Left, Some((Some(bc), acc, slots))) => {
            let mut frame = Mirror::slots(&slots, |v| m.back(&w.arena, v));
            let acc = m.back(&w.arena, acc);
            let way = w.exit.map_or(Way::Leave, |(k, _)| Way::Exit(k));
            (m.t.go_on(bc, acc, &mut frame), way)
        }
        (ran, left) => panic!("{ran:?} {left:?}"),
    };
    *t = m.t;
    out
}

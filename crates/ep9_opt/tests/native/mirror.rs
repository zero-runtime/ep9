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
use crate::common::t0::{CAPACITY, Cell, Out, Shape, T0};

/// The end of the cells: the bytecode is above.
const END: usize = super::BYTES;
/// The Value of cell 0 of [`T0::heap`].
const FIRST: u64 = 0x1010;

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
    /// The shapes, with "frozen".
    shapes: Vec<(Shape, bool)>,
    /// The constants of the function as Values of T0.
    consts: Vec<u64>,
    used: usize,
}

fn is_double(kind: ElementsKind) -> bool {
    matches!(kind, ElementsKind::PackedDouble | ElementsKind::HoleyDouble)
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
            shapes: Vec::new(),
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

    /// The shape id: an offset in the arena.
    fn shape(&mut self, arena: &Arena, shape: Shape, frozen: bool) -> u32 {
        let key = (shape, frozen);
        let i = self.shapes.iter().position(|s| *s == key);
        let i = i.unwrap_or_else(|| {
            let i = self.shapes.len();
            let at = Arena::SHAPES + 128 * (i + 1);
            assert!(at + 128 <= Arena::CELLS, "the shapes do not fit");
            let o = &LAYOUT.object;
            let kind = match key.0 {
                Shape::Array(kind) => kind,
                Shape::Keys(_) => ElementsKind::PackedInt32,
            };
            let counts = (kind as u32) << o.shape_kind_shift | 0x5;
            arena.set_half(at + o.shape_counts as usize, counts);
            let flags = if frozen { o.frozen as u32 } else { 0 };
            arena.set_half(at + o.shape_flags as usize, flags | 1);
            self.shapes.push(key);
            i
        });
        (Arena::SHAPES + 128 * (i + 1)) as u32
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
        let state = [9, 0, THRESHOLD, THRESHOLD + 1][i % 4];
        let at = self.place(arena, head + 8 * capacity, kind, state);
        arena.set_half(at + LAYOUT.array.capacity as usize, capacity as u32);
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
        for i in self.cells.len()..self.t.heap.len() {
            let (bytes, kind) = match &self.t.heap[i] {
                Cell::Array { .. } => (48, e.kind),
                Cell::Object(_) => (o.fields as usize + 8 * usize::from(CAPACITY), 20),
                Cell::Context { slots, .. } => (c.slots as usize + 8 * slots.len(), c.kind),
                Cell::Text(_) => (16, 2),
                Cell::Native(_) => (16, 13),
            };
            let at = self.place(arena, bytes, kind, 0);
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
                    let id = self.shape(arena, Shape::Array(kind), frozen);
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
                Cell::Object(fields) => {
                    let shape = self.t.shape_of(value).expect("an object");
                    let id = self.shape(arena, shape, false);
                    arena.set_half(at + o.shape_id as usize, id);
                    let inside = usize::from(CAPACITY);
                    let more = fields.len().saturating_sub(inside);
                    let slots = self.data(arena, i, more, false, 12).at;
                    arena.set_word(at + o.slots as usize, arena.base() + slots as u64);
                    for (k, (_, v)) in fields.iter().enumerate() {
                        let to = match k.checked_sub(inside) {
                            None => at + o.fields as usize + 8 * k,
                            Some(k) => slots + o.slots_data as usize + 8 * k,
                        };
                        arena.set_word(to, self.out(arena, *v));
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
                Cell::Text(_) | Cell::Native(_) => {}
            }
        }
        // The IC entries: 1 shape, or the mark of a site with none or with more.
        for slot in 0..self.t.f.feedback_slots.len() as u32 {
            if self.t.f.feedback_slots[slot as usize] != FeedbackSlotKind::LoadNamed {
                continue;
            }
            let (key, value) = match &self.t.entry(slot)[..] {
                [(shape, Some(handler))] => {
                    let id = self.shape(arena, shape.clone(), false);
                    // The high half is other bits of the cell.
                    (0x7654 << 32 | u64::from(id), *handler)
                }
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
    }

    /// Takes the elements that the code stored. It writes no other word of a cell.
    pub fn pull(&mut self, arena: &Arena) {
        let e = &LAYOUT.array;
        for i in 0..self.cells.len() {
            let (at, data) = self.cells[i];
            let (Cell::Array { items, .. }, Some(d)) = (&self.t.heap[i], data) else {
                continue;
            };
            let length = arena.word(at + e.length as usize);
            assert_eq!(
                length,
                V.int32(items.len() as i32),
                "the length of cell {i}"
            );
            let read = |k: usize| {
                let bits = arena.word(d.at + e.data as usize + 8 * k);
                if d.doubles {
                    (bits != e.double_hole).then(|| V.number(f64::from_bits(bits)))
                } else {
                    (bits != V.hole).then(|| self.back(arena, bits))
                }
            };
            let now: Vec<Option<u64>> = (0..items.len()).map(read).collect();
            assert!(!now.contains(&Some(POISON)), "a bad element in cell {i}");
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

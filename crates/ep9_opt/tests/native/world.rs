//! The world of a run: the cells, T0 and the runtime, as one answer for `eval` and for the machine code.

use std::collections::BTreeMap;

use ep9_bytecode::Register;
use ep9_facts::{ElementsKind, ElementsKindSet};
use ep9_opt::ir::eval::{Args, ArrayInfo, Host, Slots, Stored, T0};
use ep9_opt::ir::{
    FieldAt, FloatCall, FrameWord, Get, Graph, NodeId, Op, RealmCell, Safepoint, Stores,
};
use ep9_opt::request::{Control, ObjectFacts, OptLayout};

use super::Arena;
use super::mirror::Mirror;
use crate::common::random::{
    CONSTS, KINDS, OBJECT_SHAPES, Operand, Plan, Rng, SITES, handler, mix, place,
};
use crate::common::reader::Record;
use crate::common::{self, V};

/// The sample layout with a cage as big as the arena.
pub const LAYOUT: OptLayout = OptLayout {
    object: ObjectFacts {
        cage_align: 1 << 20,
        ..common::LAYOUT.object
    },
    ..common::LAYOUT
};

/// The rounds of a loop between two polls.
pub const BUDGET: i64 = 3;
/// A cell with a state byte that is not above this needs the barrier.
pub const THRESHOLD: u8 = 4;
/// The REALM cell.
const REALM: usize = 0x1_7f00;
/// The root table, and the FUSE cell.
const ROOTS: usize = 0x1_7d00;
const FUSES: usize = 0x1_7e00;
/// The live cells, by their index: they are the first cells of each world.
const VALID: usize = Arena::CELLS;
const HOLDER: usize = VALID + 32;

/// One thing that T0 or the runtime did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// An instruction or a call: its accumulator, and the registers of its state.
    Step(u32, u64, Vec<(Register, u64)>),
    Poll(u32),
}

/// Writes the root table and the FUSE cell.
pub fn set_roots(arena: &Arena, intact: bool) {
    let l = &LAYOUT.array;
    let word = if intact { l.intact } else { l.intact + 1 };
    arena.set_half(FUSES + l.no_elements as usize, word);
    arena.set_word(ROOTS + l.fuses as usize, arena.base() + FUSES as u64);
    arena.set_cx(LAYOUT.cx.roots, arena.base() + ROOTS as u64);
}

pub struct World<'r> {
    pub arena: Arena,
    pub seed: u64,
    pub params: u32,
    pub locals: u32,
    pub events: Vec<Event>,
    /// The budget at the start and after each poll.
    pub start: i64,
    budget: i64,
    /// The safepoint of each instruction that has one.
    nodes: BTreeMap<u32, NodeId>,
    graph: Graph,
    stores: BTreeMap<u32, [Operand; 3]>,
    /// The bytes of the cells that are in use.
    used: usize,
    /// The shape of the array says that it takes no store.
    frozen: bool,
    /// The holder and the object `a3`.
    objects: [u64; 2],

    // The side of the machine code.
    pub control: Control,
    pub text: u64,
    pub stack_limit: u64,
    pub records: Vec<Record>,
    pub thrown: Option<T0>,
    /// The exit that the code took: its index and the accumulator.
    pub exit: Option<(u32, Option<u64>)>,
    /// Where T0 goes on (`None`: the frame ended), the accumulator and the slots.
    pub left: Option<(Option<u32>, u64, Slots)>,
    /// The result of a return of form T.
    pub returned: Option<u64>,
    pub polls: Vec<(u32, Slots)>,
    pub overflows: u32,
    /// The new objects that the room of the code has space for, and those that the runtime made.
    pub room: usize,
    pub slow_news: u32,
    /// The native stack in `run` before the code, then at each table call. Only for a test that asks.
    pub walks: Option<Vec<Vec<usize>>>,
    /// Who runs T0, in place of the answers of the seed.
    pub mirror: Option<Mirror<'r>>,
}

/// The bits of a Value, with one form for each number.
pub fn canonical(v: u64) -> u64 {
    V.as_number(v).map_or(v, |d| V.number(d))
}

impl<'r> World<'r> {
    pub fn new(plan: &Plan, control: Control) -> World<'r> {
        let g = &plan.g;
        let mut nodes = BTreeMap::new();
        for n in g.order() {
            if g.node(n).op.safepoint() != Safepoint::None {
                nodes.insert(g.node(n).bc, n);
            }
        }
        World {
            arena: Arena::new(),
            seed: 0,
            params: g.parameter_count,
            locals: g.register_count,
            events: Vec::new(),
            start: BUDGET,
            budget: 0,
            nodes,
            graph: g.clone(),
            stores: plan.stores.clone(),
            used: 0,
            frozen: false,
            objects: [0; 2],
            control,
            text: 0,
            stack_limit: 0,
            records: Vec::new(),
            thrown: None,
            exit: None,
            left: None,
            returned: None,
            polls: Vec::new(),
            overflows: 0,
            room: 2,
            slow_news: 0,
            walks: None,
            mirror: None,
        }
    }

    /// Forgets the run before.
    pub fn clear(&mut self) {
        self.events.clear();
        self.polls.clear();
        (self.thrown, self.exit, self.left) = (None, None, None);
        self.returned = None;
        self.budget = self.start;
    }

    /// The start of a run with the world of `seed`: new cells, a new frame, and the arguments.
    pub fn reset(&mut self, seed: u64) -> Args {
        self.clear();
        self.seed = seed;
        self.used = 0;
        for o in (Arena::CELLS..Arena::CELLS_END).step_by(8) {
            self.arena.set_word(o, 0);
        }
        let l = &LAYOUT;
        let mut rng = Rng(mix(seed));
        self.frozen = rng.chance(8);
        let flags = if self.frozen { l.object.frozen } else { 0 } as u32;
        let extensible = u32::from(rng.chance(93)) << l.array.extensible_bit;
        set_roots(&self.arena, rng.chance(95));
        for (i, k) in KINDS.iter().enumerate() {
            let shape = Arena::SHAPES + 128 * (i + 1);
            let counts = (*k as u32) << l.object.shape_kind_shift | 0x5;
            let at = |o: u32| shape + o as usize;
            self.arena.set_half(at(l.object.shape_counts), counts);
            self.arena
                .set_half(at(l.object.shape_flags), flags | extensible);
        }
        for k in 0..2 {
            let at = self.cell(16, 0, 14, 0);
            assert_eq!(at, VALID + 16 * k);
            let valid = rng.chance(92);
            let state = if valid {
                l.object.validity_valid
            } else {
                V.int32(0)
            };
            let to = at + l.object.validity_state as usize;
            self.arena.set_word(to, state);
        }
        let holder = self.object(&mut rng);
        assert_eq!(holder, self.address(HOLDER));
        let object = self.object(&mut rng);
        self.objects = [holder, object];
        // A string, a symbol or a BigInt.
        let text = self.cell(16, 0, 1 + rng.below(6) as u8, 0);
        let length = text + l.object.string_length as usize;
        let long = rng.below(50) as u32;
        self.arena.set_half(length, long);
        self.arena
            .set_half(text + l.object.bigint_length as usize, long % 2);
        let text = self.address(text);
        self.arena
            .set_word(REALM + l.object.realm_lexical as usize, holder);
        self.arena.set_cx(l.cx.realm, self.address(REALM));
        self.arena.set_cx(l.cx.global_this, object);
        let array = self.array(&mut rng, object);
        let context = self.contexts(&mut rng);
        let number = rng.pick(&common::random::DOUBLES);
        let other = [
            V.undefined,
            V.true_,
            V.null,
            V.number(number),
            V.number(2.5),
            V.int32(rng.pick(&common::random::INT32S)),
        ];
        let some = |rng: &mut Rng| {
            if rng.chance(80) {
                rng.pick(&other[3..])
            } else {
                rng.pick(&other)
            }
        };
        let small = rng.pick(&common::random::INT32S);
        let mut args = Args {
            receiver: some(&mut rng),
            params: vec![
                if rng.chance(8) { text } else { some(&mut rng) },
                if rng.chance(85) {
                    V.int32(small)
                } else {
                    some(&mut rng)
                },
                if rng.chance(90) { array } else { object },
                object,
            ],
        };
        // More parameters than a random graph has: an int32 or a double.
        args.params.truncate(self.params as usize);
        for k in args.params.len() as u32..self.params {
            args.params.push(V.number(f64::from(k) / 2.0));
        }
        self.set_slots(&Slots {
            receiver: args.receiver,
            params: args.params.clone(),
            locals: vec![V.undefined; self.locals as usize],
        });
        self.arena.set_header();
        for s in 0..SITES {
            // The key has the shape in its low half; a site can also know another shape or handler.
            let other = rng.chance(6);
            let shape = if other { 0x3_0080 } else { OBJECT_SHAPES[0] };
            let key = 0x7654 << 32 | u64::from(shape);
            let value = handler(if rng.chance(6) { s + 1 } else { s });
            self.arena.set_word(Arena::feedback(2 * s), key);
            self.arena.set_word(Arena::feedback(2 * s + 1), value);
        }
        for i in 0..CONSTS {
            // A string or a BigInt.
            let at = self.cell(16, 0, 1 + rng.below(6) as u8, 0);
            self.arena
                .set_half(at + l.object.string_length as usize, i % 2);
            self.arena
                .set_half(at + l.object.bigint_length as usize, i / 2 % 2);
            self.arena.set_word(Arena::constant(i), self.address(at));
        }
        let f = &l.frame;
        self.arena.set_frame(f.callee, object);
        self.arena.set_frame(f.new_target, V.undefined);
        self.arena.set_frame(f.context, context);
        args
    }

    // ---- cells ----

    fn cell(&mut self, bytes: usize, shape: usize, kind: u8, state: u8) -> usize {
        let at = Arena::CELLS + self.used;
        self.used += bytes.next_multiple_of(16);
        assert!(Arena::CELLS + self.used <= Arena::CELLS_END);
        let o = &LAYOUT.object;
        self.arena.set_half(at + o.shape_id as usize, shape as u32);
        self.arena.set_byte(at + o.kind as usize, kind);
        self.arena.set_byte(at + o.gc_state as usize, state);
        at
    }

    fn address(&self, offset: usize) -> u64 {
        self.arena.base() + offset as u64
    }

    fn some_value(&self, rng: &mut Rng) -> u64 {
        let d = rng.pick(&common::random::DOUBLES);
        let i = rng.pick(&common::random::INT32S);
        rng.pick(&[V.int32(i), V.number(d), V.true_, V.undefined, V.int32(1)])
    }

    /// An object with 4 fields in it and 4 or more in its SLOTS cell, which may have room for 2 more.
    fn object(&mut self, rng: &mut Rng) -> u64 {
        let states = [0, THRESHOLD, THRESHOLD + 1, THRESHOLD + 1, 9, 9];
        let more = if rng.chance(75) { 0 } else { 1 + rng.below(2) };
        let shape = OBJECT_SHAPES[more] as usize;
        let object = self.cell(48, shape, 20, rng.pick(&states));
        let slots = self.slots_cell(4 + more + rng.below(3 - more), rng.pick(&states));
        let at = object + LAYOUT.object.slots as usize;
        self.arena.set_word(at, self.address(slots));
        let object = self.address(object);
        for k in 0..8 + more as u32 {
            let v = self.some_value(rng);
            let to = self.field_at(object, place(k));
            self.arena.set_word(to, v);
        }
        object
    }

    /// A SLOTS cell.
    fn slots_cell(&mut self, capacity: usize, state: u8) -> usize {
        let at = self.cell(16 + 8 * capacity, 0, 12, state);
        let to = at + LAYOUT.object.slots_capacity as usize;
        self.arena.set_word(to, V.int32(capacity as i32));
        at
    }

    /// The offset of a field.
    fn field_at(&self, object: u64, at: FieldAt) -> usize {
        let cell = self.arena.offset(object);
        match at {
            FieldAt::Inside(o) => cell + o as usize,
            FieldAt::Outside(o) => {
                let slots = self.arena.word(cell + LAYOUT.object.slots as usize);
                self.arena.offset(slots) + o as usize
            }
        }
    }

    /// The state byte of the cell that has the field.
    /// The offsets of the context `depth` steps out from `context` and of its slot `index`, if they are there.
    fn context_at(&self, context: u64, depth: u32, index: u32) -> Option<(usize, usize)> {
        let l = &LAYOUT.context;
        let mut c = context;
        for _ in 0..depth {
            if !V.is_cell(c) {
                return None;
            }
            c = self.arena.word(self.arena.offset(c) + l.previous as usize);
        }
        if !V.is_cell(c) {
            return None;
        }
        let at = self.arena.offset(c);
        let slot = at + l.slots as usize + 8 * index as usize;
        (index < self.arena.half(at + l.length as usize)).then_some((at, slot))
    }

    fn state_at(&self, object: u64, at: FieldAt) -> usize {
        let cell = match at {
            FieldAt::Inside(o) | FieldAt::Outside(o) => self.field_at(object, at) - o as usize,
        };
        cell + LAYOUT.object.gc_state as usize
    }

    fn shape_at(&self, object: u64) -> usize {
        self.arena.offset(object) + LAYOUT.object.shape_id as usize
    }

    /// The addresses of the live cells.
    pub fn live_cells(&self) -> Vec<u64> {
        [VALID, VALID + 16, HOLDER].map(|o| self.address(o)).into()
    }

    /// The store of T0 into a field, or the new field.
    fn put_in_t0(&mut self, object: u64, at: FieldAt, value: u64) {
        self.arena.set_word(self.field_at(object, at), value);
        for state in [self.state_at(object, at), self.state_at(object, place(0))] {
            let old = self.arena.byte(state);
            self.arena.set_byte(state, old.max(THRESHOLD + 1));
        }
    }

    /// Room for 2 more fields in the SLOTS cell of `object`.
    fn grow(&mut self, object: u64) {
        let old = self.field_at(object, FieldAt::Outside(0));
        let slots = self.slots_cell(6, THRESHOLD + 1);
        for k in 0..6 {
            let v = if k < 4 {
                self.arena.word(old + 16 + 8 * k)
            } else {
                V.undefined
            };
            self.arena.set_word(slots + 16 + 8 * k, v);
        }
        let at = self.arena.offset(object) + LAYOUT.object.slots as usize;
        self.arena.set_word(at, self.address(slots));
    }

    /// Room for the field `at`.
    fn grow_for(&mut self, object: u64, at: FieldAt) {
        let slots = self.field_at(object, FieldAt::Outside(0));
        let capacity = self
            .arena
            .half(slots + LAYOUT.object.slots_capacity as usize);
        if let FieldAt::Outside(o) = at
            && (o - LAYOUT.object.slots_data) / 8 >= capacity
        {
            self.grow(object);
        }
    }

    /// What JS can do to the objects in a step.
    fn change(&mut self, rng: &mut Rng) {
        let object = self.objects[rng.below(2)];
        if rng.chance(40) {
            let at = place(rng.below(8) as u32);
            let v = self.some_value(rng);
            self.arena.set_word(self.field_at(object, at), v);
        }
        if rng.chance(10) {
            let to = self.shape_at(object);
            if self.arena.half(to) == OBJECT_SHAPES[0] {
                self.grow(object);
                self.arena.set_half(to, OBJECT_SHAPES[1]);
            }
        }
        if rng.chance(4) {
            let at = VALID + 16 * rng.below(2) + LAYOUT.object.validity_state as usize;
            self.arena.set_word(at, V.int32(0));
        }
    }

    fn array(&mut self, rng: &mut Rng, object: u64) -> u64 {
        let l = &LAYOUT.array;
        let kind = rng.pick(&KINDS);
        let length = rng.pick(&[0, 1, 3, 4, 5, 5, 6]);
        let capacity = if rng.chance(85) {
            length + 1
        } else {
            length / 2
        };
        let state = rng.pick(&[0, THRESHOLD, THRESHOLD + 1, 9]);
        let array = self.cell(48, 0, l.kind, 0);
        let (byte, bit) = l.prototype;
        if rng.chance(7) {
            let at = array + byte as usize;
            self.arena.set_byte(at, self.arena.byte(at) | 1 << bit);
        }
        self.arena
            .set_word(array + l.length as usize, V.int32(length));
        if length == 0 && rng.chance(50) {
            self.arena
                .set_word(array + l.elements as usize, V.undefined);
        } else {
            let doubles = is_double(kind);
            let cell = self.elements(capacity as u32, doubles, state);
            for i in 0..capacity {
                let hole = i >= length || is_holey(kind) && rng.chance(25);
                let at = cell + l.data as usize + 8 * i as usize;
                let d = rng.pick(&common::random::DOUBLES);
                let v = match kind {
                    _ if hole && doubles => l.double_hole,
                    _ if hole => V.hole,
                    _ if doubles && d.is_nan() => self.nan(),
                    _ if doubles => d.to_bits(),
                    ElementsKind::PackedInt32 | ElementsKind::HoleyInt32 => {
                        V.int32(rng.pick(&common::random::INT32S))
                    }
                    _ if rng.chance(20) => object,
                    _ => self.some_value(rng),
                };
                self.arena.set_word(at, v);
            }
            let at = array + l.elements as usize;
            self.arena.set_word(at, self.address(cell));
        }
        self.set_kind(array, kind);
        self.address(array)
    }

    fn elements(&mut self, capacity: u32, doubles: bool, state: u8) -> usize {
        let l = &LAYOUT.array;
        let kind = if doubles {
            l.kind_doubles
        } else {
            l.kind_values
        };
        let bytes = l.data as usize + 8 * capacity as usize;
        let cell = self.cell(bytes, 0, kind, state);
        self.arena.set_half(cell + l.capacity as usize, capacity);
        cell
    }

    fn contexts(&mut self, rng: &mut Rng) -> u64 {
        let l = &LAYOUT.context;
        let mut outer = V.null;
        for depth in 0..3 {
            let c = self.cell(80, 0, l.kind, 0);
            self.arena.set_word(c + l.previous as usize, outer);
            self.arena.set_half(c + l.length as usize, 2 + depth);
            for i in 0..2 + depth as usize {
                let v = self.some_value(rng);
                let v = if rng.chance(10) { V.hole } else { v };
                self.arena.set_word(c + l.slots as usize + 8 * i, v);
            }
            outer = self.address(c);
        }
        outer
    }

    /// The raw bits of the one NaN.
    fn nan(&self) -> u64 {
        V.nan - V.double_offset
    }

    fn set_kind(&mut self, array: usize, kind: ElementsKind) {
        let i = KINDS.iter().position(|&k| k == kind).expect("a kind");
        let shape = Arena::SHAPES + 128 * (i + 1);
        let at = array + LAYOUT.object.shape_id as usize;
        self.arena.set_half(at, shape as u32);
    }

    /// The offset, the kind, the length and the elements cell of the array `v`.
    fn array_at(&self, v: u64) -> Option<(usize, ElementsKind, i32, Option<usize>)> {
        let (o, l) = (&LAYOUT.object, &LAYOUT.array);
        let at = self.arena.offset(v);
        if self.arena.byte(at + o.kind as usize) != l.kind {
            return None;
        }
        let shape = self.arena.half(at + o.shape_id as usize) as usize;
        let kind = KINDS[(shape - Arena::SHAPES) / 128 - 1];
        let length = self.arena.word(at + l.length as usize) as i32;
        let cell = self.arena.word(at + l.elements as usize);
        let cell = V.is_cell(cell).then(|| self.arena.offset(cell));
        Some((at, kind, length, cell))
    }

    /// The offset of element `i`, if it is in the bounds and in the capacity.
    fn element_at(&self, v: u64, i: i32) -> Option<(usize, ElementsKind)> {
        let (_, kind, length, cell) = self.array_at(v)?;
        let cell = cell?;
        let l = &LAYOUT.array;
        let capacity = self.arena.half(cell + l.capacity as usize);
        (0..length.min(capacity as i32))
            .contains(&i)
            .then(|| (cell + l.data as usize + 8 * i as usize, kind))
    }

    /// The elements cell `c` has the kind `kind` and room for `count` elements.
    fn fits(&self, c: usize, kind: u8, count: i32) -> bool {
        self.arena.byte(c + LAYOUT.object.kind as usize) == kind
            && self.arena.half(c + LAYOUT.array.capacity as usize) as i32 >= count
    }

    /// A store of `value` into the cell `cell` of an array of the kind `kind` goes through T0.
    fn is_slow(&self, kind: ElementsKind, cell: usize, value: u64) -> bool {
        match kind {
            ElementsKind::PackedDouble | ElementsKind::HoleyDouble => !V.is_number(value),
            ElementsKind::PackedInt32 | ElementsKind::HoleyInt32 => !V.is_int32(value),
            _ => {
                let state = self.arena.byte(cell + LAYOUT.object.gc_state as usize);
                V.is_cell(value) && state <= THRESHOLD
            }
        }
    }

    fn read_element(&self, v: u64, i: i32) -> Option<u64> {
        let (at, kind) = self.element_at(v, i)?;
        let bits = self.arena.word(at);
        if is_double(kind) {
            (bits != LAYOUT.array.double_hole).then(|| V.number(f64::from_bits(bits)))
        } else {
            (bits != V.hole).then_some(bits)
        }
    }

    /// Element `i` of the array is there after this, with `value` or 0 in it. An index far away stays out.
    fn make_element(&mut self, array: u64, i: i32, value: u64) {
        let (at, kind, length, old) = self.array_at(array).expect("an array");
        if self.read_element(array, i).is_some() || !(0..length + 20).contains(&i) {
            return;
        }
        let l = &LAYOUT.array;
        let capacity = old.map_or(0, |c| self.arena.half(c + l.capacity as usize));
        let doubles = is_double(kind);
        let data = |c: usize, k: usize| c + l.data as usize + 8 * k;
        let hole = if doubles { l.double_hole } else { V.hole };
        let cell = match old {
            Some(c) if i < capacity as i32 => c,
            _ => {
                let new = self.elements(i as u32 + 3, doubles, THRESHOLD + 1);
                for k in 0..i as usize + 3 {
                    let bits = match old {
                        Some(c) if k < capacity as usize => self.arena.word(data(c, k)),
                        _ => hole,
                    };
                    self.arena.set_word(data(new, k), bits);
                }
                self.arena
                    .set_word(at + l.elements as usize, self.address(new));
                new
            }
        };
        self.arena.set_word(
            data(cell, i as usize),
            match doubles {
                true => 0,
                false => V.int32(0),
            },
        );
        if i >= length {
            self.arena.set_word(at + l.length as usize, V.int32(i + 1));
        }
        let ints = matches!(kind, ElementsKind::PackedInt32 | ElementsKind::HoleyInt32);
        if i > length && !is_holey(kind) {
            self.set_kind(
                at,
                match kind {
                    _ if ints && !V.is_int32(value) => ElementsKind::HoleyElements,
                    ElementsKind::PackedInt32 => ElementsKind::HoleyInt32,
                    ElementsKind::PackedDouble => ElementsKind::HoleyDouble,
                    _ => ElementsKind::HoleyElements,
                },
            );
        }
    }

    /// The store of T0: it changes the kind when it must, and runs the barrier.
    fn store_in_t0(&mut self, array: u64, i: i32, value: u64) {
        let Some((at, kind)) = self.element_at(array, i) else {
            return;
        };
        let holder = self.arena.offset(array);
        let l = &LAYOUT.array;
        let general = if is_holey(kind) {
            ElementsKind::HoleyElements
        } else {
            ElementsKind::PackedElements
        };
        match (is_double(kind), V.as_number(value)) {
            (true, Some(d)) => {
                let bits = if d.is_nan() { self.nan() } else { d.to_bits() };
                self.arena.set_word(at, bits);
            }
            (true, None) => {
                // A new cell of Values, old enough to need no barrier for this store.
                let old = at - l.data as usize - 8 * i as usize;
                let capacity = self.arena.half(old + l.capacity as usize);
                let cell = self.elements(capacity, false, THRESHOLD + 1);
                for k in 0..capacity as usize {
                    let bits = self.arena.word(old + l.data as usize + 8 * k);
                    let v = if bits == l.double_hole {
                        V.hole
                    } else {
                        V.number(f64::from_bits(bits))
                    };
                    self.arena.set_word(cell + l.data as usize + 8 * k, v);
                }
                let to = cell + l.data as usize + 8 * i as usize;
                self.arena.set_word(to, value);
                self.arena
                    .set_word(holder + l.elements as usize, self.address(cell));
                self.set_kind(holder, general);
            }
            (false, _) => {
                let ints = matches!(kind, ElementsKind::PackedInt32 | ElementsKind::HoleyInt32);
                if ints && !V.is_int32(value) {
                    self.set_kind(holder, general);
                }
                self.arena.set_word(at, value);
                if V.is_cell(value) {
                    let cell = at - l.data as usize - 8 * i as usize;
                    let state = cell + LAYOUT.object.gc_state as usize;
                    let old = self.arena.byte(state);
                    self.arena.set_byte(state, old.max(THRESHOLD + 1));
                }
            }
        }
    }

    /// The cells of a run, for the compare.
    pub fn cells(&self) -> Vec<u64> {
        let end = Arena::CELLS + self.used;
        let all = (Arena::CELLS..end).step_by(8);
        all.map(|o| self.arena.word(o)).collect()
    }

    // ---- T0 ----

    fn number_of_event(&self, bc: u32) -> u64 {
        mix(self.seed ^ mix(u64::from(bc) << 32 | self.events.len() as u64))
    }

    /// T0 runs the instruction at `bc`.
    pub fn t0(&mut self, bc: u32, acc: u64, frame: &mut Slots) -> T0 {
        if let Some(m) = &mut self.mirror {
            return m.t0(&self.arena, bc, acc, frame);
        }
        let n = self.nodes[&bc];
        let state = self.graph.frame_of(n).expect("a state");
        let regs = state.regs.iter().map(|&(r, _)| {
            let v = frame.get(r).expect("a slot");
            (r, canonical(v))
        });
        let regs = regs.collect();
        let mut rng = Rng(self.number_of_event(bc));
        self.events.push(Event::Step(bc, canonical(acc), regs));
        let op = self.graph.node(n).op;
        if let Op::StoreElement { .. }
        | Op::GrowElement { .. }
        | Op::StoreField { .. }
        | Op::StoreCases { .. }
        | Op::AddField { .. } = op
        {
            let from = self.stores[&bc];
            let [cell, i, value] = from.map(|o| match o {
                Operand::Slot(r) => canonical(frame.get(r).expect("a slot")),
                Operand::Value(v) => v,
            });
            match op {
                Op::StoreField { at, .. } => self.put_in_t0(cell, at, value),
                Op::StoreCases { cases, .. } => {
                    let id = self.arena.half(self.shape_at(cell));
                    let g = &self.graph;
                    let mut list = g.cases_of(cases).iter();
                    let case = list.find(|c| g.ids_of(c.ids).contains(&id));
                    let Some(Get::Own(at)) = case.map(|c| c.get) else {
                        panic!("no case");
                    };
                    self.put_in_t0(cell, at, value);
                }
                Op::AddField { to, at, .. } => {
                    self.grow_for(cell, at);
                    self.put_in_t0(cell, at, value);
                    // Now and then T0 gives another shape than the graph counts on.
                    let id = if rng.chance(33) {
                        0x3_0fc0
                    } else {
                        self.graph.ids_of(to)[0]
                    };
                    self.arena.set_half(self.shape_at(cell), id);
                }
                Op::GrowElement { .. } => {
                    self.make_element(cell, i as i32, value);
                    self.store_in_t0(cell, i as i32, value);
                }
                _ => self.store_in_t0(cell, i as i32, value),
            }
        }
        if let Op::Step { .. } | Op::StepBranch { .. } | Op::CallAny = op {
            self.change(&mut rng);
        }
        if let Op::Step { writes, .. } = op {
            for r in writes.iter() {
                let v = self.some_value(&mut rng);
                frame.set(r, v);
            }
        }
        if let Op::StepBranch { .. } = op {
            let to = self.graph.block(self.graph.node(n).block).succs[1];
            let bc = self.graph.block(to).bc;
            if rng.chance(50) {
                return T0::At { bc, acc };
            }
        }
        match rng.below(40) {
            // No instruction of a graph is there, so the compare does not take it for a `LeaveT0`.
            0 => T0::At {
                bc: 4 * rng.below(100) as u32 + 2,
                acc: self.some_value(&mut rng),
            },
            1 => T0::Gone,
            _ => T0::Next(self.some_value(&mut rng)),
        }
    }

    /// The poll at `bc`; false if it throws.
    pub fn poll_event(&mut self, bc: u32) -> bool {
        if self.mirror.is_some() {
            return true;
        }
        let x = self.number_of_event(bc);
        self.events.push(Event::Poll(bc));
        !x.is_multiple_of(40)
    }
}

fn is_double(k: ElementsKind) -> bool {
    matches!(k, ElementsKind::PackedDouble | ElementsKind::HoleyDouble)
}

fn is_holey(k: ElementsKind) -> bool {
    matches!(
        k,
        ElementsKind::HoleyInt32 | ElementsKind::HoleyDouble | ElementsKind::HoleyElements
    )
}

/// The side of `eval`.
impl Host for World<'_> {
    fn math(&mut self, f: FloatCall, x: f64, y: f64) -> Option<f64> {
        Some(common::t0::called(f, x, y))
    }

    fn step(&mut self, bc: u32, acc: Option<u64>, frame: &mut Slots) -> Option<T0> {
        Some(self.t0(bc, acc.unwrap_or(V.undefined), frame))
    }

    fn poll(&mut self, bc: u32) -> Option<bool> {
        self.budget -= 1;
        if self.budget > 0 {
            return Some(true);
        }
        self.budget = BUDGET;
        Some(self.poll_event(bc))
    }

    fn array(&mut self, v: u64) -> Option<Option<ArrayInfo>> {
        Some(self.array_at(v).map(|(_, kind, ..)| ArrayInfo {
            kind,
            frozen: self.frozen,
        }))
    }

    fn shape(&mut self, v: u64, word: u32, handler: u64) -> Option<bool> {
        let at = self.arena.offset(v) + LAYOUT.object.shape_id as usize;
        let known = |w: u32| self.arena.word(Arena::feedback(w));
        Some(self.arena.half(at) == known(word) as u32 && known(word + 1) == handler)
    }

    fn unit_const(&mut self, i: u32) -> Option<u64> {
        Some(self.arena.word(Arena::constant(i)))
    }

    fn field(&mut self, object: u64, offset: u32, out_of_line: bool) -> Option<u64> {
        let mut at = self.arena.offset(object);
        if out_of_line {
            let slots = self.arena.word(at + LAYOUT.object.slots as usize);
            at = self.arena.offset(slots);
        }
        Some(self.arena.word(at + offset as usize))
    }

    fn has_shape(&mut self, v: u64, ids: &[u32]) -> Option<bool> {
        Some(ids.contains(&self.arena.half(self.shape_at(v))))
    }

    fn is_valid(&mut self, cell: u32) -> Option<bool> {
        let o = &LAYOUT.object;
        let at = VALID + 16 * cell as usize + o.validity_state as usize;
        (cell < 2).then(|| self.arena.word(at) == o.validity_valid)
    }

    fn holder(&mut self, holder: u32) -> Option<u64> {
        (holder == 2).then(|| self.address(HOLDER))
    }

    fn context_of(&mut self, v: u64) -> Option<u64> {
        let at = self.arena.offset(v) + LAYOUT.object.function_context as usize;
        Some(self.arena.word(at))
    }

    fn is_object(&mut self, v: u64) -> Option<bool> {
        let (o, at) = (&LAYOUT.object, self.arena.offset(v));
        Some(self.arena.byte(at + o.kind as usize) >= o.first_object)
    }

    fn string_length(&mut self, v: u64) -> Option<Option<i32>> {
        let (o, at) = (&LAYOUT.object, self.arena.offset(v));
        let text = self.arena.byte(at + o.kind as usize) <= o.string_last;
        Some(text.then(|| self.arena.half(at + o.string_length as usize) as i32))
    }

    fn bigint_length(&mut self, v: u64) -> Option<Option<u32>> {
        let (o, at) = (&LAYOUT.object, self.arena.offset(v));
        let big = self.arena.byte(at + o.kind as usize) == o.bigint;
        Some(big.then(|| self.arena.half(at + o.bigint_length as usize)))
    }

    fn realm(&mut self, cell: RealmCell) -> Option<u64> {
        Some(match cell {
            RealmCell::Global => self.objects[1],
            RealmCell::Lexical => self.objects[0],
        })
    }

    fn set_field(&mut self, object: u64, at: FieldAt, value: u64, barrier: bool) -> Option<Stored> {
        if V.is_cell(value) {
            if !barrier {
                return None;
            }
            if self.arena.byte(self.state_at(object, at)) <= THRESHOLD {
                return Some(Stored::Slow);
            }
        }
        self.arena.set_word(self.field_at(object, at), value);
        Some(Stored::Done)
    }

    fn add_field(&mut self, object: u64, at: FieldAt, value: u64, to: u32) -> Option<Stored> {
        let low = |at| self.arena.byte(self.state_at(object, at)) <= THRESHOLD;
        let slots = self.field_at(object, FieldAt::Outside(0));
        let capacity = self
            .arena
            .half(slots + LAYOUT.object.slots_capacity as usize);
        let FieldAt::Outside(o) = at else {
            return None;
        };
        let room = (o - LAYOUT.object.slots_data) / 8 < capacity;
        if low(place(0)) || !room || V.is_cell(value) && low(at) {
            return Some(Stored::Slow);
        }
        self.arena.set_word(self.field_at(object, at), value);
        self.arena.set_half(self.shape_at(object), to);
        Some(Stored::Done)
    }

    fn length(&mut self, array: u64) -> Option<i32> {
        self.array_at(array).map(|(_, _, length, _)| length)
    }

    fn element(&mut self, array: u64, index: i32) -> Option<Option<u64>> {
        Some(self.read_element(array, index))
    }

    fn elements(&mut self, array: u64, kinds: ElementsKindSet) -> Option<bool> {
        let (_, form, length, cell) = self.array_at(array)?;
        let l = &LAYOUT.array;
        let kind = if is_double(form) {
            l.kind_doubles
        } else {
            l.kind_values
        };
        let fits = cell.is_some_and(|c| self.fits(c, kind, length));
        Some(length == 0 || kinds.contains(form) && fits)
    }

    fn grows(&mut self, array: u64) -> Option<bool> {
        let l = &LAYOUT.array;
        let at = self.arena.offset(array);
        let shape = self.arena.half(at + LAYOUT.object.shape_id as usize) as usize;
        let flags = self.arena.half(shape + LAYOUT.object.shape_flags as usize);
        let (byte, bit) = l.prototype;
        let prototype = self.arena.byte(at + byte as usize) >> bit & 1 == 1;
        let fuse = self.arena.half(FUSES + l.no_elements as usize);
        Some(flags >> l.extensible_bit & 1 == 1 && !prototype && fuse == l.intact)
    }

    fn grow(&mut self, array: u64, index: i32, value: u64, stores: Stores) -> Option<Stored> {
        let (_, kind, length, cell) = self.array_at(array)?;
        let l = &LAYOUT.array;
        let has = |c, form| self.fits(c, form, index + 1);
        let Some(cell) = cell.filter(|&c| {
            index <= length
                && (stores != Stores::Doubles && has(c, l.kind_values)
                    || stores != Stores::Values && has(c, l.kind_doubles))
        }) else {
            return Some(Stored::Slow);
        };
        if self.is_slow(kind, cell, value) {
            return Some(Stored::Slow);
        }
        self.make_element(array, index, value);
        self.store_in_t0(array, index, value);
        Some(Stored::Done)
    }

    fn store(&mut self, array: u64, index: i32, value: u64) -> Option<Stored> {
        if self.read_element(array, index).is_none() {
            return Some(Stored::Leaves);
        }
        let (at, kind) = self.element_at(array, index)?;
        let cell = at - LAYOUT.array.data as usize - 8 * index as usize;
        let slow = self.is_slow(kind, cell, value);
        if slow {
            return Some(Stored::Slow);
        }
        self.store_in_t0(array, index, value);
        Some(Stored::Done)
    }

    fn context_slot(&mut self, context: u64, depth: u32, index: u32) -> Option<Option<u64>> {
        let at = self.context_at(context, depth, index);
        Some(at.map(|(_, slot)| self.arena.word(slot)))
    }

    fn set_context_slot(
        &mut self,
        context: u64,
        (depth, index): (u32, u32),
        value: u64,
        barrier: bool,
    ) -> Option<Stored> {
        let Some((cell, slot)) = self.context_at(context, depth, index) else {
            return Some(Stored::Leaves);
        };
        if V.is_cell(value) {
            if !barrier {
                return None;
            }
            if self.arena.byte(cell + LAYOUT.object.gc_state as usize) <= THRESHOLD {
                return Some(Stored::Slow);
            }
        }
        self.arena.set_word(slot, value);
        Some(Stored::Done)
    }

    fn frame_word(&mut self, word: FrameWord) -> Option<u64> {
        let f = &LAYOUT.frame;
        Some(self.arena.frame(match word {
            FrameWord::Callee => f.callee,
            FrameWord::NewTarget => f.new_target,
            FrameWord::Context => f.context,
        }))
    }
}

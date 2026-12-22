//! A small T0 for the tests: it runs the bytecode of one function on a heap of its own, records the
//! facts as the VM does, and answers the questions of the evaluator.
//!
//! ```text
//!  T0::call(args) ────────────────────────> Out      the right result
//!    └─ facts() ──> build + passes ──> Graph
//!  T0::graph(&Graph, args, ..) ───────────> Out      the same function through the evaluator; where
//!    guard exit, leave, throw ──> the bytecode loop goes on from the state
//! ```
//!
//! It has numbers, strings, plain objects, arrays, contexts and five native functions. What it does
//! not have is a panic, so a test cannot pass by a hole in it.

use std::collections::BTreeMap;
use std::sync::Arc;

use ep9_bytecode::{
    Constant, FeedbackSlotKind, Function, Opcode, Register, UnitString, VerifiedUnit, decode_at,
};
use ep9_facts::*;
use ep9_opt::ir::eval::{
    Args, ArrayInfo, End, Host, Options, POISON, Slots, Stored, T0 as Did, run,
};
use ep9_opt::ir::{FrameWord, Graph};

use super::{LAYOUT, V, no_facts};

/// The native functions, by the name of their global.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Native {
    /// `id(x)`: `x`. It writes its arguments to the log.
    Id,
    /// `boom(x)`: throws `x`.
    Boom,
    /// `spoil(a)`: replaces the elements of an array by `["x"]`, and the first field of an object by a
    /// string.
    Spoil,
    /// `grow(a)`: adds the element 7.
    Grow,
    /// `bump()`: adds 1 to slot 0 of the current context.
    Bump,
}

const NATIVES: [(&str, Native); 5] = [
    ("id", Native::Id),
    ("boom", Native::Boom),
    ("spoil", Native::Spoil),
    ("grow", Native::Grow),
    ("bump", Native::Bump),
];

/// A cell.
#[derive(Clone, Debug, PartialEq)]
pub enum Cell {
    /// An Array.
    Array {
        /// Its kind.
        kind: ElementsKind,
        /// It takes no store.
        frozen: bool,
        /// The elements; `None` is a hole.
        items: Vec<Option<u64>>,
    },
    /// A plain object with 2 fields in the object, the others in the SLOTS cell.
    Object(Vec<(String, u64)>),
    /// A context.
    Context {
        /// The context around it; 0 for none.
        previous: u64,
        /// Its slots.
        slots: Vec<u64>,
    },
    /// A string.
    Text(String),
    /// A function.
    Native(Native),
}

/// The fields in a plain object.
pub const CAPACITY: u16 = 2;

/// What one site saw.
#[derive(Clone, Debug, Default)]
struct Seen {
    binary: u8,
    compare: u16,
    shapes: Vec<(Shape, Access)>,
    keyed: KeyedFacts,
}

/// The shape of an object: an array, or the keys.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shape {
    /// An array of this kind.
    Array(ElementsKind),
    /// A plain object with these keys.
    Keys(Vec<String>),
}

/// How a run ended.
#[derive(Clone, Debug, PartialEq)]
pub enum Out {
    /// The value, as text.
    Return(String),
    /// The exception, as text.
    Throw(String),
}

/// What an instruction did.
enum Go {
    Next(u64),
    At(u32, u64),
    Return(u64),
}

/// The function with its world.
#[derive(Clone)]
pub struct T0<'a> {
    unit: &'a VerifiedUnit,
    function: u32,
    /// The function.
    pub f: &'a Function,
    /// The cells; the Value of cell i is `0x1010 + 16 i`.
    pub heap: Vec<Cell>,
    /// The current context.
    pub context: u64,
    seen: BTreeMap<u32, Seen>,
    /// The calls of `id`.
    pub log: Vec<String>,
    /// The exception that ended the frame.
    pub thrown: Option<u64>,
    steps: u32,
    /// Instructions that the graph ran in T0.
    pub table_calls: u32,
}

/// The most instructions of a run.
const STEPS: u32 = 200_000;

impl<'a> T0<'a> {
    /// Function `function` of `unit`, with two contexts around it: slot 0 of the inner one is 10, and
    /// of the outer one 20; the slots 1 are the hole.
    pub fn new(unit: &'a VerifiedUnit, function: u32) -> T0<'a> {
        let mut t = T0 {
            unit,
            function,
            f: &unit.unit().functions[function as usize],
            heap: Vec::new(),
            context: 0,
            seen: BTreeMap::new(),
            log: Vec::new(),
            thrown: None,
            steps: 0,
            table_calls: 0,
        };
        for (_, n) in NATIVES {
            t.add(Cell::Native(n));
        }
        let mut context = 0;
        for first in [20, 10] {
            let mut slots = vec![V.hole; 8];
            slots[0] = V.int32(first);
            slots[2] = V.int32(first + 1);
            context = t.add(Cell::Context {
                previous: context,
                slots,
            });
        }
        t.context = context;
        t
    }

    /// The function of the global `name`.
    pub fn native(name: &str) -> Option<u64> {
        let i = NATIVES.iter().position(|n| n.0 == name)?;
        Some(0x1010 + 16 * i as u64)
    }

    /// The same function with what its sites saw, in a new world.
    pub fn fresh(&self) -> T0<'a> {
        T0 {
            seen: self.seen.clone(),
            ..T0::new(self.unit, self.function)
        }
    }

    /// A new cell.
    pub fn add(&mut self, cell: Cell) -> u64 {
        self.heap.push(cell);
        0x1000 + 16 * self.heap.len() as u64
    }

    /// An array of these numbers, of the kind that a literal gives.
    pub fn numbers(&mut self, items: &[f64]) -> u64 {
        let int = items.iter().all(|&d| V.is_int32(V.number(d)));
        self.array(
            if int {
                ElementsKind::PackedInt32
            } else {
                ElementsKind::PackedDouble
            },
            &items.iter().map(|&d| V.number(d)).collect::<Vec<_>>(),
        )
    }

    /// An array of `kind`; the Value `hole` is a hole.
    pub fn array(&mut self, kind: ElementsKind, items: &[u64]) -> u64 {
        let items = items.iter().map(|&v| (v != V.hole).then_some(v)).collect();
        self.add(Cell::Array {
            kind,
            frozen: false,
            items,
        })
    }

    /// An object with these fields.
    pub fn object(&mut self, fields: &[(&str, u64)]) -> u64 {
        let fields = fields.iter().map(|&(k, v)| (k.to_string(), v)).collect();
        self.add(Cell::Object(fields))
    }

    /// A string.
    pub fn text(&mut self, s: &str) -> u64 {
        self.add(Cell::Text(s.to_string()))
    }

    /// The cell `v`.
    pub fn cell(&self, v: u64) -> Option<&Cell> {
        if !V.is_cell(v) || v == POISON {
            return None;
        }
        self.heap.get((v.checked_sub(0x1010)? / 16) as usize)
    }

    fn cell_mut(&mut self, v: u64) -> Option<&mut Cell> {
        self.cell(v)?;
        self.heap.get_mut(((v - 0x1010) / 16) as usize)
    }

    /// `v` with what it holds, as text: two runs with equal texts have the same result.
    pub fn show(&self, v: u64) -> String {
        if let Some(d) = V.as_number(v) {
            return if d == 0.0 && d.is_sign_negative() {
                "-0".to_string()
            } else {
                format!("{d}")
            };
        }
        for (name, bits) in [
            ("undefined", V.undefined),
            ("null", V.null),
            ("true", V.true_),
            ("false", V.false_),
            ("hole", V.hole),
        ] {
            if v == bits {
                return name.to_string();
            }
        }
        match self.cell(v) {
            Some(Cell::Text(s)) => format!("{s:?}"),
            Some(Cell::Native(n)) => format!("{n:?}"),
            Some(Cell::Context { slots, .. }) => {
                format!(
                    "context {}",
                    slots
                        .iter()
                        .map(|&v| self.show(v))
                        .collect::<Vec<_>>()
                        .join(" ")
                )
            }
            Some(Cell::Object(f)) => {
                let f: Vec<_> = f
                    .iter()
                    .map(|(k, v)| format!("{k}: {}", self.show(*v)))
                    .collect();
                format!("{{{}}}", f.join(", "))
            }
            Some(Cell::Array { kind, items, .. }) => {
                let i: Vec<_> = items
                    .iter()
                    .map(|v| v.map_or("-".to_string(), |v| self.show(v)))
                    .collect();
                format!("{kind:?}[{}]", i.join(", "))
            }
            None => panic!("a value {v:#x} that is not there"),
        }
    }

    /// Every cell that an argument or a context can reach, as text.
    pub fn world(&self) -> Vec<String> {
        (0..self.heap.len() as u64)
            .map(|i| self.show(0x1010 + 16 * i))
            .collect()
    }

    /// The facts of the runs up to now, as the exporter of the VM makes them.
    pub fn facts(&self) -> FactSnapshot {
        let mut facts = no_facts();
        for (slot, kind) in self.f.feedback_slots.iter().enumerate() {
            let slot = slot as u32;
            let seen = self.seen.get(&slot).cloned().unwrap_or_default();
            let fact = match kind {
                FeedbackSlotKind::BinaryOp => SlotFacts::BinaryOp(
                    BinaryHint::from_bits_truncate(seen.binary) | BinaryHint::INT32,
                ),
                FeedbackSlotKind::CompareOp => SlotFacts::CompareOp(
                    CompareHint::from_bits_truncate(seen.compare) | CompareHint::INT32,
                ),
                FeedbackSlotKind::LoadNamed => SlotFacts::LoadNamed(PropertyFacts {
                    state: match seen.shapes.len() {
                        0 => IcState::Uninitialized,
                        1 => IcState::Monomorphic,
                        2..=4 => IcState::Polymorphic,
                        _ => IcState::Megamorphic,
                    },
                    cases: seen
                        .shapes
                        .iter()
                        .take(4)
                        .map(|(shape, access)| PropertyCase {
                            receiver: Arc::new(describe(shape)),
                            access: access.clone(),
                        })
                        .collect(),
                    values: TypeSet::EMPTY,
                }),
                FeedbackSlotKind::LoadKeyed => {
                    let mut k = seen.keyed;
                    k.keys |= KeySet::INDEX;
                    k.hint |= KeyedHint::ARRAY;
                    SlotFacts::LoadKeyed(k)
                }
                FeedbackSlotKind::StoreKeyed => SlotFacts::StoreKeyed(seen.keyed),
                _ => continue,
            };
            facts
                .insert(self.function, slot, fact)
                .expect("a good fact");
        }
        facts
    }

    /// Runs the function in the bytecode loop.
    pub fn call(&mut self, args: &[u64]) -> Out {
        let mut frame = Slots {
            receiver: V.undefined,
            params: self.params(args),
            locals: vec![V.undefined; self.f.register_count as usize],
        };
        self.go_on(0, V.undefined, &mut frame)
    }

    /// A Value for each formal parameter.
    pub fn params(&self, args: &[u64]) -> Vec<u64> {
        (0..self.f.parameter_count as usize)
            .map(|i| args.get(i).copied().unwrap_or(V.undefined))
            .collect()
    }

    /// Runs `g`, a graph of the function, and goes on in the bytecode loop where the graph leaves.
    pub fn graph(&mut self, g: &Graph, args: &[u64], options: Options<'_>) -> Out {
        let args = Args {
            receiver: V.undefined,
            params: self.params(args),
        };
        let end = run(g, &args, self, options).unwrap_or_else(|e| panic!("{e:?}\n{g}"));
        match end {
            End::Return(v) => Out::Return(self.show(v)),
            End::Gone => {
                let v = self.thrown.expect("an exception");
                Out::Throw(self.show(v))
            }
            End::Leave { bc, acc, mut frame } => self.go_on(bc, acc.unwrap_or(POISON), &mut frame),
            End::Exit { bc, regs, acc, .. } => {
                // A register that is not in the state is dead: T0 must not read it.
                let mut frame = Slots {
                    receiver: POISON,
                    params: vec![POISON; self.f.parameter_count as usize],
                    locals: vec![POISON; self.f.register_count as usize],
                };
                for (r, v) in regs {
                    assert!(frame.set(r, v), "{r}");
                }
                self.go_on(bc, acc.unwrap_or(POISON), &mut frame)
            }
        }
    }

    /// Runs the bytecode loop from `bc` to the end of the frame.
    pub fn go_on(&mut self, bc: u32, acc: u64, frame: &mut Slots) -> Out {
        let (mut bc, mut acc) = (bc, acc);
        loop {
            match self.one(bc, acc, frame) {
                Some((_, Go::Return(v))) => return Out::Return(self.show(v)),
                Some((next, Go::Next(v))) => (bc, acc) = (next, v),
                Some((_, Go::At(to, v))) => (bc, acc) = (to, v),
                None => {
                    let v = self.thrown.expect("an exception");
                    return Out::Throw(self.show(v));
                }
            }
        }
    }

    /// One instruction, with its handler. `None`: the frame ended by a throw.
    fn one(&mut self, bc: u32, acc: u64, frame: &mut Slots) -> Option<(u32, Go)> {
        self.steps += 1;
        assert!(self.steps < STEPS, "a loop with no end");
        let insn = decode_at(&self.f.bytecode, bc).expect("an instruction");
        match self.exec(&insn, acc, frame) {
            Ok(go) => Some((insn.next_offset(), go)),
            Err(v) => {
                self.thrown = Some(v);
                let h = self
                    .f
                    .handlers
                    .iter()
                    .rev()
                    .find(|h| (h.start..h.end).contains(&bc))?;
                self.context = frame.get(h.context)?;
                Some((insn.next_offset(), Go::At(h.target, v)))
            }
        }
    }

    fn name(&self, i: u32) -> String {
        match &self.f.constants[i as usize] {
            Constant::String(id) => words(self.unit.unit().string(*id)),
            c => panic!("{c:?} is no name"),
        }
    }

    fn error(&mut self, s: &str) -> u64 {
        self.text(s)
    }

    // ---- JS operations ----

    fn to_number(&self, v: u64) -> f64 {
        if let Some(d) = V.as_number(v) {
            return d;
        }
        match self.cell(v) {
            None if v == V.null || v == V.false_ => 0.0,
            None if v == V.true_ => 1.0,
            Some(Cell::Text(s)) if s.is_empty() => 0.0,
            Some(Cell::Text(s)) => s.parse().unwrap_or(f64::NAN),
            _ => f64::NAN,
        }
    }

    fn to_text(&self, v: u64) -> String {
        match self.cell(v) {
            Some(Cell::Text(s)) => s.clone(),
            Some(_) => "[object]".to_string(),
            None if v == V.number(-0.0) => "0".to_string(),
            None => self.show(v),
        }
    }

    fn truth(&self, v: u64) -> bool {
        assert!(v != V.hole && v != POISON, "a value that is not there");
        match (V.as_number(v), self.cell(v)) {
            (Some(d), _) => d != 0.0 && !d.is_nan(),
            (_, Some(Cell::Text(s))) => !s.is_empty(),
            (_, Some(_)) => true,
            _ => v == V.true_,
        }
    }

    fn strict_equal(&self, a: u64, b: u64) -> bool {
        match (V.as_number(a), V.as_number(b)) {
            (Some(x), Some(y)) => x == y,
            _ => {
                a == b
                    || matches!((self.cell(a), self.cell(b)),
                        (Some(Cell::Text(x)), Some(Cell::Text(y))) if x == y)
            }
        }
    }

    fn equal(&self, a: u64, b: u64) -> bool {
        let nullish = |v| v == V.undefined || v == V.null;
        if nullish(a) || nullish(b) {
            return nullish(a) && nullish(b);
        }
        let object = |v| matches!(self.cell(v), Some(c) if !matches!(c, Cell::Text(_)));
        let text = |v| matches!(self.cell(v), Some(Cell::Text(_)));
        if object(a) || object(b) || (text(a) && text(b)) {
            return self.strict_equal(a, b);
        }
        self.to_number(a) == self.to_number(b)
    }

    fn binary(&mut self, op: Opcode, a: u64, b: u64) -> u64 {
        use Opcode as O;
        if matches!(op, O::Add | O::AddSmi) && (self.cell(a).is_some() || self.cell(b).is_some()) {
            // A text stops at 40 characters, so that a loop can not make one without end.
            let s = self.to_text(a) + &self.to_text(b);
            let s: String = s.chars().take(40).collect();
            return self.text(&s);
        }
        let (x, y) = (self.to_number(a), self.to_number(b));
        let shift = to_int32(y) as u32 & 31;
        V.number(match op {
            O::Add | O::AddSmi | O::Inc => x + y,
            O::Sub | O::SubSmi | O::Dec => x - y,
            O::Mul | O::MulSmi => x * y,
            O::Div | O::DivSmi => x / y,
            O::Mod | O::ModSmi => remainder(x, y),
            O::BitwiseOr | O::BitwiseOrSmi => f64::from(to_int32(x) | to_int32(y)),
            O::BitwiseXor | O::BitwiseXorSmi => f64::from(to_int32(x) ^ to_int32(y)),
            O::BitwiseAnd | O::BitwiseAndSmi => f64::from(to_int32(x) & to_int32(y)),
            O::ShiftLeft | O::ShiftLeftSmi => f64::from(to_int32(x) << shift),
            O::ShiftRight | O::ShiftRightSmi => f64::from(to_int32(x) >> shift),
            O::ShiftRightLogical | O::ShiftRightLogicalSmi => {
                f64::from(to_int32(x) as u32 >> shift)
            }
            _ => panic!("{op:?}"),
        })
    }

    /// The BinaryOp bits of one operand.
    fn class(&self, v: u64) -> BinaryHint {
        if V.is_int32(v) {
            BinaryHint::INT32
        } else if V.as_number(v).is_some() {
            BinaryHint::NUMBER
        } else {
            match self.cell(v) {
                Some(Cell::Text(_)) => BinaryHint::STRING,
                Some(_) => BinaryHint::OTHER,
                None => BinaryHint::ODDBALL,
            }
        }
    }

    fn note_binary(&mut self, slot: u32, a: u64, b: u64, result: u64) {
        let mut bits = self.class(a) | self.class(b);
        if bits == BinaryHint::INT32 && !V.is_int32(result) {
            bits = BinaryHint::INT32_OVERFLOW;
        }
        self.seen.entry(slot).or_default().binary |= bits.bits();
    }

    fn note_compare(&mut self, slot: u32, a: u64, b: u64) {
        let class = |v: u64| {
            if V.is_int32(v) {
                CompareHint::INT32
            } else if V.as_number(v).is_some() {
                CompareHint::NUMBER
            } else if v == V.true_ || v == V.false_ {
                CompareHint::BOOLEAN
            } else {
                match self.cell(v) {
                    None => CompareHint::NULLISH,
                    Some(Cell::Text(_)) => CompareHint::STRING,
                    Some(_) => CompareHint::RECEIVER,
                }
            }
        };
        let (x, y) = (class(a), class(b));
        let numbers = CompareHint::INT32 | CompareHint::NUMBER;
        let bits = if x == y {
            x
        } else if (x | y) == numbers {
            CompareHint::NUMBER
        } else {
            CompareHint::OTHER
        };
        self.seen.entry(slot).or_default().compare |= bits.bits();
    }

    /// The shape of the object `v`.
    pub fn shape_of(&self, v: u64) -> Option<Shape> {
        match self.cell(v)? {
            Cell::Array { kind, .. } => Some(Shape::Array(*kind)),
            Cell::Object(f) => Some(Shape::Keys(f.iter().map(|x| x.0.clone()).collect())),
            _ => None,
        }
    }

    /// The IC entry of a named load: the shapes that the site saw, each with its handler if it is a
    /// field.
    pub fn entry(&self, slot: u32) -> Vec<(Shape, Option<u64>)> {
        let f = &LAYOUT.feedback;
        let handler = |access: &Access| {
            let Access::OwnField { field } = access else {
                return None;
            };
            let (kind, offset) = match field.checked_sub(CAPACITY) {
                None => (f.in_object, LAYOUT.object.fields + 8 * u32::from(*field)),
                Some(k) => (f.out_of_line, LAYOUT.object.slots_data + 8 * u32::from(k)),
            };
            Some(V.int32(kind | (offset << f.shift) as i32))
        };
        let seen = self.seen.get(&slot).map_or(&[][..], |s| &s.shapes);
        let row = |(shape, access): &(Shape, Access)| (shape.clone(), handler(access));
        seen.iter().map(row).collect()
    }

    fn get_named(&mut self, slot: u32, object: u64, name: &str) -> Result<u64, u64> {
        let (value, access) = match self.cell(object) {
            Some(Cell::Array { items, .. }) if name == "length" => {
                (V.int32(items.len() as i32), Some(Access::ArrayLength))
            }
            Some(Cell::Object(fields)) => match fields.iter().position(|f| f.0 == name) {
                Some(i) => (fields[i].1, Some(Access::OwnField { field: i as u16 })),
                None => (V.undefined, Some(Access::Missing { depth: 1 })),
            },
            Some(Cell::Text(s)) if name == "length" => (V.int32(s.len() as i32), None),
            None if object == V.undefined || object == V.null => {
                return Err(self.error("no properties"));
            }
            _ => (V.undefined, None),
        };
        if let (Some(shape), Some(access)) = (self.shape_of(object), access) {
            let seen = &mut self.seen.entry(slot).or_default().shapes;
            if !seen.iter().any(|s| s.0 == shape) {
                seen.push((shape, access));
            }
        }
        Ok(value)
    }

    fn note_keyed(&mut self, slot: u32, object: u64, key: u64, store: bool) {
        let index = V.is_int32(key).then_some(key as u32 as i32);
        let mut hint = KeyedHint::EMPTY;
        let mut kinds = ElementsKindSet::EMPTY;
        match self.cell(object) {
            Some(Cell::Array { kind, items, .. }) => {
                hint |= KeyedHint::ARRAY;
                if let Some(i) = index {
                    kinds = kinds.union(ElementsKindSet::of(*kind));
                    match usize::try_from(i).ok().and_then(|i| items.get(i)) {
                        None => hint |= KeyedHint::OUT_OF_BOUNDS,
                        Some(None) => hint |= KeyedHint::HOLE,
                        Some(Some(_)) => {}
                    }
                }
            }
            Some(Cell::Text(_)) => hint |= KeyedHint::STRING,
            Some(_) => hint |= KeyedHint::OBJECT,
            None => hint |= KeyedHint::PRIMITIVE,
        }
        let keys = match (index, self.cell(key)) {
            (Some(0..), _) => KeySet::INDEX,
            (_, Some(Cell::Text(_))) => KeySet::NAME,
            _ => KeySet::OTHER,
        };
        let k = &mut self.seen.entry(slot).or_default().keyed;
        if store {
            k.property.state = IcState::Monomorphic;
        }
        k.keys |= keys;
        k.hint |= hint;
        k.kinds = k.kinds.union(kinds);
    }

    fn index(&self, key: u64) -> Option<usize> {
        let d = V.as_number(key)?;
        (V.is_int32(V.number(d)) && d >= 0.0).then_some(d as usize)
    }

    fn get_keyed(&mut self, slot: u32, object: u64, key: u64) -> Result<u64, u64> {
        self.note_keyed(slot, object, key, false);
        if object == V.undefined || object == V.null {
            return Err(self.error("no elements"));
        }
        let at = self.index(key);
        Ok(match (self.cell(object), at) {
            (Some(Cell::Array { items, .. }), Some(i)) => {
                items.get(i).copied().flatten().unwrap_or(V.undefined)
            }
            (Some(Cell::Object(f)), _) => {
                let name = self.to_text(key);
                f.iter().find(|x| x.0 == name).map_or(V.undefined, |x| x.1)
            }
            (Some(Cell::Array { items, .. }), _) if self.to_text(key) == "length" => {
                V.int32(items.len() as i32)
            }
            _ => V.undefined,
        })
    }

    fn set_keyed(&mut self, slot: u32, object: u64, key: u64, value: u64) -> Result<(), u64> {
        self.note_keyed(slot, object, key, true);
        if object == V.undefined || object == V.null {
            return Err(self.error("no elements"));
        }
        let at = self.index(key);
        let name = self.to_text(key);
        match (self.cell_mut(object), at) {
            (Some(Cell::Array { frozen: true, .. }), _) => {}
            (Some(Cell::Array { kind, items, .. }), Some(i)) => {
                assert!(i <= items.len() + 64, "a sparse store");
                let holes = i > items.len();
                while items.len() <= i {
                    items.push(None);
                }
                items[i] = Some(value);
                *kind = kind_with(*kind, value, holes);
            }
            (Some(Cell::Object(f)), _) => match f.iter_mut().find(|x| x.0 == name) {
                Some(x) => x.1 = value,
                None => f.push((name, value)),
            },
            _ => {}
        }
        Ok(())
    }

    fn slot_of(&mut self, context: u64, depth: u32, index: u32) -> Option<&mut u64> {
        let mut c = context;
        for _ in 0..depth {
            match self.cell(c)? {
                Cell::Context { previous, .. } => c = *previous,
                _ => return None,
            }
        }
        match self.cell_mut(c)? {
            Cell::Context { slots, .. } => slots.get_mut(index as usize),
            _ => None,
        }
    }

    fn call_native(&mut self, callee: u64, args: &[u64]) -> Result<u64, u64> {
        let Some(&Cell::Native(native)) = self.cell(callee) else {
            return Err(self.error("not a function"));
        };
        let first = args.first().copied().unwrap_or(V.undefined);
        match native {
            Native::Id => {
                let args: Vec<_> = args.iter().map(|&v| self.show(v)).collect();
                self.log.push(args.join(" "));
                Ok(first)
            }
            Native::Boom => Err(first),
            Native::Spoil => {
                let x = self.text("x");
                match self.cell_mut(first) {
                    Some(Cell::Array { kind, items, .. }) => {
                        *kind = ElementsKind::PackedElements;
                        *items = vec![Some(x)];
                    }
                    Some(Cell::Object(f)) if !f.is_empty() => f[0].1 = x,
                    _ => {}
                }
                Ok(V.undefined)
            }
            Native::Grow => {
                if let Some(Cell::Array { items, .. }) = self.cell_mut(first) {
                    items.push(Some(V.int32(7)));
                }
                Ok(first)
            }
            Native::Bump => {
                let context = self.context;
                let slot = self.slot_of(context, 0, 0).expect("a context");
                *slot = V.int32(*slot as u32 as i32 + 1);
                Ok(V.undefined)
            }
        }
    }

    /// The instruction itself.
    fn exec(
        &mut self,
        insn: &ep9_bytecode::Instruction<'_>,
        acc: u64,
        frame: &mut Slots,
    ) -> Result<Go, u64> {
        use Opcode as O;
        let op = insn.opcode;
        if ep9_opt::effects::reads_acc(op) {
            assert_ne!(acc, POISON, "{op:?} reads an accumulator that is not there");
        }
        let get = |frame: &Slots, r: Register| {
            let v = frame.get(r).expect("a register");
            assert_ne!(v, POISON, "{op:?} reads {r}, which is not there");
            v
        };
        let reg = |frame: &Slots, i: usize| get(frame, insn.register(i));
        let boolean = |b| Ok(Go::Next(V.boolean(b)));
        let jump = |b: bool| {
            Ok(if b {
                Go::At(insn.jump_target().expect("a target"), acc)
            } else {
                Go::Next(acc)
            })
        };
        let nullish = acc == V.undefined || acc == V.null;
        let v = match op {
            O::LdaZero => V.int32(0),
            O::LdaSmi => V.int32(insn.signed(0)),
            O::LdaUndefined => V.undefined,
            O::LdaNull => V.null,
            O::LdaTheHole => V.hole,
            O::LdaTrue => V.true_,
            O::LdaFalse => V.false_,
            O::LdaConstant => self.constant(insn.unsigned(0)),
            O::Ldar => reg(frame, 0),
            O::Star => {
                frame.set(insn.register(0), acc);
                acc
            }
            O::Mov => {
                let v = reg(frame, 0);
                frame.set(insn.register(1), v);
                acc
            }
            O::LdaGlobal => {
                let name = self.name(insn.unsigned(0));
                match T0::native(&name) {
                    Some(f) => f,
                    None if name == "undefined" => V.undefined,
                    None if name == "NaN" => V.number(f64::NAN),
                    None if name == "Infinity" => V.number(f64::INFINITY),
                    None => return Err(self.error(&format!("{name} is not defined"))),
                }
            }
            O::LdaCurrentContext => self.context,
            O::LdaCurrentContextSlot
            | O::LdaImmutableCurrentContextSlot
            | O::LdaCurrentContextSlotStar => {
                let v = *self
                    .slot_of(self.context, 0, insn.unsigned(0))
                    .expect("a slot");
                if op == O::LdaCurrentContextSlotStar {
                    frame.set(insn.register(1), v);
                }
                v
            }
            O::LdaContextSlot | O::LdaImmutableContextSlot | O::LdaContextSlotStar => {
                let c = reg(frame, 0);
                let v = *self
                    .slot_of(c, insn.unsigned(2), insn.unsigned(1))
                    .expect("a slot");
                if op == O::LdaContextSlotStar {
                    frame.set(insn.register(3), v);
                }
                v
            }
            O::StaCurrentContextSlot => {
                *self
                    .slot_of(self.context, 0, insn.unsigned(0))
                    .expect("a slot") = acc;
                acc
            }
            O::StaContextSlot => {
                let c = reg(frame, 0);
                *self
                    .slot_of(c, insn.unsigned(2), insn.unsigned(1))
                    .expect("a slot") = acc;
                acc
            }
            O::CreateFunctionContext | O::CreateBlockContext | O::CreateCatchContext => {
                let previous = self.context;
                let mut slots = vec![V.hole; 8];
                if op == O::CreateFunctionContext {
                    slots = vec![V.undefined; 8];
                }
                if op == O::CreateCatchContext {
                    slots[0] = reg(frame, 0);
                }
                self.add(Cell::Context { previous, slots })
            }
            O::PushContext => {
                frame.set(insn.register(0), self.context);
                self.context = acc;
                acc
            }
            O::PopContext => {
                self.context = reg(frame, 0);
                acc
            }
            O::SetPendingMessage => V.undefined,
            O::GetNamedProperty | O::GetNamedPropertyStar => {
                let name = self.name(insn.unsigned(1));
                let v = self.get_named(insn.unsigned(2), reg(frame, 0), &name)?;
                if op == O::GetNamedPropertyStar {
                    frame.set(insn.register(3), v);
                }
                v
            }
            O::SetNamedProperty => {
                let (object, name) = (reg(frame, 0), self.name(insn.unsigned(1)));
                match self.cell_mut(object) {
                    Some(Cell::Object(f)) => match f.iter_mut().find(|x| x.0 == name) {
                        Some(x) => x.1 = acc,
                        None => f.push((name, acc)),
                    },
                    None => return Err(self.error("no properties")),
                    _ => {}
                }
                POISON
            }
            O::GetKeyedProperty => self.get_keyed(insn.unsigned(1), reg(frame, 0), acc)?,
            O::SetKeyedProperty => {
                let (object, key) = (reg(frame, 0), reg(frame, 1));
                self.set_keyed(insn.unsigned(2), object, key, acc)?;
                POISON
            }
            O::CreateEmptyArrayLiteral => self.array(ElementsKind::PackedInt32, &[]),
            O::Add
            | O::Sub
            | O::Mul
            | O::Div
            | O::Mod
            | O::BitwiseOr
            | O::BitwiseXor
            | O::BitwiseAnd
            | O::ShiftLeft
            | O::ShiftRight
            | O::ShiftRightLogical => {
                let left = reg(frame, 0);
                let v = self.binary(op, left, acc);
                self.note_binary(insn.unsigned(1), left, acc, v);
                v
            }
            O::AddSmi
            | O::SubSmi
            | O::MulSmi
            | O::DivSmi
            | O::ModSmi
            | O::BitwiseOrSmi
            | O::BitwiseXorSmi
            | O::BitwiseAndSmi
            | O::ShiftLeftSmi
            | O::ShiftRightSmi
            | O::ShiftRightLogicalSmi => {
                let right = V.int32(insn.signed(0));
                let v = self.binary(op, acc, right);
                self.note_binary(insn.unsigned(1), acc, right, v);
                v
            }
            O::Inc | O::Dec => {
                let one = V.int32(1);
                // `++` never makes a string.
                let n = V.number(self.to_number(acc));
                let v = self.binary(op, n, one);
                self.note_binary(insn.unsigned(0), acc, one, v);
                v
            }
            O::Negate | O::BitwiseNot | O::ToNumber | O::ToNumeric => {
                let d = self.to_number(acc);
                let bits = self.class(acc).bits();
                self.seen.entry(insn.unsigned(0)).or_default().binary |= bits;
                V.number(match op {
                    O::Negate => -d,
                    O::BitwiseNot => f64::from(!to_int32(d)),
                    _ => d,
                })
            }
            O::ToBoolean => return boolean(self.truth(acc)),
            O::ToBooleanLogicalNot => return boolean(!self.truth(acc)),
            O::LogicalNot => {
                assert!(acc == V.true_ || acc == V.false_);
                return boolean(acc == V.false_);
            }
            O::TestEqual
            | O::TestEqualStrict
            | O::TestLessThan
            | O::TestGreaterThan
            | O::TestLessThanOrEqual
            | O::TestGreaterThanOrEqual => {
                let left = reg(frame, 0);
                self.note_compare(insn.unsigned(1), left, acc);
                let (x, y) = (self.to_number(left), self.to_number(acc));
                return boolean(match op {
                    O::TestEqual => self.equal(left, acc),
                    O::TestEqualStrict => self.strict_equal(left, acc),
                    O::TestLessThan => x < y,
                    O::TestGreaterThan => x > y,
                    O::TestLessThanOrEqual => x <= y,
                    _ => x >= y,
                });
            }
            O::TestReferenceEqual => return boolean(reg(frame, 0) == acc),
            O::TestUndetectable => return boolean(nullish),
            O::TestNull => return boolean(acc == V.null),
            O::TestUndefined => return boolean(acc == V.undefined),
            O::CallProperty0 => self.call_native(reg(frame, 0), &[])?,
            O::CallProperty1 => self.call_native(reg(frame, 0), &[reg(frame, 2)])?,
            O::CallUndefinedReceiver0 => self.call_native(reg(frame, 0), &[])?,
            O::CallUndefinedReceiver1 => self.call_native(reg(frame, 0), &[reg(frame, 1)])?,
            O::CallUndefinedReceiver2 => {
                self.call_native(reg(frame, 0), &[reg(frame, 1), reg(frame, 2)])?
            }
            O::CallUndefinedReceiver => {
                let first = insn.register(1).to_operand();
                let args: Vec<u64> = (0..insn.unsigned(2) as i32)
                    .map(|i| get(frame, Register::from_operand(first + i)))
                    .collect();
                self.call_native(reg(frame, 0), &args)?
            }
            O::JumpLoop => {
                return Ok(Go::At(insn.jump_target().expect("a target"), POISON));
            }
            O::Jump => return jump(true),
            O::JumpIfTrue => return jump(acc == V.true_),
            O::JumpIfFalse => return jump(acc == V.false_),
            O::JumpIfToBooleanTrue => return jump(self.truth(acc)),
            O::JumpIfToBooleanFalse => return jump(!self.truth(acc)),
            O::JumpIfNull => return jump(acc == V.null),
            O::JumpIfNotNull => return jump(acc != V.null),
            O::JumpIfUndefined => return jump(acc == V.undefined),
            O::JumpIfNotUndefined => return jump(acc != V.undefined),
            O::JumpIfUndefinedOrNull => return jump(nullish),
            O::SwitchOnSmi => {
                let Constant::JumpTable(table) = &self.f.constants[insn.unsigned(0) as usize]
                else {
                    panic!("no table");
                };
                let i = i64::from(acc as u32 as i32) - i64::from(insn.signed(1));
                let to = usize::try_from(i).ok().and_then(|i| table.get(i));
                return Ok(match to {
                    Some(&d) if V.is_int32(acc) => Go::At(insn.offset + d, acc),
                    _ => Go::Next(acc),
                });
            }
            O::Throw | O::ReThrow => return Err(acc),
            O::Return => return Ok(Go::Return(acc)),
            O::ThrowReferenceErrorIfHole => {
                if acc == V.hole {
                    return Err(self.error("before its declaration"));
                }
                acc
            }
            _ => panic!("{op:?} is not in the small T0"),
        };
        Ok(Go::Next(v))
    }

    /// Constant `i` as a Value.
    pub fn constant(&mut self, i: u32) -> u64 {
        match &self.f.constants[i as usize] {
            Constant::Number(n) => V.number(n.value()),
            Constant::String(id) => {
                let s = words(self.unit.unit().string(*id));
                self.text(&s)
            }
            c => panic!("{c:?} is not in the small T0"),
        }
    }
}

fn words(s: &UnitString) -> String {
    String::from_utf16_lossy(&s.to_utf16())
}

/// The kind of an array of `kind` after `value` is stored.
fn kind_with(kind: ElementsKind, value: u64, holes: bool) -> ElementsKind {
    use ElementsKind::*;
    let double = V.as_number(value).is_some() && !V.is_int32(value);
    let new = match kind {
        PackedInt32 | HoleyInt32 if V.is_int32(value) => kind,
        PackedInt32 if double => PackedDouble,
        HoleyInt32 if double => HoleyDouble,
        PackedDouble | HoleyDouble if V.as_number(value).is_some() => kind,
        PackedInt32 | PackedDouble | PackedElements => PackedElements,
        _ => HoleyElements,
    };
    match new {
        PackedInt32 if holes => HoleyInt32,
        PackedDouble if holes => HoleyDouble,
        PackedElements if holes => HoleyElements,
        k => k,
    }
}

fn describe(shape: &Shape) -> ShapeDesc {
    let keys: Vec<_> = match shape {
        Shape::Array(_) => Vec::new(),
        Shape::Keys(keys) => keys
            .iter()
            .map(|k| {
                let k = UnitString::new(k);
                (
                    KeyRef::String(k),
                    PropAttrs::WRITABLE | PropAttrs::ENUMERABLE | PropAttrs::CONFIGURABLE,
                )
            })
            .collect(),
    };
    ShapeDesc {
        proto: ProtoRef::Unknown,
        kind: match shape {
            Shape::Array(_) => ObjectKind::Array,
            Shape::Keys(_) => ObjectKind::Ordinary,
        },
        elements: Some(match shape {
            Shape::Array(kind) => *kind,
            Shape::Keys(_) => ElementsKind::PackedInt32,
        }),
        flags: ShapeFlags::EXTENSIBLE,
        capacity: CAPACITY,
        fields: vec![FieldHint::default(); keys.len()],
        keys,
    }
}

impl Host for T0<'_> {
    fn step(&mut self, bc: u32, acc: Option<u64>, frame: &mut Slots) -> Option<Did> {
        self.table_calls += 1;
        Some(match self.one(bc, acc.unwrap_or(POISON), frame) {
            None => Did::Gone,
            Some((_, Go::Next(v))) => Did::Next(v),
            Some((_, Go::At(bc, acc))) => Did::At { bc, acc },
            Some((_, Go::Return(_))) => panic!("a step of Return"),
        })
    }

    fn shape(&mut self, v: u64, word: u32, handler: u64) -> Option<bool> {
        let f = &LAYOUT.feedback;
        assert_eq!(word % (f.slot_size / 8), f.key / 8);
        let slot = word / (f.slot_size / 8);
        let have = self.shape_of(v);
        // The IC entry holds the shapes that the site saw, with the place of the field in each.
        let entry = self.entry(slot);
        Some(
            entry
                .iter()
                .any(|(shape, h)| Some(shape) == have.as_ref() && *h == Some(handler)),
        )
    }

    fn array(&mut self, v: u64) -> Option<Option<ArrayInfo>> {
        Some(match self.cell(v) {
            Some(Cell::Array { kind, frozen, .. }) => Some(ArrayInfo {
                kind: *kind,
                frozen: *frozen,
            }),
            _ => None,
        })
    }

    fn field(&mut self, object: u64, offset: u32, out_of_line: bool) -> Option<u64> {
        let i = if out_of_line {
            (offset - LAYOUT.object.slots_data) / 8 + u32::from(CAPACITY)
        } else {
            (offset - LAYOUT.object.fields) / 8
        };
        match self.cell(object) {
            Some(Cell::Object(f)) => f.get(i as usize).map(|x| x.1),
            _ => None,
        }
    }

    fn length(&mut self, array: u64) -> Option<i32> {
        match self.cell(array) {
            Some(Cell::Array { items, .. }) => Some(items.len() as i32),
            _ => None,
        }
    }

    fn element(&mut self, array: u64, index: i32) -> Option<Option<u64>> {
        match self.cell(array) {
            Some(Cell::Array { items, .. }) => {
                let i = usize::try_from(index).ok();
                Some(i.and_then(|i| items.get(i)).copied().flatten())
            }
            _ => None,
        }
    }

    fn store(&mut self, array: u64, index: i32, value: u64) -> Option<Stored> {
        let Some(Cell::Array { kind, items, .. }) = self.cell_mut(array) else {
            return None;
        };
        let at = usize::try_from(index).ok().and_then(|i| items.get_mut(i));
        Some(match at {
            Some(Some(_)) if kind_with(*kind, value, false) != *kind => Stored::Slow,
            Some(Some(item)) => {
                *item = value;
                Stored::Done
            }
            _ => Stored::Leaves,
        })
    }

    fn context_slot(&mut self, context: u64, depth: u32, index: u32) -> Option<Option<u64>> {
        Some(self.slot_of(context, depth, index).copied())
    }

    fn frame_word(&mut self, word: FrameWord) -> Option<u64> {
        (word == FrameWord::Context).then_some(self.context)
    }

    fn unit_const(&mut self, i: u32) -> Option<u64> {
        Some(self.constant(i))
    }
}

/// ToInt32 of any double, by its bits.
pub fn to_int32(d: f64) -> i32 {
    let bits = d.to_bits();
    let exponent = (bits >> 52 & 0x7FF) as i32 - 1075;
    let mantissa = (bits & ((1 << 52) - 1)) | 1 << 52;
    let low = match exponent {
        // An infinity, a NaN, or a multiple of 2^32.
        32.. => 0,
        0..=31 => (mantissa << exponent) as u32,
        -52..=-1 => (mantissa >> -exponent) as u32,
        _ => 0,
    };
    if d.is_sign_negative() {
        low.wrapping_neg() as i32
    } else {
        low as i32
    }
}

/// `a % b` of JS, exact, with no floating point remainder: long division on the bits.
pub fn remainder(a: f64, b: f64) -> f64 {
    if a.is_nan() || a.is_infinite() || b.is_nan() || b == 0.0 {
        return f64::NAN;
    }
    let (mut x, y) = (a.abs(), b.abs());
    if b.is_infinite() || x < y {
        return a;
    }
    // Each step takes away the largest y * 2^k that is not above x. The double of `t` is exact, and so
    // is `x - t`, because t is between x / 2 and x.
    while x >= y {
        let mut t = y;
        while t <= x - t {
            t *= 2.0;
        }
        x -= t;
    }
    if a.is_sign_negative() { -x } else { x }
}

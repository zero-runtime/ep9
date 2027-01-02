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
//! It has numbers, strings, plain objects (`object.rs`), arrays, contexts, a global object, the record of
//! the scripts, two prototypes, some native functions and `Math`. What it does not have is a panic, so a
//! test cannot pass by a hole in it.
//!
//! The functions of the script are globals, and it runs them too, each with its own feedback. A function
//! `get_x` or `set_x` is also the getter or the setter of the property `x` of the first prototype.

use std::collections::{BTreeMap, BTreeSet};

use ep9_bytecode::{
    Constant, FeedbackSlotKind, Function, FunctionFlags, FunctionKind, Instructions, Oddball,
    Opcode, Register, RuntimeId, UnitString, VerifiedUnit, decode_at,
};
use ep9_facts::*;
use ep9_opt::effects::for_each_read;
use ep9_opt::ir::eval::{
    Args, ArrayInfo, End, Host, Options, POISON, Slots, Stored, T0 as Did, run,
};
use ep9_opt::ir::{FieldAt, FloatCall, FrameWord, Graph, RealmCell, Stores};
use ep9_opt::request::{LiveIds, MathFn};

use super::object::{Hold, How, Live, Object, Shape, Site, Tables};
use super::{LAYOUT, V, no_facts};

/// True if an instruction of `f` reads the receiver.
fn reads_receiver(f: &Function) -> bool {
    let mut reads = false;
    for insn in Instructions::new(&f.bytecode) {
        for_each_read(&insn.expect("verified"), |r| reads |= r.is_receiver());
    }
    reads
}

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
    /// `poke()`: adds 1 to the field `k` of the first prototype. No shape changes.
    Poke,
    /// `extend()`: a new field in the first prototype.
    Extend,
    /// `setter()`: the first prototype gets an accessor `w`.
    Setter,
    /// `drop(o)`: takes the first property away; the object is a dictionary then.
    Drop,
    /// `freeze(o)`: no new property, and no store.
    Freeze,
    /// `reproto(o)`: the other prototype.
    Reproto,
    /// `hide()`: the scripts get a binding `gx`, which hides the global property.
    Hide,
    /// `shadow()`: the first prototype gets the fields `n`, which the second one has, and `none`, which no
    /// object has.
    Shadow,
    /// `redefine()`: each accessor of the first prototype gets other functions: `id` as the getter and the
    /// setter. No shape changes.
    Redefine,
    /// `retune()`: `Math.floor` is `Math.ceil`, and `Math.max` is `id`.
    Retune,
    /// `reform(f)`: the function `f` gets a new object as its `prototype`.
    Reform,
    /// `slow(f)`: the function `f` is in dictionary mode.
    Slow,
    /// `relink()`: each method of the script on the first prototype is the next one. No shape changes.
    Relink,
    /// A function of `Math`.
    Math(MathFn),
    ParseInt,
    /// `charCodeAt`, a method of the first prototype.
    CharCodeAt,
}

const NATIVES: [(&str, Native); 13] = [
    ("id", Native::Id),
    ("boom", Native::Boom),
    ("spoil", Native::Spoil),
    ("grow", Native::Grow),
    ("bump", Native::Bump),
    ("poke", Native::Poke),
    ("extend", Native::Extend),
    ("setter", Native::Setter),
    ("drop", Native::Drop),
    ("freeze", Native::Freeze),
    ("reproto", Native::Reproto),
    ("hide", Native::Hide),
    ("shadow", Native::Shadow),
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
    /// A plain object.
    Object(Object),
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
    /// A function of the script.
    Function(u32),
    /// The getter and the setter of an accessor. It never changes.
    Pair([u64; 2]),
    /// A symbol. The small T0 has a test of it and no other operation.
    Symbol,
    /// A BigInt with this number of digits, for a test too: `0n` has none.
    Big(u32),
}

impl Cell {
    /// True for an object: what is no string, no symbol and no BigInt.
    fn is_object(&self) -> bool {
        !matches!(self, Cell::Text(_) | Cell::Symbol | Cell::Big(_))
    }
}

/// The names of the functions of the world that came later: they have the last cells.
const MORE: [(&str, Native); 7] = [
    ("redefine", Native::Redefine),
    ("retune", Native::Retune),
    ("relink", Native::Relink),
    ("parseInt", Native::ParseInt),
    ("charCodeAt", Native::CharCodeAt),
    ("reform", Native::Reform),
    ("slow", Native::Slow),
];
/// The most calls in each other.
const DEEP: u32 = 30;

/// The fields in a plain object.
pub const CAPACITY: u16 = 2;

/// What one site saw.
#[derive(Clone, Debug, Default)]
struct Seen {
    binary: u8,
    compare: u16,
    keyed: KeyedFacts,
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
    /// The function that runs: the one under test, or one that it calls.
    pub f: &'a Function,
    /// The first slot of its feedback in the tables: 0 for the function under test ([`base`]).
    base: u32,
    /// The arguments of the running call, also those with no register.
    args: Vec<u64>,
    /// The calls in each other.
    depth: u32,
    /// The first context.
    outer: u64,
    /// The cells that every world has: a row names no other one.
    pub known: u64,
    /// The pairs of the accessors, by their names.
    pub pairs: BTreeMap<String, u64>,
    /// The `prototype` of each constructor of the script: a function whose name starts with a capital. A
    /// function `P_sum` is the method `sum` on that of `P`.
    pub prototypes: BTreeMap<u64, u64>,
    /// The functions in dictionary mode.
    pub slow: BTreeSet<u64>,
    /// The function that runs, and its new.target.
    callee: [u64; 2],
    /// The cells; the Value of cell i is `0x1010 + 16 i`.
    pub heap: Vec<Cell>,
    /// The current context.
    pub context: u64,
    seen: BTreeMap<u32, Seen>,
    /// The shapes, the validity cells and the rows of the property sites.
    pub tables: Tables,
    /// The first prototype, whose prototype is the second one, and the third one, which only a script with a
    /// function `top_..` has; the global object; the record.
    pub protos: [u64; 3],
    pub global: u64,
    pub record: u64,
    /// The calls of `id` and of the accessors.
    pub log: Vec<String>,
    /// The exception that ended the frame.
    pub thrown: Option<u64>,
    steps: u32,
    /// Instructions that the graph ran in T0.
    pub table_calls: u32,
    /// The guards that failed in [`T0::graph`].
    pub exits: u32,
}

/// The most instructions of a run.
const STEPS: u32 = 200_000;

impl<'a> T0<'a> {
    /// Function `function` of `unit`, with two contexts around it: slot 0 of the inner one is 10, and
    /// of the outer one 20; the slots 1 are the hole. The cells that every world has come first, so they
    /// have one Value in all worlds.
    pub fn new(unit: &'a VerifiedUnit, function: u32) -> T0<'a> {
        let mut t = T0 {
            unit,
            function,
            f: &unit.unit().functions[function as usize],
            base: 0,
            args: Vec::new(),
            depth: 0,
            outer: 0,
            known: 0,
            pairs: BTreeMap::new(),
            prototypes: BTreeMap::new(),
            slow: BTreeSet::new(),
            callee: [V.undefined; 2],
            heap: Vec::new(),
            context: 0,
            seen: BTreeMap::new(),
            tables: Tables::default(),
            protos: [0; 3],
            global: 0,
            record: 0,
            log: Vec::new(),
            thrown: None,
            steps: 0,
            table_calls: 0,
            exits: 0,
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
        let s = t.text("far");
        let own = |proto: u64, fields: &[(&str, u64)]| {
            Cell::Object(Object {
                own: true,
                ..Object::new(proto, fields)
            })
        };
        let id = T0::native("id").expect("id");
        let far = t.add(own(
            V.null,
            &[("deep", s), ("n", V.number(2.5)), ("far", id)],
        ));
        let near = [("k", V.int32(5)), ("m", id), ("p", V.int32(9))];
        let near = t.add(own(far, &near));
        t.protos = [near, far, 0];
        let mut fields: Vec<(&str, u64)> = vec![("gx", V.int32(3)), ("gy", V.number(1.5))];
        let native = |n: &(&'static str, Native)| (n.0, T0::native(n.0).expect("a function"));
        fields.extend(NATIVES.iter().map(native));
        fields.extend([
            ("undefined", V.undefined),
            ("NaN", V.number(f64::NAN)),
            ("Infinity", V.number(f64::INFINITY)),
        ]);
        t.global = t.add(own(V.null, &fields));
        t.record = t.add(own(V.null, &[("lx", V.int32(4)), ("later", V.hole)]));
        t.outer = context;
        t.library(own);
        t
    }

    /// The functions that came later: `Math`, those of the script, and their accessors.
    fn library(&mut self, own: impl Fn(u64, &[(&str, u64)]) -> Cell) {
        let math: Vec<(&str, u64)> = math_functions()
            .map(|(name, f)| (name, self.add(Cell::Native(Native::Math(f)))))
            .collect();
        let math = self.add(own(V.null, &math));
        let global = self.global;
        self.append(global, "Math", math);
        for (name, n) in MORE {
            let v = self.add(Cell::Native(n));
            let owner = if n == Native::CharCodeAt {
                self.protos[0]
            } else {
                global
            };
            self.append(owner, name, v);
        }
        let mut pairs: BTreeMap<String, [u64; 2]> = BTreeMap::new();
        for (i, f) in self.unit.unit().functions.iter().enumerate() {
            let (Some(name), Some(parent)) = (f.name, f.parent) else {
                continue;
            };
            let name = words(self.unit.unit().string(name));
            // A function in another one has the first context here, so its variable k is the slot k of it.
            if parent.0 != 0 && !name.starts_with("in_") {
                continue;
            }
            let v = self.add(Cell::Function(i as u32));
            self.append(global, &name, v);
            if name.starts_with(char::is_uppercase) {
                match name.split_once('_') {
                    None => {
                        let proto = self.add(own(self.protos[0], &[]));
                        self.prototypes.insert(v, proto);
                    }
                    Some((of, method)) => {
                        let of = self.function(of).expect("the constructor comes first");
                        self.append(self.prototypes[&of], method, v);
                    }
                }
            }
            // Only a script with a method for it has the third prototype.
            if name.starts_with("top_") && self.protos[2] == 0 {
                self.protos[2] = self.add(own(V.null, &[]));
            }
            for (proto, start) in self.protos.into_iter().zip(["any_", "far_", "top_"]) {
                if let Some(x) = name.strip_prefix(start) {
                    self.append(proto, x, v);
                }
            }
            for (k, start) in ["get_", "set_"].into_iter().enumerate() {
                if let Some(x) = name.strip_prefix(start) {
                    pairs.entry(x.to_string()).or_insert([V.undefined; 2])[k] = v;
                }
            }
        }
        for (name, pair) in pairs {
            let pair = self.add(Cell::Pair(pair));
            let near = self.protos[0];
            self.append(near, &name, pair);
            self.pairs.insert(name, pair);
        }
        self.known = 0x1010 + 16 * self.heap.len() as u64;
    }

    /// The function `name` of the world.
    pub fn function(&self, name: &str) -> Option<u64> {
        let global = self.object_at(self.global)?;
        let math = self.object_at(global.values[global.find("Math")?])?;
        let find = |o: &Object| Some(o.values[o.find(name)?]);
        find(global).or_else(|| find(math))
    }

    /// The function of the global `name`.
    pub fn native(name: &str) -> Option<u64> {
        let i = NATIVES.iter().position(|n| n.0 == name)?;
        Some(0x1010 + 16 * i as u64)
    }

    /// The same function with what its sites saw, in a new world.
    pub fn fresh(&self) -> T0<'a> {
        let mut t = T0 {
            seen: self.seen.clone(),
            tables: self.tables.clone(),
            ..T0::new(self.unit, self.function)
        };
        // The world of the training may have had other prototypes.
        t.settle();
        t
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

    /// An object with these fields and this prototype.
    pub fn object(&mut self, proto: u64, fields: &[(&str, u64)]) -> u64 {
        let v = self.add(Cell::Object(Object::new(proto, &[])));
        for &(name, value) in fields {
            self.append(v, name, value);
        }
        v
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

    pub fn cell_mut(&mut self, v: u64) -> Option<&mut Cell> {
        self.cell(v)?;
        self.heap.get_mut(((v - 0x1010) / 16) as usize)
    }

    /// `v` as text in an object or an array, which can have itself in it: a cell of these two kinds is its
    /// number among those of its kind, because a repeated instruction can make one more string. In a script with
    /// constructors it is what it holds, up to a depth: a graph makes no object that nobody can see.
    fn show_in(&self, v: u64, depth: u32) -> String {
        if !self.prototypes.is_empty() {
            return if depth == 4 {
                "..".to_string()
            } else {
                self.show_at(v, depth + 1)
            };
        }
        let count = |kind: fn(&Cell) -> bool| {
            let before = &self.heap[..((v - 0x1010) / 16) as usize];
            before.iter().filter(|c| kind(c)).count()
        };
        match self.cell(v) {
            Some(Cell::Object(_)) => format!("object {}", count(|c| matches!(c, Cell::Object(_)))),
            Some(Cell::Array { .. }) => {
                format!("array {}", count(|c| matches!(c, Cell::Array { .. })))
            }
            _ => self.show(v),
        }
    }

    /// `v` with what it holds, as text: two runs with equal texts have the same result.
    pub fn show(&self, v: u64) -> String {
        self.show_at(v, 0)
    }

    fn show_at(&self, v: u64, depth: u32) -> String {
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
            Some(Cell::Function(i)) => format!("function {i}"),
            Some(Cell::Symbol) => "symbol".to_string(),
            Some(Cell::Big(digits)) => format!("a BigInt of {digits} digits"),
            Some(Cell::Pair(p)) => format!("pair {}, {}", self.show(p[0]), self.show(p[1])),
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
            Some(Cell::Object(o)) => {
                // A prototype is shown by its cell: it is in no field.
                let proto = self.protos.iter().position(|&p| p == o.proto);
                let mut f: Vec<_> = proto.map(|i| format!("[{i}]")).into_iter().collect();
                f.extend(o.closed.then(|| "closed".to_string()));
                f.extend(o.dictionary.then(|| "dictionary".to_string()));
                for (k, &v) in o.keys.iter().zip(&o.values) {
                    let how = if k.how == How::Data {
                        String::new()
                    } else {
                        format!(" ({:?})", k.how)
                    };
                    let v = self.show_in(v, depth);
                    f.push(format!("{}{how}: {v}", k.name));
                }
                format!("{{{}}}", f.join(", "))
            }
            Some(Cell::Array { kind, items, .. }) => {
                let i: Vec<_> = items
                    .iter()
                    .map(|v| v.map_or("-".to_string(), |v| self.show_in(v, depth)))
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

    /// The facts of the runs up to now, as the exporter of the VM makes them, with the live ids and
    /// their cells. The rows of a function that the graph can take in are in `bodies`.
    pub fn facts(&self) -> Facts {
        let mut all = Facts {
            facts: no_facts(),
            ids: LiveIds::default(),
            holds: Vec::new(),
            bodies: Vec::new(),
        };
        let mut live = Live::default();
        self.facts_of(self.function, &mut all.facts, &mut live);
        all.ids = std::mem::take(&mut live.ids);
        let mut done = 0;
        while let Some(&body) = live.bodies.get(done) {
            done += 1;
            // The function under test can call itself: its facts are there.
            let mut none = no_facts();
            let to = if body == self.function {
                &mut none
            } else {
                &mut all.facts
            };
            self.facts_of(body, to, &mut live);
            all.bodies.push((body, std::mem::take(&mut live.ids)));
        }
        all.ids.holders = live.holders;
        all.holds = live.holds;
        all
    }

    fn facts_of(&self, function: u32, facts: &mut FactSnapshot, live: &mut Live) {
        let f = &self.unit.unit().functions[function as usize];
        let base = base(self.function, function);
        for (slot, fact) in self.live(f, base, live) {
            facts.insert(function, slot, fact).expect("a good fact");
        }
        for (slot, kind) in f.feedback_slots.iter().enumerate() {
            let slot = slot as u32;
            let seen = self.seen.get(&(base + slot)).cloned().unwrap_or_default();
            let fact = match kind {
                FeedbackSlotKind::BinaryOp => SlotFacts::BinaryOp(
                    BinaryHint::from_bits_truncate(seen.binary) | BinaryHint::INT32,
                ),
                FeedbackSlotKind::CompareOp => SlotFacts::CompareOp(
                    CompareHint::from_bits_truncate(seen.compare) | CompareHint::INT32,
                ),
                FeedbackSlotKind::LoadKeyed => {
                    let mut k = seen.keyed;
                    k.keys |= KeySet::INDEX;
                    k.hint |= KeyedHint::ARRAY;
                    SlotFacts::LoadKeyed(k)
                }
                FeedbackSlotKind::StoreKeyed => SlotFacts::StoreKeyed(seen.keyed),
                _ => continue,
            };
            facts.insert(function, slot, fact).expect("a good fact");
        }
    }

    /// The function of a fact.
    pub fn target(&self, callee: u64) -> Option<FunctionRef> {
        match *self.cell(callee)? {
            Cell::Native(Native::Math(f)) => {
                let i = math_functions().position(|x| x.1 == f)?;
                Some(FunctionRef::Builtin(0x800 + i as u16))
            }
            Cell::Native(Native::ParseInt) => Some(FunctionRef::Builtin(2)),
            Cell::Native(Native::CharCodeAt) => Some(FunctionRef::Builtin(3)),
            Cell::Native(_) => Some(FunctionRef::Builtin(1)),
            Cell::Function(function) => Some(FunctionRef::Js {
                unit: [0; 32],
                function,
            }),
            _ => None,
        }
    }

    /// Runs the function in the bytecode loop.
    pub fn call(&mut self, args: &[u64]) -> Out {
        self.args = args.to_vec();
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
        self.args = args.to_vec();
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
                self.exits += 1;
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
        match self.rest(bc, acc, frame) {
            Ok(v) => Out::Return(self.show(v)),
            Err(v) => Out::Throw(self.show(v)),
        }
    }

    fn rest(&mut self, bc: u32, acc: u64, frame: &mut Slots) -> Result<u64, u64> {
        let (mut bc, mut acc) = (bc, acc);
        loop {
            match self.one(bc, acc, frame) {
                Some((_, Go::Return(v))) => return Ok(v),
                Some((next, Go::Next(v))) => (bc, acc) = (next, v),
                Some((_, Go::At(to, v))) => (bc, acc) = (to, v),
                None => return Err(self.thrown.expect("an exception")),
            }
        }
    }

    /// True if the function `i` is the constructor of a class.
    pub fn is_class(&self, i: u32) -> bool {
        self.unit.unit().functions[i as usize].kind == FunctionKind::ClassConstructor
    }

    /// The field initializer of the class `i`: the front end puts it before the constructor.
    pub fn initializer(&self, i: u32) -> Option<u32> {
        let functions = &self.unit.unit().functions;
        let init = i.checked_sub(1).filter(|_| self.is_class(i))?;
        let kind = functions[init as usize].kind;
        (kind == FunctionKind::ClassFieldsInitializer).then_some(init)
    }

    /// `new callee(..args)`.
    fn construct(&mut self, slot: u32, callee: u64, args: &[u64]) -> Result<u64, u64> {
        let seen = self.tables.calls.entry(self.base + slot).or_default();
        if !seen.contains(&callee) {
            seen.push(callee);
        }
        let (Some(&proto), Some(&Cell::Function(i))) =
            (self.prototypes.get(&callee), self.cell(callee))
        else {
            return Err(self.error("no constructor"));
        };
        if self.depth == DEEP {
            return Err(self.error("too many calls"));
        }
        let this = self.object(proto, &[]);
        let v = self.run_function(i, [callee, callee], this, args)?;
        let object = V.is_cell(v) && self.is_object(v) == Some(true);
        Ok(if object { v } else { this })
    }

    /// Runs the function `i` in a frame of its own.
    fn run_function(
        &mut self,
        i: u32,
        callee: [u64; 2],
        receiver: u64,
        args: &[u64],
    ) -> Result<u64, u64> {
        let f = &self.unit.unit().functions[i as usize];
        let old = (self.f, self.base, self.context, self.depth, self.callee);
        let args = std::mem::replace(&mut self.args, args.to_vec());
        (self.f, self.base, self.context) = (f, base(self.function, i), self.outer);
        self.callee = callee;
        self.depth += 1;
        let mut frame = Slots {
            receiver,
            params: self.params(&self.args),
            locals: vec![V.undefined; f.register_count as usize],
        };
        let end = self.rest(0, V.undefined, &mut frame);
        (self.f, self.base, self.context, self.depth, self.callee) = old;
        self.args = args;
        end
    }

    /// A call of any value.
    fn call_value(&mut self, callee: u64, this: u64, args: &[u64]) -> Result<u64, u64> {
        let Some(&Cell::Function(i)) = self.cell(callee) else {
            return self.call_native(callee, this, args);
        };
        let f = &self.unit.unit().functions[i as usize];
        if f.kind == FunctionKind::ClassConstructor {
            return Err(self.error("a class constructor is no function"));
        }
        if self.depth == DEEP {
            return Err(self.error("too many calls"));
        }
        let nullish = this == V.undefined || this == V.null;
        let sloppy = !f.flags.contains(FunctionFlags::STRICT);
        let receiver = if sloppy && nullish {
            self.global
        } else if sloppy && self.is_object(this) != Some(true) && reads_receiver(f) {
            // Each call makes its own object of a primitive. No one can see it if the function does not
            // read it, and a graph does not make it.
            self.object(self.protos[0], &[("wrapped", this)])
        } else {
            this
        };
        self.run_function(i, [callee, V.undefined], receiver, args)
    }

    /// The call of the site `slot`.
    fn call_at(&mut self, slot: u32, callee: u64, this: u64, args: &[u64]) -> Result<u64, u64> {
        let seen = self.tables.calls.entry(self.base + slot).or_default();
        if !seen.contains(&callee) {
            seen.push(callee);
        }
        self.call_value(callee, this, args)
    }

    /// The value of a field `v` that a load found in `object`: that of the getter, if it is an accessor.
    fn loaded(&mut self, object: u64, v: u64) -> Result<u64, u64> {
        match self.cell(v) {
            Some(&Cell::Pair([getter, _])) if getter == V.undefined => Ok(V.undefined),
            Some(&Cell::Pair([getter, _])) => self.call_value(getter, object, &[]),
            _ => Ok(v),
        }
    }

    /// The end of a store: the call of the setter of `pair`.
    fn stored(&mut self, object: u64, pair: Option<u64>, value: u64) -> Result<(), u64> {
        if let Some(&Cell::Pair([_, setter])) = pair.and_then(|p| self.cell(p))
            && setter != V.undefined
        {
            self.call_value(setter, object, &[value])?;
        }
        Ok(())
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
            (_, Some(&Cell::Big(digits))) => digits != 0,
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
        let object = |v| self.cell(v).is_some_and(Cell::is_object);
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
            O::Exp | O::ExpSmi => ep9_math::pow_js(x, y),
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
        let slot = self.base + slot;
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
                    Some(c) if c.is_object() => CompareHint::RECEIVER,
                    Some(_) => CompareHint::OTHER,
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
        let slot = self.base + slot;
        self.seen.entry(slot).or_default().compare |= bits.bits();
    }

    fn get_named(&mut self, slot: u32, object: u64, name: &str) -> Result<u64, u64> {
        let (value, site) = match self.cell(object) {
            Some(Cell::Array { items, .. }) if name == "length" => {
                (V.int32(items.len() as i32), Site::ArrayLength)
            }
            Some(Cell::Object(_)) => self.get(object, name),
            Some(Cell::Text(s)) if name == "length" => {
                (V.int32(s.encode_utf16().count() as i32), Site::StringLength)
            }
            Some(Cell::Text(_)) => self.get_of_text(name),
            None if object == V.undefined || object == V.null => {
                return Err(self.error("no properties"));
            }
            _ => return Ok(self.method(name)),
        };
        // A string has no shape that a fact names.
        let id = self.shape_id(object).unwrap_or(0);
        self.note(self.base + slot, id, site);
        self.loaded(object, value)
    }

    /// `SetNamedProperty` and `DefineNamedOwnProperty`.
    fn set_named(
        &mut self,
        slot: u32,
        object: u64,
        name: &str,
        value: u64,
        define: bool,
    ) -> Result<(), u64> {
        if object == V.undefined || object == V.null {
            return Err(self.error("no properties"));
        }
        if self.object_at(object).is_some() {
            let id = self.shape_id(object).expect("a shape");
            let (site, pair) = self.set(object, name, value, define);
            self.note(self.base + slot, id, site);
            self.stored(object, pair, value)?;
        }
        Ok(())
    }

    /// The binding `name`: the record first, then the global object.
    fn binding(&mut self, name: &str) -> Option<(u64, usize, Site)> {
        let find = |t: &Self, v: u64| t.object_at(v).expect("an object").find(name);
        if let Some(i) = find(self, self.record) {
            return Some((self.record, i, Site::Lexical(i)));
        }
        let field = find(self, self.global)?;
        let lexical = self.shape_id(self.record).expect("a shape");
        Some((self.global, field, Site::Global { field, lexical }))
    }

    fn get_global(&mut self, slot: u32, name: &str, inside_typeof: bool) -> Result<u64, u64> {
        let Some((object, i, site)) = self.binding(name) else {
            if inside_typeof {
                return Ok(V.undefined);
            }
            return Err(self.error(&format!("{name} is not defined")));
        };
        let v = self.object_at(object).expect("an object").values[i];
        if v == V.hole {
            return Err(self.error(&format!("{name} before its declaration")));
        }
        let id = self.shape_id(object).expect("a shape");
        // One entry: the last binding.
        self.tables.rows.insert(self.base + slot, vec![(id, site)]);
        Ok(v)
    }

    fn set_global(&mut self, slot: u32, name: &str, value: u64) -> Result<(), u64> {
        let Some((object, i, site)) = self.binding(name) else {
            let global = self.global;
            self.append(global, name, value);
            return Ok(());
        };
        if self.object_at(object).expect("an object").values[i] == V.hole {
            return Err(self.error(&format!("{name} before its declaration")));
        }
        let id = self.shape_id(object).expect("a shape");
        self.put(object, i, value);
        self.tables.rows.insert(self.base + slot, vec![(id, site)]);
        Ok(())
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
        let slot = self.base + slot;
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
            (Some(Cell::Object(_)), _) => {
                let name = self.to_text(key);
                let v = self.get(object, &name).0;
                self.loaded(object, v)?
            }
            (Some(Cell::Array { items, .. }), _) if self.to_text(key) == "length" => {
                V.int32(items.len() as i32)
            }
            _ => self.method(&self.to_text(key)),
        })
    }

    /// The function `any_<name>` of the script is a method of every value. No site knows it for a value that
    /// is no plain object.
    fn method(&self, name: &str) -> u64 {
        let method = self.function(&format!("any_{name}"));
        method.unwrap_or(V.undefined)
    }

    fn set_keyed(&mut self, slot: u32, object: u64, key: u64, value: u64) -> Result<(), u64> {
        self.note_keyed(slot, object, key, true);
        if object == V.undefined || object == V.null {
            return Err(self.error("no elements"));
        }
        let at = self.index(key);
        let name = self.to_text(key);
        if self.object_at(object).is_some() {
            let (_, pair) = self.set(object, &name, value, false);
            return self.stored(object, pair, value);
        }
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

    fn call_native(&mut self, callee: u64, this: u64, args: &[u64]) -> Result<u64, u64> {
        let Some(&Cell::Native(native)) = self.cell(callee) else {
            return Err(self.error("not a function"));
        };
        let first = args.first().copied().unwrap_or(V.undefined);
        match native {
            Native::Math(f) => {
                let args: Vec<f64> = args.iter().map(|&v| self.to_number(v)).collect();
                Ok(V.number(math(f, &args)))
            }
            Native::CharCodeAt => {
                let index = self.to_number(first);
                let index = if index.is_nan() { 0.0 } else { index.trunc() };
                let text = self.to_text(this);
                let mut units = text.encode_utf16().enumerate();
                let unit = units.find(|u| u.0 as f64 == index);
                Ok(V.number(unit.map_or(f64::NAN, |u| f64::from(u.1))))
            }
            Native::ParseInt => {
                let base = args.get(1).map_or(0.0, |&v| self.to_number(v)) as u32;
                Ok(V.number(parse_int(&self.to_text(first), base)))
            }
            Native::Redefine => {
                let near = self.protos[0];
                let id = T0::native("id").expect("id");
                let values = self.object_at(near).expect("an object").values.clone();
                for (i, v) in values.into_iter().enumerate() {
                    if let Some(Cell::Pair(_)) = self.cell(v) {
                        let new = self.add(Cell::Pair([id, id]));
                        self.put(near, i, new);
                    }
                }
                Ok(V.undefined)
            }
            Native::Reform => {
                if self.prototypes.contains_key(&first) {
                    let near = self.protos[0];
                    let proto = self.object(near, &[("other", V.int32(1))]);
                    self.object_mut(proto).expect("an object").own = true;
                    self.prototypes.insert(first, proto);
                }
                Ok(V.undefined)
            }
            Native::Slow => {
                self.slow.insert(first);
                Ok(V.undefined)
            }
            Native::Relink => {
                let near = self.protos[0];
                let values = self.object_at(near).expect("an object").values.clone();
                let method = |v: &u64| matches!(self.cell(*v), Some(Cell::Function(_)));
                let mut at: Vec<usize> = (0..values.len()).collect();
                at.retain(|&i| method(&values[i]));
                for (k, &i) in at.iter().enumerate() {
                    self.put(near, i, values[at[(k + 1) % at.len()]]);
                }
                Ok(V.undefined)
            }
            Native::Retune => {
                let ceil = self.function("ceil").expect("Math.ceil");
                let id = T0::native("id").expect("id");
                let global = self.object_at(self.global).expect("an object");
                let math = global.values[global.find("Math").expect("Math")];
                for (name, v) in [("floor", ceil), ("max", id)] {
                    let i = self.object_at(math).and_then(|o| o.find(name));
                    self.put(math, i.expect("a function"), v);
                }
                Ok(V.undefined)
            }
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
                    Some(Cell::Object(o)) if !o.values.is_empty() => {
                        self.put(first, 0, x);
                    }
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
                // Another value may be a cell, whose number differs from run to run.
                let old = if V.is_int32(*slot) { *slot as i32 } else { 0 };
                *slot = V.int32(old.wrapping_add(1));
                Ok(V.undefined)
            }
            Native::Poke => {
                let near = self.protos[0];
                let o = self.object_at(near).expect("an object");
                let i = o.find("k").expect("a field");
                let k = self.to_number(o.values[i]);
                self.put(near, i, V.number(k + 1.0));
                Ok(V.undefined)
            }
            Native::Extend => {
                let near = self.protos[0];
                if self.object_at(near).expect("an object").keys.len() < 8 {
                    let name = format!("e{}", self.object_at(near).expect("an object").keys.len());
                    self.append(near, &name, V.int32(1));
                }
                Ok(V.undefined)
            }
            Native::Setter => {
                let near = self.protos[0];
                let o = self.object_mut(near).expect("an object");
                if o.find("w").is_none() {
                    o.push("w", How::Accessor, V.undefined);
                }
                self.settle();
                Ok(V.undefined)
            }
            Native::Drop | Native::Freeze | Native::Reproto => {
                let far = self.protos[1];
                if let Some(o) = self.object_mut(first).filter(|o| !o.own) {
                    match native {
                        Native::Drop if !o.keys.is_empty() => {
                            o.keys.remove(0);
                            o.values.remove(0);
                            o.dictionary = true;
                        }
                        Native::Freeze => {
                            o.closed = true;
                            for k in o.keys.iter_mut().filter(|k| k.how == How::Data) {
                                k.how = How::ReadOnly;
                            }
                        }
                        Native::Reproto => o.proto = far,
                        _ => {}
                    }
                    // The fields of the new shape take the values that are there.
                    let values = o.values.clone();
                    for (i, v) in values.into_iter().enumerate() {
                        self.put(first, i, v);
                    }
                }
                Ok(first)
            }
            Native::Hide => {
                let record = self.record;
                if self
                    .object_at(record)
                    .expect("an object")
                    .find("gx")
                    .is_none()
                {
                    self.append(record, "gx", V.int32(100));
                }
                Ok(V.undefined)
            }
            Native::Shadow => {
                let near = self.protos[0];
                for (name, v) in [("n", 77), ("none", 88)] {
                    let o = self.object_at(near).expect("an object");
                    if o.find(name).is_none() {
                        self.append(near, name, V.int32(v));
                    }
                }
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
            O::LdaGlobal | O::LdaGlobalInsideTypeof => {
                let name = self.name(insn.unsigned(0));
                self.get_global(insn.unsigned(1), &name, op == O::LdaGlobalInsideTypeof)?
            }
            O::StaGlobal => {
                let name = self.name(insn.unsigned(0));
                self.set_global(insn.unsigned(1), &name, acc)?;
                POISON
            }
            O::TypeOf => {
                let s = match self.cell(acc) {
                    Some(Cell::Text(_)) => "string",
                    Some(Cell::Native(_) | Cell::Function(_)) => "function",
                    Some(Cell::Symbol) => "symbol",
                    Some(Cell::Big(_)) => "bigint",
                    Some(_) => "object",
                    None if V.is_number(acc) => "number",
                    None if acc == V.undefined => "undefined",
                    None if acc == V.null => "object",
                    None => "boolean",
                };
                self.text(s)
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
            O::SetNamedProperty | O::DefineNamedOwnProperty => {
                let (object, name) = (reg(frame, 0), self.name(insn.unsigned(1)));
                let define = op == O::DefineNamedOwnProperty;
                self.set_named(insn.unsigned(2), object, &name, acc, define)?;
                POISON
            }
            O::CreateEmptyObjectLiteral => {
                let proto = self.protos[0];
                self.object(proto, &[])
            }
            O::CreateObjectLiteral => {
                let Constant::ObjectBoilerplate(list) =
                    &self.f.constants[insn.unsigned(0) as usize]
                else {
                    panic!("no boilerplate");
                };
                let proto = self.protos[0];
                let v = self.object(proto, &[]);
                for &(key, value) in list {
                    // A value that the code computes later has its place already.
                    let value = value.map_or(V.undefined, |i| self.constant(i.0));
                    let name = self.name(key.0);
                    self.append(v, &name, value);
                }
                v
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
            | O::Exp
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
            | O::ExpSmi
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
            O::CallProperty0 | O::CallProperty1 | O::CallProperty2 => {
                let count = usize::from(op as u8 - O::CallProperty0 as u8);
                let args: Vec<u64> = (0..count).map(|i| reg(frame, 2 + i)).collect();
                let slot = insn.unsigned(2 + count);
                self.call_at(slot, reg(frame, 0), reg(frame, 1), &args)?
            }
            O::CallUndefinedReceiver0 | O::CallUndefinedReceiver1 | O::CallUndefinedReceiver2 => {
                let count = usize::from(op as u8 - O::CallUndefinedReceiver0 as u8);
                let args: Vec<u64> = (0..count).map(|i| reg(frame, 1 + i)).collect();
                let slot = insn.unsigned(1 + count);
                self.call_at(slot, reg(frame, 0), V.undefined, &args)?
            }
            O::CallUndefinedReceiver | O::CallProperty | O::CallAnyReceiver => {
                let first = insn.register(1).to_operand();
                let args: Vec<u64> = (0..insn.unsigned(2) as i32)
                    .map(|i| get(frame, Register::from_operand(first + i)))
                    .collect();
                let (this, args) = match op {
                    O::CallUndefinedReceiver => (V.undefined, &args[..]),
                    _ => (args[0], &args[1..]),
                };
                self.call_at(insn.unsigned(3), reg(frame, 0), this, args)?
            }
            O::LdaNewTarget => self.callee[1],
            O::LdaCurrentFunction => self.callee[0],
            O::Construct => {
                assert_eq!(acc, reg(frame, 0), "a plain `new`");
                let first = insn.register(1).to_operand();
                let args: Vec<u64> = (0..insn.unsigned(2) as i32)
                    .map(|i| get(frame, Register::from_operand(first + i)))
                    .collect();
                self.construct(insn.unsigned(3), acc, &args)?
            }
            O::CallRuntime if insn.unsigned(0) == RuntimeId::RunClassFieldsInitializer as u32 => {
                let first = insn.register(1).to_operand();
                let this = get(frame, Register::from_operand(first + 1));
                let Some(&Cell::Function(i)) = self.cell(reg(frame, 1)) else {
                    panic!("no class");
                };
                if let Some(init) = self.initializer(i) {
                    self.run_function(init, [V.undefined; 2], this, &[])?;
                }
                V.undefined
            }
            O::CreateMappedArguments | O::CreateUnmappedArguments => {
                let args = self.args.clone();
                self.array(ElementsKind::PackedElements, &args)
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
            Constant::Oddball(o) => match o {
                Oddball::Undefined => V.undefined,
                Oddball::Null => V.null,
                Oddball::True => V.true_,
                Oddball::False => V.false_,
                Oddball::Hole => V.hole,
            },
            c => panic!("{c:?} is not in the small T0"),
        }
    }
}

fn words(s: &UnitString) -> String {
    String::from_utf16_lossy(&s.to_utf16())
}

/// The first slot of the feedback of `function` in the tables of a world for `main`.
fn base(main: u32, function: u32) -> u32 {
    if main == function {
        0
    } else {
        (function + 1) << 16
    }
}

/// A function of `Math`, by the text of the specification.
pub fn math(f: MathFn, args: &[f64]) -> f64 {
    let x = args.first().copied().unwrap_or(f64::NAN);
    let y = args.get(1).copied().unwrap_or(f64::NAN);
    // The integer next to `x` with the smaller size: the bits below the point go away.
    let whole = |x: f64| {
        let e = (x.to_bits() >> 52 & 0x7FF) as i32 - 1023;
        match e {
            ..0 => 0.0_f64.copysign(x),
            0..52 => f64::from_bits(x.to_bits() & !((1 << (52 - e)) - 1)),
            _ => x,
        }
    };
    let floor = |x: f64| {
        let t = whole(x);
        if t > x { t - 1.0 } else { t }
    };
    let largest = |list: &[f64]| {
        list.iter().fold(f64::NEG_INFINITY, |a, &b| {
            if a.is_nan() || b.is_nan() {
                f64::NAN
            } else if a == b {
                // +0 is above -0.
                if a.is_sign_negative() { b } else { a }
            } else if a > b {
                a
            } else {
                b
            }
        })
    };
    match f {
        MathFn::Abs => f64::from_bits(x.to_bits() & !(1 << 63)),
        MathFn::Ceil => -floor(-x),
        MathFn::Floor => floor(x),
        MathFn::Trunc => whole(x),
        MathFn::Clz32 => f64::from((to_int32(x) as u32).leading_zeros()),
        MathFn::Imul => f64::from(to_int32(x).wrapping_mul(to_int32(y))),
        MathFn::Fround => f64::from(x as f32),
        MathFn::Max => largest(args),
        MathFn::Min => {
            let minus: Vec<f64> = args.iter().map(|x| -x).collect();
            -largest(&minus)
        }
        // The integer `n` next to `x` with `n - 0.5 <= x < n + 0.5`; `x - n` is exact.
        MathFn::Round => {
            let n = floor(x);
            let r = if x - n >= 0.5 { n + 1.0 } else { n };
            if r == 0.0 { r.copysign(x) } else { r }
        }
        MathFn::Sign if x > 0.0 => 1.0,
        MathFn::Sign if x < 0.0 => -1.0,
        MathFn::Sign => x,
        MathFn::Sqrt => x.sqrt(),
        MathFn::Call(f) => called(f, x, y),
    }
}

/// The functions of `Math` with their names.
fn math_functions() -> impl Iterator<Item = (&'static str, MathFn)> {
    let called = FloatCall::ALL.map(|(name, f)| (name, MathFn::Call(f)));
    MathFn::ALL.into_iter().chain(called)
}

/// The function `f` of the VM, that `ep9_math` has.
pub fn called(f: FloatCall, x: f64, y: f64) -> f64 {
    use FloatCall as F;
    match f {
        F::Pow => ep9_math::pow_js(x, y),
        F::Exp => ep9_math::exp(x),
        F::Log => ep9_math::log(x),
        F::Acos => ep9_math::acos(x),
        F::Acosh => ep9_math::acosh(x),
        F::Asin => ep9_math::asin(x),
        F::Asinh => ep9_math::asinh(x),
        F::Atan => ep9_math::atan(x),
        F::Atanh => ep9_math::atanh(x),
        F::Atan2 => ep9_math::atan2(x, y),
        F::Cbrt => ep9_math::cbrt(x),
        F::Cos => ep9_math::cos(x),
        F::Cosh => ep9_math::cosh(x),
        F::Expm1 => ep9_math::expm1(x),
        F::Hypot => ep9_math::hypot_js(&[x, y]),
        F::Log1p => ep9_math::log1p(x),
        F::Log10 => ep9_math::log10(x),
        F::Log2 => ep9_math::log2(x),
        F::Sin => ep9_math::sin(x),
        F::Sinh => ep9_math::sinh(x),
        F::Tan => ep9_math::tan(x),
        F::Tanh => ep9_math::tanh(x),
        F::F16round => ep9_math::f16round(x),
        F::Mod => remainder(x, y),
    }
}

/// The facts of a world for a request.
pub struct Facts {
    /// The facts of all functions of the unit.
    pub facts: FactSnapshot,
    /// The rows of the function.
    pub ids: LiveIds,
    /// The cells of the rows.
    pub holds: Vec<Hold>,
    /// The functions that the rows name, each with its own rows.
    pub bodies: Vec<(u32, LiveIds)>,
}

/// The kind of an array of `kind` after `value` is stored.
/// The elements cell of an array of the kind has doubles.
pub fn is_double(kind: ElementsKind) -> bool {
    matches!(kind, ElementsKind::PackedDouble | ElementsKind::HoleyDouble)
}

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
        let have = self.shape_id(v);
        // The IC entry holds the shapes that the site saw, with the place of the field in each.
        let entry = self.entry(slot);
        Some(
            entry
                .iter()
                .any(|&(id, h)| Some(id) == have && h == Some(handler)),
        )
    }

    fn shape_in(&mut self, function: u32, v: u64, word: u32, handler: u64) -> Option<bool> {
        let slot = base(self.function, function) * (LAYOUT.feedback.slot_size / 8);
        self.shape(v, slot + word, handler)
    }

    fn is_function(&mut self, v: u64, function: u32) -> Option<bool> {
        Some(matches!(self.cell(v), Some(&Cell::Function(f)) if f == function))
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
        let i = number(if out_of_line {
            FieldAt::Outside(offset)
        } else {
            FieldAt::Inside(offset)
        });
        let o = self.object_at(object).filter(|o| !o.dictionary)?;
        o.values.get(i).copied()
    }

    fn has_shape(&mut self, v: u64, ids: &[u32]) -> Option<bool> {
        let id = self.shape_id(v);
        Some(id.is_some_and(|id| ids.contains(&id)))
    }

    fn is_valid(&mut self, cell: u32) -> Option<bool> {
        match *self.tables.holds.get(cell as usize)? {
            Hold::Valid(k) => Some(self.tables.valid[k].ok),
            Hold::Object(_) => None,
        }
    }

    fn holder(&mut self, holder: u32) -> Option<u64> {
        match *self.tables.holds.get(holder as usize)? {
            Hold::Object(v) => Some(v),
            Hold::Valid(_) => None,
        }
    }

    fn is_object(&mut self, v: u64) -> Option<bool> {
        self.cell(v).map(Cell::is_object)
    }

    fn string_length(&mut self, v: u64) -> Option<Option<i32>> {
        Some(match self.cell(v) {
            Some(Cell::Text(s)) => Some(s.encode_utf16().count() as i32),
            _ => None,
        })
    }

    fn bigint_length(&mut self, v: u64) -> Option<Option<u32>> {
        Some(match self.cell(v) {
            Some(&Cell::Big(digits)) => Some(digits),
            _ => None,
        })
    }

    fn realm(&mut self, cell: RealmCell) -> Option<u64> {
        Some(match cell {
            RealmCell::Global => self.global,
            RealmCell::Lexical => self.record,
        })
    }

    fn set_field(&mut self, object: u64, at: FieldAt, value: u64, barrier: bool) -> Option<Stored> {
        if !barrier && V.is_cell(value) {
            return None;
        }
        // Some cells need the barrier.
        if V.is_cell(value) && (object / 16).is_multiple_of(3) {
            return Some(Stored::Slow);
        }
        let i = number(at);
        let o = self.object_mut(object).filter(|o| !o.dictionary)?;
        *o.values.get_mut(i)? = value;
        // The check of the value came before.
        self.fits(object).then_some(Stored::Done)
    }

    fn add_field(&mut self, object: u64, at: FieldAt, value: u64, to: u32) -> Option<Stored> {
        if (object / 16).is_multiple_of(3) {
            return Some(Stored::Slow);
        }
        let Shape::Object { keys, .. } = self.shape_at(to).clone() else {
            return None;
        };
        let o = self
            .object_mut(object)
            .filter(|o| !o.dictionary && !o.own)?;
        if o.keys.len() != number(at) || o.keys[..] != keys[..o.keys.len()] {
            return None;
        }
        o.push(&keys.last()?.name, How::Data, value);
        let same = self.shape_id(object) == Some(to);
        (same && self.fits(object)).then_some(Stored::Done)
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

    // An array has room for each element here.
    fn elements(&mut self, array: u64, kinds: ElementsKindSet) -> Option<bool> {
        match self.cell(array) {
            Some(Cell::Array { kind, items, .. }) => {
                Some(items.is_empty() || kinds.contains(*kind))
            }
            _ => None,
        }
    }

    fn grows(&mut self, array: u64) -> Option<bool> {
        match self.cell(array) {
            Some(Cell::Array { frozen, .. }) => Some(!frozen),
            _ => None,
        }
    }

    fn grow(&mut self, array: u64, index: i32, value: u64, stores: Stores) -> Option<Stored> {
        let Some(Cell::Array { kind, items, .. }) = self.cell_mut(array) else {
            return None;
        };
        let form = match stores {
            Stores::Doubles => is_double(*kind),
            Stores::Values => !is_double(*kind),
            Stores::Both => true,
        };
        let i = usize::try_from(index).ok()?;
        if !form || i > items.len() || kind_with(*kind, value, false) != *kind {
            return Some(Stored::Slow);
        }
        if i == items.len() {
            items.push(None);
        }
        items[i] = Some(value);
        Some(Stored::Done)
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

    fn code_unit(&mut self, v: u64, index: i32) -> Option<Option<u16>> {
        let Cell::Text(s) = self.cell(v)? else {
            return None;
        };
        let index = usize::try_from(index).ok();
        Some(index.and_then(|i| s.encode_utf16().nth(i)))
    }

    fn math(&mut self, f: FloatCall, x: f64, y: f64) -> Option<f64> {
        Some(called(f, x, y))
    }

    fn set_context_slot(
        &mut self,
        context: u64,
        (depth, index): (u32, u32),
        value: u64,
        barrier: bool,
    ) -> Option<Stored> {
        if !barrier && V.is_cell(value) {
            return None;
        }
        // Some cells need the barrier.
        let slow = V.is_cell(value) && index.is_multiple_of(2);
        Some(match self.slot_of(context, depth, index) {
            None => Stored::Leaves,
            Some(_) if slow => Stored::Slow,
            Some(slot) => {
                *slot = value;
                Stored::Done
            }
        })
    }

    fn new_object(&mut self, shape: u32, capacity: u16) -> Option<u64> {
        let Shape::Object { proto, keys, .. } = self.shape_at(shape).clone() else {
            return None;
        };
        assert!(capacity == CAPACITY && keys.len() <= usize::from(CAPACITY));
        let mut o = Object::new(proto, &[]);
        for k in keys {
            o.push(&k.name, k.how, V.undefined);
        }
        let v = self.add(Cell::Object(o));
        (self.shape_id(v) == Some(shape)).then_some(v)
    }

    fn init_field(&mut self, object: u64, at: FieldAt, value: u64) -> Option<()> {
        let o = self.object_mut(object)?;
        let field = o.values.get_mut(number(at))?;
        (*field == V.undefined).then(|| *field = value)
    }

    fn prototype(&mut self, function: u64, offset: u32) -> Option<Option<u64>> {
        assert_eq!(offset, LAYOUT.object.slots_data);
        let slow = self.slow.contains(&function);
        let have = *self.prototypes.get(&function)?;
        Some((!slow).then_some(have))
    }

    fn frame_word(&mut self, word: FrameWord) -> Option<u64> {
        match word {
            FrameWord::Context => Some(self.context),
            FrameWord::NewTarget => Some(self.callee[1]),
            _ => None,
        }
    }

    fn context_of(&mut self, v: u64) -> Option<u64> {
        matches!(self.cell(v), Some(Cell::Function(_))).then_some(self.outer)
    }

    fn unit_const(&mut self, i: u32) -> Option<u64> {
        Some(self.constant(i))
    }
}

/// The number of a field.
fn number(at: FieldAt) -> usize {
    let i = match at {
        FieldAt::Inside(o) => (o - LAYOUT.object.fields) / 8,
        FieldAt::Outside(o) => (o - LAYOUT.object.slots_data) / 8 + u32::from(CAPACITY),
    };
    i as usize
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

/// `parseInt` for the bases 2 to 36.
fn parse_int(text: &str, base: u32) -> f64 {
    let text = text.trim();
    let (sign, text) = match text.strip_prefix('-') {
        Some(rest) => (-1.0, rest),
        None => (1.0, text),
    };
    let base = if base == 0 { 10 } else { base };
    if !(2..=36).contains(&base) {
        return f64::NAN;
    }
    let digits = text.chars().map_while(|c| c.to_digit(base));
    let value = digits.fold(None, |v: Option<f64>, d| {
        Some(v.unwrap_or(0.0) * f64::from(base) + f64::from(d))
    });
    value.map_or(f64::NAN, |v| sign * v)
}

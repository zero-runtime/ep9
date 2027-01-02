//! Random good graphs, for the allocator and for the machine code. The same seed gives the same graph.
//!
//! ```text
//!  locals   r0..r2 int32    r3, r4 double    r5, r6 Value    r7 boolean    r8, r9 loop counters
//!           r10, r11 what a step writes
//!  params   a0, a1 any Value    a2 an array, most of the time    a3 an object, always
//!  body     instructions, diamonds, loops with a poll, early returns, all nested to a small depth
//! ```
//!
//! With [`Features::native`] a graph has the nodes that read a native word of the frame too.
//!
//! A register has one form for its whole life, so a phi needs no change of form. A value is used after a
//! JS call only if a register of the state has it (rule V5 of `ir::verify`).

use std::collections::BTreeMap;
use std::sync::Arc;

use ep9_bytecode::Register;
use ep9_facts::{ElementsKind, ElementsKindSet, ObjectKind, ProtoRef, ShapeDesc, ShapeFlags};
use ep9_opt::ir::*;

use super::{Make, V, a, r};

/// A small random number generator (splitmix64).
#[derive(Clone, Debug)]
pub struct Rng(pub u64);

impl Rng {
    /// The next 64 bits.
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        mix(self.0)
    }

    /// A number below `n`.
    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    /// True `percent` times in 100.
    pub fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }

    /// One of `list`.
    pub fn pick<T: Copy>(&mut self, list: &[T]) -> T {
        list[self.below(list.len())]
    }
}

/// The mixing step of splitmix64.
pub fn mix(x: u64) -> u64 {
    let x = (x ^ x >> 30).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    let x = (x ^ x >> 27).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ x >> 31
}

pub const PARAMS: u32 = 4;
pub const LOCALS: u32 = 12;
/// The feedback slots with a named load, and the constants of the unit.
pub const SITES: u32 = 4;
pub const CONSTS: u32 = 5;

/// The random graphs of a test: `EP9_OPT_SEEDS` of them (300), from seed `EP9_OPT_SEED` (0).
pub fn seeds() -> std::ops::Range<u64> {
    let number = |name| std::env::var(name).map(|n| n.parse::<u64>().expect("a number"));
    let first = number("EP9_OPT_SEED").unwrap_or(0);
    first..first + number("EP9_OPT_SEEDS").unwrap_or(300)
}

/// The handler of the named load at feedback slot `s`: field `s` in the object.
pub fn handler(s: u32) -> u64 {
    V.int32((1 | (16 + 8 * s) << 4) as i32)
}

/// The ShapeIds of the object `a3`, by the number of its fields above 8. Those of the arrays are the
/// multiples of 128 above `0x3_0000`.
pub const OBJECT_SHAPES: [u32; 3] = [0x3_0040, 0x3_00c0, 0x3_0140];
/// The live cells: 2 validity cells, then an object with 8 fields.
pub const VALID: [u32; 2] = [0, 1];
pub const HOLDER: u32 = 2;

/// Field `k` of the object: 4 are in it.
pub fn place(k: u32) -> FieldAt {
    match k.checked_sub(4) {
        None => FieldAt::Inside(16 + 8 * k),
        Some(k) => FieldAt::Outside(16 + 8 * k),
    }
}

/// The elements kinds of the arrays.
pub const KINDS: [ElementsKind; 6] = [
    ElementsKind::PackedInt32,
    ElementsKind::HoleyInt32,
    ElementsKind::PackedDouble,
    ElementsKind::HoleyDouble,
    ElementsKind::PackedElements,
    ElementsKind::HoleyElements,
];
pub const INT32S: [i32; 16] = [
    0,
    1,
    -1,
    2,
    3,
    5,
    7,
    31,
    32,
    1000,
    4095,
    4096,
    65536,
    -100_000,
    i32::MAX,
    i32::MIN,
];
pub const DOUBLES: [f64; 28] = [
    0.0,
    -0.0,
    1.0,
    0.5,
    -1.5,
    3.0,
    1e300,
    5e-324,
    f64::NAN,
    f64::INFINITY,
    f64::NEG_INFINITY,
    // What `floor`, `round` and the others have to look at.
    2.5,
    -2.5,
    -0.5,
    -0.3,
    0.499_999_999_999_999_94,
    -0.499_999_999_999_999_94,
    4_503_599_627_370_495.5,
    -4_503_599_627_370_497.0,
    9_007_199_254_740_991.0,
    16_777_217.0,
    2147483647.0,
    2147483648.0,
    -2147483649.0,
    4294967301.5,
    9.3e18,
    -9223372036854775808.0,
    -1e10,
];

/// Where T0 finds an operand of a store.
#[derive(Clone, Copy, Debug)]
pub enum Operand {
    Slot(Register),
    Value(u64),
}

/// A graph, and what T0 needs to run its stores.
pub struct Plan {
    pub g: Graph,
    /// By instruction: the array, the index and the value; for a field the object, nothing, and the value.
    pub stores: BTreeMap<u32, [Operand; 3]>,
}

/// What a graph may have in it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Features {
    /// The nodes that read a native word of the frame: `StepBranch`, `LeaveT0`, `UnitConst` and
    /// `CheckShape`.
    pub native: bool,
    /// About how many instructions.
    pub size: usize,
}

const FORMS: [Repr; 12] = [
    Repr::Int32,
    Repr::Int32,
    Repr::Int32,
    Repr::Float64,
    Repr::Float64,
    Repr::Tagged,
    Repr::Tagged,
    Repr::Bool,
    Repr::Int32,
    Repr::Int32,
    Repr::Tagged,
    Repr::Tagged,
];
const COUNTER: u32 = 8;
const SCRATCH: u32 = 10;

/// The graph of `seed`.
pub fn graph(seed: u64, features: Features) -> Plan {
    let mut m = Make::new(PARAMS, LOCALS);
    let params = (0..PARAMS).map(|k| m.op(Op::Param(a(k)), &[])).collect();
    let mut make = Gen {
        rng: Rng(seed),
        m,
        params,
        env: [None; LOCALS as usize],
        open: Vec::new(),
        cells: Vec::new(),
        index: None,
        shape: None,
        frozen: [false; LOCALS as usize],
        depth: 0,
        left: features.size,
        calls: true,
        effects: true,
        features,
        stores: BTreeMap::new(),
    };
    for i in 0..COUNTER {
        if make.rng.chance(80) {
            make.env[i as usize] = Some(make.constant(FORMS[i as usize]));
        }
    }
    make.body();
    make.ret();
    let mut g = make.m.g;
    g.settle();
    no_barriers(&mut g, &mut make.rng);
    if make.rng.chance(70) {
        // The ops with no check, each with a good reason.
        ep9_opt::pass::range::run(&mut g);
    }
    Plan {
        g,
        stores: make.stores,
    }
}

/// Some stores of a value that is no cell know it.
fn no_barriers(g: &mut Graph, rng: &mut Rng) {
    let all: Vec<NodeId> = g.order().collect();
    for n in all {
        let new = match g.node(n).op {
            Op::StoreField { at, .. } => Op::StoreField { at, barrier: false },
            Op::StoreCases { cases, .. } => Op::StoreCases {
                cases,
                barrier: false,
            },
            _ => continue,
        };
        let v = g.node(g.node(n).ins[1]);
        let cell = v.repr == Repr::Tagged && !v.ty.disjoint(Ty::CELL);
        if cell || rng.chance(30) {
            continue;
        }
        let node = g.node_mut(n);
        node.op = new;
        if !new.is_guard() {
            node.frame = None;
        }
    }
}

type Env = [Option<NodeId>; LOCALS as usize];

struct Gen {
    rng: Rng,
    m: Make,
    params: Vec<NodeId>,
    env: Env,
    /// The values that a node here may read, next to those of `env` and the parameters.
    open: Vec<NodeId>,
    /// The counter of a loop that ends at the length of the array.
    index: Option<NodeId>,
    /// An array with its `Elements`, while no node could change the array, and if it may be
    /// written.
    cells: Vec<(NodeId, NodeId, bool)>,
    /// The object below a check of its shape, while no node could change it, and the shape if it is one.
    shape: Option<(NodeId, Option<usize>)>,
    /// The registers that the loops around this place do not write.
    frozen: [bool; LOCALS as usize],
    depth: u32,
    left: usize,
    calls: bool,
    effects: bool,
    features: Features,
    stores: BTreeMap<u32, [Operand; 3]>,
}

impl Gen {
    // ---- values ----

    fn constant(&mut self, form: Repr) -> NodeId {
        let op = match form {
            Repr::Int32 if self.rng.chance(80) => Op::ConstInt32(self.rng.pick(&INT32S)),
            Repr::Int32 => Op::ConstInt32(self.rng.next() as i32),
            Repr::Float64 => Op::ConstFloat64(self.rng.pick(&DOUBLES).to_bits()),
            Repr::Tagged => {
                let i = V.int32(self.rng.pick(&INT32S));
                let d = V.number(self.rng.pick(&DOUBLES));
                let all = [V.undefined, V.null, V.true_, V.false_, i, d, i, d];
                Op::Const(self.rng.pick(&all))
            }
            _ => {
                // There is no constant of this form.
                let x = self.value(Repr::Tagged);
                let op = self.rng.pick(&[Op::IsTrue, Op::IsFalse, Op::IsNullish]);
                return self.op(op, &[x]);
            }
        };
        self.op(op, &[])
    }

    fn values(&self, form: Repr) -> Vec<NodeId> {
        let known = self.env.iter().flatten().chain(&self.params);
        let all = known.chain(&self.open).copied();
        all.filter(|&v| self.m.g.node(v).repr == form).collect()
    }

    fn value(&mut self, form: Repr) -> NodeId {
        let all = self.values(form);
        if all.is_empty() || self.rng.chance(12) {
            self.constant(form)
        } else {
            self.rng.pick(&all)
        }
    }

    /// A node with a result that later nodes may read.
    fn op(&mut self, op: Op, ins: &[NodeId]) -> NodeId {
        let n = self.m.op(op, ins);
        self.open.push(n);
        n
    }

    fn guard(&mut self, op: Op, ins: &[NodeId]) -> NodeId {
        let forms = [Repr::Int32, Repr::Float64, Repr::Tagged, Repr::Bool];
        let form = self.rng.pick(&forms);
        let all = self.values(form);
        let acc = (!all.is_empty() && self.rng.chance(50)).then(|| self.rng.pick(&all));
        let f = self.state(acc);
        let n = self.m.guard(op, ins, f);
        if self.m.g.node(n).repr != Repr::None {
            self.open.push(n);
        }
        n
    }

    fn state(&mut self, acc: Option<NodeId>) -> FrameId {
        let params = self.params.iter().enumerate();
        let mut regs: Vec<(Register, NodeId)> = params.map(|(k, &v)| (a(k as u32), v)).collect();
        for (i, v) in self.env.iter().enumerate() {
            regs.extend(v.map(|v| (r(i as u32), v)));
        }
        self.m.state(acc, &regs)
    }

    /// The result of an instruction goes to a register, or stays a value of the graph.
    fn write(&mut self, v: NodeId) {
        let form = self.m.g.node(v).repr;
        let i = self.rng.below(COUNTER as usize);
        if FORMS[i] == form && !self.frozen[i] {
            self.env[i] = Some(v);
        }
    }

    // ---- instructions ----

    fn body(&mut self) {
        let count = 1 + self.rng.below(6);
        for _ in 0..count {
            if self.left == 0 {
                return;
            }
            self.left -= 1;
            self.m.bc += 4;
            match self.rng.below(100) {
                0..=9 if self.depth < 4 => self.diamond(),
                10..=21 if self.depth < 4 => self.count_loop(),
                22..=24 => self.early(),
                25..=27 if self.features.native && self.effects => self.step_branch(),
                _ => self.instruction(),
            }
        }
        if self.depth == 0 && self.left > 0 {
            self.body();
        }
    }

    fn instruction(&mut self) {
        let v = match self.rng.below(100) {
            0..=23 => {
                let (x, y) = (self.value(Repr::Int32), self.value(Repr::Int32));
                // Those with no check come from the pass.
                let op = self.rng.pick(&Int32Op::ALL).checked();
                if self.rng.chance(5) {
                    self.op(Op::Clz32, &[x])
                } else if op.proven() {
                    self.op(Op::Int32(op), &[x, y])
                } else {
                    self.guard(Op::Int32(op), &[x, y])
                }
            }
            24..=37 => {
                let (x, y) = (self.value(Repr::Float64), self.value(Repr::Float64));
                match self.rng.below(8) {
                    0 => self.op(Op::Float64Neg, &[x]),
                    1 => {
                        let i = self.value(Repr::Int32);
                        self.op(Op::Int32ToFloat64, &[i])
                    }
                    2 | 3 => {
                        let f = self.rng.pick(&FloatFn::ALL);
                        if self.rng.chance(20) {
                            let (_, f) = self.rng.pick(&FloatCall::ALL);
                            let args: &[NodeId] = if f.two() { &[x, y] } else { &[x] };
                            self.op(Op::Float64Call(f), args)
                        } else {
                            self.op(Op::Float64Fn(f), &[x])
                        }
                    }
                    _ => {
                        let op = self.rng.pick(&FloatOp::ALL);
                        self.op(Op::Float64(op), &[x, y])
                    }
                }
            }
            38..=49 => self.test(),
            50..=61 => self.check(),
            62..=67 => {
                let form = self.rng.pick(&[Repr::Int32, Repr::Float64, Repr::Bool]);
                let x = self.value(form);
                let op = match form {
                    Repr::Int32 => Op::BoxInt32,
                    Repr::Float64 => Op::BoxFloat64,
                    _ => Op::BoxBool,
                };
                self.op(op, &[x])
            }
            68..=82 => match self.element() {
                Some(v) => v,
                None => return,
            },
            83..=84 => self.memory(),
            85..=88 => match self.property() {
                Some(v) => v,
                None => return,
            },
            _ if !self.effects => self.value(Repr::Int32),
            89..=96 => self.step(),
            _ if self.calls => self.call(),
            _ => self.value(Repr::Float64),
        };
        self.write(v);
        // One register goes dead, but not in a loop: its phi needs a value at the end.
        if self.depth == 0 && self.rng.chance(5) {
            let i = self.rng.below(COUNTER as usize);
            self.env[i] = None;
        }
    }

    fn test(&mut self) -> NodeId {
        let conds = [Cond::Eq, Cond::Ne, Cond::Lt, Cond::Le, Cond::Gt, Cond::Ge];
        let c = self.rng.pick(&conds);
        match self.rng.below(10) {
            8 => {
                let x = self.value(Repr::Tagged);
                self.op(Op::Truthy, &[x])
            }
            9 => {
                let x = match self.rng.below(3) {
                    0 => self.value(Repr::Tagged),
                    1 => self.params[3],
                    _ => {
                        let o = self.op(Op::Realm(RealmCell::Lexical), &[]);
                        self.open.pop();
                        o
                    }
                };
                self.op(Op::Is(HOLDER), &[x])
            }
            0..=2 => {
                let (x, y) = (self.value(Repr::Int32), self.value(Repr::Int32));
                self.op(Op::CompareInt32(c), &[x, y])
            }
            3 | 4 => {
                let (x, y) = (self.value(Repr::Float64), self.value(Repr::Float64));
                self.op(Op::CompareFloat64(c), &[x, y])
            }
            5 => {
                let x = self.value(Repr::Float64);
                self.op(Op::Float64ToBool, &[x])
            }
            6 => {
                let (x, y) = (self.value(Repr::Tagged), self.value(Repr::Tagged));
                self.op(Op::RefEqual, &[x, y])
            }
            _ => {
                let x = self.value(Repr::Bool);
                self.op(Op::BoolNot, &[x])
            }
        }
    }

    fn check(&mut self) -> NodeId {
        if self.rng.chance(25) {
            let x = self.value(Repr::Float64);
            return self.guard(Op::TruncateFloat64, &[x]);
        }
        if self.rng.chance(15) {
            // Most doubles are no int32: a floor of one is one more often.
            let mut x = self.value(Repr::Float64);
            if self.rng.chance(70) {
                let i = self.value(Repr::Int32);
                x = self.op(Op::Int32ToFloat64, &[i]);
            } else if self.rng.chance(70) {
                x = self.op(Op::Float64Fn(FloatFn::Floor), &[x]);
            }
            return self.guard(Op::Float64ToInt32, &[x]);
        }
        if self.rng.chance(10) {
            let some = [
                self.params[3],
                self.params[3],
                self.params[2],
                self.params[0],
            ];
            let x = self.rng.pick(&some);
            return self.guard(Op::CheckObject, &[x]);
        }
        let x = self.value(Repr::Tagged);
        // Most checks pass: a run that ends at once tests little.
        let ty = self.m.g.node(x).ty;
        let op = if self.rng.chance(6) {
            let all = [Op::CheckInt32, Op::CheckNumber, Op::CheckBool];
            self.rng.pick(&all)
        } else if ty.is(Ty::INT32) {
            self.rng.pick(&[Op::CheckInt32, Op::TruncateInt32])
        } else if ty.is(Ty::NUMBER) || x == self.params[0] {
            Op::CheckNumber
        } else if ty.is(Ty::BOOL) {
            Op::CheckBool
        } else if x == self.params[1] {
            Op::CheckInt32
        } else {
            Op::CheckNotHole
        };
        self.guard(op, &[x])
    }

    fn array(&mut self) -> (NodeId, Stores, bool) {
        let mut kinds = ElementsKindSet::of(self.rng.pick(&KINDS));
        let wide = self.rng.chance(70);
        for k in KINDS {
            if wide || self.rng.chance(20) {
                kinds = kinds.union(ElementsKindSet::of(k));
            }
        }
        let writable = self.rng.chance(40);
        let stores = Stores::of(kinds).expect("no dictionary");
        let p = self.params[2];
        let n = self.guard(Op::CheckArray { kinds, writable }, &[p]);
        (n, stores, writable)
    }

    fn element(&mut self) -> Option<NodeId> {
        let known = (!self.cells.is_empty() && self.rng.chance(60)).then(|| {
            let i = self.rng.below(self.cells.len());
            self.cells[i]
        });
        let (array, cell, stores, writable) = match known {
            Some((array, cell, writable)) => (array, Some(cell), Stores::Both, writable),
            None => {
                let (array, stores, writable) = self.array();
                let cell = self.rng.chance(40).then(|| {
                    let all: Vec<ElementsKind> = stores.kinds().kinds().collect();
                    let mut some = ElementsKindSet::of(self.rng.pick(&all));
                    for &k in &all {
                        if self.rng.chance(60) {
                            some = some.union(ElementsKindSet::of(k));
                        }
                    }
                    let op = Op::Elements { kinds: some };
                    let cell = self.guard(op, &[array]);
                    // No Value, so no other node may take it.
                    self.open.pop();
                    self.cells.push((array, cell, writable));
                    cell
                });
                (array, cell, stores, writable)
            }
        };
        if self.rng.chance(15) {
            return Some(self.op(Op::ArrayLength, &[array]));
        }
        let mut index = self.value(Repr::Int32);
        match self.index.filter(|_| self.rng.chance(60)) {
            Some(i) => index = i,
            None if self.rng.chance(70) => {
                let i = self.rng.below(5) as i32;
                index = self.op(Op::ConstInt32(i), &[]);
            }
            None => {}
        }
        if self.effects && writable && self.rng.chance(70) {
            return self.store(array, index, cell, stores);
        }
        let mut ins = vec![array, index];
        ins.extend(cell);
        let load = Op::LoadElement {
            stores,
            inside: false,
            kinds: ElementsKindSet::EMPTY,
        };
        let n = self.guard(load, &ins);
        let form = match self.rng.below(4) {
            0 | 1 => Repr::Float64,
            2 if stores == Stores::Values => Repr::Int32,
            _ => Repr::Tagged,
        };
        let ty = {
            self.m.g.node_mut(n).repr = form;
            self.m.g.ty_of(n)
        };
        self.m.g.node_mut(n).ty = ty;
        Some(n)
    }

    /// T0 must be able to run the store too, so its operands are constants or in registers.
    fn store(
        &mut self,
        array: NodeId,
        index: NodeId,
        cell: Option<NodeId>,
        stores: Stores,
    ) -> Option<NodeId> {
        let i = match self.m.g.const_value(index) {
            Some(v) => Operand::Value(v),
            None => {
                let i = self.env.iter().position(|&v| v == Some(index))?;
                Operand::Slot(r(i as u32))
            }
        };
        let (value, from) = self.stored()?;
        if self.rng.chance(35) {
            let array = self.guard(Op::CheckGrows, &[array]);
            self.guard(Op::GrowElement { stores }, &[array, index, value]);
        } else {
            let mut ins = vec![array, index, value];
            let takes = |c: &NodeId| match self.m.g.node(*c).op {
                Op::Elements { kinds } => match Stores::of(kinds) {
                    Some(Stores::Doubles) => true,
                    Some(Stores::Values) => self.m.g.node(value).repr == Repr::Int32,
                    _ => false,
                },
                _ => false,
            };
            ins.extend(cell.filter(takes));
            let store = Op::StoreElement {
                stores,
                inside: false,
                kinds: ElementsKindSet::EMPTY,
            };
            self.guard(store, &ins);
        }
        let bc = self.m.bc;
        self.stores.insert(bc, [Operand::Slot(a(2)), i, from]);
        // The slow arm can give the array another cell.
        self.cells.clear();
        None
    }

    /// A value for a store, and where T0 finds it.
    fn stored(&mut self) -> Option<(NodeId, Operand)> {
        let form = self.rng.pick(&[Repr::Int32, Repr::Float64, Repr::Tagged]);
        let all: Vec<usize> = (0..LOCALS as usize)
            .filter(|&i| self.env[i].is_some_and(|v| self.m.g.node(v).repr == form))
            .collect();
        Some(if all.is_empty() || self.rng.chance(20) {
            let c = self.constant(form);
            (c, Operand::Value(self.m.g.const_value(c)?))
        } else if form == Repr::Tagged && self.rng.chance(30) {
            (self.params[3], Operand::Slot(a(3)))
        } else {
            let i = self.rng.pick(&all);
            (self.env[i]?, Operand::Slot(r(i as u32)))
        })
    }

    // ---- properties ----

    fn ids(&mut self, shapes: &[usize]) -> IdSet {
        let ids: Vec<u32> = shapes.iter().map(|&k| OBJECT_SHAPES[k]).collect();
        self.m.g.add_ids(&ids)
    }

    /// The object `a3` below a check of its shape: one shape, or any of them.
    fn object(&mut self, one: Option<usize>) -> NodeId {
        if let Some((n, have)) = self.shape
            && (one.is_none() || one == have)
            && self.rng.chance(80)
        {
            return n;
        }
        let one = one.or_else(|| self.rng.chance(30).then_some(0));
        let ids = match one {
            Some(k) => self.ids(&[k]),
            None => self.ids(&[0, 1, 2]),
        };
        let p = self.params[3];
        let n = self.guard(Op::CheckShapes(ids), &[p]);
        self.shape = Some((n, one));
        n
    }

    fn cases(&mut self, store: bool) -> CaseList {
        let mut shapes = vec![0, 1, 2];
        if self.rng.chance(20) {
            shapes.pop();
        }
        if self.rng.chance(50) {
            shapes.reverse();
        }
        let mut cases = Vec::new();
        while !shapes.is_empty() {
            let count = 1 + self.rng.below(shapes.len());
            let some: Vec<usize> = shapes.drain(..count).collect();
            let ids = self.ids(&some);
            let at = place(self.rng.below(8) as u32);
            let cell = self.rng.pick(&VALID);
            let get = match self.rng.below(4) {
                0 if !store => Get::Holder {
                    holder: HOLDER,
                    cell,
                    at,
                },
                1 if !store => Get::Missing { cell },
                _ => Get::Own(at),
            };
            cases.push(Case { ids, get });
        }
        self.m.g.add_cases(cases)
    }

    fn property(&mut self) -> Option<NodeId> {
        let at = place(self.rng.below(8) as u32);
        match self.rng.below(if self.effects { 16 } else { 10 }) {
            0 | 1 => {
                let o = self.object(None);
                Some(self.op(at.load(), &[o]))
            }
            2 => {
                let cell = self.rng.pick(&VALID);
                let holder = HOLDER;
                let o = self.guard(Op::CheckValid { cell, holder }, &[]);
                // It is the cell, and the object `a3` is not.
                let other = match self.rng.below(20) {
                    0..=9 => Some(o),
                    10 => Some(self.params[3]),
                    _ => None,
                };
                if let Some(x) = other {
                    self.guard(Op::CheckIs(holder), &[x]);
                }
                Some(self.op(at.load(), &[o]))
            }
            3 => {
                let cell = self.rng.pick(&VALID);
                self.guard(Op::CheckValid { cell, holder: cell }, &[]);
                // Nothing may read the result.
                self.open.pop();
                None
            }
            4 => {
                let x = self.params[0];
                let s = self.guard(Op::CheckString, &[x]);
                Some(self.op(Op::StringLength, &[s]))
            }
            5 => {
                let x = self.value(Repr::Tagged);
                let ty = self.m.g.node(x).ty;
                let number = ty.is(Ty::NUMBER) || x == self.params[0];
                let number = number != self.rng.chance(5);
                Some(self.guard(Op::CheckTag(number), &[x]))
            }
            6 => {
                let cell = self.rng.pick(&[RealmCell::Global, RealmCell::Lexical]);
                let o = self.op(Op::Realm(cell), &[]);
                let ids = self.ids(&[0, 1, 2]);
                let o = self.guard(Op::CheckShapes(ids), &[o]);
                Some(self.op(at.load(), &[o]))
            }
            7..=9 => {
                let list = self.cases(false);
                let o = self.params[3];
                Some(self.guard(Op::LoadCases(list), &[o]))
            }
            10..=12 => {
                let (value, from) = self.stored()?;
                let o = self.object(None);
                let f = self.state(None);
                let op = Op::StoreField { at, barrier: true };
                self.m.safe(op, &[o, value], f);
                self.put(from)
            }
            13 => {
                let (value, from) = self.stored()?;
                let cases = self.cases(true);
                let o = self.params[3];
                let op = Op::StoreCases {
                    cases,
                    barrier: true,
                };
                self.guard(op, &[o, value]);
                self.put(from)
            }
            _ => {
                let (value, from) = self.stored()?;
                let k = match self.shape {
                    Some((_, Some(k))) if k < 2 => k,
                    _ => self.rng.below(2),
                };
                let o = self.object(Some(k));
                let f = self.state(None);
                self.m.g.add_loose(&[OBJECT_SHAPES[k]]);
                let op = Op::AddField {
                    from: self.ids(&[k]),
                    to: self.ids(&[k + 1]),
                    at: place(8 + k as u32),
                    next: self.m.bc + 2,
                };
                self.m.safe(op, &[o, value], f);
                self.shape = Some((o, Some(k + 1)));
                self.put(from)
            }
        }
    }

    fn put(&mut self, from: Operand) -> Option<NodeId> {
        let bc = self.m.bc;
        let from = [Operand::Slot(a(3)), Operand::Value(0), from];
        self.stores.insert(bc, from);
        None
    }

    fn memory(&mut self) -> NodeId {
        if self.features.native && self.rng.chance(40) {
            return self.unit();
        }
        match self.rng.below(7) {
            // The cell is no function here: the word is the address of its SLOTS cell, which is no context.
            6 => self.op(Op::ContextOf(HOLDER), &[]),
            0 | 1 => {
                let at = place(self.rng.below(8) as u32);
                let object = self.object(None);
                self.op(at.load(), &[object])
            }
            2 => {
                let w = self.rng.pick(&[FrameWord::Callee, FrameWord::NewTarget]);
                self.op(Op::FrameWord(w), &[])
            }
            _ => {
                let c = self.op(Op::FrameWord(FrameWord::Context), &[]);
                let depth = self.rng.pick(&[0, 1, 1, 2, 2, 3]);
                let index = self.rng.pick(&[0, 1, 2, 3, 3, 9]);
                self.guard(Op::LoadContextSlot { depth, index }, &[c])
            }
        }
    }

    /// What the FunctionInfo and the FEEDBACK cell of the function have.
    fn unit(&mut self) -> NodeId {
        if self.rng.chance(40) {
            let i = self.rng.below(CONSTS as usize) as u32;
            return self.op(Op::UnitConst(i), &[]);
        }
        let s = self.rng.below(SITES as usize) as u32;
        let g = &mut self.m.g;
        let desc = Arc::new(ShapeDesc {
            proto: ProtoRef::Unknown,
            kind: ObjectKind::Ordinary,
            elements: None,
            flags: ShapeFlags::EMPTY,
            capacity: 4,
            keys: Vec::new(),
            fields: Vec::new(),
        });
        let live_id = None;
        let check = Op::CheckShape {
            cell: g.add_cell(2 * s),
            shapes: g.add_shapes([ShapeFact { desc, live_id }]),
            handler: handler(s),
        };
        let object = if self.rng.chance(95) {
            self.params[3]
        } else {
            self.value(Repr::Tagged)
        };
        let object = self.guard(check, &[object]);
        let offset = 16 + 8 * s;
        self.op(Op::LoadField { offset }, &[object])
    }

    // ---- safepoints ----

    fn acc(&mut self) -> Option<NodeId> {
        self.rng.chance(60).then(|| self.value(Repr::Tagged))
    }

    fn step(&mut self) -> NodeId {
        let acc = self.acc();
        let f = self.state(acc);
        let entries = [StepEntry::Step1, StepEntry::Number, StepEntry::Access];
        let entry = self.rng.pick(&entries);
        let count = self.rng.below(3) as u32;
        let writes = match count {
            0 => RegRange::NONE,
            _ => RegRange {
                first: r(SCRATCH),
                count,
            },
        };
        let ins: Vec<NodeId> = acc.into_iter().collect();
        let n = self.m.safe(Op::Step { entry, writes }, &ins, f);
        self.open.push(n);
        self.cells.clear();
        self.shape = None;
        for w in writes.iter() {
            let i = w.local_index().expect("a local") as usize;
            self.env[i] = None;
            if !self.in_loop() && self.rng.chance(70) {
                self.env[i] = Some(self.op(Op::SlotLoad(w), &[]));
            } else if self.rng.chance(50) {
                self.op(Op::SlotLoad(w), &[]);
            }
        }
        n
    }

    fn call(&mut self) -> NodeId {
        let f = self.state(None);
        let n = self.m.safe(Op::CallAny, &[], f);
        self.cells.clear();
        self.shape = None;
        self.keep_homes();
        self.open.push(n);
        n
    }

    /// Only the values that a register has are there after a JS call.
    fn keep_homes(&mut self) {
        let g = &self.m.g;
        // `Graph::js`, but an `IsTrue` is a value of its own: it is that of its input only while the input is
        // a boolean, and the phi of a loop can get a wider type when its last input comes.
        let js = |v: NodeId| {
            let mut from = v;
            while g.node(from).op.same_js_value() {
                from = g.node(from).ins[0];
            }
            match g.node(from).op {
                Op::IsTrue if g.const_value(v).is_none() => JsValue::Node(from),
                _ => g.js(v),
            }
        };
        let all = self.env.iter().flatten().chain(&self.params);
        let homes: Vec<JsValue> = all.map(|&v| js(v)).collect();
        self.open
            .retain(|&v| g.const_node(v) || homes.contains(&js(v)));
    }

    fn in_loop(&self) -> bool {
        self.frozen[COUNTER as usize]
    }

    // ---- control ----

    fn ret(&mut self) {
        self.m.bc += 4;
        if self.features.native && self.rng.chance(30) {
            let acc = self.acc();
            let f = self.state(acc);
            let ins: Vec<NodeId> = acc.into_iter().collect();
            self.m.safe(Op::LeaveT0, &ins, f);
            return;
        }
        let x = self.value(Repr::Tagged);
        self.m.op(Op::Return, &[x]);
    }

    fn condition(&mut self) -> NodeId {
        if self.rng.chance(60) {
            self.test()
        } else {
            self.value(Repr::Bool)
        }
    }

    /// `if (c) return x`, or an exit in the place of the return.
    fn early(&mut self) {
        let c = self.condition();
        let (yes, no) = (self.m.g.add_block(0), self.m.g.add_block(0));
        self.m.branch(c, yes, no);
        let open = self.open.len();
        self.enter(yes);
        if self.rng.chance(25) {
            self.guard(Op::Exit, &[]);
        } else {
            self.ret();
        }
        self.open.truncate(open);
        self.m.bc += 4;
        self.enter(no);
    }

    fn enter(&mut self, b: BlockId) {
        self.m.b = b;
        self.m.g.blocks[b.index()].bc = self.m.bc;
    }

    fn diamond(&mut self) {
        let c = self.condition();
        let (yes, no) = (self.m.g.add_block(0), self.m.g.add_block(0));
        self.m.branch(c, yes, no);
        self.arms(yes, no);
    }

    fn step_branch(&mut self) {
        let acc = self.acc();
        let f = self.state(acc);
        let ins: Vec<NodeId> = acc.into_iter().collect();
        let entry = StepEntry::Step1;
        self.m.safe(Op::StepBranch { entry }, &ins, f);
        self.cells.clear();
        self.shape = None;
        let (next, target) = (self.m.g.add_block(0), self.m.g.add_block(0));
        self.m.g.add_edge(self.m.b, next);
        self.m.g.add_edge(self.m.b, target);
        self.arms(next, target);
    }

    /// The two ways of a branch, and the merge.
    fn arms(&mut self, yes: BlockId, no: BlockId) {
        self.depth += 1;
        let (env, open, cells) = (self.env, self.open.clone(), self.cells.clone());
        let shape = self.shape;
        let mut shapes = Vec::new();
        let mut ends = Vec::new();
        for b in [yes, no] {
            (self.env, self.open, self.cells) = (env, open.clone(), cells.clone());
            self.shape = shape;
            self.m.bc += 4;
            self.enter(b);
            if self.rng.chance(75) {
                self.body();
            }
            self.m.bc += 4;
            ends.push((self.m.b, self.env, self.open.clone(), self.cells.clone()));
            shapes.push(self.shape);
        }
        self.shape = shapes[0].filter(|_| shapes[0] == shapes[1]);
        self.depth -= 1;
        self.m.bc += 4;
        let to = self.m.g.add_block(self.m.bc);
        for (b, ..) in &ends {
            self.m.b = *b;
            self.m.jump(to);
        }
        self.enter(to);
        // A value of before the branch may go on if no call was in its way.
        self.open = open;
        let both = |v: &NodeId| ends.iter().all(|e| e.2.contains(v));
        self.open.retain(|v| both(v));
        self.cells = cells;
        let both = |c: &(NodeId, NodeId, bool)| ends.iter().all(|e| e.3.contains(c));
        self.cells.retain(|c| both(c));
        for (i, form) in FORMS.into_iter().enumerate() {
            self.env[i] = match (ends[0].1[i], ends[1].1[i]) {
                (Some(x), Some(y)) if x == y && (self.frozen[i] || self.rng.chance(90)) => Some(x),
                (Some(x), Some(y)) => Some(self.m.phi(form, &[x, y])),
                _ => None,
            };
        }
        // A phi that no register has.
        let pairs = (
            ends[0].2.iter().rev().take(4),
            ends[1].2.iter().rev().take(4),
        );
        let pairs: Vec<(NodeId, NodeId)> = pairs.0.copied().zip(pairs.1.copied()).collect();
        for (x, y) in pairs {
            let form = self.m.g.node(x).repr;
            if form == self.m.g.node(y).repr && self.rng.chance(50) {
                let p = self.m.phi(form, &[x, y]);
                self.open.push(p);
            }
        }
    }

    /// A loop of a few rounds with a counter, a poll and one phi for each register that it writes.
    fn count_loop(&mut self) {
        let old = (self.frozen, self.calls, self.effects);
        let counter = (COUNTER + self.in_loop() as u32) as usize;
        if counter > COUNTER as usize && self.frozen[counter] {
            // Two loops around this place use both counters.
            return self.instruction();
        }
        self.calls &= self.rng.chance(40);
        self.effects &= self.calls || self.rng.chance(60);
        for i in 0..COUNTER as usize {
            self.frozen[i] |= self.rng.chance(40);
        }
        self.frozen[counter] = true;
        self.depth += 1;
        let zero = self.m.op(Op::ConstInt32(0), &[]);
        self.env[counter] = Some(zero);
        // What a step wrote is no value of a loop.
        for i in SCRATCH..LOCALS {
            self.env[i as usize] = None;
        }
        if self.effects {
            self.cells.clear();
            self.shape = None;
        }
        let header = self.m.bc + 4;
        let from = self.m.b;
        self.m.bc = header;
        if self.rng.chance(40) {
            // A check that `hoist` put here: its state is that of the header.
            self.array();
        }
        let h = self.m.g.add_block(header);
        self.m.b = from;
        self.m.jump(h);
        self.enter(h);
        let mut phis = Vec::new();
        for (i, form) in FORMS.into_iter().enumerate().take(SCRATCH as usize) {
            if let Some(v) = self.env[i]
                && (!self.frozen[i] || i == counter)
            {
                let p = self.m.phi(form, &[v]);
                self.env[i] = Some(p);
                phis.push((i, p, v));
            }
        }
        if self.calls {
            // A call in the loop is on the way from the use in one round to that in the next.
            let new = self.env;
            for &(i, ..) in &phis {
                self.env[i] = None;
            }
            self.keep_homes();
            self.env = new;
        }
        let entry = self.state(None);
        self.m.g.blocks[h.index()].entry = Some(entry);
        let old_index = self.index;
        let count = self.env[counter].expect("the counter");
        let limit = if self.rng.chance(30) {
            let (array, ..) = self.array();
            self.index = Some(count);
            self.op(Op::ArrayLength, &[array])
        } else {
            let rounds = self.rng.pick(&[0, 1, 2, 3, 5, 9]);
            self.op(Op::ConstInt32(rounds), &[])
        };
        let c = self.op(Op::CompareInt32(Cond::Lt), &[count, limit]);
        let (body, exit) = (self.m.g.add_block(0), self.m.g.add_block(0));
        self.m.branch(c, body, exit);
        let (env, open, cells) = (self.env, self.open.clone(), self.cells.clone());
        let shape = self.shape;
        self.m.bc += 4;
        self.enter(body);
        self.body();
        self.m.bc += 4;
        let one = self.op(Op::ConstInt32(1), &[]);
        let next = self.guard(Op::Int32(Int32Op::Add), &[count, one]);
        self.env[counter] = Some(next);
        self.m.bc += 4;
        let f = self.state(None);
        self.m.safe(Op::Poll { slot: 7 }, &[], f);
        self.m.jump(h);
        for (i, p, v) in phis {
            let last = self.env[i].expect("a register of a loop has a value");
            self.m.g.set_ins(p, &[v, last]);
        }
        self.m.bc += 4;
        (self.env, self.open, self.cells) = (env, open, cells);
        (self.shape, self.index) = (shape, old_index);
        self.enter(exit);
        self.env[counter] = None;
        self.depth -= 1;
        (self.frozen, self.calls, self.effects) = old;
    }
}

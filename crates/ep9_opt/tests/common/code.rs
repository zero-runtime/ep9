//! Random functions as bytecode, with random facts, from the builder of `ep9_bytecode`: every opcode with
//! every kind of operand, also in places where no JS source gives it. The VM verifier takes each of them.
//! The same seed gives the same function.
//!
//! ```text
//!  body     instructions ; if, if else ; loops with breaks and continues ; try ; switch ; return, throw
//!  facts    right, wrong or none: a fact is a prediction, so the code must be right with each of them
//! ```
//!
//! The accumulator has no value after some opcodes, and at the start of a loop. A function that reads it
//! there is no function of the front end; 1 function in 50 may do so ([`Made::sane`]).

use std::sync::Arc;

use ep9_bytecode::*;
use ep9_facts::*;
use ep9_opt::request::{
    Callee, Inlinee, LiveAccess, LiveCall, LiveCase, LiveHolder, LiveIds, MathFn,
};

use super::no_facts;
use super::random::Rng;

/// The registers of the function under test.
const WIDTHS: [u32; 5] = [1, 3, 8, 20, 300];
/// The slots of each scope, and how many scopes are in each other.
const SLOTS: u32 = 8;
const SCOPES: u32 = 4;

/// Opcodes that the builder has a typed form for: they come more often.
const COMMON: [Opcode; 59] = {
    use Opcode as O;
    [
        O::LdaZero,
        O::LdaSmi,
        O::LdaUndefined,
        O::LdaNull,
        O::LdaTrue,
        O::LdaConstant,
        O::Ldar,
        O::Ldar,
        O::Ldar,
        O::Star,
        O::Star,
        O::Star,
        O::Star,
        O::Mov,
        O::Add,
        O::Add,
        O::Sub,
        O::Mul,
        O::Div,
        O::Mod,
        O::BitwiseOr,
        O::BitwiseAnd,
        O::ShiftLeft,
        O::ShiftRightLogical,
        O::AddSmi,
        O::MulSmi,
        O::BitwiseOrSmi,
        O::ShiftRightLogicalSmi,
        O::Inc,
        O::Dec,
        O::Negate,
        O::BitwiseNot,
        O::ToNumeric,
        O::TestEqual,
        O::TestEqualStrict,
        O::TestLessThan,
        O::TestGreaterThanOrEqual,
        O::TestUndetectable,
        O::ToBooleanLogicalNot,
        O::GetNamedProperty,
        O::GetKeyedProperty,
        O::GetKeyedProperty,
        O::SetKeyedProperty,
        O::SetKeyedProperty,
        O::LdaContextSlot,
        O::LdaCurrentContextSlot,
        O::StaContextSlot,
        O::StaCurrentContextSlot,
        O::ThrowReferenceErrorIfHole,
        O::GetNamedProperty,
        O::GetNamedProperty,
        O::GetNamedProperty,
        O::SetNamedProperty,
        O::SetNamedProperty,
        O::SetNamedProperty,
        O::DefineNamedOwnProperty,
        O::LdaGlobal,
        O::LdaGlobal,
        O::StaGlobal,
    ]
};

const JUMPS: [Opcode; 11] = {
    use Opcode as O;
    [
        O::JumpIfTrue,
        O::JumpIfFalse,
        O::JumpIfToBooleanTrue,
        O::JumpIfToBooleanFalse,
        O::JumpIfNull,
        O::JumpIfNotNull,
        O::JumpIfUndefined,
        O::JumpIfNotUndefined,
        O::JumpIfUndefinedOrNull,
        O::JumpIfJSReceiver,
        O::JumpIfForInDone,
    ]
};

/// The opcodes that come more often in a function whose calls can go into the graph.
const CALLS: [Opcode; 10] = {
    use Opcode as O;
    [
        O::CallUndefinedReceiver0,
        O::CallUndefinedReceiver1,
        O::CallUndefinedReceiver1,
        O::CallUndefinedReceiver2,
        O::CallUndefinedReceiver2,
        O::CallUndefinedReceiver,
        O::CallProperty1,
        O::CallProperty2,
        O::GetNamedProperty,
        O::SetNamedProperty,
    ]
};

/// The functions that a call, a getter and a setter can name.
pub const BODIES: [u32; 3] = [3, 4, 5];

/// A small function, with what a request has of it.
pub struct Body {
    pub function: u32,
    pub live: LiveIds,
    pub exited: Vec<u32>,
    pub flags: u32,
}

/// A function (number 1 of the unit) with its facts.
pub struct Made {
    pub unit: VerifiedUnit,
    pub facts: FactSnapshot,
    /// The live ids: 4 in 5 rows agree with the fact.
    pub live: LiveIds,
    /// The slots with exits.
    pub exited: Vec<u32>,
    /// The accumulator has a value at each read.
    pub sane: bool,
    /// The functions of `live` by their index; none in 2 of 3 seeds.
    pub bodies: Vec<Body>,
}

impl Made {
    /// The bodies as a request has them.
    pub fn inlinees(&self) -> Vec<Inlinee<'_>> {
        let one = |b: &'_ Body| {
            let f = &self.unit.unit().functions[b.function as usize];
            (f, b.function, b.flags)
        };
        self.bodies
            .iter()
            .map(|b| {
                let (f, function, flags) = one(b);
                Inlinee {
                    function,
                    bytecode: &f.bytecode,
                    handlers: &f.handlers,
                    constants: &f.constants,
                    slot_kinds: &f.feedback_slots,
                    register_count: f.register_count,
                    parameter_count: f.parameter_count,
                    flags,
                    facts: &self.facts,
                    exited: &b.exited,
                    live: Some(&b.live),
                    has_vector: true,
                }
            })
            .collect()
    }
}

/// The function of `seed`.
pub fn function(seed: u64) -> Made {
    let mut rng = Rng(super::random::mix(seed));
    let options = UnitOptions {
        code_kind: CodeKind::Script,
        strict: false,
        typescript: None,
        engine_build_id: [0; 16],
        embed_source: false,
    };
    let mut unit = UnitBuilder::new("f", options);
    let mut scope = None;
    for _ in 0..SCOPES {
        let slots = (0..SLOTS).map(|i| (UnitString::new(&format!("v{i}")), VariableMode::Let));
        let flags = ScopeFlags::NEEDS_CONTEXT;
        scope = Some(unit.add_scope(ScopeKind::Function, flags, scope, slots.collect()));
    }
    let mut meta = FunctionMeta::entry(CodeKind::Script, false, 1);
    let leaf = |meta: FunctionMeta| {
        let mut b = FunctionBuilder::new(meta);
        b.set_statement_position(0);
        b.lda_undefined().return_();
        b.finish().expect("a leaf")
    };
    unit.set_function(FunctionId(0), leaf(meta.clone()));
    meta.kind = FunctionKind::Normal;
    meta.parent = Some(FunctionId(1));
    unit.set_function(FunctionId(2), leaf(meta.clone()));
    meta.parent = Some(FunctionId(0));
    // The bodies have random numbers of their own, so a seed keeps its function 1.
    let mut more = Rng(super::random::mix(seed ^ 0xB0D1));
    let calls = seed % 3 == 1;
    let mut slots_of = Vec::new();
    for function in BODIES {
        meta.parameter_count = more.below(3) as u32;
        let mut g = Gen {
            room: [2, 4, 8, 16][more.below(4)],
            params: meta.parameter_count,
            width: [1, 3, 8][more.below(3)],
            depth: more.below(3) as u32,
            loops: Vec::new(),
            slots: Vec::new(),
            scope: scope.expect("a scope"),
            acc: true,
            sane: true,
            wild: 3,
            calls: false,
            b: FunctionBuilder::new(meta.clone()),
            rng: more,
        };
        g.b.set_statement_position(0);
        g.b.new_register_list(g.width);
        g.b.lda_smi(3);
        while g.room > 0 {
            g.statement();
        }
        g.need_acc();
        g.b.return_();
        unit.set_function(FunctionId(function), g.b.finish().expect("a body"));
        slots_of.push(g.slots);
        more = g.rng;
    }
    meta.parameter_count = rng.below(5) as u32;

    let sane = !rng.chance(2);
    let width = rng.pick(&WIDTHS);
    let params = meta.parameter_count;
    let mut b = FunctionBuilder::new(meta);
    b.set_statement_position(0);
    b.new_register_list(width);
    let depth = rng.below(5) as u32;
    let mut g = Gen {
        room: [10, 25, 60, 150][rng.below(4)],
        rng,
        b,
        params,
        width,
        depth,
        loops: Vec::new(),
        slots: Vec::new(),
        scope: scope.expect("a scope"),
        acc: true,
        sane,
        wild: 25,
        calls,
    };
    g.b.lda_smi(3);
    while g.room > 0 {
        g.statement();
    }
    g.need_acc();
    g.b.return_();
    let Gen {
        mut rng, b, slots, ..
    } = g;
    unit.set_function(FunctionId(1), b.finish().expect("the function"));
    let unit = unit.finish().expect("a unit that the verifier takes");

    let mut facts = no_facts();
    let mut live = LiveIds::default();
    let mut exited = Vec::new();
    for (slot, kind) in slots.into_iter().enumerate() {
        let slot = slot as u32;
        if rng.chance(4) {
            exited.push(slot);
        }
        let Some(fact) = fact(&mut rng, kind).filter(|_| rng.chance(90)) else {
            continue;
        };
        let mut flags = RecordFlags::EMPTY;
        if rng.chance(3) {
            flags |= RecordFlags::EXITED;
        }
        let meta = RecordMeta {
            flags,
            confidence: 0,
        };
        rows(&mut rng, slot, &fact, &mut live);
        facts.insert_with(1, slot, fact, meta).expect("a good fact");
    }
    let mut bodies = Vec::new();
    if calls {
        let kinds = &unit.unit().functions[1].feedback_slots;
        let old = std::mem::replace(&mut facts, no_facts());
        let mut kept: Vec<(u32, SlotFacts)> = Vec::new();
        for slot in 0..kinds.len() as u32 {
            if let Some(f) = old.get(1, slot) {
                kept.push((slot, f.clone()));
            }
        }
        calls_of(&mut more, kinds, &mut kept, &mut live);
        for (slot, f) in kept {
            let meta = old.meta(1, slot).unwrap_or(RecordMeta {
                flags: RecordFlags::EMPTY,
                confidence: 0,
            });
            facts.insert_with(1, slot, f, meta).expect("a good fact");
        }
        for (function, kinds) in BODIES.into_iter().zip(slots_of) {
            let mut own = LiveIds {
                holders: std::mem::take(&mut live.holders),
                ..LiveIds::default()
            };
            let mut exited = Vec::new();
            for (slot, kind) in kinds.into_iter().enumerate() {
                let slot = slot as u32;
                if more.chance(3) {
                    exited.push(slot);
                }
                if let Some(fact) = fact(&mut more, kind) {
                    rows(&mut more, slot, &fact, &mut own);
                    facts.insert(function, slot, fact).expect("a good fact");
                }
            }
            live.holders = std::mem::take(&mut own.holders);
            bodies.push(Body {
                function,
                live: own,
                exited,
                flags: if more.chance(3) {
                    64 << more.below(5)
                } else {
                    0
                },
            });
        }
    }
    Made {
        bodies,
        unit,
        facts,
        live,
        exited,
        sane,
    }
}

/// Facts and rows of the call sites, and getters and setters in place of some fields.
fn calls_of(
    rng: &mut Rng,
    kinds: &[FeedbackSlotKind],
    facts: &mut Vec<(u32, SlotFacts)>,
    live: &mut LiveIds,
) {
    let js = |i: u32| FunctionRef::Js {
        unit: [0; 32],
        function: BODIES[i as usize],
    };
    let cell = |rng: &mut Rng, live: &mut LiveIds, slot| {
        if live.holders.len() > 3 && rng.chance(50) {
            return rng.below(live.holders.len()) as u32;
        }
        let cell = 0x5000 + 16 * live.holders.len() as u64;
        live.holders.push(LiveHolder {
            slot,
            case: 0,
            cell,
        });
        live.holders.len() as u32 - 1
    };
    for (slot, kind) in kinds.iter().enumerate() {
        let slot = slot as u32;
        let i = rng.below(BODIES.len()) as u32;
        if *kind == FeedbackSlotKind::Call {
            let math = rng.chance(40);
            let targets = match rng.below(20) {
                0 => Vec::new(),
                1 => vec![js(0), js(1)],
                _ if math => vec![FunctionRef::Builtin(0x800)],
                _ => vec![js(i)],
            };
            let state = match targets.len() {
                0 => IcState::Megamorphic,
                1 => IcState::Monomorphic,
                _ => IcState::Polymorphic,
            };
            let fact = SlotFacts::Call(CallFacts {
                count: 1,
                callees: TargetFacts { state, targets },
                result: TypeSet::EMPTY,
            });
            facts.push((slot, fact));
            if rng.chance(90) {
                let is = if math != rng.chance(3) {
                    if rng.chance(8) {
                        Callee::ParseInt
                    } else {
                        Callee::Math(rng.pick(&MathFn::ALL).1)
                    }
                } else {
                    Callee::Body(if rng.chance(3) { 7 } else { i })
                };
                let callee = cell(rng, live, slot);
                live.calls.push(LiveCall { slot, callee, is });
            }
            continue;
        }
        let set = *kind == FeedbackSlotKind::StoreNamed;
        let place = facts.iter_mut().find(|f| f.0 == slot);
        let Some((_, SlotFacts::LoadNamed(p) | SlotFacts::StoreNamed(p))) = place else {
            continue;
        };
        let rows: Vec<usize> = (0..live.cases.len())
            .filter(|&k| live.cases[k].slot == slot)
            .collect();
        let ([case], &[row], true) = (&mut p.cases[..], &rows[..], rng.chance(50)) else {
            continue;
        };
        let depth = rng.below(2) as u8;
        case.access = match set {
            true => Access::Setter {
                depth,
                setter: js(i),
            },
            false => Access::Getter {
                depth,
                getter: js(i),
            },
        };
        let deep = (depth == 1) != rng.chance(3);
        let chain = deep.then(|| (cell(rng, live, slot), cell(rng, live, slot)));
        let pair = cell(rng, live, slot);
        let kind = if rng.chance(97) { 1 } else { 9 };
        live.cases[row].handler = super::V.int32(kind | (24 + 8 * rng.below(4) as i32) << 4);
        live.cases[row].access = LiveAccess::Accessor {
            chain,
            pair,
            body: i,
        };
    }
}

/// The rows of the slot.
fn rows(rng: &mut Rng, slot: u32, fact: &SlotFacts, live: &mut LiveIds) {
    let cell = |rng: &mut Rng, live: &mut LiveIds, case| {
        // Some sites have a holder and a validity cell in common.
        if !live.holders.is_empty() && rng.chance(50) {
            return rng.below(live.holders.len()) as u32;
        }
        let cell = 0x5000 + 16 * live.holders.len() as u64;
        live.holders.push(LiveHolder { slot, case, cell });
        live.holders.len() as u32 - 1
    };
    let id = |rng: &mut Rng| 0x3_0000 + 64 * rng.below(5) as u32;
    let handler = |rng: &mut Rng, field: u32, kinds: usize| {
        let (inside, k) = (field < 4, rng.below(kinds) as i32);
        let kind = [1, 9, 11, 13][k as usize] + i32::from(!inside);
        let offset = 24 + 8 * if inside { field } else { field - 4 };
        super::V.int32(kind | (offset as i32) << 4)
    };
    let row = |rng: &mut Rng, case, handler, access| LiveCase {
        slot,
        case,
        shape_id: id(rng),
        handler,
        access,
    };
    let (facts, kinds) = match fact {
        SlotFacts::LoadNamed(f) => (f, 1),
        SlotFacts::StoreNamed(f) | SlotFacts::DefineNamedOwn(f) => (f, 4),
        SlotFacts::LoadGlobal(_)
        | SlotFacts::LoadGlobalInsideTypeof(_)
        | SlotFacts::StoreGlobal(_) => {
            let access = if rng.chance(50) {
                LiveAccess::Lexical
            } else {
                LiveAccess::Global { lexical: id(rng) }
            };
            let h = handler(rng, 5, 1);
            for _ in 0..rng.pick(&[1, 1, 1, 1, 0, 2]) {
                live.cases.push(row(rng, 0, h, access));
            }
            return;
        }
        _ => return,
    };
    for (i, case) in facts.cases.iter().enumerate() {
        for _ in 0..rng.pick(&[1, 1, 1, 1, 1, 2, 0]) {
            let good = rng.chance(95);
            let i = i as u32;
            let capacity = |s: &ShapeDesc| u32::from(s.capacity);
            let field =
                |place: u32, capacity: u32| if place < capacity { place } else { 4 + place };
            let (at, access) = match &case.access {
                Access::OwnField { field: k } if good => (
                    field(u32::from(*k), capacity(&case.receiver)),
                    LiveAccess::Own,
                ),
                Access::StringLength => (0, LiveAccess::StringLength),
                Access::ProtoField { field: k, .. }
                    if case.receiver.kind == ObjectKind::String && rng.chance(95) =>
                {
                    let (holder, valid) = (cell(rng, live, i), cell(rng, live, i));
                    (u32::from(*k), LiveAccess::OfString { holder, valid })
                }
                Access::ProtoField { field: k, .. } if good => {
                    let (holder, valid) = (cell(rng, live, i), cell(rng, live, i));
                    (u32::from(*k), LiveAccess::Proto { holder, valid })
                }
                Access::Missing { .. } if good => {
                    let valid = cell(rng, live, i);
                    (0, LiveAccess::Missing { valid })
                }
                Access::AddField { to, field: k } if good => {
                    let valid = rng.chance(70).then(|| cell(rng, live, i));
                    let at = field(u32::from(*k), capacity(to));
                    (at, LiveAccess::Add { to: id(rng), valid })
                }
                _ => (rng.below(8) as u32, LiveAccess::Own),
            };
            let handler = handler(rng, at, kinds);
            live.cases.push(row(rng, i, handler, access));
        }
    }
}

/// A loop around the instruction.
#[derive(Clone, Copy)]
struct Loop {
    exit: Label,
    next: Label,
}

struct Gen {
    rng: Rng,
    b: FunctionBuilder,
    params: u32,
    width: u32,
    /// How many statements may still be in each other.
    depth: u32,
    /// How many instructions may still come.
    room: u32,
    loops: Vec<Loop>,
    /// The kind of each feedback slot.
    slots: Vec<FeedbackSlotKind>,
    scope: ScopeId,
    /// The accumulator has a value.
    acc: bool,
    sane: bool,
    /// How many of 100 instructions have any opcode.
    wild: u64,
    /// Calls come more often.
    calls: bool,
}

impl Gen {
    fn statement(&mut self) {
        if self.depth == 0 || self.rng.chance(70) {
            return self.instruction();
        }
        self.depth -= 1;
        match self.rng.below(20) {
            0..=6 => self.condition(),
            7..=13 => self.repeat(),
            14 | 15 => self.attempt(),
            16 => self.switch(),
            17 | 18 if !self.loops.is_empty() => {
                // A break or a continue, also out of more than one loop.
                let l = self.loops[self.rng.below(self.loops.len())];
                let to = if self.rng.chance(60) { l.exit } else { l.next };
                self.jump_if(to);
            }
            _ => {
                let over = self.b.new_label();
                self.jump_if(over);
                let had = self.acc;
                self.need_acc();
                match self.rng.below(4) {
                    0 => self.b.throw(),
                    1 => self.b.re_throw(),
                    _ => self.b.return_(),
                };
                if self.rng.chance(20) {
                    // Code that nothing reaches.
                    self.instruction();
                }
                self.b.bind(over);
                self.acc = had;
            }
        }
        self.depth += 1;
    }

    fn body(&mut self) {
        for _ in 0..self.rng.below(5) {
            self.statement();
        }
    }

    /// A value in the accumulator, if it has none.
    fn need_acc(&mut self) {
        if !self.acc && self.sane {
            let r = self.register();
            self.b.ldar(r);
            self.acc = true;
        }
    }

    /// A conditional jump; both ways keep the accumulator.
    fn jump_if(&mut self, to: Label) {
        let op = self.rng.pick(&JUMPS);
        if op == Opcode::JumpIfForInDone {
            let (i, n) = (self.register(), self.register());
            self.b.jump_if_for_in_done(to, i, n);
        } else {
            self.need_acc();
            self.b.emit(op, &[to.into_pending()]);
        }
        self.room = self.room.saturating_sub(1);
    }

    fn condition(&mut self) {
        let (other, end) = (self.b.new_label(), self.b.new_label());
        self.jump_if(other);
        let before = self.acc;
        self.body();
        let both = self.rng.chance(50);
        if both {
            self.b.jump(end);
        }
        let first = std::mem::replace(&mut self.acc, before);
        self.b.bind(other);
        if both {
            self.body();
        }
        self.b.bind(end);
        self.acc &= first;
    }

    fn repeat(&mut self) {
        let l = Loop {
            exit: self.b.new_label(),
            next: self.b.new_label(),
        };
        let depth = self.loops.len() as i32;
        let head = self.b.bound_label();
        self.acc = false;
        self.loops.push(l);
        self.body();
        // Without a way out the code after the loop is dead.
        if !self.rng.chance(3) {
            self.jump_if(l.exit);
        }
        self.body();
        self.b.bind(l.next);
        let slot = self.slot(FeedbackSlotKind::JumpLoop);
        self.b.jump_loop(head, depth, slot);
        self.loops.pop();
        self.b.bind(l.exit);
        self.acc = false;
    }

    fn attempt(&mut self) {
        let [start, end, target, done] = [(); 4].map(|()| self.b.new_label());
        let context = self.local();
        let kind = HandlerKind::Caught;
        self.b.add_handler(start, end, target, context, kind);
        self.b.bind(start);
        self.instruction();
        self.body();
        self.b.bind(end);
        self.b.jump(done);
        self.b.bind(target);
        // The exception is in the accumulator.
        self.acc = true;
        self.body();
        self.b.bind(done);
        self.acc = false;
    }

    fn switch(&mut self) {
        self.need_acc();
        let count = 1 + self.rng.below(4) as u32;
        let (table, cases) = self.b.jump_table(count);
        let base = self.rng.below(3) as i32 - 1;
        self.b.switch_on_smi(table, base);
        let end = self.b.new_label();
        self.body();
        for case in cases {
            if self.rng.chance(60) {
                self.b.jump(end);
            }
            self.b.bind(case);
            self.acc = false;
            self.body();
        }
        self.b.bind(end);
        self.acc = false;
    }

    fn instruction(&mut self) {
        self.room = self.room.saturating_sub(1);
        let op = if self.calls && self.rng.chance(25) {
            self.rng.pick(&CALLS)
        } else if self.rng.chance(100 - self.wild) {
            self.rng.pick(&COMMON)
        } else {
            self.any_opcode()
        };
        let info = op.info();
        if info.acc.reads() {
            self.need_acc();
        }
        let mut operands: Vec<PendingOperand> = Vec::new();
        // The registers of a list or a runtime call, for the operands after it.
        let mut count = None;
        for (i, o) in info.operands.iter().enumerate() {
            let pending = match o.kind {
                OperandKind::Reg | OperandKind::RegInOut => self.register().into_pending(),
                OperandKind::RegOut => self.target().into_pending(),
                OperandKind::RegList | OperandKind::RegOutList => {
                    let n = count.unwrap_or(self.rng.below(5) as u32);
                    let list = self.list(n);
                    count = Some(list.len());
                    list.into_pending()
                }
                OperandKind::RegPair | OperandKind::RegOutPair => self.list(2).into_pending(),
                OperandKind::RegOutTriple => self.list(3).into_pending(),
                OperandKind::RegCount => count.expect("a list").into_pending(),
                OperandKind::Imm => self.immediate().into_pending(),
                OperandKind::UImm => SLOTS.into_pending(),
                OperandKind::Const => {
                    let OperandParam::Const(kind) = o.param else {
                        panic!("{op:?}, operand {i}");
                    };
                    self.constant(kind).into_pending()
                }
                OperandKind::Slot => {
                    let OperandParam::Slot(kind) = o.param else {
                        panic!("{op:?}, operand {i}");
                    };
                    self.slot(kind).into_pending()
                }
                OperandKind::CtxSlot => (self.rng.below(SLOTS as usize) as u32).into_pending(),
                OperandKind::CtxDepth => (self.rng.below(SCOPES as usize) as u32).into_pending(),
                OperandKind::Flag8 | OperandKind::Flag16 => {
                    let OperandParam::FlagMask(mask) = o.param else {
                        panic!("{op:?}, operand {i}");
                    };
                    (self.rng.next() as u16 & mask).into_pending()
                }
                OperandKind::TypeOfLiteral => self.rng.pick(TypeOfLiteral::ALL).into_pending(),
                OperandKind::Runtime => {
                    let pair = op == Opcode::CallRuntimeForPair;
                    let all: Vec<&RuntimeInfo> = RUNTIME_FUNCTIONS
                        .iter()
                        .filter(|f| f.returns_pair == pair)
                        .filter(|f| f.arity.is_none_or(|n| n <= self.width))
                        .collect();
                    let Some(&f) = all.get(self.rng.below(all.len().max(1))) else {
                        return;
                    };
                    count = f.arity;
                    f.id.into_pending()
                }
                OperandKind::JumpFwd | OperandKind::JumpBack => panic!("{op:?} is no jump"),
            };
            operands.push(pending);
        }
        self.b.emit(op, &operands);
        if info.flags.contains(OpcodeFlags::CLOBBER) {
            self.acc = false;
        } else if info.acc.writes() {
            self.acc = true;
        }
    }

    /// An opcode that goes to the next instruction.
    fn any_opcode(&mut self) -> Opcode {
        let special = OpcodeFlags(
            OpcodeFlags::PREFIX.0
                | OpcodeFlags::JUMP.0
                | OpcodeFlags::SWITCH.0
                | OpcodeFlags::TERMINATOR.0
                | OpcodeFlags::RESERVED.0
                | OpcodeFlags::GENERATOR.0,
        );
        loop {
            let info = &OPCODES[self.rng.below(OPCODE_COUNT)];
            let triple = info
                .operands
                .iter()
                .any(|o| o.kind == OperandKind::RegOutTriple);
            let pair = info
                .operands
                .iter()
                .any(|o| matches!(o.kind, OperandKind::RegPair | OperandKind::RegOutPair));
            let fits = self.width >= if triple { 3 } else { 1 + u32::from(pair) };
            // The function of a mapped arguments object is refused as a whole: rarely, and only where the
            // VM verifier needs no list of the parameters.
            let mapped = info.opcode == Opcode::CreateMappedArguments
                && (self.params > 0 || !self.rng.chance(5));
            // Only function 1 has a function in it.
            let closure = self.wild < 25
                && info
                    .operands
                    .iter()
                    .any(|o| o.param == OperandParam::Const(ConstOperand::Function));
            if info.flags.0 & special.0 == 0 && fits && !mapped && !closure {
                return info.opcode;
            }
        }
    }

    fn local(&mut self) -> Register {
        // The first registers more often, so that values meet.
        let most = if self.rng.chance(80) {
            self.width.min(6)
        } else {
            self.width
        };
        Register::local(self.rng.below(most as usize) as u32)
    }

    /// A register to read.
    fn register(&mut self) -> Register {
        match self.rng.below(20) {
            0 => Register::RECEIVER,
            1..=6 if self.params > 0 => {
                Register::parameter(self.rng.below(self.params as usize) as u32)
            }
            _ => self.local(),
        }
    }

    /// A register to write.
    fn target(&mut self) -> Register {
        if self.params > 0 && self.rng.chance(15) {
            Register::parameter(self.rng.below(self.params as usize) as u32)
        } else {
            self.local()
        }
    }

    fn list(&mut self, count: u32) -> RegisterList {
        let count = count.min(self.width);
        if count == 0 {
            return RegisterList::EMPTY;
        }
        let first = self.rng.below((self.width - count + 1) as usize) as u32;
        RegisterList::new(first, count)
    }

    fn immediate(&mut self) -> i32 {
        self.rng.pick(&super::random::INT32S)
    }

    fn slot(&mut self, kind: FeedbackSlotKind) -> FeedbackSlot {
        self.slots.push(kind);
        self.b.feedback_slot(kind)
    }

    fn constant(&mut self, kind: ConstOperand) -> ConstIndex {
        let text = |rng: &mut Rng| format!("k{}", rng.below(4));
        match kind {
            ConstOperand::Value => match self.rng.below(8) {
                0 => self.b.bigint_constant(BigIntConst::new(false, &[7])),
                1 => {
                    let s = text(&mut self.rng);
                    self.b.text_constant(&s)
                }
                _ => {
                    let d = self.rng.pick(&super::random::DOUBLES);
                    self.b.number_constant(d)
                }
            },
            ConstOperand::String => {
                let s = text(&mut self.rng);
                self.b.text_constant(&s)
            }
            ConstOperand::Function => self.b.function_constant(FunctionId(2)),
            ConstOperand::Scope => self.b.scope_constant(self.scope),
            ConstOperand::JumpTable => panic!("only a switch has a table"),
            ConstOperand::ArrayBoilerplate => {
                let k = self.b.number_constant(1.0);
                self.b.array_boilerplate(vec![Some(k), None])
            }
            ConstOperand::ObjectBoilerplate => {
                let (k, v) = (self.b.text_constant("k0"), self.b.number_constant(1.0));
                self.b.object_boilerplate(vec![(k, Some(v))])
            }
            ConstOperand::TemplateObject => {
                let s = UnitString::new("t");
                self.b.template_object(vec![(s.clone(), Some(s))])
            }
        }
    }
}

/// A fact of a slot of `kind`; none for the kinds that the builder does not read.
fn fact(rng: &mut Rng, kind: FeedbackSlotKind) -> Option<SlotFacts> {
    Some(match kind {
        FeedbackSlotKind::BinaryOp => SlotFacts::BinaryOp(match rng.below(10) {
            0..=4 => BinaryHint::INT32,
            5 | 6 => BinaryHint::INT32 | BinaryHint::NUMBER,
            7 => BinaryHint::INT32 | BinaryHint::INT32_OVERFLOW,
            _ => BinaryHint::INT32 | BinaryHint::from_bits_truncate(rng.next() as u8),
        }),
        FeedbackSlotKind::CompareOp => SlotFacts::CompareOp(match rng.below(10) {
            0..=4 => CompareHint::INT32,
            5 | 6 => CompareHint::INT32 | CompareHint::NUMBER,
            _ => CompareHint::INT32 | CompareHint::from_bits_truncate(rng.next() as u16),
        }),
        FeedbackSlotKind::LoadKeyed => SlotFacts::LoadKeyed(keyed(rng, IcState::Uninitialized)),
        FeedbackSlotKind::StoreKeyed => {
            let state = rng.pick(&[IcState::Monomorphic, IcState::Uninitialized]);
            SlotFacts::StoreKeyed(keyed(rng, state))
        }
        FeedbackSlotKind::LoadNamed => SlotFacts::LoadNamed(named(rng, false)),
        FeedbackSlotKind::StoreNamed => SlotFacts::StoreNamed(named(rng, true)),
        FeedbackSlotKind::DefineNamedOwn => SlotFacts::DefineNamedOwn(named(rng, true)),
        FeedbackSlotKind::LoadGlobal => SlotFacts::LoadGlobal(GlobalFacts::default()),
        FeedbackSlotKind::LoadGlobalInsideTypeof => {
            SlotFacts::LoadGlobalInsideTypeof(GlobalFacts::default())
        }
        FeedbackSlotKind::StoreGlobal => SlotFacts::StoreGlobal(GlobalFacts::default()),
        _ => return None,
    })
}

fn keyed(rng: &mut Rng, state: IcState) -> KeyedFacts {
    let good = rng.chance(75);
    let mut facts = KeyedFacts {
        keys: KeySet::INDEX,
        hint: KeyedHint::ARRAY,
        ..KeyedFacts::default()
    };
    facts.property.state = state;
    if !good {
        facts.keys |= KeySet::from_bits_truncate(rng.next() as u8 as _);
        facts.hint |= KeyedHint::from_bits_truncate(rng.next() as u8 as _);
    }
    for _ in 0..rng.below(3) {
        let last = if good { 6 } else { 7 };
        let kind = ElementsKind::ALL[rng.below(last)];
        facts.kinds = facts.kinds.union(ElementsKindSet::of(kind));
    }
    facts
}

/// A load from a string.
fn of_string(rng: &mut Rng) -> PropertyCase {
    PropertyCase {
        receiver: Arc::new(ShapeDesc {
            proto: ProtoRef::Unknown,
            kind: ObjectKind::String,
            elements: None,
            flags: ShapeFlags::EMPTY,
            capacity: 0,
            keys: Vec::new(),
            fields: Vec::new(),
        }),
        access: match rng.below(4) {
            0 => Access::Generic,
            1 => Access::StringLength,
            _ => Access::ProtoField {
                depth: 1,
                field: 2,
                place: FieldPlace::Unknown,
                holds: None,
            },
        },
    }
}

fn named(rng: &mut Rng, store: bool) -> PropertyFacts {
    let count = rng.pick(&[1, 1, 1, 1, 2, 0]);
    let string = !store && rng.chance(15);
    let string = string.then(|| of_string(rng));
    let cases = (0..count).map(|i| {
        let array = !store && rng.chance(25);
        let keys = 1 + rng.below(6) as u16;
        let kind = if array {
            ObjectKind::Array
        } else if rng.chance(90) {
            ObjectKind::Ordinary
        } else {
            ObjectKind::Function
        };
        let adds = store && count == 1 && rng.chance(40);
        let elements = rng.pick(&[
            Some(ElementsKind::PackedInt32),
            Some(ElementsKind::HoleyDouble),
            Some(ElementsKind::Dictionary),
            None,
        ]);
        let capacity = i + rng.below(5) as u16;
        let any = FieldHint {
            rep: FieldRep::Any,
            constant: false,
        };
        let shape = |keys: u16| {
            let name = |k| KeyRef::String(UnitString::new(&format!("k{k}")));
            Arc::new(ShapeDesc {
                proto: ProtoRef::Unknown,
                kind,
                elements,
                flags: ShapeFlags::EXTENSIBLE,
                capacity,
                keys: (0..keys).map(|k| (name(k), PropAttrs::WRITABLE)).collect(),
                // Each kind of handler agrees with it (rule L7 of `build/prop.rs`).
                fields: vec![any; usize::from(keys)],
            })
        };
        PropertyCase {
            receiver: shape(keys),
            access: match rng.below(10) {
                _ if array => Access::ArrayLength,
                _ if adds => Access::AddField {
                    to: shape(keys + 1),
                    field: keys,
                },
                0 => Access::Missing { depth: 1 },
                1 if !store => Access::ProtoField {
                    depth: 1,
                    field: 2,
                    place: FieldPlace::Unknown,
                    holds: None,
                },
                _ => Access::OwnField {
                    field: rng.below(usize::from(keys)) as u16,
                },
            },
        }
    });
    let mut cases: Vec<PropertyCase> = cases.collect();
    if let Some(case) = string {
        // Most such sites have seen strings only.
        if rng.chance(80) {
            cases.clear();
        }
        cases.push(case);
    }
    // The snapshot sorts them, and a row has the index in the sorted list.
    cases.sort();
    cases.dedup_by(|a, b| a.receiver == b.receiver);
    PropertyFacts {
        state: match cases.len() {
            0 => rng.pick(&[IcState::Uninitialized, IcState::Megamorphic]),
            1 => IcState::Monomorphic,
            _ => IcState::Polymorphic,
        },
        cases,
        values: TypeSet::EMPTY,
    }
}

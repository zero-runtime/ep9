//! Wrong facts on purpose, for the tests that say "a wrong fact changes no result".
//!
//! ```text
//!  a snapshot + a seed ──> the same snapshot with some records changed, moved or removed
//!  the same seed gives the same change
//! ```
//!
//! | # | Rule |
//! |---|---|
//! | H1 | Each record that comes out keeps the rules of the format, so an encoder takes it. It may be wrong for its place in every other way: a slot of another kind, a function that does not exist |
//! | H2 | The new parts come from the other records of the snapshot where that is possible: a wrong shape of the same program is closer to the truth than a made-up one, and so harder for the reader |
//! | H3 | With `Amount::One` exactly one record changes, so a test that fails names the kind of the change ([`Change`]) |

use std::sync::Arc;

use ep9_facts::{
    Access, BinaryHint, BindingSet, CompareHint, ElementsKind, ElementsKindSet, FactSnapshot,
    FieldPlace, FieldRep, FunctionRef, IcState, KeySet, KeyedFacts, KeyedHint, LiteralFacts,
    PropertyCase, PropertyFacts, ProtoRef, RecordFlags, RecordMeta, ShapeDesc, SlotFacts, SlotKey,
    TypeSet, ViewSet,
};

/// How many records change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Amount {
    One,
    /// One of so many.
    Share(u32),
}

/// What was done to one record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub at: SlotKey,
    pub what: &'static str,
}

/// A small generator of numbers (xorshift). Not for anything secret.
struct Dice(u64);

impl Dice {
    fn new(seed: u64) -> Dice {
        Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xA5A5_5A5A_DEAD_BEEF | 1)
    }

    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 >> 11
    }

    /// A number below `n`, or 0.
    fn below(&mut self, n: usize) -> usize {
        self.next() as usize % n.max(1)
    }

    fn pick<'a, T>(&mut self, of: &'a [T]) -> Option<&'a T> {
        of.get(self.below(of.len()))
    }
}

/// The parts of the snapshot that a change can use (rule H2).
struct Parts {
    shapes: Vec<Arc<ShapeDesc>>,
    targets: Vec<FunctionRef>,
    keys: Vec<SlotKey>,
}

impl Parts {
    fn of(s: &FactSnapshot) -> Parts {
        let mut p = Parts {
            shapes: Vec::new(),
            targets: Vec::new(),
            keys: Vec::new(),
        };
        for (key, facts) in s.records() {
            p.keys.push(key);
            facts.for_each_shape(&mut |x| p.shapes.push(Arc::new(x.clone())));
            facts.for_each_function(&mut |f| p.targets.push(*f));
        }
        p.shapes.sort();
        p.shapes.dedup();
        p.targets.sort();
        p.targets.dedup();
        p
    }
}

/// `snapshot` with wrong records.
#[must_use]
pub fn mutate(snapshot: &FactSnapshot, seed: u64, amount: Amount) -> (FactSnapshot, Vec<Change>) {
    let mut dice = Dice::new(seed);
    let parts = Parts::of(snapshot);
    let mut out = snapshot.clone();
    let mut done = Vec::new();
    let list: Vec<(SlotKey, SlotFacts, RecordMeta)> = snapshot
        .records_with_meta()
        .map(|(k, f, m)| (k, f.clone(), m))
        .collect();
    let chosen: Vec<usize> = match amount {
        Amount::One if list.is_empty() => Vec::new(),
        Amount::One => vec![dice.below(list.len())],
        Amount::Share(n) => (0..list.len())
            .filter(|_| dice.below(n as usize) == 0)
            .collect(),
    };
    for i in chosen {
        let (key, facts, meta) = &list[i];
        // Some changes give the record back as it was: try a few.
        for _ in 0..16 {
            let mut changed = facts.clone();
            let mut meta = *meta;
            let mut at = *key;
            let what = change(&mut changed, &mut meta, &mut at, &parts, &mut dice);
            if what == "removed" {
                out.remove(key.function, key.slot);
            } else if (&changed, meta, at) == (facts, list[i].2, *key)
                || out
                    .insert_with(at.function, at.slot, changed, meta)
                    .is_err()
            {
                continue;
            }
            done.push(Change { at: *key, what });
            break;
        }
    }
    (out, done)
}

/// One change of a record. The caller drops a record that breaks the format (rule H1).
fn change(
    facts: &mut SlotFacts,
    meta: &mut RecordMeta,
    at: &mut SlotKey,
    parts: &Parts,
    dice: &mut Dice,
) -> &'static str {
    match dice.below(12) {
        0 => return "removed",
        1 => {
            meta.confidence = if dice.below(2) == 0 {
                255
            } else {
                dice.next() as u8
            };
            return "another confidence";
        }
        2 => {
            meta.flags = RecordFlags::from_bits_truncate(dice.next() as u8);
            return "other flags";
        }
        3 => {
            *at = match (dice.below(4), dice.pick(&parts.keys)) {
                (0, _) => SlotKey {
                    function: at.function + 1_000_000,
                    ..*at
                },
                (1, _) => SlotKey {
                    slot: at.slot + 1 + dice.below(3) as u32,
                    ..*at
                },
                (_, Some(k)) => *k,
                (_, None) => *at,
            };
            return "at another place";
        }
        _ => {}
    }
    match facts {
        SlotFacts::BinaryOp(h) => {
            *h = BinaryHint::from_bits_truncate(random_bits(h.bits().into(), dice) as u8);
            "another operator hint"
        }
        SlotFacts::CompareOp(h) => {
            *h = CompareHint::from_bits_truncate(random_bits(h.bits().into(), dice) as u16);
            "another compare hint"
        }
        SlotFacts::TypeOf(t) => {
            types(t, dice);
            "other kinds"
        }
        SlotFacts::Call(c) => match dice.below(4) {
            0 => {
                types(&mut c.result, dice);
                "another kind of result"
            }
            1 => {
                c.count = [0, 1, u32::MAX][dice.below(3)];
                "another count of calls"
            }
            _ => {
                targets(&mut c.callees.state, &mut c.callees.targets, parts, dice);
                "another call target"
            }
        },
        SlotFacts::InstanceOf(t) => {
            targets(&mut t.state, &mut t.targets, parts, dice);
            "another class"
        }
        SlotFacts::LoadNamed(p) | SlotFacts::StoreNamed(p) | SlotFacts::DefineNamedOwn(p) => {
            property(p, parts, dice)
        }
        SlotFacts::LoadKeyed(k)
        | SlotFacts::StoreKeyed(k)
        | SlotFacts::DefineKeyedOwn(k)
        | SlotFacts::HasKeyed(k)
        | SlotFacts::StoreInArrayLiteral(k) => keyed(k, parts, dice),
        SlotFacts::LoadGlobal(g)
        | SlotFacts::LoadGlobalInsideTypeof(g)
        | SlotFacts::StoreGlobal(g) => match dice.below(3) {
            0 => {
                types(&mut g.values, dice);
                "another kind of a global name"
            }
            1 => {
                g.place = place(dice);
                "another place of a global name"
            }
            _ => {
                g.bindings =
                    [BindingSet::EMPTY, BindingSet::LEXICAL, BindingSet::DATA][dice.below(3)];
                "another kind of a binding"
            }
        },
        SlotFacts::Literal(l) => literal(l, parts, dice),
        SlotFacts::CloneObject(c) => {
            c.state = IcState::Megamorphic;
            c.cases.clear();
            "a clone with many shapes"
        }
        SlotFacts::ForIn(_) | SlotFacts::JumpLoop(_) | SlotFacts::CreateClosure(_) => {
            meta.confidence = 255;
            "another confidence"
        }
    }
}

/// One bit less, one bit more, one bit alone, or all of them.
fn random_bits(bits: u32, dice: &mut Dice) -> u32 {
    let one = 1 << dice.below(12);
    match dice.below(4) {
        0 => bits & !one,
        1 => bits | one,
        2 => one,
        _ => [0, u32::MAX][dice.below(2)],
    }
}

fn types(t: &mut TypeSet, dice: &mut Dice) {
    *t = TypeSet::from_bits_truncate(random_bits(t.bits().into(), dice) as u16);
}

fn targets(state: &mut IcState, list: &mut Vec<FunctionRef>, parts: &Parts, dice: &mut Dice) {
    let other = match dice.below(5) {
        // A function that does not exist, one of a unit that does not exist, a built-in.
        0 => match parts
            .targets
            .iter()
            .find(|t| matches!(t, FunctionRef::Js { .. }))
        {
            Some(&FunctionRef::Js { unit, .. }) => FunctionRef::Js {
                unit,
                function: 1 << 30,
            },
            _ => FunctionRef::Builtin(u16::MAX),
        },
        1 => FunctionRef::Js {
            unit: [7; 32],
            function: 0,
        },
        2 => FunctionRef::Builtin(dice.next() as u16),
        _ => match dice.pick(&parts.targets) {
            Some(t) => *t,
            None => FunctionRef::Builtin(0),
        },
    };
    match dice.below(4) {
        0 => {
            *state = IcState::Megamorphic;
            list.clear();
        }
        1 if list.len() < 4 => {
            list.push(other);
            list.sort();
            list.dedup();
            *state = if list.len() > 1 {
                IcState::Polymorphic
            } else {
                IcState::Monomorphic
            };
        }
        _ => {
            *list = vec![other];
            *state = IcState::Monomorphic;
        }
    }
}

/// A place that the field of a small object can have, in its cell or in its cell of slots.
fn place(dice: &mut Dice) -> FieldPlace {
    let word = dice.below(9) as u16;
    [
        FieldPlace::Unknown,
        FieldPlace::Inside(word),
        FieldPlace::Outside(word),
    ][dice.below(3)]
}

fn property(p: &mut PropertyFacts, parts: &Parts, dice: &mut Dice) -> &'static str {
    if dice.below(6) == 0 {
        types(&mut p.values, dice);
        return "another kind of a field";
    }
    let at = dice.below(p.cases.len());
    let Some(case) = p.cases.get_mut(at) else {
        // A site with no case gets one.
        let Some(s) = dice.pick(&parts.shapes) else {
            types(&mut p.values, dice);
            return "another kind of a field";
        };
        let field = dice.below(s.keys.len()) as u16;
        p.state = IcState::Monomorphic;
        p.cases = vec![PropertyCase {
            receiver: s.clone(),
            access: Access::OwnField { field },
        }];
        return "a case where there was none";
    };
    let count = case.receiver.keys.len() as u16;
    if let Access::ProtoField {
        place: p, holds: h, ..
    } = &mut case.access
    {
        // The field of a holder: its place, and the function that the code may take in.
        match dice.below(4) {
            0 => {
                *p = place(dice);
                return "another place of a field";
            }
            1 => {
                *h = dice.pick(&parts.targets).copied();
                return "another function in a field";
            }
            _ => {}
        }
    }
    match dice.below(6) {
        0 => {
            let field = dice.below(count.into()) as u16;
            match &mut case.access {
                Access::OwnField { field: f } => *f = field,
                Access::AddField { field: f, .. } => *f = f.wrapping_add(1),
                a => *a = Access::OwnField { field },
            }
            "another field"
        }
        1 => {
            let to = [0, 1, 2, 4, 8, 16, 60][dice.below(7)];
            let change = |s: &mut Arc<ShapeDesc>| Arc::make_mut(s).capacity = to;
            change(&mut case.receiver);
            if let Access::AddField { to, .. } = &mut case.access {
                change(to);
            }
            "another capacity"
        }
        2 => {
            let s = Arc::make_mut(&mut case.receiver);
            let (a, b) = (dice.below(s.keys.len()), dice.below(s.keys.len()));
            if a != b {
                s.keys.swap(a, b);
            }
            "two fields swapped"
        }
        3 => {
            if let Some(s) = dice.pick(&parts.shapes) {
                case.receiver = s.clone();
            }
            "another shape"
        }
        4 => {
            let s = Arc::make_mut(&mut case.receiver);
            match dice.below(3) {
                0 => s.proto = ProtoRef::Unknown,
                1 => s.elements = Some(ElementsKind::PackedDouble),
                _ => {
                    for f in &mut s.fields {
                        f.rep = [FieldRep::Int32, FieldRep::Double, FieldRep::Heap][dice.below(3)];
                        f.constant = true;
                    }
                }
            }
            "a shape with other parts"
        }
        _ => {
            case.access = [
                Access::ArrayLength,
                Access::StringLength,
                Access::Generic,
                Access::Missing { depth: 1 },
                Access::ProtoField {
                    depth: 1,
                    field: 0,
                    place: place(dice),
                    holds: dice.pick(&parts.targets).copied(),
                },
            ][dice.below(5)]
            .clone();
            "another way to the value"
        }
    }
}

fn keyed(k: &mut KeyedFacts, parts: &Parts, dice: &mut Dice) -> &'static str {
    match dice.below(6) {
        0 => {
            k.keys = KeySet::from_bits_truncate(random_bits(k.keys.bits().into(), dice) as u8);
            "another kind of key"
        }
        1 => {
            k.hint = KeyedHint::from_bits_truncate(random_bits(k.hint.bits().into(), dice) as u8);
            "another kind of a receiver"
        }
        2 => property(&mut k.property, parts, dice),
        3 => {
            k.views = ViewSet::BITS[dice.below(ViewSet::BITS.len())].0;
            "another type of a typed array"
        }
        _ => {
            let bits = random_bits(k.kinds.bits().into(), dice) as u16;
            k.kinds = ElementsKindSet::from_bits_truncate(bits);
            "another kind of an array"
        }
    }
}

fn literal(l: &mut LiteralFacts, parts: &Parts, dice: &mut Dice) -> &'static str {
    match dice.below(3) {
        0 => {
            l.shape = dice.pick(&parts.shapes).cloned();
            "another shape of a literal"
        }
        1 => {
            l.count = [0, 1, u32::MAX][dice.below(3)];
            "another count of a literal"
        }
        _ => {
            l.elements = [
                None,
                Some(ElementsKind::PackedInt32),
                Some(ElementsKind::PackedDouble),
                Some(ElementsKind::HoleyDouble),
                Some(ElementsKind::PackedElements),
            ][dice.below(5)];
            "another kind of an array literal"
        }
    }
}

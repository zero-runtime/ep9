//! Facts that are wrong: reads a facts file, changes its records at random, and writes a file that a reader
//! still accepts (the same unit hash, each record in its canonical form). A compiler that takes facts for
//! guesses gives code with the same results from both files (`tools/aot-gate/random.mjs`).
//!
//! ```text
//!  wrong_facts <in.facts> <out.facts> <seed> [percent of the records, default 60]
//!
//!  a record that is picked   gone | the record of another slot of its kind | each field of it at random:
//!    states, value types and hints; cases with another access, another field, another shape (a key less, two
//!    keys in the other order, another kind of field, prototype, elements or capacity); callees that are other
//!    functions of the unit or other built-ins; places of fields and what they held; element types of typed
//!    arrays; counts; exit flags
//! ```
//!
//! It prints how many records of each kind it changed.
#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::process::ExitCode;
use std::sync::Arc;

use ep9_facts::*;

struct Random(u64);

impl Random {
    /// A number below `n` (`n` > 0).
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 32) as usize * n) >> 32
    }

    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }

    fn bits(&mut self) -> u32 {
        // Few bits, or many.
        let (a, b) = (self.below(1 << 16) as u32, self.below(1 << 16) as u32);
        if self.one_in(2) { a & b } else { a }
    }

    fn pick<T: Copy>(&mut self, from: &[T]) -> T {
        from[self.below(from.len())]
    }
}

/// What the changes take from the whole snapshot.
struct World {
    unit: UnitHash,
    functions: u32,
    builtins: Vec<u16>,
    shapes: Vec<Arc<ShapeDesc>>,
}

impl World {
    fn of(facts: &FactSnapshot) -> World {
        let mut world = World {
            unit: facts.header().unit_hash,
            functions: 2,
            builtins: vec![0, 1, 0x200, 0x401],
            shapes: Vec::new(),
        };
        for (key, record) in facts.records() {
            world.functions = world.functions.max(key.function + 1);
            for target in targets(record) {
                match target {
                    FunctionRef::Builtin(id) => world.builtins.push(*id),
                    FunctionRef::Js { unit, function } if *unit == world.unit => {
                        world.functions = world.functions.max(function + 1);
                    }
                    FunctionRef::Js { .. } => {}
                }
            }
            if let Some(p) = property(record) {
                world
                    .shapes
                    .extend(p.cases.iter().map(|c| c.receiver.clone()));
            }
        }
        world
    }

    fn function(&self, r: &mut Random) -> FunctionRef {
        if r.one_in(3) {
            FunctionRef::Builtin(r.pick(&self.builtins))
        } else {
            let function = 1 + r.below(self.functions as usize - 1) as u32;
            FunctionRef::Js {
                unit: self.unit,
                function,
            }
        }
    }

    /// A place that a field of a small object can have, or none.
    fn place(&self, r: &mut Random) -> FieldPlace {
        let word = r.below(9) as u16;
        r.pick(&[
            FieldPlace::Unknown,
            FieldPlace::Inside(word),
            FieldPlace::Outside(word),
        ])
    }

    fn proto(&self, r: &mut Random) -> ProtoRef {
        match r.below(4) {
            0 => ProtoRef::Null,
            1 => ProtoRef::Intrinsic(r.below(40) as u32),
            2 => ProtoRef::FunctionPrototype(self.function(r)),
            _ => ProtoRef::Unknown,
        }
    }

    /// `shape` with one or two lies in it, or another shape of the program.
    fn shape(&self, r: &mut Random, shape: &ShapeDesc) -> Arc<ShapeDesc> {
        if !self.shapes.is_empty() && r.one_in(4) {
            return self.shapes[r.below(self.shapes.len())].clone();
        }
        let mut s = shape.clone();
        for _ in 0..1 + r.below(2) {
            let n = s.keys.len();
            match r.below(8) {
                0 => s.proto = self.proto(r),
                1 => s.kind = r.pick(ObjectKind::ALL),
                2 => s.elements = Some(r.pick(ElementsKind::ALL)),
                3 => s.capacity = r.below(12) as u16,
                4 if n > 0 => {
                    let at = r.below(n);
                    s.keys.remove(at);
                    s.fields.remove(at);
                }
                5 if n > 1 => {
                    let (a, b) = (r.below(n), r.below(n));
                    s.keys.swap(a, b);
                }
                6 if n > 0 => {
                    let at = r.below(n);
                    s.keys[at].1 = PropAttrs::from_bits_truncate(r.bits() as u8);
                }
                _ if n > 0 => {
                    let at = r.below(n);
                    s.fields[at] = FieldHint {
                        rep: r.pick(FieldRep::ALL),
                        constant: r.one_in(2),
                    };
                }
                _ => s.flags = ShapeFlags::from_bits_truncate(r.bits() as u8),
            }
        }
        Arc::new(s)
    }

    fn access(&self, r: &mut Random, shape: &Arc<ShapeDesc>) -> Access {
        let field = r.below(shape.keys.len().max(1)) as u16;
        let depth = r.below(3) as u8;
        match r.below(10) {
            0..=2 => Access::OwnField { field },
            3 => Access::ProtoField {
                depth: depth + 1,
                field,
                place: self.place(r),
                holds: r.one_in(2).then(|| self.function(r)),
            },
            4 => Access::Missing { depth },
            5 => Access::Getter {
                depth,
                getter: self.function(r),
            },
            6 => Access::Setter {
                depth,
                setter: self.function(r),
            },
            7 => Access::AddField {
                to: self.shape(r, shape),
                field,
            },
            8 => match r.below(3) {
                0 => Access::ArrayLength,
                1 => Access::StringLength,
                _ => Access::Element {
                    kind: Some(r.pick(ElementsKind::ALL)),
                },
            },
            _ => Access::Generic,
        }
    }

    fn property(&self, r: &mut Random, p: &mut PropertyFacts) {
        if r.one_in(3) {
            p.state = r.pick(IcState::ALL);
        }
        if r.one_in(3) {
            p.values = TypeSet::from_bits_truncate(r.bits() as u16);
        }
        for c in &mut p.cases {
            if r.one_in(2) {
                c.receiver = self.shape(r, &c.receiver);
            }
            if let Access::ProtoField { place, holds, .. } = &mut c.access
                && r.one_in(2)
            {
                match r.one_in(2) {
                    true => *place = self.place(r),
                    false => *holds = Some(self.function(r)),
                }
            }
            if r.one_in(2) {
                c.access = self.access(r, &c.receiver);
            }
        }
        if r.one_in(6) {
            p.cases.pop();
        }
        if !self.shapes.is_empty() && p.cases.len() < MAX_CASES && r.one_in(4) {
            let receiver = self.shapes[r.below(self.shapes.len())].clone();
            let access = self.access(r, &receiver);
            p.cases.push(PropertyCase { receiver, access });
        }
    }

    fn targets(&self, r: &mut Random, t: &mut TargetFacts) {
        t.state = r.pick(IcState::ALL);
        for f in &mut t.targets {
            if r.one_in(2) {
                *f = self.function(r);
            }
        }
        if t.targets.len() < MAX_CASES && r.one_in(3) {
            t.targets.push(self.function(r));
        }
        t.targets.sort();
        t.targets.dedup();
    }

    fn change(&self, r: &mut Random, facts: &mut SlotFacts) {
        match facts {
            SlotFacts::LoadNamed(p) | SlotFacts::StoreNamed(p) | SlotFacts::DefineNamedOwn(p) => {
                self.property(r, p);
            }
            SlotFacts::LoadKeyed(k)
            | SlotFacts::StoreKeyed(k)
            | SlotFacts::DefineKeyedOwn(k)
            | SlotFacts::HasKeyed(k)
            | SlotFacts::StoreInArrayLiteral(k) => {
                self.property(r, &mut k.property);
                k.keys = KeySet::from_bits_truncate(r.bits() as u8);
                k.hint = KeyedHint::from_bits_truncate(r.bits() as u8);
                k.kinds = ElementsKindSet::from_bits_truncate(r.bits() as u16);
                // One type more often than some: only one type has a plain form.
                k.views = match r.below(3) {
                    0 => ViewSet::from_bits_truncate(r.bits() as u16),
                    _ => r.pick(ViewSet::BITS).0,
                };
            }
            SlotFacts::Call(c) => {
                self.targets(r, &mut c.callees);
                c.count = r.below(3000) as u32;
                c.result = TypeSet::from_bits_truncate(r.bits() as u16);
            }
            SlotFacts::InstanceOf(t) => self.targets(r, t),
            SlotFacts::LoadGlobal(g)
            | SlotFacts::LoadGlobalInsideTypeof(g)
            | SlotFacts::StoreGlobal(g) => {
                g.bindings = BindingSet::from_bits_truncate(r.bits() as u8);
                if r.one_in(2) {
                    g.place = self.place(r);
                }
                g.values = TypeSet::from_bits_truncate(r.bits() as u16);
            }
            SlotFacts::BinaryOp(b) => *b = BinaryHint::from_bits_truncate(r.bits() as u8),
            SlotFacts::CompareOp(c) => *c = CompareHint::from_bits_truncate(r.bits() as u16),
            SlotFacts::TypeOf(t) => *t = TypeSet::from_bits_truncate(r.bits() as u16),
            SlotFacts::ForIn(f) => *f = ForInHint::from_bits_truncate(r.bits() as u8),
            SlotFacts::Literal(l) => {
                l.count = r.below(3000) as u32;
                l.shape = l.shape.as_ref().map(|s| self.shape(r, s));
                if l.elements.is_some() || r.one_in(4) {
                    l.elements = Some(r.pick(ElementsKind::ALL));
                }
            }
            SlotFacts::CloneObject(c) => {
                c.state = r.pick(IcState::ALL);
                for case in &mut c.cases {
                    case.source = self.shape(r, &case.source);
                    case.result = self.shape(r, &case.result);
                }
            }
            SlotFacts::JumpLoop(l) => l.back_edges = r.below(5000) as u32,
            SlotFacts::CreateClosure(c) => c.closures = r.pick(ClosureCount::ALL),
        }
    }
}

fn property(facts: &SlotFacts) -> Option<&PropertyFacts> {
    match facts {
        SlotFacts::LoadNamed(p) | SlotFacts::StoreNamed(p) | SlotFacts::DefineNamedOwn(p) => {
            Some(p)
        }
        SlotFacts::LoadKeyed(k)
        | SlotFacts::StoreKeyed(k)
        | SlotFacts::DefineKeyedOwn(k)
        | SlotFacts::HasKeyed(k)
        | SlotFacts::StoreInArrayLiteral(k) => Some(&k.property),
        _ => None,
    }
}

fn targets(facts: &SlotFacts) -> &[FunctionRef] {
    match facts {
        SlotFacts::Call(c) => &c.callees.targets,
        SlotFacts::InstanceOf(t) => &t.targets,
        _ => &[],
    }
}

/// The changed snapshot, and how many records of each kind are another one now.
fn wrong(facts: &FactSnapshot, seed: u64, percent: usize) -> (FactSnapshot, BTreeMap<String, u32>) {
    let mut r = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    r.below(2);
    let world = World::of(facts);
    let mut out = FactSnapshot::new(*facts.header());
    let mut changed = BTreeMap::new();
    for (key, old, meta) in facts.records_with_meta() {
        let (mut new, mut new_meta) = (old.clone(), meta);
        if r.below(100) < percent {
            match r.below(10) {
                0 => {
                    *changed.entry("gone".to_string()).or_insert(0) += 1;
                    continue;
                }
                1 | 2 => {
                    let same: Vec<&SlotFacts> = facts
                        .records()
                        .map(|(_, f)| f)
                        .filter(|f| f.kind() == old.kind())
                        .collect();
                    new = same[r.below(same.len())].clone();
                }
                _ => world.change(&mut r, &mut new),
            }
            if r.one_in(8) {
                new_meta.flags = RecordFlags::from_bits_truncate(r.bits() as u8);
            }
        }
        // A change that breaks a rule of the format is no fact that a compiler gets: the old record stays.
        let (function, slot) = (key.function, key.slot);
        let kind = format!("{:?}", old.kind());
        if out
            .insert_with(function, slot, new.clone(), new_meta)
            .is_err()
            && out.insert_with(function, slot, new, meta).is_err()
        {
            out.insert_with(function, slot, old.clone(), meta)
                .expect("a record of the file");
        }
        if out.get(function, slot) != Some(old) || out.meta(function, slot) != Some(meta) {
            *changed.entry(kind).or_insert(0) += 1;
        }
    }
    (out, changed)
}

/// The snapshots of a facts file: one for each unit, one behind the other, each with its size in its header.
fn snapshots(mut bytes: &[u8]) -> Vec<&[u8]> {
    let mut all = Vec::new();
    while let Some(size) = bytes.get(offsets::TOTAL_SIZE..offsets::TOTAL_SIZE + 4) {
        let size = u32::from_le_bytes([size[0], size[1], size[2], size[3]]) as usize;
        let Some((one, rest)) = bytes
            .split_at_checked(size)
            .filter(|(one, _)| !one.is_empty())
        else {
            break;
        };
        all.push(one);
        bytes = rest;
    }
    if !bytes.is_empty() {
        all.push(bytes); // The decoder says what is wrong with it.
    }
    all
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (input, output, seed, percent) = match args.as_slice() {
        [i, o, s] => (i, o, s.parse::<u64>(), Ok(60)),
        [i, o, s, p] => (i, o, s.parse(), p.parse()),
        _ => {
            eprintln!("usage: wrong_facts <in.facts> <out.facts> <seed> [percent]");
            return ExitCode::from(2);
        }
    };
    let (Ok(seed), Ok(percent)) = (seed, percent) else {
        eprintln!("wrong_facts: the seed and the percent are numbers");
        return ExitCode::from(2);
    };
    let bytes = match std::fs::read(input) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("wrong_facts: {input}: {e}");
            return ExitCode::from(2);
        }
    };
    let (mut out, mut records, mut changed) = (Vec::new(), 0, BTreeMap::new());
    for (n, part) in snapshots(&bytes).into_iter().enumerate() {
        let facts = match FactSnapshot::decode(part) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("wrong_facts: {input}: snapshot {n}: {e}");
                return ExitCode::from(1);
            }
        };
        let (new, kinds) = wrong(&facts, seed.wrapping_add(n as u64 * 7919), percent);
        let bytes = new.encode();
        // The reader of the compiler takes it.
        assert_eq!(FactSnapshot::decode(&bytes).as_ref(), Ok(&new));
        out.extend_from_slice(&bytes);
        records += facts.len();
        for (kind, count) in kinds {
            *changed.entry(kind).or_insert(0) += count;
        }
    }
    if let Err(e) = std::fs::write(output, out) {
        eprintln!("wrong_facts: {output}: {e}");
        return ExitCode::from(2);
    }
    let changed: Vec<String> = changed.iter().map(|(k, n)| format!("{k} {n}")).collect();
    println!("{records} records, changed: {}", changed.join(", "));
    ExitCode::SUCCESS
}

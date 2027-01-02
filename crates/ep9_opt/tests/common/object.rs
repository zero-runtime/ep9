//! The objects of the small T0 (`t0.rs`): shapes with ids, prototypes with validity cells, what a field
//! takes, and the rows of an IC with the live ids that a request gets.
//!
//! ```text
//!  Object { proto, keys, values } ──shape_id()──> Shapes: id = SHAPES + 128 (i + 1), as in the arena
//!     get_named, set_named ──> Site (own, prototype, missing, added, generic) ──> the row of the slot
//!  live()                    the rows that still hold ──> the facts, LiveIds, the cells by index
//! ```
//!
//! As in the VM: an object that is a prototype, and one in dictionary mode, has a shape of its own; a
//! validity cell ends when the shape of an object of its chain changes, and never starts again; a field
//! of a shape only takes more values with time.

use std::collections::BTreeMap;
use std::sync::Arc;

use ep9_bytecode::{FeedbackSlotKind, Function, Instruction, Instructions, Opcode, UnitString};
use ep9_facts::*;
use ep9_opt::request::{
    Callee, LiveAccess, LiveCall, LiveCase, LiveHolder, LiveIds, LiveMethod, LiveNew, LivePrototype,
};

use super::t0::{CAPACITY, Cell, Native, T0};
use super::{LAYOUT, V};

/// The id of shape 0; the shape of the random graphs comes before it.
const SHAPES: u32 = 0x3_0000;

/// What a property is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    Data,
    ReadOnly,
    /// An accessor. The value is the pair of its functions; with no pair the getter gives 77, and both write
    /// to the log.
    Accessor,
}

/// A property.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Key {
    pub name: String,
    pub how: How,
}

/// A plain object: 2 fields in the object, the others in the SLOTS cell.
#[derive(Clone, Debug, PartialEq)]
pub struct Object {
    /// `null` for none.
    pub proto: u64,
    pub keys: Vec<Key>,
    pub values: Vec<u64>,
    /// It takes no new property.
    pub closed: bool,
    /// The fields are not in their places.
    pub dictionary: bool,
    /// It is a prototype, or the global object, or the record of the scripts.
    pub own: bool,
}

impl Object {
    pub fn new(proto: u64, fields: &[(&str, u64)]) -> Object {
        let key = |f: &(&str, u64)| Key {
            name: f.0.to_string(),
            how: How::Data,
        };
        Object {
            proto,
            keys: fields.iter().map(key).collect(),
            values: fields.iter().map(|f| f.1).collect(),
            closed: false,
            dictionary: false,
            own: false,
        }
    }

    pub fn find(&self, name: &str) -> Option<usize> {
        self.keys.iter().position(|k| k.name == name)
    }

    pub fn push(&mut self, name: &str, how: How, value: u64) {
        let name = name.to_string();
        self.keys.push(Key { name, how });
        self.values.push(value);
    }
}

/// A shape.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shape {
    /// An array of this kind, and if it is frozen.
    Array(ElementsKind, bool),
    /// A plain object.
    Object {
        proto: u64,
        keys: Vec<Key>,
        closed: bool,
        dictionary: bool,
        /// The one object that has it.
        of: Option<u64>,
    },
}

/// The values that a field takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rep {
    Int32,
    Number,
    Heap,
    Any,
}

impl Rep {
    pub fn of(v: u64) -> Rep {
        if V.is_int32(v) {
            Rep::Int32
        } else if V.is_number(v) {
            Rep::Number
        } else {
            Rep::Heap
        }
    }

    fn join(self, other: Rep) -> Rep {
        match (self, other) {
            (a, b) if a == b => a,
            (Rep::Int32, Rep::Number) | (Rep::Number, Rep::Int32) => Rep::Number,
            _ => Rep::Any,
        }
    }
}

/// How a site found its property.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Site {
    Own(usize),
    Proto {
        holder: u64,
        field: usize,
        depth: u8,
        valid: usize,
    },
    Missing {
        depth: u8,
        valid: usize,
    },
    Add {
        to: u32,
        valid: Option<usize>,
    },
    ArrayLength,
    StringLength,
    Generic,
    /// An accessor whose getter ran, or whose setter (`set`).
    Accessor {
        holder: u64,
        field: usize,
        depth: u8,
        /// For one of a prototype.
        valid: Option<usize>,
        pair: u64,
        set: bool,
    },
    Lexical(usize),
    Global {
        field: usize,
        lexical: u32,
    },
}

/// A validity cell: the objects of a chain with their shapes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Valid {
    chain: Vec<(u64, u32)>,
    pub ok: bool,
}

/// A cell that the code has by its index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hold {
    Object(u64),
    Valid(usize),
}

/// The tables of a world.
#[derive(Clone, Debug, Default)]
pub struct Tables {
    pub shapes: Vec<Shape>,
    /// By prototype and keys: what the last of the keys takes.
    reps: BTreeMap<(u64, Vec<String>), Rep>,
    pub valid: Vec<Valid>,
    /// By slot: the shape and what the site found.
    pub rows: BTreeMap<u32, Vec<(u32, Site)>>,
    /// The cells of the live ids.
    pub holds: Vec<Hold>,
    /// By slot: the callees.
    pub calls: BTreeMap<u32, Vec<u64>>,
}

/// The rows of one request: those of one function, and the lists that all its functions have in common.
#[derive(Default)]
pub struct Live {
    pub ids: LiveIds,
    pub holders: Vec<LiveHolder>,
    pub holds: Vec<Hold>,
    /// The functions that a row names.
    pub bodies: Vec<u32>,
}

impl Live {
    /// The index of a cell.
    fn hold(&mut self, slot: u32, h: Hold) -> u32 {
        let i = self.holds.iter().position(|x| *x == h);
        let i = i.unwrap_or_else(|| {
            let cell = match h {
                Hold::Object(v) => v,
                Hold::Valid(k) => 0x8000_0000 + 16 * k as u64,
            };
            self.holders.push(LiveHolder {
                slot,
                case: 0,
                cell,
            });
            self.holds.push(h);
            self.holds.len() - 1
        });
        i as u32
    }

    /// The index of a function.
    fn body(&mut self, function: u32) -> u32 {
        let i = self.bodies.iter().position(|f| *f == function);
        let i = i.unwrap_or_else(|| {
            self.bodies.push(function);
            self.bodies.len() - 1
        });
        i as u32
    }
}

impl T0<'_> {
    pub fn object_at(&self, v: u64) -> Option<&Object> {
        match self.cell(v)? {
            Cell::Object(o) => Some(o),
            _ => None,
        }
    }

    pub fn object_mut(&mut self, v: u64) -> Option<&mut Object> {
        match self.cell_mut(v)? {
            Cell::Object(o) => Some(o),
            _ => None,
        }
    }

    // ---- shapes ----

    fn shape_of(&self, v: u64) -> Option<Shape> {
        match self.cell(v)? {
            Cell::Array { kind, frozen, .. } => Some(Shape::Array(*kind, *frozen)),
            Cell::Object(o) => Some(Shape::Object {
                proto: o.proto,
                keys: o.keys.clone(),
                closed: o.closed,
                dictionary: o.dictionary,
                of: (o.own || o.dictionary).then_some(v),
            }),
            _ => None,
        }
    }

    /// The ShapeId of the cell `v`, if it is an object.
    pub fn shape_id(&mut self, v: u64) -> Option<u32> {
        let shape = self.shape_of(v)?;
        Some(self.id_of(shape))
    }

    pub fn id_of(&mut self, shape: Shape) -> u32 {
        let shapes = &mut self.tables.shapes;
        let i = shapes.iter().position(|s| *s == shape);
        let i = i.unwrap_or_else(|| {
            shapes.push(shape);
            shapes.len() - 1
        });
        SHAPES + 128 * (i as u32 + 1)
    }

    pub fn shape_at(&self, id: u32) -> &Shape {
        &self.tables.shapes[(id - SHAPES) as usize / 128 - 1]
    }

    /// What field `i` takes, by the shape of its object. A field of a shape that one object has takes
    /// anything, and its kind is not in the table: an ordinary object can have the same keys.
    fn rep(&self, shape: &Shape, i: usize) -> Rep {
        let Shape::Object {
            proto,
            keys,
            of: None,
            ..
        } = shape
        else {
            return Rep::Any;
        };
        let names = keys[..=i].iter().map(|k| k.name.clone()).collect();
        let rep = self.tables.reps.get(&(*proto, names));
        rep.copied().unwrap_or(Rep::Any)
    }

    /// The field `i` of `object` takes `v` from now on.
    fn widen(&mut self, object: u64, i: usize, v: u64) {
        let Some(Shape::Object {
            proto,
            keys,
            of: None,
            ..
        }) = self.shape_of(object)
        else {
            return;
        };
        let names = keys[..=i].iter().map(|k| k.name.clone()).collect();
        let new = Rep::of(v);
        let rep = self.tables.reps.entry((proto, names)).or_insert(new);
        *rep = rep.join(new);
    }

    /// Every value of `object` fits what its field takes.
    pub fn fits(&self, object: u64) -> bool {
        let (Some(o), Some(shape)) = (self.object_at(object), self.shape_of(object)) else {
            return true;
        };
        let fit = |(i, &v): (usize, &u64)| {
            let rep = self.rep(&shape, i);
            rep.join(Rep::of(v)) == rep
        };
        o.dictionary || o.values.iter().enumerate().all(fit)
    }

    /// Writes field `i`.
    pub fn put(&mut self, object: u64, i: usize, v: u64) {
        self.widen(object, i, v);
        self.object_mut(object).expect("an object").values[i] = v;
    }

    /// A new field.
    pub fn append(&mut self, object: u64, name: &str, v: u64) {
        let how = match self.cell(v) {
            Some(Cell::Pair(_)) => How::Accessor,
            _ => How::Data,
        };
        let o = self.object_mut(object).expect("an object");
        o.push(name, how, v);
        let i = o.keys.len() - 1;
        self.widen(object, i, v);
        self.settle();
    }

    /// Ends the validity cells whose chain is another one now.
    pub fn settle(&mut self) {
        for k in 0..self.tables.valid.len() {
            let v = self.tables.valid[k].clone();
            let same = |&(o, id): &(u64, u32)| self.shape_id(o) == Some(id);
            if v.ok && !v.chain.iter().all(same) {
                self.tables.valid[k].ok = false;
            }
        }
    }

    /// The validity cell of the objects of `chain`.
    fn valid(&mut self, chain: &[u64]) -> usize {
        let chain: Vec<(u64, u32)> = chain
            .iter()
            .map(|&o| (o, self.shape_id(o).expect("an object")))
            .collect();
        let new = Valid { chain, ok: true };
        let all = &mut self.tables.valid;
        all.iter().position(|v| *v == new).unwrap_or_else(|| {
            all.push(new);
            all.len() - 1
        })
    }

    // ---- properties ----

    /// The prototypes of `v`.
    fn chain(&self, v: u64) -> Vec<u64> {
        let mut out = Vec::new();
        let mut at = self.object_at(v).map_or(V.null, |o| o.proto);
        while let Some(o) = self.object_at(at) {
            out.push(at);
            at = o.proto;
        }
        out
    }

    /// The property `name` of the object `v`: the holder, the steps to it, and the field.
    fn lookup(&self, v: u64, name: &str) -> Option<(u64, usize, usize)> {
        let all = std::iter::once(v).chain(self.chain(v));
        let mut found = all.enumerate().filter_map(|(depth, at)| {
            let i = self.object_at(at)?.find(name)?;
            Some((at, depth, i))
        });
        found.next()
    }

    /// The site of an accessor that `lookup` found.
    fn accessor(
        &mut self,
        object: u64,
        (holder, depth, field): (u64, usize, usize),
        set: bool,
    ) -> Site {
        let slow = |t: &Self, v: u64| t.object_at(v).is_none_or(|o| o.dictionary);
        let walked = self.chain(object)[..depth].to_vec();
        let pair = self.object_at(holder).expect("the holder").values[field];
        if slow(self, object) || walked.iter().any(|&v| slow(self, v)) || pair == V.undefined {
            return Site::Generic;
        }
        Site::Accessor {
            holder,
            field,
            depth: depth as u8,
            valid: (depth > 0).then(|| self.valid(&walked)),
            pair,
            set,
        }
    }

    /// The value of `object.name` and how the site found it. For an accessor it is the pair, and the caller
    /// runs the getter.
    pub fn get(&mut self, object: u64, name: &str) -> (u64, Site) {
        let chain = self.chain(object);
        let slow = |t: &Self, v: u64| t.object_at(v).is_none_or(|o| o.dictionary);
        match self.lookup(object, name) {
            Some((at, depth, i)) => {
                let o = self.object_at(at).expect("the holder");
                let value = o.values[i];
                if o.keys[i].how == How::Accessor && value != V.undefined {
                    return (value, self.accessor(object, (at, depth, i), false));
                }
                if o.keys[i].how == How::Accessor {
                    self.log.push(format!("get {name}"));
                    return (V.int32(77), Site::Generic);
                }
                let walked = &chain[..depth];
                if slow(self, object) || walked.iter().any(|&v| slow(self, v)) {
                    return (value, Site::Generic);
                }
                if depth == 0 {
                    return (value, Site::Own(i));
                }
                let site = Site::Proto {
                    holder: at,
                    field: i,
                    depth: depth as u8,
                    valid: self.valid(walked),
                };
                (value, site)
            }
            None if slow(self, object) || chain.iter().any(|&v| slow(self, v)) => {
                (V.undefined, Site::Generic)
            }
            None => {
                let site = Site::Missing {
                    depth: chain.len().max(1) as u8,
                    valid: self.valid(&chain),
                };
                (V.undefined, site)
            }
        }
    }

    /// The value of `text.name` from the prototype of strings, which is the one of most objects.
    pub fn get_of_text(&mut self, name: &str) -> (u64, Site) {
        let start = self.protos[0];
        let mut chain = vec![start];
        chain.extend(self.chain(start));
        match self.get(start, name) {
            (v, Site::Own(_) | Site::Proto { .. }) => {
                let (holder, depth, field) = self.lookup(start, name).expect("the property");
                let site = Site::Proto {
                    holder,
                    field,
                    depth: depth as u8 + 1,
                    valid: self.valid(&chain[..=depth]),
                };
                (v, site)
            }
            // An accessor here would get the string itself.
            (v, _) => (v, Site::Generic),
        }
    }

    /// `object.name = value`; `define`: with no look at the prototypes. With the pair of a setter, which the
    /// caller runs.
    pub fn set(
        &mut self,
        object: u64,
        name: &str,
        value: u64,
        define: bool,
    ) -> (Site, Option<u64>) {
        let found = self
            .lookup(object, name)
            .filter(|&(_, depth, _)| depth == 0 || !define);
        if let Some((at, _, i)) = found
            && let o = self.object_at(at).expect("the holder")
            && (o.keys[i].how, define) == (How::Accessor, false)
            && o.values[i] != V.undefined
        {
            let pair = o.values[i];
            let site = self.accessor(object, found.expect("the place"), true);
            return (site, Some(pair));
        }
        (self.set_data(object, name, value, define), None)
    }

    fn set_data(&mut self, object: u64, name: &str, value: u64, define: bool) -> Site {
        let o = self.object_at(object).expect("an object");
        let (slow, own, closed) = (o.dictionary, o.own, o.closed);
        let chain = self.chain(object);
        let found = self
            .lookup(object, name)
            .filter(|&(_, depth, _)| depth == 0 || !define);
        let how = |t: &Self, at: u64, i: usize| t.object_at(at).expect("the holder").keys[i].how;
        match found {
            Some((_, 0, i)) if define || how(self, object, i) == How::Data => {
                let data = how(self, object, i) == How::Data;
                self.object_mut(object).expect("an object").keys[i].how = How::Data;
                self.put(object, i, value);
                self.settle();
                return if slow || !data {
                    Site::Generic
                } else {
                    Site::Own(i)
                };
            }
            Some((at, _, i)) if how(self, at, i) == How::Accessor => {
                let value = self.show(value);
                self.log.push(format!("set {name} {value}"));
                return Site::Generic;
            }
            Some((at, _, i)) if how(self, at, i) == How::ReadOnly => return Site::Generic,
            _ if closed => return Site::Generic,
            _ => {}
        }
        // The chain is that of before the store.
        let clean = chain
            .iter()
            .all(|&v| !self.object_at(v).expect("an object").dictionary);
        let valid = (!define && clean).then(|| self.valid(&chain));
        self.append(object, name, value);
        if slow || own || !clean {
            return Site::Generic;
        }
        Site::Add {
            to: self.shape_id(object).expect("a shape"),
            valid,
        }
    }

    /// The site of `slot` found `site` in an object of the shape `id`.
    pub fn note(&mut self, slot: u32, id: u32, site: Site) {
        let rows = self.tables.rows.entry(slot).or_default();
        match rows.iter_mut().find(|r| r.0 == id) {
            Some(r) => r.1 = site,
            None => rows.push((id, site)),
        }
    }

    // ---- the request ----

    /// The IC entry of a named load for S1: the shapes, each with its handler if it is a field.
    pub fn entry(&self, slot: u32) -> Vec<(u32, Option<u64>)> {
        let rows = self.tables.rows.get(&slot);
        let handler = |site: Site| match site {
            Site::Own(i) => Some(handler(i, None)),
            _ => None,
        };
        let rows = rows.into_iter().flatten();
        rows.map(|&(id, site)| (id, handler(site))).collect()
    }

    fn describe(&self, shape: &Shape) -> Arc<ShapeDesc> {
        let hint = |i: usize| FieldHint {
            rep: match self.rep(shape, i) {
                Rep::Int32 => FieldRep::Int32,
                Rep::Number => FieldRep::Double,
                Rep::Heap => FieldRep::Heap,
                Rep::Any => FieldRep::Any,
            },
            constant: false,
        };
        let data = PropAttrs::WRITABLE | PropAttrs::ENUMERABLE | PropAttrs::CONFIGURABLE;
        let (kind, elements, flags, keys) = match shape {
            Shape::Array(kind, _) => (ObjectKind::Array, *kind, ShapeFlags::EXTENSIBLE, Vec::new()),
            Shape::Object { keys, closed, .. } => {
                let key = |k: &Key| {
                    let attrs = match k.how {
                        How::Data => data,
                        _ => PropAttrs::ENUMERABLE,
                    };
                    (KeyRef::String(UnitString::new(&k.name)), attrs)
                };
                let flags = if *closed {
                    ShapeFlags::EMPTY
                } else {
                    ShapeFlags::EXTENSIBLE
                };
                (
                    ObjectKind::Ordinary,
                    ElementsKind::PackedInt32,
                    flags,
                    keys.iter().map(key).collect(),
                )
            }
        };
        Arc::new(ShapeDesc {
            proto: ProtoRef::Unknown,
            kind,
            elements: Some(elements),
            flags,
            capacity: CAPACITY,
            fields: (0..keys.len()).map(hint).collect(),
            keys,
        })
    }

    /// The facts of the property sites and of the calls of `f` as the exporter of the VM makes them, and the
    /// ids of the same rows as the tier makes them. `base`: the place of its feedback in the tables.
    pub fn live(&self, f: &Function, base: u32, out: &mut Live) -> Vec<(u32, SlotFacts)> {
        let mut facts = Vec::new();
        for (slot, kind) in f.feedback_slots.iter().enumerate() {
            use FeedbackSlotKind as K;
            let rows = self.tables.rows.get(&(base + slot as u32));
            let rows = rows.map_or(&[][..], |r| &r[..]);
            let slot = slot as u32;
            let global = || GlobalFacts::default();
            let fact = match kind {
                K::Call => {
                    let new = |x: &Instruction<'_>| {
                        x.opcode == Opcode::Construct && x.unsigned(3) == slot
                    };
                    let mut all = Instructions::new(&f.bytecode).map_while(Result::ok);
                    let new = all.any(|x| new(&x));
                    SlotFacts::Call(self.callees(slot, base, new, out))
                }
                K::LoadNamed => SlotFacts::LoadNamed(self.property(slot, rows, false, out)),
                K::StoreNamed => SlotFacts::StoreNamed(self.property(slot, rows, true, out)),
                K::DefineNamedOwn => {
                    SlotFacts::DefineNamedOwn(self.property(slot, rows, true, out))
                }
                K::LoadGlobal => SlotFacts::LoadGlobal(global()),
                K::LoadGlobalInsideTypeof => SlotFacts::LoadGlobalInsideTypeof(global()),
                K::StoreGlobal => SlotFacts::StoreGlobal(global()),
                _ => continue,
            };
            if let (K::LoadGlobal | K::LoadGlobalInsideTypeof | K::StoreGlobal, &[(id, site)]) =
                (kind, rows)
            {
                let (field, access) = match site {
                    Site::Lexical(i) => (i, LiveAccess::Lexical),
                    Site::Global { field, lexical } => (field, LiveAccess::Global { lexical }),
                    _ => continue,
                };
                out.ids.cases.push(LiveCase {
                    slot,
                    case: 0,
                    shape_id: id,
                    handler: handler(field, None),
                    access,
                });
            }
            facts.push((slot, fact));
        }
        facts
    }

    /// The callees of a site. It has a row if there is one, and if the graph can have it in it.
    fn callees(&self, slot: u32, base: u32, new: bool, out: &mut Live) -> CallFacts {
        let seen = self.tables.calls.get(&(base + slot));
        let seen = seen.map_or(&[][..], |s| &s[..]);
        let mut targets: Vec<FunctionRef> = seen.iter().filter_map(|&v| self.target(v)).collect();
        targets.sort();
        targets.dedup();
        let state = match targets.len() {
            0 => IcState::Uninitialized,
            1 => IcState::Monomorphic,
            2..=4 => IcState::Polymorphic,
            _ => {
                targets.clear();
                IcState::Megamorphic
            }
        };
        if let &[callee] = seen
            && new
        {
            let row = self.constructor(slot, callee, out);
            out.ids.news.extend(row);
        } else if let &[callee] = seen
            && callee < self.known
        {
            let is = match self.cell(callee) {
                Some(&Cell::Native(Native::Math(f))) => Some(Callee::Math(f)),
                Some(&Cell::Native(Native::ParseInt)) => Some(Callee::ParseInt),
                Some(&Cell::Native(Native::CharCodeAt)) => Some(Callee::CharCodeAt),
                Some(&Cell::Function(f)) => Some(Callee::Body(out.body(f))),
                _ => None,
            };
            if let Some(is) = is {
                let callee = out.hold(slot, Hold::Object(callee));
                out.ids.calls.push(LiveCall { slot, callee, is });
            }
        }
        CallFacts {
            count: 1,
            callees: TargetFacts { state, targets },
            result: TypeSet::EMPTY,
        }
    }

    /// The row of a `new` with the constructor `callee`. It needs the first shape of its objects.
    fn constructor(&self, slot: u32, callee: u64, out: &mut Live) -> Option<LiveNew> {
        let &Cell::Function(f) = self.cell(callee)? else {
            return None;
        };
        let proto = *self.prototypes.get(&callee)?;
        let first = Shape::Object {
            proto,
            keys: Vec::new(),
            closed: false,
            dictionary: false,
            of: None,
        };
        let i = self.tables.shapes.iter().position(|s| *s == first)?;
        // A class never gets another prototype.
        let class = self.is_class(f);
        if self.slow.contains(&callee) || proto >= self.known {
            return None;
        }
        let prototype = (!class).then(|| LivePrototype {
            offset: LAYOUT.object.slots_data,
            value: out.hold(slot, Hold::Object(proto)),
        });
        Some(LiveNew {
            slot,
            callee: out.hold(slot, Hold::Object(callee)),
            body: out.body(f),
            first: SHAPES + 128 * (i as u32 + 1),
            capacity: CAPACITY,
            size: 48,
            prototype,
            initializer: self.initializer(f).map(|i| (None, out.body(i))),
        })
    }

    fn property(
        &self,
        slot: u32,
        rows: &[(u32, Site)],
        store: bool,
        out: &mut Live,
    ) -> PropertyFacts {
        let state = match rows.len() {
            0 => IcState::Uninitialized,
            1 => IcState::Monomorphic,
            2..=4 => IcState::Polymorphic,
            _ => IcState::Megamorphic,
        };
        let mut facts = PropertyFacts {
            state,
            cases: Vec::new(),
            values: TypeSet::EMPTY,
        };
        if state == IcState::Megamorphic {
            return facts;
        }
        let mut live: Vec<(Arc<ShapeDesc>, Access, LiveCase)> = Vec::new();
        for &(id, site) in rows {
            let ok = |v: usize| self.tables.valid[v].ok;
            let case = |handler: u64, access: LiveAccess| LiveCase {
                slot,
                case: 0,
                shape_id: id,
                handler,
                access,
            };
            // A string.
            if id == 0 {
                let mut hold = |h: Hold| out.hold(slot, h);
                let (access, row) = match site {
                    Site::StringLength => (Access::StringLength, case(0, LiveAccess::StringLength)),
                    Site::Proto {
                        holder,
                        field,
                        depth,
                        valid,
                    } if ok(valid) => {
                        let access = Access::ProtoField {
                            depth,
                            field: field as u16,
                            place: FieldPlace::Unknown,
                            holds: None,
                        };
                        let row = LiveAccess::OfString {
                            holder: hold(Hold::Object(holder)),
                            valid: hold(Hold::Valid(valid)),
                        };
                        (access, case(handler(field, None), row))
                    }
                    Site::Generic => (Access::Generic, case(0, LiveAccess::Own)),
                    _ => continue,
                };
                let desc = ShapeDesc {
                    proto: ProtoRef::Unknown,
                    kind: ObjectKind::String,
                    elements: None,
                    flags: ShapeFlags::EMPTY,
                    capacity: 0,
                    keys: Vec::new(),
                    fields: Vec::new(),
                };
                live.push((Arc::new(desc), access, row));
                continue;
            }
            let shape = self.shape_at(id);
            let mut hold = |h: Hold| out.hold(slot, h);
            let takes = |shape: &Shape, i: usize| store.then(|| self.rep(shape, i));
            let field = |i: usize| i as u16;
            let (access, row) = match site {
                Site::Own(i) => (
                    Access::OwnField { field: field(i) },
                    case(handler(i, takes(shape, i)), LiveAccess::Own),
                ),
                Site::Proto {
                    holder,
                    field: i,
                    depth,
                    valid,
                } if ok(valid) => {
                    let access = LiveAccess::Proto {
                        holder: hold(Hold::Object(holder)),
                        valid: hold(Hold::Valid(valid)),
                    };
                    let field = field(i);
                    let method = self.object_at(holder).expect("the holder").values[i];
                    if let Some(&Cell::Function(f)) = self.cell(method)
                        && method < self.known
                        && let LiveAccess::Proto { holder, .. } = access
                    {
                        let callee = hold(Hold::Object(method));
                        let is = Callee::Body(out.body(f));
                        let handler = handler(i, None);
                        let row = LiveMethod {
                            holder,
                            handler,
                            callee,
                            is,
                        };
                        if !out.ids.methods.contains(&row) {
                            out.ids.methods.push(row);
                            out.ids.methods.sort_by_key(|m| m.holder);
                        }
                    }
                    (
                        Access::ProtoField {
                            depth,
                            field,
                            place: FieldPlace::Unknown,
                            holds: None,
                        },
                        case(handler(i, None), access),
                    )
                }
                Site::Missing { depth, valid } if ok(valid) => {
                    let valid = hold(Hold::Valid(valid));
                    (
                        Access::Missing { depth },
                        case(0, LiveAccess::Missing { valid }),
                    )
                }
                Site::Add { to, valid } if valid.is_none_or(ok) => {
                    let valid = valid.map(|v| hold(Hold::Valid(v)));
                    let to_shape = self.shape_at(to);
                    let Shape::Object { keys, .. } = to_shape else {
                        unreachable!()
                    };
                    let i = keys.len() - 1;
                    let access = Access::AddField {
                        to: self.describe(to_shape),
                        field: field(i),
                    };
                    let row = LiveAccess::Add { to, valid };
                    (access, case(handler(i, takes(to_shape, i)), row))
                }
                Site::Accessor {
                    holder,
                    field: i,
                    depth,
                    valid,
                    pair,
                    set,
                } if valid.is_none_or(ok) => {
                    let Some(&Cell::Pair(functions)) = self.cell(pair) else {
                        unreachable!()
                    };
                    let function = functions[usize::from(set)];
                    let Some(target) = self.target(function) else {
                        // No setter.
                        continue;
                    };
                    let access = if set {
                        let setter = target;
                        Access::Setter { depth, setter }
                    } else {
                        let getter = target;
                        Access::Getter { depth, getter }
                    };
                    let row = match target {
                        FunctionRef::Js { function, .. } if pair < self.known => {
                            let chain =
                                valid.map(|v| (hold(Hold::Object(holder)), hold(Hold::Valid(v))));
                            let pair = hold(Hold::Object(pair));
                            let body = out.body(function);
                            LiveAccess::Accessor { chain, pair, body }
                        }
                        // A row that says nothing: the site is generic.
                        _ => LiveAccess::Own,
                    };
                    (access, case(handler(i, None), row))
                }
                Site::ArrayLength => (Access::ArrayLength, case(0, LiveAccess::Own)),
                Site::Generic => (Access::Generic, case(0, LiveAccess::Own)),
                // The validity cell has ended.
                _ => continue,
            };
            live.push((self.describe(shape), access, row));
        }
        // Two shapes with one description are one case; with two answers they are none.
        let one_answer = |l: &(Arc<ShapeDesc>, Access, LiveCase)| {
            let mut same = live.iter().filter(|k| k.0 == l.0);
            same.all(|k| k.1 == l.1)
        };
        for (desc, access, _) in live.iter().filter(|l| one_answer(l)) {
            facts.cases.push(PropertyCase {
                receiver: desc.clone(),
                access: access.clone(),
            });
        }
        // The snapshot sorts the cases, and a row has the index in the sorted list.
        facts.cases.sort();
        facts.cases.dedup();
        for (desc, access, row) in &live {
            let case = facts.cases.iter().position(|c| c.receiver == *desc);
            let Some(case) = case else { continue };
            if matches!(access, Access::Generic | Access::ArrayLength) {
                continue;
            }
            out.ids.cases.push(LiveCase {
                case: case as u32,
                ..*row
            });
        }
        facts
    }
}

/// The handler Value of field `i`: of a load, or of a store into a field that takes `rep`.
fn handler(i: usize, rep: Option<Rep>) -> u64 {
    let (f, o) = (&LAYOUT.feedback, &LAYOUT.object);
    let kind = match rep {
        None | Some(Rep::Any) => f.in_object,
        Some(Rep::Int32) => f.store_int32,
        Some(Rep::Number) => f.store_number,
        Some(Rep::Heap) => f.store_heap,
    };
    let (kind, offset) = match i.checked_sub(usize::from(CAPACITY)) {
        None => (kind, o.fields as usize + 8 * i),
        Some(k) => (kind + 1, o.slots_data as usize + 8 * k),
    };
    V.int32(kind | (offset << f.shift) as i32)
}

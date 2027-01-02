//! The live ids of a function in a unit (rule I9 of `ep9_opt::request::LiveIds`): links in place of ShapeIds and
//! cells, and the rows that say what each link must be. The VM finds the shapes and the cells at run time
//! (`unit_links.rs` of `ep9_vm`).
//!
//! ```text
//!  the facts of f and of the small functions that it calls
//!     one link for each shape text, for the 2 global records, for each prototype and each validity cell,
//!     for each callee
//!       ──> LiveIds with the numbers of the links ──> ep9_opt ──> the links that the text reads
//!       ──> the rows whose links are all among those, with new numbers ──> the words of the unit
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | L1 | Equal shape texts are one link. If two live shapes have one text, the objects of the second one leave the code: that costs time |
//! | L2 | A site has rows only if each case of its fact gives one. A site with one more shape stays generic |
//! | L3 | The place of a field comes from the capacity of the shape. For a holder and a global it is in the fact. It is a guess: the VM compares it before it fills the link |
//! | L5 | A constructor has a link of its own: the closure whose first shape is the one of its row. The code makes objects with a shape that it does not check, so the VM never puts another closure there |
//! | L6 | A method of objects with more than one prototype is a row of `methods`: the function that the field of the holder had, by its number in the unit. No link names it, because the text asks a callee for its number. The field can have another function now, as in the JIT |
//! | L7 | The shape of the result objects of iterators is no link that the text reads: a step that makes no object checks none. So its rows stay in the ids, with the number [`word::RESULT`] |
//! | L8 | The link step knows the number of a method in the prototype of its class and no place. The place follows from the room that the VM gives such a prototype: of a class with no `extends`, and of one with it. Two steps up it is the one with no `extends`. It is a guess as in rule L3 |
//! | L4 | A validity cell belongs to a prototype. So shapes with the same named prototype share its link, and a shape with an unknown one has its own |

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

use ep9_bytecode::{
    Constant, FeedbackSlotKind, Function, FunctionKind, Instruction, Instructions, Opcode,
    Register, RuntimeId, UnitString, VerifiedUnit,
};
use ep9_facts::{
    Access, BindingSet, FactSnapshot, FieldPlace, FieldRep, FunctionRef, IcState, KeyRef,
    ObjectKind, PropertyCase, PropertyFacts, ProtoRef, ShapeDesc, SlotFacts,
};
use ep9_opt::OptLayout;
use ep9_opt::build::leaf::{DEEP, MOST_FRAMED as LENGTH};
use ep9_opt::request::{
    Callee, Inlinee, LiveAccess, LiveCall, LiveCase, LiveHolder, LiveIds, LiveMethod, LiveNew,
    LivePrototype, MathFn,
};
use ep9_vm::{Cx, layout};

/// The most functions of one compile beside its own (the number of `ep9_tier`).
const MOST: usize = 32;
/// The most links of a function: each one is a slot of its vector.
const LINKS: usize = 1024;

/// What a link is.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Link {
    Shape(Arc<ShapeDesc>),
    /// The lexical record.
    Lexical,
    /// The global object.
    Global,
    /// The validity cell of a chain.
    Valid(Chain),
    /// The prototype that many steps up in a chain.
    Holder(Chain, u8),
    Callee(FunctionRef),
    /// The closure of a constructor whose objects the code makes, and its `prototype`.
    Constructor(FunctionRef),
    Prototype(FunctionRef),
}

/// The chain that starts at a prototype (rule L4).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Chain {
    Named(ProtoRef),
    Of(Arc<ShapeDesc>),
}

impl Chain {
    fn of(shape: &Arc<ShapeDesc>) -> Chain {
        match shape.proto {
            ProtoRef::Unknown => Chain::Of(shape.clone()),
            named => Chain::Named(named),
        }
    }
}

/// The words of `unit_links.rs`.
mod word {
    pub const ORDINARY: u32 = 0;
    pub const SHAPE: u32 = 1;
    pub const CELL: u32 = 2;

    pub const OWN: u32 = 0;
    pub const PROTO: u32 = 1;
    pub const MISSING: u32 = 2;
    pub const ADD: u32 = 3;
    pub const LEXICAL: u32 = 4;
    pub const GLOBAL: u32 = 5;
    pub const CALL: u32 = 6;
    pub const NEW: u32 = 7;
    pub const PROTOTYPE: u32 = 8;
    pub const STRING: u32 = 9;

    pub const NONE: u32 = u32::MAX;
    /// The shape of the result objects of iterators, if no text reads it (rule L7).
    pub const RESULT: u32 = u32::MAX - 1;
    /// The highest function in the row of a constructor: its place has the capacity too.
    pub const NEW_MOST: u32 = (1 << 24) - 1;
    pub const BUILTIN: u32 = 1 << 31;
}

/// The row of a site: the function, the slot, the tag, up to 3 links, a number, the place, the function that the
/// field of a prototype had.
#[derive(Clone, Copy, Debug)]
struct Row {
    function: u32,
    slot: u32,
    tag: u32,
    links: [Option<u32>; 3],
    /// The callee of a call row, which is its second word; the field initializer of a constructor, which is the
    /// third one.
    what: Option<u32>,
    place: u32,
    had: Option<u32>,
}

impl Row {
    /// The words, with the new number of each link.
    fn words(&self, number: &BTreeMap<u32, u32>) -> [u32; 8] {
        let link = |i: usize| self.links[i].map_or(word::NONE, |k| number[&k]);
        let [a, b, c] = match (self.tag, self.what) {
            (word::CALL, Some(what)) => [link(0), what, word::NONE],
            (word::NEW, what) => [link(0), link(1), what.unwrap_or(word::NONE)],
            _ => [link(0), link(1), link(2)],
        };
        let had = self.had.unwrap_or(word::NONE);
        [self.function, self.slot, self.tag, a, b, c, self.place, had]
    }
}

/// One function of a compile: the first is its own, the others are the inlinees.
#[derive(Clone, Debug)]
struct Part {
    index: usize,
    live: LiveIds,
}

/// The live ids of one compile.
#[derive(Clone, Debug)]
pub struct Links {
    links: Vec<Link>,
    rows: Vec<Row>,
    parts: Vec<Part>,
}

/// What the ids are made from.
#[derive(Clone, Copy, Debug)]
pub struct Source<'a> {
    pub unit: &'a VerifiedUnit,
    pub facts: &'a FactSnapshot,
    pub layout: &'a OptLayout,
}

impl<'a> Source<'a> {
    /// The ids of the function `index`.
    pub fn links(&self, index: usize) -> Links {
        let mut m = Maker {
            source: *self,
            number: BTreeMap::new(),
            links: Vec::new(),
            rows: Vec::new(),
            bodies: Vec::new(),
            next: VecDeque::new(),
            initializers: initializers(self.unit),
        };
        let mut parts = vec![Part {
            index,
            live: m.ids(index, 1),
        }];
        while let Some(i) = m.next.pop_front() {
            let (index, deep) = m.bodies[i];
            let live = m.ids(index, deep + 1);
            parts.push(Part { index, live });
        }
        let holder = LiveHolder {
            slot: 0,
            case: 0,
            cell: 0,
        };
        // The numbers of shapes and cells are of one row, so there is a holder for each.
        parts[0].live.holders = vec![holder; m.links.len()];
        Links {
            links: m.links,
            rows: m.rows,
            parts,
        }
    }

    /// The bodies that the calls of `links` name.
    pub fn inlinees<'r>(&self, links: &'r Links) -> Vec<Inlinee<'r>>
    where
        'a: 'r,
    {
        let body = |p: &'r Part| {
            let f = &self.unit.functions[p.index];
            Inlinee {
                function: p.index as u32,
                bytecode: &f.bytecode,
                handlers: &f.handlers,
                constants: &f.constants,
                slot_kinds: &f.feedback_slots,
                register_count: f.register_count,
                parameter_count: f.parameter_count,
                flags: Cx::unit_function_flags(f),
                facts: self.facts,
                exited: &[],
                live: links.live().map(|_| &p.live),
                has_vector: true,
            }
        };
        links.parts[1..].iter().map(body).collect()
    }
}

impl Links {
    /// The ids of the function itself; `None` if they are too many.
    pub fn live(&self) -> Option<&LiveIds> {
        (self.links.len() <= LINKS).then_some(&self.parts[0].live)
    }

    /// How many links there are.
    pub fn count(&self) -> usize {
        self.links.len()
    }

    /// The same with the links `used` only, in new numbers. A row with another link belongs to a site that the
    /// text has no typed form for.
    pub fn only(&self, used: &[u32]) -> Links {
        let set: BTreeSet<u32> = used.iter().copied().collect();
        let number: BTreeMap<u32, u32> = set.iter().zip(0..).map(|(&k, n)| (k, n)).collect();
        // A number that is not used stays a number that no link has.
        let far = |k: u32| number.get(&k).copied().unwrap_or(word::NONE);
        let mut out = Links {
            links: set
                .iter()
                .map(|&k| self.links[k as usize].clone())
                .collect(),
            rows: Vec::new(),
            parts: self.parts.clone(),
        };
        let whole = |r: &&Row| r.links.iter().flatten().all(|k| set.contains(k));
        out.rows.extend(self.rows.iter().filter(whole).map(|r| Row {
            links: r.links.map(|k| k.map(far)),
            ..*r
        }));
        for p in &mut out.parts {
            renumber(&mut p.live, &far);
        }
        out.parts[0].live.holders.truncate(set.len());
        out
    }

    /// The words of the unit; none if there is no link.
    pub fn words(&self) -> Vec<u32> {
        if self.links.is_empty() {
            return Vec::new();
        }
        let number: BTreeMap<u32, u32> = (0..self.links.len() as u32).map(|k| (k, k)).collect();
        let mut out = vec![self.links.len() as u32];
        out.extend(self.links.iter().map(|l| match l {
            Link::Shape(s) if s.kind == ObjectKind::Ordinary => word::ORDINARY,
            Link::Shape(_) | Link::Lexical | Link::Global => word::SHAPE,
            Link::Valid(_)
            | Link::Holder(..)
            | Link::Callee(_)
            | Link::Constructor(_)
            | Link::Prototype(_) => word::CELL,
        }));
        out.extend(self.rows.iter().flat_map(|r| r.words(&number)));
        out
    }
}

/// Gives each link of `live` the number `to`, and drops each row with a link that has none.
fn renumber(live: &mut LiveIds, to: &impl Fn(u32) -> u32) {
    // Rule L7.
    let result = live.iter_result;
    let to = |k: u32| match to(k) {
        word::NONE if Some(k) == result => word::RESULT,
        k => k,
    };
    live.iter_result = result.map(to);
    let good = |k: &mut u32| {
        *k = to(*k);
        *k != word::NONE
    };
    live.methods.retain_mut(|m| good(&mut m.holder));
    live.cases.retain_mut(|c| {
        let string = matches!(
            c.access,
            LiveAccess::StringLength | LiveAccess::OfString { .. }
        );
        (string || good(&mut c.shape_id))
            && match &mut c.access {
                LiveAccess::Proto { holder, valid } | LiveAccess::OfString { holder, valid } => {
                    good(holder) && good(valid)
                }
                LiveAccess::Missing { valid } => good(valid),
                LiveAccess::Add { to, valid } => good(to) && valid.as_mut().is_none_or(good),
                LiveAccess::Global { lexical } => good(lexical),
                LiveAccess::Own | LiveAccess::Lexical | LiveAccess::StringLength => true,
                LiveAccess::Accessor { .. } => false,
            }
    });
    live.calls.retain_mut(|c| good(&mut c.callee));
    live.news.retain_mut(|n| {
        let own = good(&mut n.callee) && good(&mut n.first);
        own && n.prototype.as_mut().is_none_or(|p| good(&mut p.value))
    });
}

/// The ids in the making.
struct Maker<'a> {
    source: Source<'a>,
    number: BTreeMap<Link, u32>,
    links: Vec<Link>,
    rows: Vec<Row>,
    /// The inlinees: the function, and how deep its call is.
    bodies: Vec<(usize, usize)>,
    next: VecDeque<usize>,
    /// The field initializer of each class that has one.
    initializers: BTreeMap<u32, u32>,
}

impl Maker<'_> {
    fn link(&mut self, l: Link) -> u32 {
        if let Some(&k) = self.number.get(&l) {
            return k;
        }
        let k = self.links.len() as u32;
        self.links.push(l.clone());
        self.number.insert(l, k);
        k
    }

    /// The handler of the place `p`, as a load has it.
    fn handler(&self, p: FieldPlace) -> Option<i32> {
        let f = &self.source.layout.feedback;
        let (kind, word) = match p {
            FieldPlace::Unknown => return None,
            FieldPlace::Inside(w) => (f.in_object, w),
            FieldPlace::Outside(w) => (f.out_of_line, w),
        };
        Some(kind | (8 * i32::from(word)) << f.shift)
    }

    /// The place of field `field` of the shape `s`.
    fn place(&self, s: &ShapeDesc, field: u16) -> Option<FieldPlace> {
        let ordinary = s.kind == ObjectKind::Ordinary;
        (ordinary || field >= s.capacity).then(|| self.place_in(s.capacity, field))?
    }

    /// The place of field `field` of an object with `capacity` fields inside.
    fn place_in(&self, capacity: u16, field: u16) -> Option<FieldPlace> {
        let o = &self.source.layout.object;
        let word = |first: u32, i: u16| u16::try_from(first / 8 + u32::from(i)).ok();
        match field.checked_sub(capacity) {
            Some(i) => word(o.slots_data, i).map(FieldPlace::Outside),
            None => word(o.fields, field).map(FieldPlace::Inside),
        }
    }

    /// The place of field `field` of the prototype of a class, `depth` steps up from an object with the prototype
    /// `first` (rule L8).
    fn place_in_class(&self, first: ProtoRef, depth: u8, field: u16) -> Option<FieldPlace> {
        let ProtoRef::FunctionPrototype(FunctionRef::Js { unit, function }) = first else {
            return None;
        };
        if unit != self.source.facts.header().unit_hash {
            return None;
        }
        let derived = match self.source.unit.functions.get(function as usize)?.kind {
            FunctionKind::ClassConstructor if depth == 1 => false,
            FunctionKind::DerivedConstructor => depth == 1,
            _ => return None,
        };
        self.place_in(layout::class_prototype_capacity(derived), field)
    }

    /// The handler of a store into a field with the representation of `field` of `s`.
    fn store(&self, s: &ShapeDesc, field: u16) -> Option<i32> {
        let f = &self.source.layout.feedback;
        let plain = self.handler(self.place(s, field)?)?;
        let first = match s.fields.get(usize::from(field))?.rep {
            FieldRep::Unset => return None,
            FieldRep::Any => return Some(plain),
            FieldRep::Int32 => f.store_int32,
            FieldRep::Double => f.store_number,
            FieldRep::Heap => f.store_heap,
        };
        Some(plain - f.in_object + first)
    }

    /// The rows of the function `index`; the functions that it calls are at the depth `deep`.
    fn ids(&mut self, index: usize, deep: usize) -> LiveIds {
        let unit = self.source.unit;
        let kinds = &unit.functions[index].feedback_slots;
        let constructs: BTreeSet<u32> = instructions(&unit.functions[index])
            .filter(|x| x.opcode == Opcode::Construct)
            .map(|x| x.unsigned(3))
            .collect();
        let mut out = LiveIds::default();
        for (slot, kind) in kinds.iter().enumerate() {
            let (function, slot) = (index as u32, slot as u32);
            let Some(fact) = self.source.facts.get(function, slot) else {
                continue;
            };
            let from = (out.cases.len(), self.rows.len());
            let site = At {
                function,
                slot,
                kind: *kind,
            };
            let whole = match fact {
                SlotFacts::LoadNamed(f)
                | SlotFacts::StoreNamed(f)
                | SlotFacts::DefineNamedOwn(f) => self.property(site, f, deep, &mut out),
                SlotFacts::LoadGlobal(f)
                | SlotFacts::LoadGlobalInsideTypeof(f)
                | SlotFacts::StoreGlobal(f) => self.global(site, f.bindings, f.place, &mut out),
                SlotFacts::Call(f) => {
                    if let (IcState::Monomorphic, &[target]) =
                        (f.callees.state, &f.callees.targets[..])
                    {
                        if constructs.contains(&slot) {
                            self.construct(site, target, deep, &mut out);
                        } else {
                            self.call(site, target, deep, &mut out);
                        }
                    }
                    Some(())
                }
                _ => Some(()),
            };
            // Rule L2.
            if whole.is_none() {
                out.cases.truncate(from.0);
                self.rows.truncate(from.1);
            }
        }
        out.methods.sort_by_key(|m| m.holder);
        out
    }

    fn property(
        &mut self,
        at: At,
        facts: &PropertyFacts,
        deep: usize,
        out: &mut LiveIds,
    ) -> Option<()> {
        let count = facts.cases.len();
        let known = match facts.state {
            IcState::Monomorphic => count == 1,
            IcState::Polymorphic => count > 1,
            _ => false,
        };
        if !known {
            return None;
        }
        for (i, case) in facts.cases.iter().enumerate() {
            let (access, place, tag, links) = self.case(at, case)?;
            // A string has no shape.
            let shape_id = match case.receiver.kind {
                ObjectKind::String => 0,
                _ => links[0]?,
            };
            let handler = self.source.layout.values.int32(place);
            if is_result(&case.receiver) {
                out.iter_result = Some(shape_id);
            }
            if let LiveAccess::Proto { holder, .. } = access {
                self.method(case, holder, handler, deep, out);
            }
            out.cases.push(LiveCase {
                slot: at.slot,
                case: i as u32,
                shape_id,
                handler,
                access,
            });
            // The length of a string needs no link.
            if access != LiveAccess::StringLength {
                self.rows.push(Row {
                    function: at.function,
                    slot: at.slot,
                    tag,
                    links,
                    what: None,
                    place: place as u32,
                    had: self.had(case),
                });
            }
        }
        Some(())
    }

    /// The function of this unit that the field of a prototype had.
    fn had(&self, case: &PropertyCase) -> Option<u32> {
        match case.access {
            Access::ProtoField {
                holds: Some(FunctionRef::Js { unit, function }),
                ..
            } if unit == self.source.facts.header().unit_hash => Some(function),
            _ => None,
        }
    }

    /// The row of the function that the field of `case` had (rule L6).
    fn method(
        &mut self,
        case: &PropertyCase,
        holder: u32,
        handler: u64,
        deep: usize,
        out: &mut LiveIds,
    ) {
        let Some(function) = self.had(case) else {
            return;
        };
        let known = |m: &LiveMethod| m.holder == holder && m.handler == handler;
        if out.methods.iter().any(known) {
            return;
        }
        let Some(f) = self.source.unit.functions.get(function as usize) else {
            return;
        };
        let is = match self.body(function, deep) {
            Some(i) => Callee::Body(i),
            None => Callee::Large(crate::opt::signature(f)),
        };
        out.methods.push(LiveMethod {
            holder,
            handler,
            callee: function,
            is,
        });
    }

    /// The access of `case`, its place, and the tag and the links of its row.
    fn case(
        &mut self,
        at: At,
        case: &PropertyCase,
    ) -> Option<(LiveAccess, i32, u32, [Option<u32>; 3])> {
        use FeedbackSlotKind as K;
        let s = &case.receiver;
        let load = at.kind == K::LoadNamed;
        Some(match case.access {
            Access::OwnField { field } => {
                let place = if load {
                    self.handler(self.place(s, field)?)?
                } else {
                    self.store(s, field)?
                };
                let shape = self.link(Link::Shape(s.clone()));
                (LiveAccess::Own, place, word::OWN, [Some(shape), None, None])
            }
            Access::StringLength if load && s.kind == ObjectKind::String => {
                (LiveAccess::StringLength, 0, word::STRING, [None; 3])
            }
            Access::ProtoField { depth, place, .. } if load && s.kind == ObjectKind::String => {
                let place = self.handler(place)?;
                let holder = self.link(Link::Holder(Chain::of(s), depth));
                let valid = self.link(Link::Valid(Chain::of(s)));
                (
                    LiveAccess::OfString { holder, valid },
                    place,
                    word::STRING,
                    [None, Some(holder), Some(valid)],
                )
            }
            _ if s.kind == ObjectKind::String => return None,
            Access::ProtoField {
                depth,
                field,
                place,
                ..
            } if load => {
                let place = match place {
                    FieldPlace::Unknown => self.place_in_class(s.proto, depth, field)?,
                    known => known,
                };
                let place = self.handler(place)?;
                let shape = self.link(Link::Shape(s.clone()));
                let holder = self.link(Link::Holder(Chain::of(s), depth));
                let valid = self.link(Link::Valid(Chain::of(s)));
                (
                    LiveAccess::Proto { holder, valid },
                    place,
                    word::PROTO,
                    [Some(shape), Some(holder), Some(valid)],
                )
            }
            Access::Missing { .. } if load => {
                let shape = self.link(Link::Shape(s.clone()));
                let valid = self.link(Link::Valid(Chain::of(s)));
                let links = [Some(shape), None, Some(valid)];
                (LiveAccess::Missing { valid }, 0, word::MISSING, links)
            }
            Access::AddField { ref to, field } if !load => {
                if s.kind != ObjectKind::Ordinary || usize::from(field) != s.keys.len() {
                    return None;
                }
                let place = self.store(to, field)?;
                let shape = self.link(Link::Shape(s.clone()));
                let to = self.link(Link::Shape(to.clone()));
                let valid =
                    (at.kind == K::StoreNamed).then(|| self.link(Link::Valid(Chain::of(s))));
                (
                    LiveAccess::Add { to, valid },
                    place,
                    word::ADD,
                    [Some(shape), Some(to), valid],
                )
            }
            _ => return None,
        })
    }

    fn global(
        &mut self,
        at: At,
        bindings: BindingSet,
        place: FieldPlace,
        out: &mut LiveIds,
    ) -> Option<()> {
        let place = self.handler(place)?;
        let lexical = self.link(Link::Lexical);
        let (shape_id, access, tag, links) = if bindings == BindingSet::LEXICAL {
            let links = [Some(lexical), None, None];
            (lexical, LiveAccess::Lexical, word::LEXICAL, links)
        } else if bindings == BindingSet::DATA {
            let shape = self.link(Link::Global);
            let links = [Some(shape), Some(lexical), None];
            (shape, LiveAccess::Global { lexical }, word::GLOBAL, links)
        } else {
            return None;
        };
        out.cases.push(LiveCase {
            slot: at.slot,
            case: 0,
            shape_id,
            handler: self.source.layout.values.int32(place),
            access,
        });
        self.rows.push(Row {
            function: at.function,
            slot: at.slot,
            tag,
            links,
            what: None,
            place: place as u32,
            had: None,
        });
        Some(())
    }

    /// The one callee of a call site, if the graph can have it in it.
    ///
    /// The text names a function of the unit by its number (rule L10 of `build/call.rs` in `ep9_opt`), so that one
    /// needs its body here and no link.
    fn call(&mut self, at: At, target: FunctionRef, deep: usize, out: &mut LiveIds) {
        let id = match target {
            FunctionRef::Builtin(id) => id,
            FunctionRef::Js { unit, function } => {
                if unit == self.source.facts.header().unit_hash {
                    self.body(function, deep);
                }
                return;
            }
        };
        let is = match layout::OPERATIONS.iter().find(|o| o.0 == id) {
            Some(&(_, "math", name)) => MathFn::named(name).map(Callee::Math),
            Some(&(_, "number", "parseInt")) => Some(Callee::ParseInt),
            Some(&(_, "string", "charCodeAt")) => Some(Callee::CharCodeAt),
            _ if id == layout::ARRAY_ITERATOR_NEXT => Some(Callee::ArrayNext),
            _ => None,
        };
        let Some(is) = is else { return };
        let what = word::BUILTIN | u32::from(id);
        let callee = self.link(Link::Callee(target));
        out.calls.push(LiveCall {
            slot: at.slot,
            callee,
            is,
        });
        self.rows.push(Row {
            function: at.function,
            slot: at.slot,
            tag: word::CALL,
            links: [Some(callee), None, None],
            what: Some(what),
            place: 0,
            had: None,
        });
    }

    /// The one constructor of a site, if the graph can have it in it.
    fn construct(&mut self, at: At, target: FunctionRef, deep: usize, out: &mut LiveIds) {
        let FunctionRef::Js { unit, function } = target else {
            return;
        };
        let Some(f) = self.source.unit.functions.get(function as usize) else {
            return;
        };
        let own = unit == self.source.facts.header().unit_hash && function <= word::NEW_MOST;
        let class = f.kind == FunctionKind::ClassConstructor;
        if !own || !(class || f.kind == FunctionKind::Normal) {
            return;
        }
        let init = self.initializers.get(&function).copied();
        let Some(first) = self.first(target, [Some(function), init]) else {
            return;
        };
        let Some(size) = layout::new_object_size(first.capacity) else {
            return;
        };
        let capacity = first.capacity;
        let Some(body) = self.body(function, deep) else {
            return;
        };
        let initializer = match init {
            None => None,
            // (It is as deep as its constructor: rule T8 of `leaf.rs`.)
            Some(i) => match self.body(i, deep) {
                Some(i) => Some((None, i)),
                None => return,
            },
        };
        let callee = self.link(Link::Constructor(target));
        let first = self.link(Link::Shape(first));
        let prototype = (!class).then(|| LivePrototype {
            offset: layout::FUNCTION_PROTOTYPE,
            value: self.link(Link::Prototype(target)),
        });
        let row = |tag, second, what| Row {
            function: at.function,
            slot: at.slot,
            tag,
            links: [Some(callee), Some(second), None],
            what,
            place: function << 8 | u32::from(capacity),
            had: None,
        };
        self.rows.push(row(word::NEW, first, init));
        if let Some(p) = prototype {
            self.rows.push(row(word::PROTOTYPE, p.value, None));
        }
        out.news.push(LiveNew {
            slot: at.slot,
            callee,
            body,
            first,
            capacity,
            size,
            prototype,
            initializer,
        });
    }

    /// The shape of a new object of `target`: the one with no property that a store into `this` in `functions`, its
    /// body and its field initializer, adds to. The facts have no name for the prototype of a function that is no
    /// class, because it can get another one. So for such a function the shape is a guess, as each link is.
    fn first(&self, target: FunctionRef, functions: [Option<u32>; 2]) -> Option<Arc<ShapeDesc>> {
        let facts = self.source.facts;
        let all = functions.into_iter().flatten();
        let mut sites = all.flat_map(|f| {
            instructions(&self.source.unit.functions[f as usize])
                .filter(|x| {
                    let store = matches!(
                        x.opcode,
                        Opcode::SetNamedProperty | Opcode::DefineNamedOwnProperty
                    );
                    store && x.register(0).is_receiver()
                })
                .filter_map(move |x| facts.get(f, x.unsigned(2)))
        });
        sites.find_map(|fact| {
            let (SlotFacts::StoreNamed(f) | SlotFacts::DefineNamedOwn(f)) = fact else {
                return None;
            };
            let first = f.cases.iter().find(|c| {
                let s = &c.receiver;
                let named = matches!(s.proto, ProtoRef::Unknown)
                    || s.proto == ProtoRef::FunctionPrototype(target);
                let adds = matches!(c.access, Access::AddField { .. });
                adds && named && s.keys.is_empty() && s.kind == ObjectKind::Ordinary
            })?;
            Some(first.receiver.clone())
        })
    }

    /// The index of the inlinee `function`, called at the depth `deep`; `None` if it is not small.
    fn body(&mut self, function: u32, deep: usize) -> Option<u32> {
        let index = function as usize;
        if let Some(i) = self.bodies.iter().position(|b| b.0 == index) {
            return Some(i as u32);
        }
        let fits = self.source.unit.functions.get(index).is_some_and(small);
        if !fits || deep > DEEP || self.bodies.len() >= MOST {
            return None;
        }
        self.bodies.push((index, deep));
        self.next.push_back(self.bodies.len() - 1);
        Some(self.bodies.len() as u32 - 1)
    }
}

/// A site.
#[derive(Clone, Copy, Debug)]
struct At {
    function: u32,
    slot: u32,
    kind: FeedbackSlotKind,
}

/// True for the shape of the result objects of iterators, `{ value, done }`.
fn is_result(s: &ShapeDesc) -> bool {
    let names = ["value", "done"].map(|k| KeyRef::String(UnitString::from(k)));
    s.kind == ObjectKind::Ordinary && s.keys.iter().map(|k| &k.0).eq(&names)
}

/// True if the body of `f` can be a leaf: `ep9_opt` looks closer (the rule of `ep9_tier`).
fn small(f: &Function) -> bool {
    let never = layout::FI_FLAG_GENERATOR | layout::FI_FLAG_ASYNC | layout::FI_FLAG_ASYNC_GENERATOR;
    Cx::unit_function_flags(f) & never == 0
        && f.handlers.is_empty()
        && instructions(f).take(LENGTH + 1).count() <= LENGTH
}

fn instructions(f: &Function) -> impl Iterator<Item = Instruction<'_>> {
    Instructions::new(&f.bytecode).map_while(Result::ok)
}

/// The field initializer of each class of `unit`, by the numbers of the functions. The code of a class makes its
/// constructor and its initializer, and joins them with 1 runtime call:
///
/// ```text
/// CreateClosure C ; Star a ; .. DefineClass a.. ; Mov a, b ; .. CreateClosure I ; Star i ; Mov b, i-1 ;
/// SetClassFieldsInitializer i-1, i
/// ```
///
/// It is a guess: the VM asks the constructor for its initializer before it fills a link.
fn initializers(unit: &VerifiedUnit) -> BTreeMap<u32, u32> {
    let mut out = BTreeMap::new();
    for f in &unit.functions {
        // What the registers and the accumulator have: a closure of this function.
        let mut regs: BTreeMap<i32, u32> = BTreeMap::new();
        let mut acc = None;
        for x in instructions(f) {
            match x.opcode {
                Opcode::CreateClosure => {
                    acc = match f.constants.get(x.unsigned(0) as usize) {
                        Some(&Constant::Function(i)) => Some(i.0),
                        _ => None,
                    };
                }
                Opcode::Ldar => acc = regs.get(&x.register(0).to_operand()).copied(),
                Opcode::Star => put(&mut regs, x.register(0), acc),
                Opcode::Mov => {
                    let v = regs.get(&x.register(0).to_operand()).copied();
                    put(&mut regs, x.register(1), v);
                }
                Opcode::CallRuntime
                    if x.unsigned(0) == RuntimeId::SetClassFieldsInitializer as u32 =>
                {
                    let at = x.register(1).to_operand();
                    if let (Some(&c), Some(&i)) = (regs.get(&at), regs.get(&(at + 1))) {
                        out.insert(c, i);
                    }
                }
                _ => {}
            }
        }
    }
    out
}

fn put(regs: &mut BTreeMap<i32, u32>, r: Register, v: Option<u32>) {
    match v {
        Some(v) => regs.insert(r.to_operand(), v),
        None => regs.remove(&r.to_operand()),
    };
}

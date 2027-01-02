//! The facts: one record for each place where the values say what a run will see.
//!
//! | # | Rule |
//! |---|---|
//! | F1 | A record is what the feedback of T0 would hold after a run (`facts_export.rs` of `ep9_vm`), so a reader treats a link fact as a run fact. The kinds of a value and the target of a constructor call are more than a run records |
//! | F2 | No record where a value may be anything: a wrong guess costs exits, a missing one costs only speed |
//! | F3 | The confidence is [`SURE`]; [`NAMED_ONLY`] for a value that only the name of a property gave |

use std::sync::Arc;

use ep9_bytecode::ABI_VERSION;
use ep9_facts::{
    Access, BinaryHint, BindingSet, CallFacts, CheckedShapes, CompareHint, ElementsKind,
    ElementsKindSet, FactHeader, FactSnapshot, FactSource, FieldPlace, FunctionRef, GlobalFacts,
    IcState, KeySet, KeyedFacts, KeyedHint, LiteralFacts, MAX_CASES, PropertyCase, PropertyFacts,
    RecordFlags, RecordMeta, SlotFacts, TargetFacts, TypeSet, UnitHash, ViewSet,
};

use crate::builtins::{
    MAP_SIZE, NEXT_ARRAY, NEXT_GENERATOR, NEXT_MAP, NEXT_SET, NEXT_STRING, Owner, SET_SIZE,
    VIEW_LENGTH,
};
use crate::heap::{Found, Heap, Site, Thing};
use crate::layout::{Layouts, array, array_kind, fixed_place, string_shape};
use crate::program::{Fun, Name, Program, name};
use crate::value::{
    ANY, BIGINT, BOOLEAN, FRACTION, INT32, KINDS, MANY, NAMED, NULL, NULLISH, NUMBER, OBJECT,
    STRING, SYMBOL, UNDEFINED, Val, WIDE,
};

/// Rule F3.
pub(crate) const SURE: u8 = 120;
pub(crate) const NAMED_ONLY: u8 = 60;

/// The records of one program.
pub(crate) struct Recorder {
    pub units: Vec<FactSnapshot>,
    seen: CheckedShapes,
    pub layouts: Layouts,
    /// The unit of the function that is walked, and its first function.
    unit: usize,
    base: Fun,
    /// The highest confidence of a record.
    sure: u8,
}

/// The kinds of a value for a reader. Empty: not known.
pub(crate) fn types(h: &Heap, v: Val) -> TypeSet {
    if v.has(ANY | MANY | OBJECT) {
        return TypeSet::EMPTY;
    }
    let mut t = TypeSet::EMPTY;
    for (bits, kind) in [
        (INT32, TypeSet::INT32),
        (WIDE, TypeSet::INT32 | TypeSet::DOUBLE),
        (FRACTION, TypeSet::DOUBLE),
        (UNDEFINED, TypeSet::UNDEFINED),
        (NULL, TypeSet::NULL),
        (BOOLEAN, TypeSet::BOOLEAN),
        (STRING, TypeSet::STRING),
        (SYMBOL, TypeSet::SYMBOL),
        (BIGINT, TypeSet::BIGINT),
    ] {
        if v.has(bits) {
            t |= kind;
        }
    }
    for &o in v.objs() {
        t |= match h.thing(o) {
            Thing::Func(_) | Thing::Next(_) | Thing::Resolve(_) => TypeSet::FUNCTION,
            Thing::Builtin(_) => TypeSet::FUNCTION,
            Thing::Array(_) | Thing::Entry(_) => TypeSet::ARRAY,
            Thing::Inst(_) | Thing::Literal(_) | Thing::Proto(_) => TypeSet::PLAIN_OBJECT,
            Thing::Private(..) => TypeSet::SYMBOL,
            _ => TypeSet::OTHER_OBJECT,
        };
    }
    t
}

impl Recorder {
    pub fn new(hashes: Vec<UnitHash>, sure: u8) -> Recorder {
        let units = hashes
            .iter()
            .map(|&unit_hash| {
                FactSnapshot::new(FactHeader {
                    bytecode_abi: ABI_VERSION,
                    unit_hash,
                    source: FactSource::Hinted,
                })
            })
            .collect();
        Recorder {
            units,
            seen: CheckedShapes::default(),
            layouts: Layouts::new(hashes),
            unit: 0,
            base: 0,
            sure,
        }
    }

    /// The next records are of `f`.
    pub fn start(&mut self, p: &Program<'_>, f: Fun) {
        self.unit = p.part_of[f as usize] as usize;
        self.base = p.parts[self.unit].base;
    }

    fn put(&mut self, f: Fun, slot: u32, facts: SlotFacts, by: Val) {
        let confidence = if by.has(NAMED) { NAMED_ONLY } else { self.sure }.min(self.sure);
        let meta = RecordMeta {
            flags: RecordFlags::EMPTY,
            confidence,
        };
        // A record that breaks a rule of the format is no fact.
        let _ =
            self.units[self.unit].insert_shared(f - self.base, slot, facts, meta, &mut self.seen);
    }

    pub fn binary(&mut self, f: Fun, slot: u32, hint: BinaryHint, out: Val) {
        self.put(f, slot, SlotFacts::BinaryOp(hint), out);
    }

    pub fn compare(&mut self, f: Fun, slot: u32, hint: CompareHint, by: Val) {
        self.put(f, slot, SlotFacts::CompareOp(hint), by);
    }

    pub fn type_of(&mut self, h: &Heap, f: Fun, slot: u32, v: Val) {
        let t = types(h, v);
        if !t.is_empty() {
            self.put(f, slot, SlotFacts::TypeOf(t), v);
        }
    }

    pub fn load_global(&mut self, h: &Heap, f: Fun, slot: u32, n: Name, inside: bool, v: Val) {
        let (bindings, place) = if let Some(place) = h.lexical_global(n) {
            (BindingSet::LEXICAL, place)
        } else if h.has_global(n).is_none()
            && let Some(place) = h.builtin_global_place(n)
        {
            (BindingSet::DATA, place)
        } else {
            (BindingSet::EMPTY, FieldPlace::Unknown)
        };
        let facts = GlobalFacts {
            bindings,
            place,
            values: types(h, v),
        };
        if facts.values.is_empty() && facts.bindings.is_empty() {
            return;
        }
        let facts = if inside {
            SlotFacts::LoadGlobalInsideTypeof(facts)
        } else {
            SlotFacts::LoadGlobal(facts)
        };
        self.put(f, slot, facts, v);
    }

    /// The cases of a property site: one or more per object. `None`: some receiver has no known shape,
    /// two cases disagree on one shape, or there are more than [`MAX_CASES`].
    fn cases_many(
        &mut self,
        object: Val,
        mut emit: impl FnMut(&mut Layouts, u32, &mut Vec<PropertyCase>) -> Option<()>,
    ) -> Option<Vec<PropertyCase>> {
        let object = object.used();
        if !object.only_objs() || object.has(ANY) {
            return None;
        }
        let mut out: Vec<PropertyCase> = Vec::new();
        let mut one: Vec<PropertyCase> = Vec::new();
        for &o in object.objs() {
            one.clear();
            emit(&mut self.layouts, o, &mut one)?;
            if one.is_empty() {
                return None;
            }
            for c in one.drain(..) {
                if let Some(old) = out.iter().find(|x| x.receiver == c.receiver) {
                    if old.access != c.access {
                        return None;
                    }
                    continue;
                }
                if out.len() == MAX_CASES {
                    return None;
                }
                out.push(c);
            }
        }
        out.sort();
        (!out.is_empty()).then_some(out)
    }

    /// The cases of a property site: one for each shape. `None`: some receiver has no known shape.
    fn cases(
        &mut self,
        object: Val,
        mut case: impl FnMut(&mut Layouts, u32) -> Option<PropertyCase>,
    ) -> Option<Vec<PropertyCase>> {
        self.cases_many(object, |layouts, o, out| {
            out.push(case(layouts, o)?);
            Some(())
        })
    }

    fn property(cases: Vec<PropertyCase>, values: TypeSet) -> PropertyFacts {
        PropertyFacts {
            state: if cases.len() == 1 {
                IcState::Monomorphic
            } else {
                IcState::Polymorphic
            },
            cases,
            values,
        }
    }

    #[expect(clippy::too_many_arguments, reason = "the line and its operands")]
    pub fn load_named(
        &mut self,
        h: &Heap,
        p: &Program<'_>,
        at: Site,
        slot: u32,
        object: Val,
        n: Name,
        v: Val,
    ) {
        let used = object.used();
        if used.objs().is_empty() && used.bits & (KINDS | ANY) == STRING {
            let access = if n == name::LENGTH {
                Some(Access::StringLength)
            } else if h.is_maybe_replaced(Owner::Str, n) || h.is_proto_mutated(Owner::Str) {
                None
            } else if let Some(row) = h.row(Owner::Str, n) {
                let b = h.builtin(row);
                b.at.map(|(field, place)| Access::ProtoField {
                    depth: 1,
                    field,
                    place,
                    holds: b.id.map(FunctionRef::Builtin),
                })
            } else if !h.is_proto_mutated(Owner::ObjectProto)
                && !h.is_maybe_replaced(Owner::ObjectProto, n)
                && let Some(row) = h.row(Owner::ObjectProto, n)
            {
                let b = h.builtin(row);
                b.at.map(|(field, place)| Access::ProtoField {
                    depth: 2,
                    field,
                    place,
                    holds: b.id.map(FunctionRef::Builtin),
                })
            } else {
                None
            };
            if let Some(access) = access {
                let case = PropertyCase {
                    receiver: Arc::new(string_shape()),
                    access,
                };
                let facts = Self::property(vec![case], types(h, v));
                self.put(at.0, slot, SlotFacts::LoadNamed(facts), object);
            }
            return;
        }
        // Two typed arrays whose view types are both unknown (`ViewSet::MANY`) share one shape description.
        let mut unknown_views = object
            .objs()
            .iter()
            .filter(|&&o| matches!(h.thing(o), Thing::Typed(_, _, ViewSet::MANY)));
        if unknown_views.nth(1).is_some() {
            return;
        }
        let cases = self.cases_many(object, |layouts, o, out| {
            if matches!(h.thing(o), Thing::Array(_)) {
                let kind = array_kind(h, o);
                let items = h.items_of(o);
                let access = if n == name::LENGTH {
                    Access::ArrayLength
                } else if h.own(o, n).is_none()
                    && !h.own_accessor(o, n)
                    && let Found::Builtin(depth, row) = h.find(o, n)
                    && depth > 0
                    && !h.is_proto_mutated(h.builtin(row).owner)
                    && !h.is_maybe_replaced(Owner::Arr, n)
                    && !h.is_maybe_replaced(h.builtin(row).owner, n)
                    && let Some((field, place)) = h.builtin(row).at
                {
                    Access::ProtoField {
                        depth,
                        field,
                        place,
                        holds: h.builtin(row).id.map(FunctionRef::Builtin),
                    }
                } else {
                    return None;
                };
                // An array that starts empty or receives int32s first is born int32 before transitioning.
                let init_kind = match kind {
                    ElementsKind::PackedDouble | ElementsKind::PackedElements => {
                        ElementsKind::PackedInt32
                    }
                    ElementsKind::HoleyDouble | ElementsKind::HoleyElements => {
                        ElementsKind::HoleyInt32
                    }
                    k => k,
                };
                if init_kind != kind && (items.ints || items.empty) {
                    out.push(PropertyCase {
                        receiver: Arc::new(array(init_kind)),
                        access: access.clone(),
                    });
                }
                out.push(PropertyCase {
                    receiver: Arc::new(array(kind)),
                    access,
                });
                return Some(());
            }
            let count = layouts.count(h, p, o, n);
            let receiver = layouts.shape(h, p, o, count)?;
            let access = match h.thing(o) {
                Thing::Typed(..) if n == name::LENGTH && !h.is_maybe_replaced(Owner::Typed, n) => {
                    Access::Getter {
                        depth: 2,
                        getter: FunctionRef::Builtin(VIEW_LENGTH),
                    }
                }
                Thing::Map(_)
                    if n == name::SIZE
                        && !h.is_maybe_replaced(Owner::Map, n)
                        && !h.is_getter_deleted(Owner::Map, n) =>
                {
                    Access::Getter {
                        depth: 1,
                        getter: FunctionRef::Builtin(MAP_SIZE),
                    }
                }
                Thing::Set(_)
                    if n == name::SIZE
                        && !h.is_maybe_replaced(Owner::Set, n)
                        && !h.is_getter_deleted(Owner::Set, n) =>
                {
                    Access::Getter {
                        depth: 1,
                        getter: FunctionRef::Builtin(SET_SIZE),
                    }
                }
                Thing::Iterator(of, _)
                    if n == name::NEXT
                        && !h.is_maybe_replaced(Owner::Iterator, n)
                        && !h.is_proto_mutated(Owner::Iterator) =>
                {
                    let next = match h.thing(of) {
                        Thing::None => NEXT_STRING,
                        Thing::Map(_) => NEXT_MAP,
                        Thing::Set(_) => NEXT_SET,
                        _ => NEXT_ARRAY,
                    };
                    Access::ProtoField {
                        depth: 1,
                        field: 0,
                        place: FieldPlace::Inside(3),
                        holds: Some(FunctionRef::Builtin(next)),
                    }
                }
                Thing::Iterator(..)
                    if n == name::RETURN
                        && h.find(o, n) == Found::Unknown
                        && h.loose(n).is_none() =>
                {
                    Access::Missing { depth: 3 }
                }
                _ if fixed_place(h, p, o, n).is_some() => Access::OwnField {
                    field: fixed_place(h, p, o, n)?,
                },
                Thing::Map(_)
                | Thing::Set(_)
                | Thing::Promise(_)
                | Thing::RegExp
                | Thing::Typed(..) => match h.find(o, n) {
                    Found::Builtin(depth, row) if depth > 0 => {
                        let b = h.builtin(row);
                        let recv_owner = match h.thing(o) {
                            Thing::Map(_) => Owner::Map,
                            Thing::Set(_) => Owner::Set,
                            Thing::Promise(_) => Owner::Promise,
                            Thing::RegExp => Owner::RegExp,
                            Thing::Typed(..) => Owner::Typed,
                            _ => b.owner,
                        };
                        if h.is_proto_mutated(b.owner)
                            || h.is_maybe_replaced(recv_owner, n)
                            || h.is_maybe_replaced(b.owner, n)
                        {
                            return None;
                        }
                        let (field, place) = b.at?;
                        Access::ProtoField {
                            depth,
                            field,
                            place,
                            holds: b.id.map(FunctionRef::Builtin),
                        }
                    }
                    _ => return None,
                },
                _ => {
                    let layout = layouts.layout(h, p, o)?;
                    // Also a field that a constructor stores on more objects than a value names.
                    match (layout.find(n), h.find(o, n)) {
                        (Some(i), _) if !h.own_accessor(o, n) => {
                            Access::OwnField { field: i as u16 }
                        }
                        (
                            _,
                            Found::Proto {
                                depth,
                                holder,
                                cell,
                            },
                        ) => Access::ProtoField {
                            depth,
                            field: match h.thing(holder) {
                                Thing::Literal(_) => layouts.layout(h, p, holder)?.find(n)? as u16,
                                _ => place_in_proto(h, holder, n)?,
                            },
                            // The step knows no cell of the VM.
                            place: FieldPlace::Unknown,
                            holds: one_function(h, p, layouts, h.read(cell)),
                        },
                        (_, Found::Accessor(depth, a)) => Access::Getter {
                            depth,
                            getter: layouts.function(p, a.getter?),
                        },
                        (None, Found::Builtin(depth, row)) if depth > 0 && layout.is_complete() => {
                            let b = h.builtin(row);
                            if h.is_proto_mutated(b.owner) || h.is_maybe_replaced(b.owner, n) {
                                return None;
                            }
                            let (field, place) = b.at?;
                            Access::ProtoField {
                                depth,
                                field,
                                place,
                                holds: b.id.map(FunctionRef::Builtin),
                            }
                        }
                        _ => return None,
                    }
                }
            };
            out.push(PropertyCase { receiver, access });
            Some(())
        });
        if let Some(cases) = cases {
            let facts = Self::property(cases, types(h, v));
            self.put(at.0, slot, SlotFacts::LoadNamed(facts), object);
        }
    }

    #[expect(clippy::too_many_arguments, reason = "the line and its operands")]
    pub fn store_named(
        &mut self,
        h: &Heap,
        p: &Program<'_>,
        at: Site,
        slot: u32,
        define: bool,
        object: Val,
        n: Name,
        v: Val,
    ) {
        let cases = self.cases(object, |layouts, o| {
            let l = layouts.layout(h, p, o)?;
            let i = l.find(n).filter(|_| !h.own_accessor(o, n))?;
            if l.added[i] == Some(at) {
                // The line that adds the name: the object has the names before it.
                return Some(PropertyCase {
                    receiver: layouts.shape(h, p, o, Layouts::before(i)?)?,
                    access: Access::AddField {
                        to: layouts.shape(h, p, o, i + 1)?,
                        field: i as u16,
                    },
                });
            }
            let count = if define && i < l.sure {
                l.sure
            } else {
                l.names.len()
            };
            Some(PropertyCase {
                receiver: layouts.shape(h, p, o, count)?,
                access: Access::OwnField { field: i as u16 },
            })
        });
        if let Some(cases) = cases {
            let facts = Self::property(cases, types(h, v));
            let facts = if define {
                SlotFacts::DefineNamedOwn(facts)
            } else {
                SlotFacts::StoreNamed(facts)
            };
            self.put(at.0, slot, facts, object);
        }
    }

    /// The keyed facts of an index key on arrays. `None`: another receiver or key.
    ///
    /// ```text
    ///  the array gets ..                 the kinds of its places
    ///  int32 values, then other numbers  int32 and double: the array changes when the first one comes
    ///  only `a[i] = v`, from `[]`        a store is past the end: the site is generic
    ///  only `a[i] = v`, `new Array(n)`   a store finds a hole: the site is generic
    ///  (both)                            an array with no value yet is one of int32 values, so that kind too
    ///
    ///  a typed array                     the hint `object`, beside `array` for a load, and the type of its
    ///                                    elements; beside another receiver the site is generic
    /// ```
    fn keyed(h: &Heap, object: Val, key: Val, v: Val, store: bool) -> Option<KeyedFacts> {
        let object = object.used();
        let key = key.used();
        if !object.only_objs() || object.has(ANY) || !key.has(NUMBER) {
            return None;
        }
        if key.bits & (KINDS | ANY) & !NUMBER != 0 || !key.objs().is_empty() {
            return None;
        }
        let mut kinds = ElementsKindSet::EMPTY;
        let mut views = ViewSet::EMPTY;
        // T0 starts a load as one from an array, so the bit stays beside those of other objects.
        let mut hint = if store {
            KeyedHint::EMPTY
        } else {
            KeyedHint::ARRAY
        };
        for &o in object.objs() {
            match h.thing(o) {
                Thing::Array(_) => {
                    hint |= KeyedHint::ARRAY;
                    let (kind, items) = (array_kind(h, o), h.items_of(o));
                    kinds |= ElementsKindSet::of(kind);
                    let empty = store && !items.filled;
                    if items.ints || empty {
                        kinds |= ElementsKindSet::of(match kind {
                            ElementsKind::PackedDouble => ElementsKind::PackedInt32,
                            ElementsKind::HoleyDouble => ElementsKind::HoleyInt32,
                            ElementsKind::PackedElements if empty => ElementsKind::PackedInt32,
                            ElementsKind::HoleyElements if empty => ElementsKind::HoleyInt32,
                            k => k,
                        });
                    }
                    if store && !items.filled {
                        hint |= if items.holes {
                            KeyedHint::HOLE
                        } else {
                            KeyedHint::OUT_OF_BOUNDS
                        };
                    }
                }
                Thing::Typed(_, _, ty) => {
                    hint |= KeyedHint::OBJECT;
                    // A run keeps one type.
                    views = match views.is_empty() || views == ty {
                        true => ty,
                        false => ViewSet::MANY,
                    };
                }
                _ => return None,
            }
        }
        Some(KeyedFacts {
            property: PropertyFacts {
                state: IcState::Uninitialized,
                cases: Vec::new(),
                values: types(h, v),
            },
            keys: KeySet::INDEX,
            hint,
            kinds,
            views,
        })
    }

    pub fn load_keyed(&mut self, h: &Heap, f: Fun, slot: u32, object: Val, key: Val, v: Val) {
        if let Some(facts) = Self::keyed(h, object, key, v, false) {
            self.put(f, slot, SlotFacts::LoadKeyed(facts), object);
        }
    }

    pub fn store_keyed(&mut self, h: &Heap, f: Fun, slot: u32, object: Val, key: Val, v: Val) {
        if let Some(mut facts) = Self::keyed(h, object, key, v, true) {
            if facts.hint == KeyedHint::ARRAY {
                // The state that the fast case of a store to an array writes.
                facts.property.state = IcState::Monomorphic;
            }
            self.put(f, slot, SlotFacts::StoreKeyed(facts), object);
        }
    }

    /// The functions that a value can be. `None`: also others.
    fn targets(&self, h: &Heap, p: &Program<'_>, callee: Val) -> Option<TargetFacts> {
        let v = callee.without(NULLISH);
        if !v.only_objs() || v.has(ANY) {
            return None;
        }
        let mut targets = Vec::with_capacity(MAX_CASES);
        for &o in v.objs() {
            targets.push(match h.thing(o) {
                Thing::Func(f) => self.layouts.function(p, f),
                Thing::Builtin(row) => FunctionRef::Builtin(h.builtin(row).id?),
                Thing::Next(it) => FunctionRef::Builtin(match h.thing(it) {
                    Thing::Generator(_) => NEXT_GENERATOR,
                    Thing::Iterator(of, _) => match h.thing(of) {
                        Thing::None => NEXT_STRING,
                        Thing::Map(_) => NEXT_MAP,
                        Thing::Set(_) => NEXT_SET,
                        _ => NEXT_ARRAY,
                    },
                    _ => return None,
                }),
                _ => return None,
            });
        }
        targets.sort();
        targets.dedup();
        Some(TargetFacts {
            state: if targets.len() == 1 {
                IcState::Monomorphic
            } else {
                IcState::Polymorphic
            },
            targets,
        })
    }

    pub fn call(&mut self, h: &Heap, p: &Program<'_>, f: Fun, slot: u32, callee: Val, out: Val) {
        if let Some(callees) = self.targets(h, p, callee) {
            let facts = CallFacts {
                count: 1,
                callees,
                result: types(h, out),
            };
            self.put(f, slot, SlotFacts::Call(facts), callee);
        }
    }

    pub fn construct(
        &mut self,
        h: &Heap,
        p: &Program<'_>,
        f: Fun,
        slot: u32,
        callee: Val,
        out: Val,
    ) {
        self.call(h, p, f, slot, callee, out);
    }

    pub fn instance_of(&mut self, h: &Heap, p: &Program<'_>, f: Fun, slot: u32, class: Val) {
        if let Some(t) = self.targets(h, p, class) {
            self.put(f, slot, SlotFacts::InstanceOf(t), class);
        }
    }

    pub fn array_literal(&mut self, h: &Heap, f: Fun, slot: u32, o: u32) {
        let facts = LiteralFacts {
            count: 1,
            shape: None,
            elements: Some(array_kind(h, o)),
        };
        self.put(f, slot, SlotFacts::Literal(facts), Val::object(o));
    }

    pub fn object_literal(&mut self, h: &Heap, p: &Program<'_>, f: Fun, slot: u32, o: u32) {
        let names = h.literals.get(&o).map_or(0, |l| l.0.len());
        let shape: Option<Arc<_>> = self.layouts.shape(h, p, o, names);
        let facts = LiteralFacts {
            count: 1,
            shape,
            elements: None,
        };
        self.put(f, slot, SlotFacts::Literal(facts), Val::object(o));
    }
}

/// The one function that `v` is.
fn one_function(h: &Heap, p: &Program<'_>, layouts: &Layouts, v: Val) -> Option<FunctionRef> {
    match v.objs() {
        &[o] if v.only_objs() && !v.has(ANY) => match h.thing(o) {
            Thing::Func(f) => Some(layouts.function(p, f)),
            _ => None,
        },
        _ => None,
    }
}

/// The place of a method in its prototype: `constructor` is first, then the methods as the class has them.
fn place_in_proto(h: &Heap, holder: u32, n: Name) -> Option<u16> {
    let adds = h.adds.get(&holder)?;
    let i = adds.iter().position(|a| a.name == n)?;
    adds[..=i]
        .iter()
        .all(|a| a.when.sure)
        .then_some(1 + i as u16)
}

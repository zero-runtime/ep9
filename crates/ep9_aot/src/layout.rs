//! The shape of an object: its names in the order of the first stores, and its room.
//!
//! ```text
//!  class B extends A { c = 0; constructor() { super(); this.d = 1; if (x) this.e = 2; } }
//!  events of B:  Run(A)  Run(initializer of B)  Add(d)  Add(e, not sure)
//!  names:        a b     c                      d       e
//!                └────────── sure ──────────────┘       └── has a place: an object with `e` has all names before it.
//!                                                           A name after `e` has none, but for one in the same block
//! ```
//!
//! | # | Rule |
//! |---|---|
//! | L1 | The names of `new F` are the stores of `this` in the constructor, with the calls that get the same `this` in their place, [`DEEP`] calls deep |
//! | L2 | A name has a place if each line that adds a name before it runs whenever the line of the name runs: it is on the straight way of the constructor, or earlier in the same block. An object that has the name then has all names before it |
//! | L3 | The room is what `slack.rs` and `literal_site.rs` of `ep9_vm` give. The test `tests/run.rs` compares both with a run |
//! | L4 | A class with a parent that the step does not know has no layout |
//! | L7 | A field takes the kind of value that all its stores give: int32, number, or no number, as the VM has it in the shape of the live object. With another kind a store of optimized code does not fit the live field, and the function leaves at each call |
//! | L5 | A name that no constructor adds has a place if one function adds all such names, or the program fills the object once (a namespace) |
//! | L6 | The parent of a class is what `extends` names. In the old style (`B.prototype = new T()` in a helper for all classes) it is the function that the constructor calls with its own `this` |

use std::sync::Arc;

use ep9_bytecode::{Constant, Instructions, Opcode, OperandKind, Register, RuntimeId, UnitString};
use ep9_facts::{
    ElementsKind, FieldHint, FieldRep, FunctionRef, KeyRef, ObjectKind, PropAttrs, ProtoRef,
    ShapeDesc, ShapeFlags, UnitHash, ViewSet, WellKnownSymbol,
};

use crate::builtins::{
    ARRAY_FN_KEYS, BIGINT_KEYS, DATE_FN_KEYS, JSON_KEYS, MATH, NUMBER_FN_KEYS, OBJECT_FN_KEYS,
    Owner, PROMISE_FN_KEYS, REFLECT_KEYS, STRING_FN_KEYS,
};
use crate::heap::{Add, Event, Heap, Site, Thing, When};
use crate::map::Map;
use crate::program::{Fun, Name, Program, name};
use crate::value::{ANY, FRACTION, KINDS, MANY, NUMBER, Obj, Val, WIDE};

/// Rule L1.
const DEEP: usize = 6;

/// The most names of one shape: a namespace has some hundred, and a larger object is a dictionary.
const MOST_NAMES: usize = 1024;

/// The most names of an object whose lines get a shape of their own: two for each line that adds a name. So
/// the work for a class stays small.
const MOST_ADDS: usize = 64;

/// `slack::GENEROUS`, `slack::MAX_NAMES`, `slack::CHAIN_LEVELS` and `slack::CHAIN_CAP_MAX` of `ep9_vm`.
const GENEROUS: usize = 8;
const SCAN_NAMES: usize = 64;
const CHAIN_LEVELS: usize = 8;
const CHAIN_MOST: usize = 253;
/// The room of `{}`.
const EMPTY: usize = 4;

/// The names and the room of an object.
#[derive(Clone, Debug, Default)]
pub(crate) struct Layout {
    pub names: Vec<Name>,
    /// The line that adds each name, if it is known.
    pub added: Vec<Option<Site>>,
    /// By name: it has a place (rule L2).
    placed: Vec<bool>,
    /// Each object has the names before this one.
    pub sure: usize,
    pub capacity: u16,
    place: Map<Name, usize>,
    /// While the names come in: the smallest end of a block with a name in it, in the function at hand. 0:
    /// some name before may be missing at every line.
    until: u32,
}

impl Layout {
    fn new() -> Layout {
        Layout {
            until: u32::MAX,
            ..Layout::default()
        }
    }

    fn push(&mut self, n: Name, when: When, at: Option<Site>) {
        if self.place.contains_key(&n) {
            return;
        }
        if when.sure && self.sure == self.names.len() && self.until == u32::MAX {
            self.sure += 1;
        }
        self.placed.push(self.until > when.at);
        self.until = self.until.min(when.until);
        self.place.insert(n, self.names.len());
        self.names.push(n);
        self.added.push(at);
    }

    /// The place of a name (rule L2).
    pub fn find(&self, n: Name) -> Option<usize> {
        self.place.get(&n).copied().filter(|&i| self.placed[i])
    }

    /// True if all own fields of this object are accounted for (no unknown spread or unplaced tail).
    pub fn is_complete(&self) -> bool {
        self.until == u32::MAX && self.sure == self.names.len()
    }
}

/// The layouts and shapes of a program, made once each.
#[derive(Default)]
pub(crate) struct Layouts {
    known: Map<Obj, Option<Arc<Layout>>>,
    shapes: Map<(Obj, usize), Option<Arc<ShapeDesc>>>,
    hashes: Vec<UnitHash>,
}

impl Layouts {
    pub fn new(hashes: Vec<UnitHash>) -> Layouts {
        Layouts {
            hashes,
            ..Layouts::default()
        }
    }

    pub fn layout(&mut self, h: &Heap, p: &Program<'_>, o: Obj) -> Option<Arc<Layout>> {
        if let Some(l) = self.known.get(&o) {
            return l.clone();
        }
        let l = match h.thing(o) {
            Thing::Inst(f) => instance(h, p, o, f),
            Thing::Literal(_) => Some(literal(h, o)),
            _ => None,
        }
        .map(Arc::new);
        self.known.insert(o, l.clone());
        l
    }

    /// The names before a line that adds the name `i`, if it gets a shape.
    pub fn before(i: usize) -> Option<usize> {
        (i < MOST_ADDS).then_some(i)
    }

    /// The names of `o` when a line reads `n`: all names, if `n` has a place. Only the place counts for a
    /// reader, and one shape for all lines is less work.
    pub fn count(&mut self, h: &Heap, p: &Program<'_>, o: Obj, n: Name) -> usize {
        match self.layout(h, p, o) {
            Some(l) if l.find(n).is_some() => l.names.len(),
            Some(l) => l.sure,
            None => 0,
        }
    }

    /// The shape of `o` after its first `count` names.
    pub fn shape(
        &mut self,
        h: &Heap,
        p: &Program<'_>,
        o: Obj,
        count: usize,
    ) -> Option<Arc<ShapeDesc>> {
        if let Some(s) = self.shapes.get(&(o, count)) {
            return s.clone();
        }
        let s = match h.thing(o) {
            Thing::Array(_) => Some(array(array_kind(h, o))),
            Thing::Typed(_, _, ty) => Some(typed_array(ty)),
            Thing::Map(_) => Some(intrinsic_object(53, ObjectKind::Other)),
            Thing::Set(_) => Some(intrinsic_object(55, ObjectKind::Other)),
            Thing::Promise(_) => Some(intrinsic_object(40, ObjectKind::Other)),
            Thing::RegExp => Some(regexp()),
            Thing::Iterator(of, _) => iterator_shape(h, of),
            Thing::Step(..) => Some(step(p)),
            Thing::Builtin(row) => builtin_shape(h.builtin(row).members),
            _ => self
                .layout(h, p, o)
                .map(|l| self.describe(h, p, o, &l, count.min(l.names.len()))),
        }
        .map(Arc::new);
        self.shapes.insert((o, count), s.clone());
        s
    }

    fn describe(&self, h: &Heap, p: &Program<'_>, o: Obj, l: &Layout, count: usize) -> ShapeDesc {
        let proto = match h.thing(o) {
            // The prototype of a function that is no class has no name in a run either.
            Thing::Inst(f) if p.is_class(f) => ProtoRef::FunctionPrototype(self.function(p, f)),
            Thing::Inst(_) => ProtoRef::Unknown,
            _ => ProtoRef::Intrinsic(0),
        };
        let attrs = PropAttrs::WRITABLE | PropAttrs::ENUMERABLE | PropAttrs::CONFIGURABLE;
        ShapeDesc {
            proto,
            kind: ObjectKind::Ordinary,
            elements: Some(ElementsKind::PackedInt32),
            flags: ShapeFlags::EXTENSIBLE,
            capacity: l.capacity,
            keys: l.names[..count]
                .iter()
                .map(|&n| (KeyRef::String(p.texts[n as usize].clone()), attrs))
                .collect(),
            fields: l.names[..count]
                .iter()
                .map(|&n| FieldHint {
                    rep: h.own(o, n).map_or(FieldRep::Any, |c| rep(h.read(c))),
                    constant: false,
                })
                .collect(),
        }
    }

    pub fn function(&self, p: &Program<'_>, f: Fun) -> FunctionRef {
        let (_, function) = p.at(f);
        FunctionRef::Js {
            unit: self.hashes[p.part_of[f as usize] as usize],
            function,
        }
    }
}

/// The kind of a field with the values `v` (rule L7).
fn rep(v: Val) -> FieldRep {
    let other = v.has(KINDS & !NUMBER) || !v.objs().is_empty();
    match (v.has(NUMBER), other) {
        _ if v.has(ANY) => FieldRep::Any,
        (true, false) if v.has(WIDE | FRACTION) => FieldRep::Double,
        (true, false) => FieldRep::Int32,
        (false, true) => FieldRep::Heap,
        _ => FieldRep::Any,
    }
}

/// The shape of an array.
pub(crate) fn array(kind: ElementsKind) -> ShapeDesc {
    ShapeDesc {
        proto: ProtoRef::Intrinsic(2),
        kind: ObjectKind::Array,
        elements: Some(kind),
        flags: ShapeFlags::EXTENSIBLE,
        capacity: 0,
        keys: Vec::new(),
        fields: Vec::new(),
    }
}

/// The shape of a primitive string receiver (`%String.prototype%`, intrinsic #3).
pub(crate) fn string_shape() -> ShapeDesc {
    ShapeDesc {
        proto: ProtoRef::Intrinsic(3),
        kind: ObjectKind::String,
        elements: None,
        flags: ShapeFlags::EMPTY,
        capacity: 0,
        keys: Vec::new(),
        fields: Vec::new(),
    }
}

/// The shape of a typed array, with its specific view prototype intrinsic id when known.
fn typed_array(ty: ViewSet) -> ShapeDesc {
    let proto = match ty {
        ViewSet::INT8 => ProtoRef::Intrinsic(132),
        ViewSet::UINT8 => ProtoRef::Intrinsic(134),
        ViewSet::UINT8_CLAMPED => ProtoRef::Intrinsic(136),
        ViewSet::INT16 => ProtoRef::Intrinsic(138),
        ViewSet::UINT16 => ProtoRef::Intrinsic(140),
        ViewSet::INT32 => ProtoRef::Intrinsic(142),
        ViewSet::UINT32 => ProtoRef::Intrinsic(144),
        ViewSet::FLOAT16 => ProtoRef::Intrinsic(150),
        ViewSet::FLOAT32 => ProtoRef::Intrinsic(152),
        ViewSet::FLOAT64 => ProtoRef::Intrinsic(154),
        _ => ProtoRef::Unknown,
    };
    ShapeDesc {
        proto,
        kind: ObjectKind::TypedArray,
        elements: None,
        flags: ShapeFlags::EXTENSIBLE,
        capacity: 0,
        keys: Vec::new(),
        fields: Vec::new(),
    }
}

/// An extensible built-in instance with 0 in-object properties (`Map`, `Set`, `Promise`, iterators).
fn intrinsic_object(proto: u32, kind: ObjectKind) -> ShapeDesc {
    ShapeDesc {
        proto: ProtoRef::Intrinsic(proto),
        kind,
        elements: Some(ElementsKind::PackedInt32),
        flags: ShapeFlags::EXTENSIBLE,
        capacity: 0,
        keys: Vec::new(),
        fields: Vec::new(),
    }
}

/// `RegExp` instance (`%RegExp.prototype%`, intrinsic #66, 1 in-object field `lastIndex`).
fn regexp() -> ShapeDesc {
    ShapeDesc {
        proto: ProtoRef::Intrinsic(66),
        kind: ObjectKind::Other,
        elements: Some(ElementsKind::PackedInt32),
        flags: ShapeFlags::EXTENSIBLE,
        capacity: 1,
        keys: vec![(
            KeyRef::String(UnitString::new("lastIndex")),
            PropAttrs::WRITABLE,
        )],
        fields: vec![FieldHint {
            rep: FieldRep::Int32,
            constant: true,
        }],
    }
}

/// Built-in iterator shape by iterated container (`Array`, `String`, `Map`, `Set`).
fn iterator_shape(h: &Heap, of: Obj) -> Option<ShapeDesc> {
    Some(match h.thing(of) {
        Thing::Array(_) | Thing::Typed(..) | Thing::Entry(_) => {
            intrinsic_object(13, ObjectKind::Iterator)
        }
        Thing::None => intrinsic_object(32, ObjectKind::Iterator),
        Thing::Map(_) => intrinsic_object(60, ObjectKind::Other),
        Thing::Set(_) => intrinsic_object(61, ObjectKind::Other),
        _ => return None,
    })
}

fn shape_of(capacity: u16, keys: Vec<(KeyRef, PropAttrs)>) -> ShapeDesc {
    let field = FieldHint {
        rep: FieldRep::Any,
        constant: false,
    };
    ShapeDesc {
        proto: ProtoRef::Intrinsic(0),
        kind: ObjectKind::Ordinary,
        elements: Some(ElementsKind::PackedInt32),
        flags: ShapeFlags::EXTENSIBLE,
        capacity,
        fields: vec![field; keys.len()],
        keys,
    }
}

/// `{ value, done }`, which the `next` of a built-in iterator gives.
fn step(p: &Program<'_>) -> ShapeDesc {
    let attrs = PropAttrs::WRITABLE | PropAttrs::ENUMERABLE | PropAttrs::CONFIGURABLE;
    let key = |n: Name| (KeyRef::String(p.texts[n as usize].clone()), attrs);
    shape_of(2, vec![key(name::VALUE), key(name::DONE)])
}

/// `Math`.
fn math() -> ShapeDesc {
    let function = PropAttrs::WRITABLE | PropAttrs::CONFIGURABLE;
    let mut keys: Vec<(KeyRef, PropAttrs)> = MATH
        .iter()
        .map(|&n| {
            let number = n.as_bytes()[0].is_ascii_uppercase();
            let attrs = if number { PropAttrs::EMPTY } else { function };
            (KeyRef::String(UnitString::new(n)), attrs)
        })
        .collect();
    keys.push((
        KeyRef::WellKnownSymbol(WellKnownSymbol::ToStringTag),
        PropAttrs::CONFIGURABLE,
    ));
    shape_of(EMPTY as u16, keys)
}

/// Ordinary built-in namespace (`JSON`, `Reflect`).
fn namespace(names: &[&str]) -> ShapeDesc {
    let function = PropAttrs::WRITABLE | PropAttrs::CONFIGURABLE;
    let mut keys: Vec<(KeyRef, PropAttrs)> = names
        .iter()
        .map(|&n| (KeyRef::String(UnitString::new(n)), function))
        .collect();
    keys.push((
        KeyRef::WellKnownSymbol(WellKnownSymbol::ToStringTag),
        PropAttrs::CONFIGURABLE,
    ));
    shape_of(EMPTY as u16, keys)
}

/// Built-in constructor function (`BigInt`, `Array`, `String`, `Date`, `Object`, `Promise`, `Number`).
fn builtin_ctor(names: &[&str], species: bool, const_from: Option<usize>) -> ShapeDesc {
    let function = PropAttrs::WRITABLE | PropAttrs::CONFIGURABLE;
    let mut keys: Vec<(KeyRef, PropAttrs)> = names
        .iter()
        .enumerate()
        .map(|(i, &n)| {
            let attrs = match i {
                0 | 1 => PropAttrs::CONFIGURABLE,
                2 => PropAttrs::EMPTY,
                _ if const_from.is_some_and(|c| i >= c) => PropAttrs::EMPTY,
                _ => function,
            };
            (KeyRef::String(UnitString::new(n)), attrs)
        })
        .collect();
    if species {
        keys.push((
            KeyRef::WellKnownSymbol(WellKnownSymbol::Species),
            PropAttrs::CONFIGURABLE | PropAttrs::ACCESSOR,
        ));
    }
    let field = FieldHint {
        rep: FieldRep::Any,
        constant: false,
    };
    ShapeDesc {
        proto: ProtoRef::Intrinsic(1),
        kind: ObjectKind::Function,
        elements: Some(ElementsKind::PackedInt32),
        flags: ShapeFlags::EXTENSIBLE,
        capacity: 2,
        fields: vec![field; keys.len()],
        keys,
    }
}

fn builtin_shape(members: Option<Owner>) -> Option<ShapeDesc> {
    Some(match members? {
        Owner::Math => math(),
        Owner::Json => namespace(JSON_KEYS),
        Owner::Reflect => namespace(REFLECT_KEYS),
        Owner::BigIntFn => builtin_ctor(BIGINT_KEYS, false, None),
        Owner::ArrayFn => builtin_ctor(ARRAY_FN_KEYS, true, None),
        Owner::StringFn => builtin_ctor(STRING_FN_KEYS, false, None),
        Owner::DateFn => builtin_ctor(DATE_FN_KEYS, false, None),
        Owner::NumberFn => builtin_ctor(NUMBER_FN_KEYS, false, Some(9)),
        Owner::Object => builtin_ctor(OBJECT_FN_KEYS, false, None),
        Owner::PromiseFn => builtin_ctor(PROMISE_FN_KEYS, true, None),
        _ => return None,
    })
}

/// The key list and first valid own-field index for a built-in namespace or constructor.
fn builtin_keys(members: Owner) -> Option<(&'static [&'static str], usize)> {
    Some(match members {
        Owner::Math => (MATH, 0),
        Owner::Json => (JSON_KEYS, 0),
        Owner::Reflect => (REFLECT_KEYS, 0),
        Owner::BigIntFn => (BIGINT_KEYS, 3),
        Owner::ArrayFn => (ARRAY_FN_KEYS, 3),
        Owner::StringFn => (STRING_FN_KEYS, 3),
        Owner::DateFn => (DATE_FN_KEYS, 3),
        Owner::NumberFn => (NUMBER_FN_KEYS, 3),
        Owner::Object => (OBJECT_FN_KEYS, 3),
        Owner::PromiseFn => (PROMISE_FN_KEYS, 3),
        _ => return None,
    })
}

/// The place of the field `n` in the fixed shapes of [`step`] and built-in namespaces/constructors.
pub(crate) fn fixed_place(h: &Heap, p: &Program<'_>, o: Obj, n: Name) -> Option<u16> {
    match (h.thing(o), n) {
        (Thing::Step(..), name::VALUE) => Some(0),
        (Thing::Step(..), name::DONE) => Some(1),
        (Thing::Builtin(row), _) => {
            if h.is_builtin_mutated(o) || h.adds.contains_key(&o) || h.own(o, n).is_some() {
                return None;
            }
            let (keys, min_index) = builtin_keys(h.builtin(row).members?)?;
            let text = p.texts[n as usize];
            let i = keys.iter().position(|m| UnitString::new(m) == *text)?;
            (i >= min_index).then_some(i as u16)
        }
        _ => None,
    }
}

/// The kind of the elements, from what the program stores there.
pub(crate) fn array_kind(h: &Heap, o: Obj) -> ElementsKind {
    use crate::value::{FULL, INT, NUMBER};
    let holes = h.items_of(o).holes;
    let v = h
        .own(o, name::ELEMENT)
        .map(|c| h.read(c))
        .unwrap_or_default();
    let kinds = v.bits & (KINDS | ANY);
    let pick = |packed, holey| if holes { holey } else { packed };
    if !v.objs().is_empty() || kinds & !NUMBER != 0 {
        pick(ElementsKind::PackedElements, ElementsKind::HoleyElements)
    } else if kinds & !(INT | FULL) != 0 {
        pick(ElementsKind::PackedDouble, ElementsKind::HoleyDouble)
    } else {
        pick(ElementsKind::PackedInt32, ElementsKind::HoleyInt32)
    }
}

/// A name of a boilerplate.
const FIRST: When = When {
    sure: true,
    at: 0,
    until: u32::MAX,
};

fn literal(h: &Heap, o: Obj) -> Layout {
    let mut l = Layout::new();
    if let Some((names, all)) = h.literals.get(&o) {
        for &n in names {
            l.push(n, FIRST, None);
        }
        if !*all {
            l.until = 0;
        }
        l.capacity = l.names.len().min(255) as u16;
    } else {
        l.capacity = EMPTY as u16;
    }
    let Thing::Literal((home, _)) = h.thing(o) else {
        return l;
    };
    // The stores in the order of the function that makes the object: a store of a function that it calls has
    // the place of the call.
    let mut adds: Vec<(u32, &Add)> = Vec::new();
    for a in h.adds.get(&o).into_iter().flatten().take(MOST_NAMES) {
        adds.push((line_in(h, home, a.at), a));
    }
    adds.sort_by_key(|a| a.0);
    let (mut from, mut outer) = (home, l.until);
    let mut whole = true;
    for (at, a) in adds {
        if a.at.0 != from {
            if from != home {
                // The function before this one is over.
                l.until = if whole { outer } else { 0 };
            }
            if a.at.0 != home {
                outer = l.until;
                l.until = if outer > at { u32::MAX } else { 0 };
            }
            (from, whole) = (a.at.0, true);
        }
        if !l.place.contains_key(&a.name) {
            l.push(a.name, a.when, Some(a.at));
            whole &= a.when.sure;
        }
    }
    l
}

/// The line of `home` that leads to the line `at`: the end for one that `home` does not call.
fn line_in(h: &Heap, home: Fun, mut at: Site) -> u32 {
    for _ in 0..DEEP {
        if at.0 == home {
            return at.1;
        }
        match h.info(at.0).called {
            Some(by) => at = by,
            None => break,
        }
    }
    u32::MAX - 1
}

/// Rule L5.
fn late<'a>(l: &mut Layout, adds: impl Iterator<Item = &'a Add>) {
    let mut from = None;
    let mut sure = l.until == u32::MAX;
    for a in adds.take(MOST_NAMES) {
        if l.names.len() >= MOST_NAMES {
            break;
        }
        if l.place.contains_key(&a.name) {
            continue;
        }
        if from != Some(a.at.0) {
            // The lines of another function.
            l.until = if sure { u32::MAX } else { 0 };
            from = Some(a.at.0);
        }
        l.push(a.name, a.when, Some(a.at));
        sure &= a.when.sure;
        // Not each object has a late name.
        l.sure = l.sure.min(l.names.len() - 1);
    }
}

/// Rule L1.
fn instance(h: &Heap, p: &Program<'_>, o: Obj, f: Fun) -> Option<Layout> {
    let mut l = Layout::new();
    if !expand(h, p, f, &mut l, &mut Vec::new(), &mut Map::default())? {
        l.until = 0;
    }
    late(&mut l, h.adds.get(&o).into_iter().flatten());
    l.capacity = capacity(h, p, f)?.min(255) as u16;
    Some(l)
}

/// Adds the names of `f`. True: an object has all of them when `f` ends. `None`: an object of a class
/// whose parent is not known (rule L4).
///
/// `done`: the least depth at which a function was here before. Its names are in the layout then, so it adds
/// nothing at this depth or below it. Else a constructor with some calls, each with some calls, .. would take
/// a time that grows with the power [`DEEP`].
fn expand(
    h: &Heap,
    p: &Program<'_>,
    f: Fun,
    l: &mut Layout,
    stack: &mut Vec<Fun>,
    done: &mut Map<Fun, usize>,
) -> Option<bool> {
    if stack.contains(&f) || stack.len() == DEEP {
        return Some(true);
    }
    if done.get(&f).is_some_and(|&d| d <= stack.len()) {
        return Some(true);
    }
    done.insert(f, stack.len());
    stack.push(f);
    let mut all = true;
    let mut above = !p.is_derived(f);
    for e in &h.info(f).events {
        if l.names.len() >= MOST_NAMES {
            break;
        }
        match *e {
            Event::Add { name, when } => {
                let count = l.names.len();
                l.push(name, when, Some((f, when.at)));
                all &= when.sure || l.names.len() == count;
            }
            Event::Lost => {
                l.until = 0;
                all = false;
            }
            Event::Run { f: g, when, .. } => {
                // The parent of a derived class is the first call that is no initializer.
                above |= h.info(f).fields != Some(g);
                let (count, sure, until) = (l.names.len(), l.sure, l.until);
                l.until = if until > when.at { u32::MAX } else { 0 };
                let whole = expand(h, p, g, l, stack, done)?;
                l.until = until;
                if l.names.len() > count {
                    l.until = if whole { until.min(when.until) } else { 0 };
                    all &= whole && when.sure;
                    if !when.sure {
                        l.sure = sure;
                    }
                }
            }
        }
    }
    stack.pop();
    above.then_some(all)
}

// ---- the room (rule L3) ---------------------------------------------------------------------------

/// The names of the stores on `this` in a function, and true if `this` leaves it.
#[derive(Default)]
struct Scan {
    names: Vec<Name>,
    keyed: usize,
    escaped: bool,
    /// The registers that hold `this`: locals from bit 0, parameters from bit 64.
    held: u128,
}

impl Scan {
    fn bit(r: Register) -> u128 {
        match (r.local_index(), r.parameter_index()) {
            (Some(i), _) if i < 64 => 1 << i,
            (_, Some(i)) if i < 64 => 1 << (64 + i),
            _ => 0,
        }
    }

    fn holds(&self, r: Register) -> bool {
        r.is_receiver() || self.held & Scan::bit(r) != 0
    }

    fn set(&mut self, r: Register, on: bool) {
        let bit = Scan::bit(r);
        if r.is_receiver() || on && bit == 0 {
            self.escaped = true;
        } else if on {
            self.held |= bit;
        } else {
            self.held &= !bit;
        }
    }
}

/// `slack::instance_capacity`.
fn capacity(h: &Heap, p: &Program<'_>, f: Fun) -> Option<usize> {
    if p.is_derived(f) {
        return Some(GENEROUS);
    }
    let proto = h.known(Thing::Inst(f)).and_then(|o| h.super_of(o));
    let extra = |names: &[Name]| proto_fields(h, proto, names).min(GENEROUS);
    if p.is_class(f)
        && let Some(init) = h.info(f).fields
    {
        let mut names = Vec::new();
        let (mut keyed, mut escaped) = (0, false);
        for g in [init, f] {
            let s = scan(p, g, true)?;
            escaped |= s.escaped;
            keyed += s.keyed;
            for n in s.names {
                if !names.contains(&n) {
                    names.push(n);
                }
            }
        }
        let n = names.len() + keyed + extra(&names);
        if n > 0 {
            let n = if escaped { n + 1 } else { n };
            return Some(if !escaped || n > GENEROUS {
                n.min(CHAIN_MOST)
            } else {
                GENEROUS
            });
        }
    }
    let Some(own) = scan(p, f, false) else {
        return Some(GENEROUS);
    };
    if own.escaped {
        // `slack::chain_names`: the constructors up the chain.
        let mut names = own.names;
        for c in chain(h, f, proto) {
            if p.is_derived(c) {
                break;
            }
            if c == f {
                continue;
            }
            for n in scan(p, c, false).map(|s| s.names).unwrap_or_default() {
                if !names.contains(&n) {
                    names.push(n);
                }
            }
        }
        let n = names.len() + extra(&names) + 1;
        return Some(if n > GENEROUS {
            n.min(CHAIN_MOST)
        } else {
            GENEROUS
        });
    }
    if own.names.is_empty() {
        return Some(GENEROUS);
    }
    Some(own.names.len() + extra(&own.names))
}

/// The constructors up the chain of prototypes. Where one function sets the prototypes of many classes
/// (`extend(B, A)`), so that the step can not tell them apart, the parent is what the constructor calls with
/// its own `this`.
fn chain(h: &Heap, f: Fun, proto: Option<Obj>) -> Vec<Fun> {
    let mut out = Vec::new();
    let mut at = proto;
    while let Some(o) = at
        && out.len() < CHAIN_LEVELS
        && let Some(c) = h.constructor_of(o)
    {
        out.push(c);
        at = h.super_of(o);
    }
    let mut c = out.last().copied().unwrap_or(f);
    if h.loose(name::PROTOTYPE).is_none() {
        return out;
    }
    while out.len() < CHAIN_LEVELS {
        let parent = h.info(c).events.iter().find_map(|e| match *e {
            Event::Run { f, parent, .. } if parent => Some(f),
            _ => None,
        });
        let Some(p) = parent else { break };
        out.push(p);
        c = p;
    }
    out
}

/// The data properties of the prototype that are no functions and no names of `names`.
fn proto_fields(h: &Heap, proto: Option<Obj>, names: &[Name]) -> usize {
    let Some(o) = proto else { return 0 };
    let field = |n: Name| {
        let v = h.own(o, n).map(|c| h.read(c)).unwrap_or_default();
        let is = |&o: &Obj| matches!(h.thing(o), Thing::Func(_));
        !v.objs().iter().any(is) && !v.has(ANY | MANY)
    };
    let mut of = h.names_of(o);
    of.truncate(MOST_NAMES);
    let new = |n: &Name| *n != name::CONSTRUCTOR && !names.contains(n) && !h.own_accessor(o, *n);
    of.into_iter().filter(|n| new(n) && field(*n)).count()
}

/// `slack::scan_stores`. `None`: more than [`SCAN_NAMES`] names.
fn scan(p: &Program<'_>, f: Fun, fields: bool) -> Option<Scan> {
    let (part, _) = p.at(f);
    let func = p.function(f);
    let mut out = Scan::default();
    let mut acc = false;
    for insn in Instructions::new(&func.bytecode).map_while(Result::ok) {
        let op = insn.opcode;
        match op {
            Opcode::Ldar => {
                acc = out.holds(insn.register(0));
                continue;
            }
            Opcode::Star => {
                out.set(insn.register(0), acc);
                continue;
            }
            Opcode::Mov => {
                let on = out.holds(insn.register(0));
                out.set(insn.register(1), on);
                continue;
            }
            Opcode::Return => continue,
            Opcode::SetNamedProperty | Opcode::DefineNamedOwnProperty => {
                out.escaped |= acc;
                if out.holds(insn.register(0))
                    && let Constant::String(s) = &func.constants[insn.unsigned(1) as usize]
                {
                    let n = part.names[s.index()];
                    if !out.names.contains(&n) {
                        if out.names.len() == SCAN_NAMES {
                            return None;
                        }
                        out.names.push(n);
                    }
                }
                continue;
            }
            Opcode::GetNamedProperty => {
                acc = false;
                continue;
            }
            Opcode::CallRuntime
                if fields && insn.operand(0) == RuntimeId::RunClassFieldsInitializer as i64 =>
            {
                acc = false;
                continue;
            }
            Opcode::DefineKeyedOwnProperty | Opcode::SetKeyedProperty
                if fields && out.holds(insn.register(0)) && !out.holds(insn.register(1)) =>
            {
                out.escaped |= acc;
                if op == Opcode::DefineKeyedOwnProperty {
                    out.keyed += 1;
                }
                continue;
            }
            Opcode::GetKeyedProperty if fields && !acc && out.holds(insn.register(0)) => continue,
            Opcode::GetNamedPropertyStar => {
                acc = false;
                out.set(insn.register(3), false);
                continue;
            }
            _ => {}
        }
        out.escaped |= acc && op.info().acc.reads();
        let mut i = 0;
        while i < insn.operand_count() {
            let k = insn.operand_kind(i);
            let (count, reads) = match k {
                OperandKind::Reg | OperandKind::RegInOut => (1, true),
                OperandKind::RegOut => (1, false),
                OperandKind::RegList => (insn.unsigned(i + 1), true),
                OperandKind::RegOutList => (insn.unsigned(i + 1), false),
                OperandKind::RegPair => (2, true),
                OperandKind::RegOutPair => (2, false),
                OperandKind::RegOutTriple => (3, false),
                OperandKind::Runtime => {
                    out.escaped |= insn.operand(i) == RuntimeId::ResolvePossiblyDirectEval as i64;
                    (0, true)
                }
                _ => (0, true),
            };
            for j in 0..count as i32 {
                let r = Register::from_operand(insn.register(i).to_operand() + j);
                if reads {
                    out.escaped |= out.holds(r);
                } else {
                    out.set(r, false);
                }
            }
            i += if matches!(k, OperandKind::RegList | OperandKind::RegOutList) {
                2
            } else {
                1
            };
        }
        if op.info().acc.writes() {
            acc = false;
        }
    }
    Some(out)
}

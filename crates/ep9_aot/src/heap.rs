//! The objects of the program and the cells with their values.
//!
//! ```text
//!  Obj  ──> Thing        what the object is: one number for all objects that one line makes
//!  (Obj, Name) ──> Cell  a field; ELEMENT and KEY are the elements of an array and the keys of a map
//!  Cell ──> Val          the join of everything that some line stores there
//! ```
//!
//! | # | Rule |
//! |---|---|
//! | O1 | One [`Thing`] stands for all objects of one line of the program (`new F`, `{..}`, `[..]`) |
//! | O2 | A cell only grows ([`crate::value`] V1). [`Heap::changed`] tells if a round changed something |
//! | O3 | A store to an object that the step does not know goes to the name ([`Named::loose`]). A read of that name sees it, but not where the name is a built-in function |
//! | O4 | A read from an object that the step does not know gives what the program stores under that name, with the mark [`NAMED`] |
//! | O5 | A store on a built-in object (`Math.sqrt = f`) is a field of it, which a read finds first. A store on the prototype of one (`String.prototype.trim = f`) takes the row of [`crate::builtins`] away for all strings. A store that may not run changes nothing where there is a row: it is for an engine without the function |
//! | O6 | A read of a name that the program stores somewhere, but with no value so far, gives no value: the line that stores it comes in a later round. When nothing changes any more, [`Heap::settled`] is set, and such a read gives [`ANY`] |
//! | O7 | A read of a name on an object that the step does not know ([`Heap::holders`]): the object is one of those that have a field of that name, if they are at most as many as a value names. Not for a name that an object of the engine has as well: `length` and `get` of a built-in object, `value` of a step of an iterator, `writable` of a descriptor ([`OF_ENGINE`]) |

use ep9_bytecode::{Constant, Instructions, Opcode, ScopeKind, VariableMode};
use ep9_facts::{FieldPlace, ViewSet};

use crate::builtins::{BUILTINS, Builtin, GLOBAL_PLACES, NUMBERS, Owner};
use crate::map::Map;
use crate::program::{Fun, Name, Program, name};
use crate::value::{
    ANY, BIGINT, BOOLEAN, CONSTANT, CUT, FRACTION, FULL, GROWS, HOT, INT, LOOP, MANY, NAMED, NEG,
    NUMBER, OBJECT, Obj, SELF, STRING, SUM, VARIES, Val, WIDE,
};

/// A monotone upper bound on a non-negative integer value.
/// `0`: unseen (`NONE`); `1..=u32::MAX-1`: at most `v - 1`; `u32::MAX`: unbounded (`ANY`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Bound(u32);

/// Largest safe upper bound for bounded loop sums (`i32::MAX / 4`, leaving wide headroom).
pub(crate) const BOUND_SAFE: u32 = (i32::MAX / 4) as u32;

impl Bound {
    pub const NONE: Bound = Bound(0);
    pub const ANY: Bound = Bound(u32::MAX);

    pub const fn of(n: u32) -> Bound {
        if n >= u32::MAX - 1 {
            Bound::ANY
        } else {
            Bound(n + 1)
        }
    }

    pub const fn get(self) -> Option<u32> {
        if self.0 == 0 || self.0 == u32::MAX {
            None
        } else {
            Some(self.0 - 1)
        }
    }

    pub const fn join(self, other: Bound) -> Bound {
        if self.0 >= other.0 { self } else { other }
    }

    pub const fn add(self, other: Bound) -> Bound {
        match (self.get(), other.get()) {
            (Some(a), Some(b)) => match a.checked_add(b) {
                Some(s) if s < u32::MAX - 1 => Bound::of(s),
                _ => Bound::ANY,
            },
            _ if self.0 == 0 || other.0 == 0 => Bound::NONE,
            _ => Bound::ANY,
        }
    }

    pub const fn mul(self, other: Bound) -> Bound {
        match (self.get(), other.get()) {
            (Some(a), Some(b)) => match a.checked_mul(b) {
                Some(p) if p < u32::MAX - 1 => Bound::of(p),
                _ => Bound::ANY,
            },
            _ if self.0 == 0 || other.0 == 0 => Bound::NONE,
            _ => Bound::ANY,
        }
    }
}

/// Number of distinct rounds a heap bound may strictly grow before widening to [`Bound::ANY`].
const BOUND_WIDEN: u8 = 3;

/// A monotone [`Bound`] with cross-round widening so cyclic heap counters converge quickly.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct BoundTrack {
    bound: Bound,
    round: u16,
    bumps: u8,
}

impl BoundTrack {
    fn join(&mut self, other: Bound, round: u16) -> bool {
        let mut next = self.bound.join(other);
        if next == self.bound {
            return false;
        }
        if self.bound != Bound::NONE && next != Bound::ANY && self.round != round {
            if self.bumps >= BOUND_WIDEN {
                next = Bound::ANY;
            } else {
                self.bumps += 1;
            }
        }
        self.round = round;
        self.bound = next;
        true
    }
}

/// The index of a value.
pub(crate) type Cell = u32;

/// A line that makes objects: a function and an offset in its bytecode.
pub(crate) type Site = (Fun, u32);

/// How an iterator goes over its object.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Over {
    Keys,
    Values,
    Entries,
}

/// What an object is (rule O1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Thing {
    None,
    /// A function of the program.
    Func(Fun),
    /// Its `prototype` object.
    Proto(Fun),
    /// `new F`.
    Inst(Fun),
    /// An object literal.
    Literal(Site),
    /// An array that the line makes. True: it starts with holes or grows past its length.
    Array(Site),
    /// `Map`, `WeakMap`.
    Map(Site),
    /// `Set`, `WeakSet`.
    Set(Site),
    /// A typed array: allocation `Site` when numeric-length `Uint32Array(n)` (tracked `ELEMENT` cell),
    /// default element kinds, and view type.
    Typed(Option<Site>, u32, ViewSet),
    Promise(Site),
    /// The generator object of a function.
    Generator(Fun),
    /// An iterator over an object.
    Iterator(Obj, Over),
    /// The `next` of an iterator.
    Next(Obj),
    /// What `next` gives: the iterator, and the number of the step in a pattern (255: any).
    Step(Obj, u8),
    /// The pair `[key, value]` of a map or an array.
    Entry(Obj),
    /// A row of `builtins.rs`.
    Builtin(u16),
    /// The `prototype` of one (`Array.prototype`).
    Native(u16),
    /// The function that gives a promise its value.
    Resolve(Obj),
    /// The private name `#x` of a part of the program.
    Private(u32, Name),
    /// The namespace of a module.
    Namespace(u32),
    /// A context: a part of the program and a scope.
    Context(u32, u32),
    /// A regular expression.
    RegExp,
    /// `globalThis`.
    Global,
}

/// The first store of a field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Add {
    pub name: Name,
    pub when: When,
    /// The line.
    pub at: Site,
}

/// How a line runs beside the other lines of its function (rule L2 of `layout.rs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct When {
    /// It runs each time that the function runs.
    pub sure: bool,
    pub at: u32,
    /// The end of the smallest block around it: a line before this offset runs only after this one did.
    pub until: u32,
}

/// The most functions of one name that a call of an unknown object goes to.
const OWNERS: usize = 256;

/// The most classes below one that a line looks at.
const BELOW: usize = 64;

/// The built-in prototypes whose names say nothing of an object (rule O7).
const SHARED: [Owner; 11] = [
    Owner::Object,
    Owner::ObjectProto,
    Owner::Function,
    Owner::Str,
    Owner::Num,
    Owner::Arr,
    Owner::Typed,
    Owner::Map,
    Owner::Set,
    Owner::Promise,
    Owner::RegExp,
];

/// The fields of the plain objects that the engine itself makes: a step of an iterator, a property descriptor.
const OF_ENGINE: [&str; 7] = [
    "value",
    "done",
    "writable",
    "enumerable",
    "configurable",
    "get",
    "set",
];

/// How an array gets its elements.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Items {
    /// It starts with holes (`new Array(n)`, a literal with values that are no constants).
    pub holes: bool,
    /// Something else than `a[i] = v` gives it elements: a literal, `push`, `fill`, `map`.
    pub filled: bool,
    /// Some line gives it an int32, so it starts as an array of int32 values.
    pub ints: bool,
    /// It is created empty (`[]`, `new Array()`, `new Array(n)`), so it is born as an int32 array
    /// before its first non-int32 element transitions it.
    pub empty: bool,
}

/// What the program does with one name on objects that the step does not know.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Named {
    /// Rule O4.
    pub all: Val,
    /// Rule O3.
    pub loose: Val,
    /// Some line of the program stores the name (rule O6).
    pub stored: bool,
    /// The objects with a field of that name (rule O7).
    pub holders: Val,
    /// [`OF_ENGINE`].
    pub of_engine: bool,
}

/// A property that is a pair of functions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Accessor {
    pub getter: Option<Fun>,
    pub setter: Option<Fun>,
}

/// Where a read finds a name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Found {
    Own(Cell),
    /// In the object `holder`, `depth` prototypes up.
    Proto {
        depth: u8,
        holder: Obj,
        cell: Cell,
    },
    Accessor(u8, Accessor),
    /// A built-in member: `depth` prototypes up (`0` = own member), row in [`BUILTINS`].
    Builtin(u8, u16),
    Unknown,
}

/// What the step knows of one function.
#[derive(Clone, Debug, Default)]
pub(crate) struct Info {
    /// The cells: `this`, `new.target`, the return value, `yield`, what `next` gives, then the parameters.
    pub base: Cell,
    pub params: u32,
    /// Some line of the program can reach it.
    pub reached: bool,
    /// The first line that calls it.
    pub called: Option<Site>,
    /// Code outside of the program can call it.
    pub escaped: bool,
    /// `new` makes objects of it: it is a `new.target`, not only the parent of one.
    pub made: bool,
    /// The classes with this one as their parent.
    pub below: Vec<Fun>,
    /// The function gives its first parameter plus something back: a callback of `reduce`.
    pub sums: bool,
    pub heritage: Val,
    pub has_heritage: bool,
    /// The initializer of the fields.
    pub fields: Option<Fun>,
    /// The object of `super`.
    pub home: Obj,
    /// What the function does with `this`, in order.
    pub events: Vec<Event>,
}

/// One step of a constructor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Event {
    /// `this.name = ..`.
    Add { name: Name, when: When },
    /// A call that gets the same `this`: the initializer, `super(..)`, `Base.call(this)`, `this.init()`.
    /// `parent`: by `f.call(this)`.
    Run { f: Fun, when: When, parent: bool },
    /// The same, but the call goes to more than one function.
    Lost,
}

/// The cells of a function before its parameters.
pub(crate) const THIS: u32 = 0;
pub(crate) const TARGET: u32 = 1;
pub(crate) const RETURN: u32 = 2;
pub(crate) const YIELD: u32 = 3;
pub(crate) const SENT: u32 = 4;
const PARAMS: u32 = 5;

/// More objects than a value names keep the name that they were read with, so that a call finds the
/// functions of that name ([`Heap::owners`]).
fn by_name(mut v: Val, n: Name) -> Val {
    if v.has(MANY) {
        v.from = CONSTANT | n;
    }
    v
}

/// `v` as a cell keeps it: with no mark of the line that it comes from.
fn stored(mut v: Val) -> Val {
    v.from = 0;
    v.without(LOOP | GROWS | SUM | HOT | CUT | SELF)
}

/// See the module docs.
pub(crate) struct Heap {
    pub things: Vec<Thing>,
    index: Map<Thing, Obj>,
    cells: Vec<Val>,
    /// Upper bound on non-negative integer values stored in each cell (widens across rounds).
    cell_bounds: Vec<BoundTrack>,
    /// Initial (non-self-update) upper bound on each cell, for bounded loop accumulations.
    init_bounds: Vec<BoundTrack>,
    /// Bounded self-update contributions per cell: `cell -> [(site, max_delta_total)]`.
    self_adds: Map<Cell, Vec<(Site, u32)>>,
    /// Upper bound on the length of an array / typed array object (widens across rounds).
    len_bounds: Map<Obj, BoundTrack>,
    fields: Map<(Obj, Name), Cell>,
    /// By object, in the order of the walk.
    pub adds: Map<Obj, Vec<Add>>,
    accessors: Map<(Obj, Name), Accessor>,
    named: Vec<Named>,
    globals: Map<Name, Cell>,
    /// Rule B4 of `builtins.rs`: initial-realm `globalThis` property places.
    global_places: Map<Name, FieldPlace>,
    /// True if a `delete` on `globalThis` may have shifted/dictionarized core built-in slots.
    global_mutated: bool,
    /// Single-script lexical global slots (`Root::Lexical`, `capacity = 8`).
    lexical_globals: Map<Name, FieldPlace>,
    rows: Map<(Owner, Name), u16>,
    /// The rows (or shadowed prototype properties) that the program unconditionally replaces (rule O5).
    gone: Map<(Owner, Name), ()>,
    /// Prototype properties conditionally assigned (suppress static `FieldPlace` while joining both
    /// inherited and assigned values).
    maybe_gone: Map<(Owner, Name), ()>,
    /// Built-in prototypes whose shape was mutated by `delete` (suppresses static `FieldPlace` hints
    /// without hiding modeled writes of methods that may still run).
    mutated_protos: Map<Owner, ()>,
    /// Built-in getters (`Map.size`, `Set.size`) that a `delete` may have removed.
    deleted_getters: Map<(Owner, Name), ()>,
    /// Built-in namespace/constructor objects mutated by `delete` (suppresses `fixed_place`).
    mutated_builtins: Map<Obj, ()>,
    numbers: Map<(Owner, Name), u32>,
    pub functions: Vec<Info>,
    items: Map<Obj, Items>,
    /// By name, the functions that the program stores there, at most [`OWNERS`].
    owners: Map<Name, Vec<Fun>>,
    /// The boilerplate of an object literal: its names, and true if a name follows that is not known.
    pub literals: Map<Obj, (Vec<Name>, bool)>,
    /// Monotonic round counter used for cross-round bound widening.
    pub round: u16,
    pub changed: bool,
    /// The rounds are over: nothing changes any more, and the lines only read.
    pub frozen: bool,
    /// Rule O6.
    pub settled: bool,
    /// The functions that this round reached first.
    pub fresh: Vec<Fun>,
    /// Rule A4 of `lib.rs`: by cell, true if the code that some line reaches gave it a value. The rest of the
    /// code only reads it.
    kept: Vec<bool>,
}

impl Heap {
    pub fn new() -> Heap {
        Heap {
            things: vec![Thing::None],
            index: Map::default(),
            cells: vec![Val::NONE],
            cell_bounds: vec![BoundTrack::default()],
            init_bounds: vec![BoundTrack::default()],
            self_adds: Map::default(),
            len_bounds: Map::default(),
            fields: Map::default(),
            adds: Map::default(),
            accessors: Map::default(),
            named: Vec::new(),
            globals: Map::default(),
            global_places: Map::default(),
            global_mutated: false,
            lexical_globals: Map::default(),
            rows: Map::default(),
            gone: Map::default(),
            maybe_gone: Map::default(),
            mutated_protos: Map::default(),
            deleted_getters: Map::default(),
            mutated_builtins: Map::default(),
            numbers: Map::default(),
            functions: Vec::new(),
            items: Map::default(),
            owners: Map::default(),
            literals: Map::default(),
            round: 0,
            changed: false,
            frozen: false,
            settled: false,
            fresh: Vec::new(),
            kept: Vec::new(),
        }
    }

    /// `n` new cells; the first one.
    pub fn cells(&mut self, n: u32) -> Cell {
        let first = self.cells.len() as Cell;
        self.cells.resize(self.cells.len() + n as usize, Val::NONE);
        self.cell_bounds
            .resize(self.cell_bounds.len() + n as usize, BoundTrack::default());
        self.init_bounds
            .resize(self.init_bounds.len() + n as usize, BoundTrack::default());
        first
    }

    /// The tables for `p`.
    pub fn start(&mut self, p: &Program<'_>) {
        self.named = vec![Named::default(); p.texts.len()];
        let mut by_text: Map<&ep9_bytecode::UnitString, Name> = Map::default();
        for (i, &t) in p.texts.iter().enumerate() {
            by_text.insert(t, i as Name);
        }
        for (i, b) in BUILTINS.iter().enumerate() {
            let text = ep9_bytecode::UnitString::new(b.name);
            if let Some(&n) = by_text.get(&text) {
                self.rows.insert((b.owner, n), i as u16);
            }
        }
        for text in OF_ENGINE {
            if let Some(&n) = by_text.get(&ep9_bytecode::UnitString::new(text)) {
                self.named[n as usize].of_engine = true;
            }
        }
        for &(owner, text, kind) in NUMBERS {
            if let Some(&n) = by_text.get(&ep9_bytecode::UnitString::new(text)) {
                self.numbers.insert((owner, n), kind);
            }
        }
        for &(text, place) in GLOBAL_PLACES {
            if let Some(&n) = by_text.get(&ep9_bytecode::UnitString::new(text)) {
                self.global_places.insert(n, place);
            }
        }
        if p.parts.len() == 1
            && !p.dynamic()
            && let Some(scope) = p.parts[0]
                .unit
                .scopes
                .iter()
                .find(|s| s.kind == ScopeKind::Script)
        {
            let mut idx = 0u16;
            for slot in scope.slots.iter() {
                if matches!(
                    slot.mode,
                    VariableMode::Let | VariableMode::Const | VariableMode::Class
                ) {
                    if idx >= u16::MAX - 2 {
                        break;
                    }
                    let place = if idx < 8 {
                        FieldPlace::Inside(3 + idx)
                    } else {
                        FieldPlace::Outside(2 + (idx - 8))
                    };
                    let n = p.parts[0].names[slot.name.index()];
                    self.lexical_globals.insert(n, place);
                    idx += 1;
                }
            }
        }
        for part in &p.parts {
            for s in part
                .unit
                .scopes
                .iter()
                .filter(|s| s.kind == ScopeKind::Script)
            {
                for slot in s.slots.iter() {
                    self.global(part.names[slot.name.index()]);
                }
            }
        }
        for f in 0..p.functions() {
            self.names_stored(p, f);
            let params = p.function(f).parameter_count;
            let base = self.cells(PARAMS + params);
            self.functions.push(Info {
                base,
                params,
                ..Info::default()
            });
        }
    }

    /// Marks the names that the lines of `f` store (rule O6).
    fn names_stored(&mut self, p: &Program<'_>, f: Fun) {
        let (part, _) = p.at(f);
        let code = p.function(f);
        let name = |i: u32| match &code.constants[i as usize] {
            Constant::String(s) => Some(part.names[s.index()]),
            _ => None,
        };
        for insn in Instructions::new(&code.bytecode).map_while(Result::ok) {
            match insn.opcode {
                Opcode::SetNamedProperty | Opcode::DefineNamedOwnProperty => {
                    if let Some(n) = name(insn.unsigned(1)) {
                        self.named[n as usize].stored = true;
                    }
                }
                // The name of a method, or any other text: too many names only make a round longer.
                Opcode::LdaConstant => {
                    if let Some(n) = name(insn.unsigned(0)) {
                        self.named[n as usize].stored = true;
                    }
                }
                Opcode::StaGlobal => {
                    if let Some(n) = name(insn.unsigned(0)) {
                        self.global(n);
                    }
                }
                Opcode::CreateObjectLiteral => {
                    if let Constant::ObjectBoilerplate(items) =
                        &code.constants[insn.unsigned(0) as usize]
                    {
                        for n in items.iter().filter_map(|(k, _)| name(k.0)) {
                            self.named[n as usize].stored = true;
                        }
                    }
                }
                _ => {}
            }
        }
    }

    pub fn obj(&mut self, t: Thing) -> Obj {
        let next = self.things.len() as Obj;
        let o = *self.index.entry(t).or_insert(next);
        if o == next {
            self.things.push(t);
        }
        o
    }

    /// The object of `t`, if some line made it.
    pub fn known(&self, t: Thing) -> Option<Obj> {
        self.index.get(&t).copied()
    }

    pub fn val(&mut self, t: Thing) -> Val {
        Val::object(self.obj(t))
    }

    pub fn thing(&self, o: Obj) -> Thing {
        self.things[o as usize]
    }

    /// The value of a cell. A number of it is one that other lines change.
    pub fn read(&self, c: Cell) -> Val {
        let mut v = self.cells[c as usize];
        if v.has(NUMBER) {
            v.bits |= VARIES;
            v.from = c;
        }
        v
    }

    /// Joins `v` into a cell (rules O2 and V6).
    pub fn write(&mut self, c: Cell, v: Val) {
        self.write_bounded(c, v, Bound::ANY);
    }

    /// Joins `v` and its non-negative upper bound `b` into a cell.
    pub fn write_bounded(&mut self, c: Cell, v: Val, b: Bound) {
        if self.frozen || v.is_none() {
            return;
        }
        if self.kept.get(c as usize) == Some(&true) {
            return;
        }
        let grows = v.has(SUM) && v.has(NUMBER) && v.from == c;
        let past = if v.has(CUT) { FULL } else { WIDE };
        let v = stored(if grows { v.with(past) } else { v });
        let old = self.cells[c as usize];
        let new = old.join(v);
        if new != old {
            self.cells[c as usize] = new;
            self.changed = true;
        }
        let b = if grows
            || b == Bound::NONE
            || v.has(NEG | FRACTION | WIDE | FULL | ANY)
            || !v.has(NUMBER)
        {
            Bound::ANY
        } else {
            b
        };
        if self.cell_bounds[c as usize].join(b, self.round) {
            self.changed = true;
        }
        if !grows && self.init_bounds[c as usize].join(b, self.round) {
            self.changed = true;
        }
    }

    /// Records a bounded self-accumulation on cell `c` at `site` (`c += delta` at most `total` across
    /// the lifetime of a local array). Returns `true` if `init_bounds[c] + sum(self_adds) <= BOUND_SAFE`,
    /// in which case `c` is updated with `v` (without touching `init_bounds[c]`) and stays `INT`.
    pub fn write_self_add(&mut self, c: Cell, site: Site, total: u32, v: Val) -> bool {
        if self.cell_bounds[c as usize].bound == Bound::ANY {
            return false;
        }
        if self.frozen || self.kept.get(c as usize) == Some(&true) {
            return self.init_bounds[c as usize]
                .bound
                .get()
                .is_some_and(|init| self.self_add_total(c, init, Some((site, total))).is_some());
        }
        let Some(init) = self.init_bounds[c as usize].bound.get() else {
            return false;
        };
        let Some(sum) = self.self_add_total(c, init, Some((site, total))) else {
            return false;
        };
        let v = stored(v);
        let old = self.cells[c as usize];
        let new = old.join(v);
        if new != old {
            self.cells[c as usize] = new;
            self.changed = true;
        }
        let sites = self.self_adds.entry(c).or_default();
        if let Some((_, amt)) = sites.iter_mut().find(|(s, _)| *s == site) {
            if total > *amt {
                *amt = total;
                self.changed = true;
            }
        } else {
            sites.push((site, total));
            self.changed = true;
        }
        if self.cell_bounds[c as usize].join(Bound::of(sum), self.round) {
            self.changed = true;
        }
        self.cell_bounds[c as usize].bound != Bound::ANY
    }

    fn self_add_total(&self, c: Cell, init: u32, extra: Option<(Site, u32)>) -> Option<u32> {
        let mut sum = u64::from(init);
        let mut seen_extra = false;
        if let Some(sites) = self.self_adds.get(&c) {
            for &(site, amt) in sites {
                let v = match extra {
                    Some((s, a)) if s == site => {
                        seen_extra = true;
                        amt.max(a)
                    }
                    _ => amt,
                };
                sum = sum.saturating_add(u64::from(v));
            }
        }
        if let Some((_, a)) = extra
            && !seen_extra
        {
            sum = sum.saturating_add(u64::from(a));
        }
        (sum <= u64::from(BOUND_SAFE)).then_some(sum as u32)
    }

    pub fn read_bound(&self, c: Cell) -> Bound {
        self.cell_bounds[c as usize].bound
    }

    pub fn note_len_bound(&mut self, o: Obj, b: Bound) {
        if self.frozen {
            return;
        }
        let entry = self.len_bounds.entry(o).or_default();
        if entry.join(b, self.round) {
            self.changed = true;
        }
    }

    pub fn len_bound(&self, o: Obj) -> Bound {
        self.len_bounds
            .get(&o)
            .map_or(Bound::ANY, |track| track.bound)
    }

    /// Reads an element of a typed array, using the tracked `ELEMENT` cell for counted `Uint32Array(n)`.
    pub fn typed_element(&mut self, o: Obj, site: Option<Site>, bits: u32) -> Val {
        if site.is_some() {
            self.element(o, name::ELEMENT)
        } else {
            Val::of(bits | VARIES)
        }
    }

    pub fn info(&self, f: Fun) -> &Info {
        &self.functions[f as usize]
    }

    pub fn info_mut(&mut self, f: Fun) -> &mut Info {
        &mut self.functions[f as usize]
    }

    /// The number of cells.
    pub fn size(&self) -> usize {
        self.cells.len()
    }

    /// Every cell that has a value keeps it from here on.
    pub fn keep(&mut self) {
        self.kept = self.cells.iter().map(|v| *v != Val::NONE).collect();
    }

    /// The cell of a parameter.
    pub fn param(&self, f: Fun, i: u32) -> Option<Cell> {
        let info = self.info(f);
        (i < info.params).then_some(info.base + PARAMS + i)
    }

    pub fn reach(&mut self, f: Fun) {
        if self.frozen {
            return;
        }
        let info = self.info_mut(f);
        if !info.reached {
            info.reached = true;
            self.changed = true;
            self.fresh.push(f);
        }
    }

    // ---- names ----------------------------------------------------------------------------------

    /// The cell of the field `n` of `o`, new if there is none.
    pub fn field(&mut self, o: Obj, n: Name) -> Cell {
        if let Some(&c) = self.fields.get(&(o, n)) {
            return c;
        }
        if self.frozen {
            // Cell 0 has no value.
            return 0;
        }
        let c = self.cells(1);
        self.fields.insert((o, n), c);
        self.changed = true;
        // The names of `name::ELEMENT` and the like are no names of the program.
        if let Some(named) = self.named.get_mut(n as usize) {
            named.holders = named.holders.join(Val::object(o));
        }
        c
    }

    /// Rule O7. Nothing: not known.
    pub fn holders(&self, n: Name) -> Val {
        let v = self.named[n as usize].holders;
        let shared = self.named[n as usize].of_engine
            || matches!(
                n,
                name::LENGTH | name::SIZE | name::CONSTRUCTOR | name::PROTOTYPE
            );
        if v.has(MANY) || shared || SHARED.iter().any(|&w| self.rows.contains_key(&(w, n))) {
            return Val::NONE;
        }
        let mut out = Val::NONE;
        for &o in v.objs() {
            out = out.join(match self.thing(o) {
                Thing::Proto(c) => self.below(c),
                _ => Val::object(o),
            });
        }
        if out.has(MANY) { Val::NONE } else { out }
    }

    /// The objects of the class `c` and of the classes below it. More than a value names, or than
    /// [`BELOW`] classes: `MANY`. Two mixins can each have the class of the other one above it
    /// (`A(B(x))` and `B(A(y))`), so a class counts once.
    fn below(&self, c: Fun) -> Val {
        let mut out = Val::NONE;
        let mut seen = vec![c];
        let mut at = 0;
        while let Some(&c) = seen.get(at) {
            at += 1;
            let info = self.info(c);
            if info.made
                && let Some(i) = self.known(Thing::Inst(c))
            {
                out = out.join(Val::object(i));
            }
            for &d in &info.below {
                if seen.len() > BELOW || out.has(MANY) {
                    return Val::of(MANY);
                }
                if !seen.contains(&d) {
                    seen.push(d);
                }
            }
        }
        out
    }

    pub fn own(&self, o: Obj, n: Name) -> Option<Cell> {
        self.fields.get(&(o, n)).copied()
    }

    /// The row of a built-in function (rule O5).
    pub fn row(&self, owner: Owner, n: Name) -> Option<u16> {
        if self.is_replaced(owner, n) {
            return None;
        }
        self.rows.get(&(owner, n)).copied()
    }

    /// The function `n` of the engine that a store on `o` replaces (rule O5).
    pub fn replaces(&self, o: Obj, n: Name) -> Option<(Owner, Name)> {
        let owner = match self.thing(o) {
            Thing::Builtin(row) => self.builtin(row).members,
            Thing::Native(row) => self.instances(row),
            _ => None,
        }?;
        self.rows.contains_key(&(owner, n)).then_some((owner, n))
    }

    /// The rows of what the constructor `row` makes.
    fn instances(&self, row: u16) -> Option<Owner> {
        let b = self.builtin(row);
        if b.owner != Owner::Global {
            return None;
        }
        Some(match b.name {
            "Object" => Owner::ObjectProto,
            "Function" => Owner::Function,
            "String" => Owner::Str,
            "Number" => Owner::Num,
            "BigInt" => Owner::Big,
            "Array" => Owner::Arr,
            "Map" => Owner::Map,
            "Set" => Owner::Set,
            "Promise" => Owner::Promise,
            "RegExp" => Owner::RegExp,
            name if Heap::typed(name).is_some() => Owner::Typed,
            _ => return None,
        })
    }

    pub fn builtin_global_place(&self, n: Name) -> Option<FieldPlace> {
        (!self.global_mutated)
            .then(|| self.global_places.get(&n).copied())
            .flatten()
    }

    pub fn lexical_global(&self, n: Name) -> Option<FieldPlace> {
        self.lexical_globals.get(&n).copied()
    }

    pub fn is_replaced(&self, owner: Owner, n: Name) -> bool {
        self.gone.contains_key(&(owner, n))
    }

    pub fn is_maybe_replaced(&self, owner: Owner, n: Name) -> bool {
        self.gone.contains_key(&(owner, n)) || self.maybe_gone.contains_key(&(owner, n))
    }

    pub fn is_proto_mutated(&self, owner: Owner) -> bool {
        self.mutated_protos.contains_key(&owner)
    }

    pub fn is_getter_deleted(&self, owner: Owner, n: Name) -> bool {
        self.deleted_getters.contains_key(&(owner, n))
    }

    pub fn is_builtin_mutated(&self, o: Obj) -> bool {
        self.mutated_builtins.contains_key(&o)
    }

    /// Notes a `delete` on `o` (key `n` when statically known), suppressing static built-in places
    /// whose shape or offsets may have changed without hiding modeled writes of mutating methods.
    pub fn delete(&mut self, o: Obj, n: Option<Name>) {
        if self.frozen {
            return;
        }
        match self.thing(o) {
            Thing::Global => {
                if n.is_none_or(|n| self.global_places.contains_key(&n)) && !self.global_mutated {
                    self.global_mutated = true;
                    self.changed = true;
                }
            }
            Thing::Native(row) => {
                if let Some(owner) = self.instances(row) {
                    if self.mutated_protos.insert(owner, ()).is_none() {
                        self.changed = true;
                    }
                    // Deleting own `size` on `Map.prototype` / `Set.prototype` (or any dynamic key)
                    // widens `m.size` / `s.size` to `ANY` and suppresses the `Access::Getter` hint,
                    // while keeping `BUILTINS` method rows intact so conditional or late `delete`
                    // never hides modeled writes (e.g. `a.push`, `u.fill`, `m.set`).
                    if matches!(owner, Owner::Map | Owner::Set)
                        && (n.is_none() || n == Some(name::SIZE))
                        && self
                            .deleted_getters
                            .insert((owner, name::SIZE), ())
                            .is_none()
                    {
                        self.changed = true;
                    }
                }
            }
            Thing::Builtin(_) => {
                if self.mutated_builtins.insert(o, ()).is_none() {
                    self.changed = true;
                }
            }
            Thing::Array(_) => {
                self.items(o, |a| a.holes = true);
            }
            _ => {}
        }
    }

    pub fn global(&mut self, n: Name) -> Cell {
        if let Some(&c) = self.globals.get(&n) {
            return c;
        }
        if self.frozen {
            return 0;
        }
        let c = self.cells(1);
        self.globals.insert(n, c);
        self.changed = true;
        c
    }

    pub fn has_global(&self, n: Name) -> Option<Cell> {
        self.globals.get(&n).copied()
    }

    /// Stores `v` in the field `n` of `o`. `add` tells of the first store of the walk.
    pub fn store(&mut self, o: Obj, n: Name, v: Val, when: When, at: Site) {
        if self.frozen {
            return;
        }
        if let Thing::Native(row) = self.thing(o)
            && let Some(owner) = self.instances(row)
        {
            let map = if when.sure {
                &mut self.gone
            } else {
                &mut self.maybe_gone
            };
            if map.insert((owner, n), ()).is_none() {
                self.changed = true;
            }
        }
        if let Some(a) = self.accessor(o, n) {
            if let Some(s) = a.setter {
                self.reach(s);
                if let Some(c) = self.param(s, 0) {
                    self.write(c, v);
                }
                self.write(self.info(s).base + THIS, Val::object(o));
            }
            return;
        }
        let c = self.field(o, n);
        self.write(c, v);
        self.add(o, n, when, at);
        self.write_all(n, v);
    }

    /// The line `at` gives `o` the name `n`, if it has none of that name yet.
    fn add(&mut self, o: Obj, n: Name, when: When, at: Site) {
        let adds = self.adds.entry(o).or_default();
        if !adds.iter().rev().take(64).any(|a| a.name == n) {
            adds.push(Add { name: n, when, at });
        }
    }

    /// The value that a literal gives its field `n`. The order of its names is in [`Heap::literals`].
    pub fn first(&mut self, o: Obj, n: Name, v: Val) {
        let c = self.field(o, n);
        self.write(c, v);
        self.write_all(n, v);
    }

    fn write_all(&mut self, n: Name, v: Val) {
        if self.frozen {
            return;
        }
        for &o in v.objs() {
            if let Thing::Func(f) = self.thing(o) {
                let list = self.owners.entry(n).or_default();
                if list.len() < OWNERS && !list.contains(&f) {
                    list.push(f);
                    self.changed = true;
                }
            }
        }
        let v = stored(v);
        let named = &mut self.named[n as usize];
        let new = named.all.join(v);
        if new != named.all {
            named.all = new;
            self.changed = true;
        }
    }

    /// Rule O3. `many`: the line stores the name on more objects than a value names, so rule O7 has no
    /// list for it.
    pub fn store_loose(&mut self, n: Name, v: Val, many: bool) {
        if self.frozen {
            return;
        }
        self.write_all(n, v);
        let v = stored(v).with(NAMED);
        let named = &mut self.named[n as usize];
        if many && !named.holders.has(MANY) {
            named.holders = Val::of(MANY);
            self.changed = true;
        }
        let new = named.loose.join(v);
        if new != named.loose {
            named.loose = new;
            self.changed = true;
        }
    }

    /// `get n() {..}` in a literal or a class. The pair of functions has a place among the fields, as a value.
    pub fn define_accessor(&mut self, o: Obj, n: Name, a: Accessor, when: When, at: Site) {
        if self.frozen {
            return;
        }
        self.add(o, n, when, at);
        let old = self.accessors.entry((o, n)).or_default();
        let new = Accessor {
            getter: a.getter.or(old.getter),
            setter: a.setter.or(old.setter),
        };
        if new != *old {
            *old = new;
            self.changed = true;
        }
    }

    /// `o` itself has `n` as an accessor.
    pub fn own_accessor(&self, o: Obj, n: Name) -> bool {
        self.accessors.contains_key(&(o, n))
    }

    /// The accessor that a read or a store of `n` on `o` runs.
    fn accessor(&self, o: Obj, n: Name) -> Option<Accessor> {
        if self.accessors.is_empty() || self.own(o, n).is_some() {
            return None;
        }
        match self.find(o, n) {
            Found::Accessor(_, a) => Some(a),
            _ => None,
        }
    }

    /// The prototype of `o`: an object of the program, or the rows of a built-in one.
    fn proto(&self, o: Obj) -> Result<Obj, Option<Owner>> {
        let of = |v: Val| match (v.objs(), v.has(ANY | OBJECT | MANY)) {
            ([o], false) => Ok(*o),
            _ => Err(()),
        };
        match self.thing(o) {
            Thing::Inst(f) => self.proto_of(f),
            Thing::Proto(f) => {
                let info = self.info(f);
                if !info.has_heritage {
                    return Err(Some(Owner::ObjectProto));
                }
                match of(info.heritage) {
                    Ok(h) => match self.thing(h) {
                        Thing::Func(g) => self.proto_of(g),
                        _ => Err(None),
                    },
                    Err(_) => Err(None),
                }
            }
            Thing::Func(f) => {
                let info = self.info(f);
                match of(info.heritage) {
                    Ok(h) if matches!(self.thing(h), Thing::Func(_)) => Ok(h),
                    _ if info.has_heritage => Err(None),
                    _ => Err(Some(Owner::Function)),
                }
            }
            Thing::Literal(_) => Err(Some(Owner::ObjectProto)),
            Thing::Array(_) | Thing::Entry(_) => Err(Some(Owner::Arr)),
            Thing::Map(_) => Err(Some(Owner::Map)),
            Thing::Set(_) => Err(Some(Owner::Set)),
            Thing::Typed(..) => Err(Some(Owner::Typed)),
            Thing::Promise(_) => Err(Some(Owner::Promise)),
            Thing::RegExp => Err(Some(Owner::RegExp)),
            Thing::Builtin(row) => Err(BUILTINS[row as usize].members.or(Some(Owner::Function))),
            Thing::Native(row) => Err(self.instances(row)),
            Thing::Generator(_) | Thing::Iterator(..) => Err(Some(Owner::Iterator)),
            _ => Err(None),
        }
    }

    /// The object above `o`.
    pub fn super_of(&self, o: Obj) -> Option<Obj> {
        self.proto(o).ok()
    }

    /// The function that `o.constructor` is, for a prototype object.
    pub fn constructor_of(&self, o: Obj) -> Option<Fun> {
        if let Some(c) = self.own(o, name::CONSTRUCTOR) {
            return match self.cells[c as usize].objs() {
                [f] => match self.thing(*f) {
                    Thing::Func(f) => Some(f),
                    _ => None,
                },
                _ => None,
            };
        }
        match self.thing(o) {
            Thing::Proto(f) => Some(f),
            _ => None,
        }
    }

    /// The names of the fields of `o`.
    pub fn names_of(&self, o: Obj) -> Vec<Name> {
        let mut out = self
            .literals
            .get(&o)
            .map(|l| l.0.clone())
            .unwrap_or_default();
        out.extend(self.adds.get(&o).into_iter().flatten().map(|a| a.name));
        out
    }

    /// The receivers of `this` that find the method `f` in their chain of prototypes. A value that is
    /// more objects than a value names: the classes below the one of `f`.
    pub fn receivers(&self, f: Fun, this: Val) -> Val {
        let home = self.info(f).home;
        if home == 0 {
            return this;
        }
        let below = |mut o: Obj| {
            for _ in 0..32 {
                if o == home {
                    return true;
                }
                match self.proto(o) {
                    Ok(p) => o = p,
                    Err(_) => return false,
                }
            }
            false
        };
        if this.has(MANY) || this.objs().is_empty() && this.has(ANY | OBJECT) {
            return match self.thing(home) {
                Thing::Proto(c) => self.below(c),
                _ => Val::object(home),
            };
        }
        if this.objs().len() < 2 {
            return this;
        }
        let some = this.objs().iter().filter(|&&o| below(o));
        let out = some.fold(Val::NONE, |v, &o| v.join(Val::object(o)));
        if out.is_none() { this } else { out }
    }

    /// The functions that the program stores under a name.
    pub fn owners(&self, n: Name) -> Vec<Fun> {
        self.owners.get(&n).cloned().unwrap_or_default()
    }

    /// `F.prototype`: what the program stored there, or the object that the function came with.
    fn proto_of(&self, f: Fun) -> Result<Obj, Option<Owner>> {
        let func = self.known(Thing::Func(f)).ok_or(None)?;
        if let Some(c) = self.own(func, name::PROTOTYPE) {
            let v = self.cells[c as usize];
            if let ([o], false) = (v.objs(), v.has(ANY | OBJECT | MANY)) {
                return Ok(*o);
            }
            return Err(None);
        }
        self.known(Thing::Proto(f)).ok_or(Some(Owner::ObjectProto))
    }

    /// Where a read of `n` on `o` ends.
    pub fn find(&self, o: Obj, n: Name) -> Found {
        let mut at = o;
        for depth in 0..32u8 {
            if let Some(cell) = self.own(at, n) {
                return if depth == 0 {
                    Found::Own(cell)
                } else {
                    Found::Proto {
                        depth,
                        holder: at,
                        cell,
                    }
                };
            }
            if let Some(&a) = self.accessors.get(&(at, n)) {
                return Found::Accessor(depth, a);
            }
            match self.proto(at) {
                Ok(p) => at = p,
                Err(owner) => {
                    let thing = self.thing(at);
                    let member_depth = match thing {
                        Thing::Builtin(row) if self.builtin(row).members.is_some() => depth,
                        Thing::Native(_) => depth,
                        Thing::Typed(..) | Thing::Inst(_) => depth.saturating_add(2),
                        Thing::Proto(f) if self.info(f).has_heritage => depth.saturating_add(2),
                        _ => depth.saturating_add(1),
                    };
                    if let Some(row) = owner.and_then(|w| self.row(w, n)) {
                        return Found::Builtin(member_depth, row);
                    }
                    if owner.is_some_and(|w| self.is_replaced(w, n)) {
                        return Found::Unknown;
                    }
                    if let Thing::Builtin(b_row) = thing
                        && self.builtin(b_row).members.is_some()
                        && self.builtin(b_row).id.is_some()
                        && let Some(row) = self.row(Owner::Function, n)
                    {
                        return Found::Builtin(depth.saturating_add(1), row);
                    }
                    if owner.is_some()
                        && owner != Some(Owner::ObjectProto)
                        && !matches!(thing, Thing::Native(_))
                        && let Some(row) = self.row(Owner::ObjectProto, n)
                    {
                        let obj_depth = match thing {
                            Thing::Builtin(b_row) if self.builtin(b_row).members.is_some() => {
                                if self.builtin(b_row).id.is_some() {
                                    depth.saturating_add(2)
                                } else {
                                    depth.saturating_add(1)
                                }
                            }
                            Thing::Typed(..) | Thing::Iterator(..) => depth.saturating_add(3),
                            Thing::Generator(_) => depth.saturating_add(4),
                            _ => depth.saturating_add(2),
                        };
                        return Found::Builtin(obj_depth, row);
                    }
                    return Found::Unknown;
                }
            }
        }
        Found::Unknown
    }

    /// `o.n`.
    pub fn load(&mut self, o: Obj, n: Name) -> Val {
        match (self.thing(o), n) {
            (Thing::Array(_), name::LENGTH) => return Val::of(INT | VARIES),
            (Thing::Typed(..), name::LENGTH) => {
                return Val::of(if self.is_replaced(Owner::Typed, n) {
                    ANY
                } else {
                    INT | VARIES
                });
            }
            (Thing::Map(_), name::SIZE) => {
                return Val::of(
                    if self.is_replaced(Owner::Map, n) || self.is_getter_deleted(Owner::Map, n) {
                        ANY
                    } else {
                        INT | VARIES
                    },
                );
            }
            (Thing::Set(_), name::SIZE) => {
                return Val::of(
                    if self.is_replaced(Owner::Set, n) || self.is_getter_deleted(Owner::Set, n) {
                        ANY
                    } else {
                        INT | VARIES
                    },
                );
            }
            (Thing::Func(_), name::LENGTH) => return Val::of(INT),
            (Thing::Func(f), name::PROTOTYPE) if self.own(o, n).is_none() => {
                return self.val(Thing::Proto(f));
            }
            (Thing::Proto(f), name::CONSTRUCTOR) if self.own(o, n).is_none() => {
                return self.val(Thing::Func(f));
            }
            (Thing::Iterator(..) | Thing::Generator(_), name::NEXT) => {
                return self.val(Thing::Next(o));
            }
            (Thing::Builtin(row), name::PROTOTYPE) if self.instances(row).is_some() => {
                return self.val(Thing::Native(row));
            }
            (Thing::Builtin(row), _) => {
                let of = self.builtin(row).members;
                if let Some(&kind) = of.and_then(|w| self.numbers.get(&(w, n))) {
                    return Val::of(kind | VARIES);
                }
            }
            (Thing::Step(..), name::DONE) => return Val::of(BOOLEAN),
            (Thing::Step(of, k), name::VALUE) => return self.step(of, k),
            _ => {}
        }
        let v = match self.find(o, n) {
            Found::Own(c) | Found::Proto { cell: c, .. } => self.read(c),
            Found::Accessor(_, a) => match a.getter {
                Some(g) => {
                    self.reach(g);
                    let base = self.info(g).base;
                    self.write(base + THIS, Val::object(o));
                    self.read(base + RETURN)
                }
                None => Val::of(crate::value::UNDEFINED),
            },
            // `f.call` is the built-in one, also if the program has a field `call` on some object.
            // If an intermediate prototype conditionally shadowed `n`, join both targets.
            Found::Builtin(_, row) => {
                let b = self.val(Thing::Builtin(row));
                let owner = match self.proto(o) {
                    Err(Some(w)) => Some(w),
                    _ => None,
                };
                if owner.is_some_and(|w| self.maybe_gone.contains_key(&(w, n))) {
                    return b.join(self.guess(n));
                }
                return b;
            }
            Found::Unknown => return self.guess(n),
        };
        by_name(v.join(self.named[n as usize].loose), n)
    }

    /// What the program stores under `n` on objects that the step does not know (rule O3).
    pub fn loose(&self, n: Name) -> Val {
        self.named[n as usize].loose
    }

    /// Rule O4.
    pub fn guess(&self, n: Name) -> Val {
        let named = &self.named[n as usize];
        let all = named.all;
        if all.is_none() {
            return Val::of(if self.settled || !named.stored {
                ANY
            } else {
                0
            });
        }
        let mut v = all.with(NAMED);
        if v.has(NUMBER) {
            v.bits |= VARIES;
        }
        by_name(v, n)
    }

    /// The value of step `k` of an iterator.
    pub fn step(&mut self, of: Obj, k: u8) -> Val {
        match self.thing(of) {
            Thing::Generator(f) => {
                let base = self.info(f).base;
                self.read(base + YIELD).join(self.read(base + RETURN))
            }
            Thing::Iterator(o, over) => match (self.thing(o), over) {
                (Thing::Map(_), Over::Keys) => self.element(o, name::KEY),
                (Thing::Array(_) | Thing::Typed(..), Over::Keys) => Val::of(INT | VARIES),
                (_, Over::Entries) => self.val(Thing::Entry(o)),
                (Thing::Entry(m), Over::Values) => self.pair(m, k),
                (Thing::Array(_), Over::Values) => self.place(o, k),
                (Thing::Typed(site, bits, _), Over::Values) => self.typed_element(o, site, bits),
                (Thing::Set(_) | Thing::Map(_), _) => self.element(o, name::ELEMENT),
                // No object: the characters of a string.
                (Thing::None, _) => Val::of(STRING),
                _ => Val::of(ANY),
            },
            _ => Val::of(ANY),
        }
    }

    /// The value at `k` of an entry `[key, value]` of `m`.
    pub fn pair(&mut self, m: Obj, k: u8) -> Val {
        let key = match self.thing(m) {
            Thing::Map(_) => self.element(m, name::KEY),
            Thing::Set(_) => self.element(m, name::ELEMENT),
            _ => Val::of(INT | VARIES),
        };
        let value = match self.thing(m) {
            Thing::Typed(site, bits, _) => self.typed_element(m, site, bits),
            _ => self.element(m, name::ELEMENT),
        };
        match k {
            0 => key,
            1 => value,
            _ => key.join(value),
        }
    }

    /// Notes how the array `o` gets its elements.
    pub fn items(&mut self, o: Obj, note: impl FnOnce(&mut Items)) {
        if self.frozen {
            return;
        }
        let old = self.items.entry(o).or_default();
        let mut new = *old;
        note(&mut new);
        if new != *old {
            *old = new;
            self.changed = true;
        }
    }

    pub fn items_of(&self, o: Obj) -> Items {
        self.items.get(&o).copied().unwrap_or_default()
    }

    pub fn element(&mut self, o: Obj, n: Name) -> Val {
        let c = self.field(o, n);
        self.read(c)
    }

    /// The value at the constant index `k` of an array (255: any index).
    pub fn place(&mut self, o: Obj, k: u8) -> Val {
        if let Some(&p) = name::PLACES.get(usize::from(k))
            && let Some(c) = self.own(o, p)
        {
            return self.read(c).join(self.element(o, name::KEY));
        }
        self.element(o, name::ELEMENT)
    }

    /// Stores an element at a constant index, or at any one.
    pub fn store_element(&mut self, o: Obj, k: Option<u32>, v: Val) {
        self.store_element_bounded(o, k, v, Bound::ANY);
    }

    /// Stores an element with a non-negative upper bound `b`.
    pub fn store_element_bounded(&mut self, o: Obj, k: Option<u32>, v: Val, b: Bound) {
        let place = k.and_then(|k| name::PLACES.get(k as usize).copied());
        let c = self.field(o, place.unwrap_or(name::KEY));
        self.write_bounded(c, v, b);
        let c = self.field(o, name::ELEMENT);
        self.write_bounded(c, v, b);
    }

    /// The elements of a typed array with this constructor.
    pub fn typed(name: &str) -> Option<Thing> {
        let (kinds, ty) = match name {
            "Float64Array" => (FRACTION | NEG, ViewSet::FLOAT64),
            "Float32Array" => (FRACTION | NEG, ViewSet::FLOAT32),
            "Float16Array" => (FRACTION | NEG, ViewSet::FLOAT16),
            "Int32Array" => (FULL | NEG, ViewSet::INT32),
            "Uint32Array" => (WIDE, ViewSet::UINT32),
            "Int16Array" => (INT | NEG, ViewSet::INT16),
            "Uint16Array" => (INT, ViewSet::UINT16),
            "Int8Array" => (INT | NEG, ViewSet::INT8),
            "Uint8Array" => (INT, ViewSet::UINT8),
            "Uint8ClampedArray" => (INT, ViewSet::UINT8_CLAMPED),
            // As a run says it.
            "BigInt64Array" | "BigUint64Array" => (BIGINT, ViewSet::MANY),
            _ => return None,
        };
        Some(Thing::Typed(None, kinds, ty))
    }

    pub fn builtin(&self, row: u16) -> &'static Builtin {
        &BUILTINS[usize::from(row)]
    }

    /// The array of strings of a line.
    pub fn strings(&mut self, site: Site) -> Val {
        let o = self.obj(Thing::Array(site));
        self.store_element(o, None, Val::of(STRING));
        Val::object(o)
    }
}

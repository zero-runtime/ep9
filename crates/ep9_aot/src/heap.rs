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

use ep9_bytecode::{Constant, Instructions, Opcode, ScopeKind};
use ep9_facts::ViewSet;

use crate::builtins::{BUILTINS, Builtin, NUMBERS, Owner};
use crate::map::Map;
use crate::program::{Fun, Name, Program, name};
use crate::value::{
    ANY, BIGINT, BOOLEAN, CONSTANT, CUT, FRACTION, FULL, GROWS, HOT, INT, LOOP, MANY, NAMED,
    NUMBER, OBJECT, Obj, SELF, STRING, SUM, VARIES, Val, WIDE,
};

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
    /// A typed array, by the kinds of its elements and the type of them.
    Typed(u32, ViewSet),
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
const SHARED: [Owner; 10] = [
    Owner::Object,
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
    Builtin(u16),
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
    fields: Map<(Obj, Name), Cell>,
    /// By object, in the order of the walk.
    pub adds: Map<Obj, Vec<Add>>,
    accessors: Map<(Obj, Name), Accessor>,
    named: Vec<Named>,
    globals: Map<Name, Cell>,
    rows: Map<(Owner, Name), u16>,
    /// The rows that the program replaces (rule O5).
    gone: Map<(Owner, Name), ()>,
    numbers: Map<(Owner, Name), u32>,
    pub functions: Vec<Info>,
    items: Map<Obj, Items>,
    /// By name, the functions that the program stores there, at most [`OWNERS`].
    owners: Map<Name, Vec<Fun>>,
    /// The boilerplate of an object literal: its names, and true if a name follows that is not known.
    pub literals: Map<Obj, (Vec<Name>, bool)>,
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
            fields: Map::default(),
            adds: Map::default(),
            accessors: Map::default(),
            named: Vec::new(),
            globals: Map::default(),
            rows: Map::default(),
            gone: Map::default(),
            numbers: Map::default(),
            functions: Vec::new(),
            items: Map::default(),
            owners: Map::default(),
            literals: Map::default(),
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
        if self.frozen {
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
        if self.gone.contains_key(&(owner, n)) {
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
        if matches!(self.thing(o), Thing::Native(_))
            && let Some(row) = self.replaces(o, n)
            && self.gone.insert(row, ()).is_none()
        {
            self.changed = true;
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
                    return Err(Some(Owner::Object));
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
            Thing::Literal(_) => Err(Some(Owner::Object)),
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
        self.known(Thing::Proto(f)).ok_or(Some(Owner::Object))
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
                    return match owner.and_then(|w| self.row(w, n)) {
                        Some(row) => Found::Builtin(row),
                        None => Found::Unknown,
                    };
                }
            }
        }
        Found::Unknown
    }

    /// `o.n`.
    pub fn load(&mut self, o: Obj, n: Name) -> Val {
        match (self.thing(o), n) {
            (Thing::Array(_), name::LENGTH) => return Val::of(INT | VARIES),
            (Thing::Typed(..), name::LENGTH) => return Val::of(INT | VARIES),
            (Thing::Map(_) | Thing::Set(_), name::SIZE) => return Val::of(INT | VARIES),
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
            Found::Builtin(row) => return self.val(Thing::Builtin(row)),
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
                (Thing::Typed(bits, _), Over::Values) => Val::of(bits | VARIES),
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
            Thing::Typed(bits, _) => Val::of(bits | VARIES),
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
        let place = k.and_then(|k| name::PLACES.get(k as usize).copied());
        let c = self.field(o, place.unwrap_or(name::KEY));
        self.write(c, v);
        let c = self.field(o, name::ELEMENT);
        self.write(c, v);
    }

    /// The elements of a typed array with this constructor.
    pub fn typed(name: &str) -> Option<Thing> {
        let (kinds, ty) = match name {
            "Float64Array" => (FRACTION, ViewSet::FLOAT64),
            "Float32Array" => (FRACTION, ViewSet::FLOAT32),
            "Float16Array" => (FRACTION, ViewSet::FLOAT16),
            "Int32Array" => (FULL, ViewSet::INT32),
            "Uint32Array" => (WIDE, ViewSet::UINT32),
            "Int16Array" => (INT, ViewSet::INT16),
            "Uint16Array" => (INT, ViewSet::UINT16),
            "Int8Array" => (INT, ViewSet::INT8),
            "Uint8Array" => (INT, ViewSet::UINT8),
            "Uint8ClampedArray" => (INT, ViewSet::UINT8_CLAMPED),
            // As a run says it.
            "BigInt64Array" | "BigUint64Array" => (BIGINT, ViewSet::MANY),
            _ => return None,
        };
        Some(Thing::Typed(kinds, ty))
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

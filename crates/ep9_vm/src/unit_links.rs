//! The links of the optimized code of a unit: the shapes and the cells of this isolate that the code counts on.
//!
//! The text of a unit names no ShapeId and no cell. Where the text of the JIT has one, it reads a **link**: a
//! value word behind the slots of the FEEDBACK cell of its function. The unit says what each link must be: its
//! rows ([`Row`]). An exit of the code asks for the links ([`link`]).
//!
//! ```text
//!  FEEDBACK cell    +24  slot 0 .. slot n-1     the inline caches, as for each function
//!                        slot n+k               value: the link k ; the key is not used
//!
//!  first call   the first check finds no link --> an exit --> T0 goes on and fills its inline caches
//!  next exit    for each row: a shape that its cache has (a global: the shape of the record)
//!               --> every row that names the link is true for it? --> the link
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | N1 | A link has a value only if every row that names it is true with it (`ic/claim.rs`). So a check that passes says all that the rows say. A set of links that name each other gets its values together or not at all |
//! | N2 | Two links of shapes never have one shape: the optimizer takes objects of two links for two objects |
//! | N3 | A link with no value is `undefined` for a shape: no ShapeId is 10. For a cell it is the FEEDBACK cell itself: no Value that JS has is this cell, and its word at +8 is a slot count above 1, which is not the state of a valid cell |
//! | N4 | The words change only at an exit of optimized code of the function, and only as a whole. A frame of the function further up waits in a call or a step, and there the code knows nothing about a shape or a chain |
//! | N5 | The link of a function never changes once it has a value: a check of a callee holds over a call. The one of a constructor has the same count of fields and the same field initializer for its whole life. Its `prototype` is another link |
//! | N6 | The value words are strong, so a shape in a link does not die, and its ShapeId goes to no other shape |
//! | N8 | A load from a prototype at a site that did not run yet has no validity cell. Then the shape gets its link and the cell none: the check of the cell fails (rule N3), T0 makes the cell there, and the exit finds it. Without this rule one site that waits for its first run keeps the shape from all others |
//! | N9 | The same for a store that adds a field: with no next shape yet, or with no cell, the shape before gets its link and these get none. The code checks both above the store |
//! | N10 | The link of a validity cell is one chain, and the links of its holders are on that chain: each row that names it starts at the same prototype, also a row whose chain has no cell yet. The unit gives shapes with the same class one such link, but the live shapes can be of two classes. Without this rule a shape of the second class gets its link by rule N8, the cell and the method are those of the first, and the code calls the method of the wrong class |
//! | N11 | The row of a load from a prototype can name the function of the unit that the field had. First a shape goes to a link only if the field has that function, and then the shapes and the links that are left are asked with no function. Objects of 2 classes with equal fields are alike for the other rules, and with a shape in the link of the other class each call at the site leaves. It is no claim: the code asks the callee for its number |
//! | N7 | [`link`] allocates nothing and runs no JS |

use std::collections::BTreeMap;

use ep9_bytecode::FeedbackSlotKind;

use crate::construct_ic::{self, FirstObject};
use crate::error::FrameRef;
use crate::feedback;
use crate::frame::UNDEFINED;
use crate::ic::claim::{self, Chained, Site};
use crate::kinds::{self as kind, is_cell_bits};
use crate::object;
use crate::runtime::{Root, Runtime};
use crate::shape;
use crate::unit::{FunctionInfo, LoadedUnit};

/// The kinds of a link.
mod is {
    /// The shape of an ordinary object.
    pub(super) const ORDINARY: u32 = 0;
    /// The shape of any object.
    pub(super) const SHAPE: u32 = 1;
    /// Another cell.
    pub(super) const CELL: u32 = 2;
}

/// The tags of a row.
mod tag {
    pub(super) const OWN: u32 = 0;
    pub(super) const PROTO: u32 = 1;
    pub(super) const MISSING: u32 = 2;
    pub(super) const ADD: u32 = 3;
    pub(super) const LEXICAL: u32 = 4;
    pub(super) const GLOBAL: u32 = 5;
    pub(super) const CALL: u32 = 6;
    pub(super) const NEW: u32 = 7;
    pub(super) const PROTOTYPE: u32 = 8;
    pub(super) const STRING: u32 = 9;
}

/// The words of a row: the function and the slot of the site, the tag, 3 links or numbers, the place, the function
/// in the field (rule N11).
const ROW: usize = 8;
/// No link.
const NONE: u32 = u32::MAX;
/// The bit of a callee that is a builtin; the rest is its `BuiltinId`. Else it is the number of a function of
/// the unit.
const BUILTIN: u32 = 1 << 31;

/// What the code counts on at one site. A `u32` is a link, a place is a field handler.
#[derive(Clone, Copy, Debug)]
enum Claim {
    /// Objects of `shape` have the field at `place`.
    Own { shape: u32, place: i32 },
    /// Objects of `shape` get the field at `place` of `holder` while `valid` says so.
    Proto {
        shape: u32,
        holder: u32,
        valid: u32,
        place: i32,
    },
    /// Strings get the field at `place` of `holder` while `valid` says so.
    OfString { holder: u32, valid: u32, place: i32 },
    /// Objects of `shape` have no such property while `valid` says so.
    Missing { shape: u32, valid: u32 },
    /// The store gives an object of `shape` the shape `to`.
    Add {
        shape: u32,
        to: u32,
        valid: Option<u32>,
        place: i32,
    },
    /// The lexical record has the shape `shape` and the binding at `place`.
    Lexical { shape: u32, place: i32 },
    /// The global object has the shape `shape` and the property at `place`; the lexical record has the shape
    /// `lexical` and no such binding.
    Global {
        shape: u32,
        lexical: u32,
        place: i32,
    },
    /// The callee is `function`, a function of `what`.
    Call { function: u32, what: u32 },
    /// The constructor is `function`, a closure of `made.function`. A new object of it has the shape `first`.
    New {
        function: u32,
        first: u32,
        made: Made,
    },
    /// The same constructor has the object `value` as its `prototype`.
    Prototype {
        function: u32,
        value: u32,
        made: Made,
    },
}

/// What a constructor is, as numbers of the unit.
#[derive(Clone, Copy, Debug)]
struct Made {
    /// The function.
    function: u32,
    /// The fields inside its objects.
    capacity: u16,
    /// The field initializer.
    initializer: Option<u32>,
}

impl Made {
    /// The words `[c, place]` of a row.
    fn of(c: u32, place: u32) -> Self {
        Self {
            function: place >> 8,
            capacity: (place & 0xff) as u16,
            initializer: (c != NONE).then_some(c),
        }
    }
}

/// A row: a site and its claim.
#[derive(Clone, Copy, Debug)]
struct Row {
    function: u32,
    slot: u32,
    claim: Claim,
    /// Rule N11.
    had: Option<u32>,
}

/// The kinds of the links of `words`, and the words of the rows; `None` for words with another form.
fn parts(words: &[u32]) -> Option<(&[u32], &[[u32; ROW]])> {
    let (&n, rest) = words.split_first()?;
    let (kinds, rest) = rest.split_at_checked(n as usize)?;
    let (rows, []) = rest.as_chunks() else {
        return None;
    };
    let known = |k: &u32| matches!(*k, is::ORDINARY | is::SHAPE | is::CELL);
    kinds.iter().all(known).then_some((kinds, rows))
}

/// The count of the links that `words` asks for: the more slots of the vector.
pub(crate) fn count(words: &[u32]) -> usize {
    parts(words).map_or(0, |(kinds, _)| kinds.len())
}

/// The functions whose sites the rows of `words` name, each one time.
pub(crate) fn functions(words: &[u32]) -> Vec<u32> {
    let mut out: Vec<u32> =
        parts(words).map_or_else(Vec::new, |p| p.1.iter().map(|r| r[0]).collect());
    out.sort_unstable();
    out.dedup();
    out
}

/// The word of the link `k` with no value (rule N3), in the vector `v`.
fn empty(words: &[u32], k: usize, v: u64) -> u64 {
    match words.get(1 + k) {
        Some(&is::CELL) => v,
        _ => UNDEFINED,
    }
}

/// The words of the links of the new vector `v`, whose slots of the function are those below `first`. Not a GC
/// point.
pub(crate) fn clear(words: &[u32], v: u64, first: usize) {
    for k in 0..count(words) {
        let i = (first + k) as u32;
        feedback::init_value(v, i, empty(words, k, v));
    }
}

/// The rows of `words`; `None` if a row names a link that is not there.
fn rows(words: &[u32]) -> Option<Vec<Row>> {
    let (kinds, rows) = parts(words)?;
    let shape = |k: u32| (*kinds.get(k as usize)? != is::CELL).then_some(k);
    let cell = |k: u32| (*kinds.get(k as usize)? == is::CELL).then_some(k);
    let row = |r: &[u32; ROW]| {
        let &[function, slot, t, a, b, c, place, had] = r;
        let place = place as i32;
        let claim = match t {
            tag::OWN => Claim::Own {
                shape: shape(a)?,
                place,
            },
            tag::PROTO => Claim::Proto {
                shape: shape(a)?,
                holder: cell(b)?,
                valid: cell(c)?,
                place,
            },
            tag::STRING => Claim::OfString {
                holder: cell(b)?,
                valid: cell(c)?,
                place,
            },
            tag::MISSING => Claim::Missing {
                shape: shape(a)?,
                valid: cell(c)?,
            },
            tag::ADD => Claim::Add {
                shape: shape(a)?,
                to: shape(b)?,
                valid: if c == NONE { None } else { Some(cell(c)?) },
                place,
            },
            tag::LEXICAL => Claim::Lexical {
                shape: shape(a)?,
                place,
            },
            tag::GLOBAL => Claim::Global {
                shape: shape(a)?,
                lexical: shape(b)?,
                place,
            },
            tag::CALL => Claim::Call {
                function: cell(a)?,
                what: b,
            },
            tag::NEW => Claim::New {
                function: cell(a)?,
                first: shape(b)?,
                made: Made::of(c, place as u32),
            },
            tag::PROTOTYPE => Claim::Prototype {
                function: cell(a)?,
                value: cell(b)?,
                made: Made::of(c, place as u32),
            },
            _ => return None,
        };
        Some(Row {
            function,
            slot,
            claim,
            had: (had != NONE).then_some(had),
        })
    };
    rows.iter().map(row).collect()
}

/// The search for the values of the links of one function.
struct Search<'a> {
    rt: &'a Runtime,
    unit: &'a LoadedUnit,
    kinds: &'a [u32],
    rows: &'a [Row],
    /// For each link the rows that name it.
    of: Vec<Vec<usize>>,
    /// By function: the names of its sites.
    names: BTreeMap<u32, BTreeMap<u32, u64>>,
    /// The value of each link; 0: none yet.
    value: Vec<u64>,
    /// For the link of a validity cell the first prototype of its chain (rule N10); 0: none yet.
    first: Vec<u64>,
    /// What got a value, in the order.
    trail: Vec<Set>,
    /// True if a row asks for its function (rule N11).
    strict: bool,
}

/// A step of [`Search::trail`].
#[derive(Clone, Copy, Debug)]
enum Set {
    /// The link has a value.
    Value(u32),
    /// The link has the start of its chain.
    First(u32),
}

impl Search<'_> {
    fn is(&self, k: u32) -> u64 {
        self.value[k as usize]
    }

    /// The name and the kind of the site of `r`.
    fn site(&self, r: &Row) -> Option<(u64, Site)> {
        use FeedbackSlotKind as K;
        let name = *self.names.get(&r.function)?.get(&r.slot)?;
        let f = self.unit.unit.functions.get(r.function as usize)?;
        let site = match f.feedback_slots.get(r.slot as usize)? {
            K::LoadNamed | K::LoadGlobal | K::LoadGlobalInsideTypeof => Site::Load,
            K::StoreNamed | K::StoreGlobal => Site::Store,
            K::DefineNamedOwn => Site::Define,
            _ => return None,
        };
        Some((name, site))
    }

    /// Gives the link `k` the value `x`, and the links that its rows need. False: a row is not true with it.
    /// Then the caller goes back ([`Search::back`]).
    fn bind(&mut self, k: u32, x: u64) -> bool {
        let have = self.is(k);
        if have != 0 {
            return have == x;
        }
        let kind = self.kinds[k as usize];
        if kind != is::CELL {
            // Rule N2.
            let shapes = self.kinds.iter().zip(&self.value);
            if shapes.clone().any(|(&t, &v)| t != is::CELL && v == x) {
                return false;
            }
            if kind == is::ORDINARY && shape::object_kind(x) != kind::OBJECT.get() {
                return false;
            }
        }
        self.value[k as usize] = x;
        self.trail.push(Set::Value(k));
        (0..self.of[k as usize].len()).all(|i| {
            let row = self.rows[self.of[k as usize][i]];
            self.holds(&row)
        })
    }

    /// The chain `c` is the one of the link `valid` (rule N10), whose cell it gets, and its holder is `holder`.
    /// With no cell both stay empty (rule N8).
    fn on_chain(&mut self, c: Chained, holder: Option<u32>, valid: u32) -> bool {
        let first = &mut self.first[valid as usize];
        if *first == 0 {
            *first = c.first;
            self.trail.push(Set::First(valid));
        } else if *first != c.first {
            return false;
        }
        c.valid.is_none_or(|cell| {
            holder.is_none_or(|k| self.bind(k, c.holder)) && self.bind(valid, cell)
        })
    }

    /// Rule N11 for the row `r` with the chain `c`.
    fn has_function(&self, r: &Row, c: Chained, name: u64) -> bool {
        let info = r.had.filter(|_| self.strict);
        let info = info.and_then(|f| self.unit.infos.get(f as usize));
        info.is_none_or(|info| {
            claim::value_in(c.holder, name).is_some_and(|f| is_closure(self.rt, f, info))
        })
    }

    /// True if `r` is true with the values so far. It gives the links of `r` that have none their values. A row
    /// whose shape has no value yet is asked again with that shape.
    fn holds(&mut self, r: &Row) -> bool {
        let rt = self.rt;
        match r.claim {
            // Its link has a value only by `Search::callee`.
            Claim::Call { .. } => return true,
            Claim::New {
                function,
                first,
                made,
            } => {
                return self.is(function) == 0
                    || self
                        .made(function, made)
                        .is_some_and(|o| self.bind(first, o.shape));
            }
            Claim::Prototype {
                function,
                value,
                made,
            } => {
                return self.is(function) == 0
                    || self
                        .made(function, made)
                        .and_then(|o| o.prototype)
                        .is_some_and(|p| self.bind(value, p));
            }
            _ => {}
        }
        let Some((name, site)) = self.site(r) else {
            return false;
        };
        let store = site != Site::Load;
        match r.claim {
            Claim::Own { shape, place } => claim::own(rt, self.is(shape), name, site, place),
            Claim::Proto {
                shape,
                holder,
                valid,
                place,
            } => {
                self.is(shape) == 0
                    || claim::proto(rt, self.is(shape), name, place).is_some_and(|c| {
                        self.has_function(r, c, name) && self.on_chain(c, Some(holder), valid)
                    })
            }
            Claim::OfString {
                holder,
                valid,
                place,
            } => claim::of_string(rt, name, place)
                .is_some_and(|c| self.on_chain(c, Some(holder), valid)),
            Claim::Missing { shape, valid } => {
                self.is(shape) == 0
                    || claim::missing(rt, self.is(shape), name)
                        .is_some_and(|c| self.on_chain(c, None, valid))
            }
            Claim::Add {
                shape: from,
                to,
                valid,
                place,
            } => {
                if self.is(from) == 0 {
                    // The shape before an added field is one shape. A `valid` alone says nothing of it.
                    return self.is(to) == 0
                        || shape::before(self.is(to)).is_some_and(|s| self.bind(from, s));
                }
                claim::add(rt, self.is(from), name, site, place).is_some_and(|(next, c)| {
                    // Rule N9.
                    next.is_none_or(|next| self.bind(to, next))
                        && match (valid, c) {
                            (Some(k), Some(c)) => self.on_chain(c, None, k),
                            (None, None) => true,
                            _ => false,
                        }
                })
            }
            Claim::Lexical { shape, place } => {
                claim::lexical(rt, name, store, place).is_some_and(|s| self.bind(shape, s))
            }
            Claim::Global {
                shape,
                lexical,
                place,
            } => claim::global(rt, name, store, place)
                .is_some_and(|(s, l)| self.bind(shape, s) && self.bind(lexical, l)),
            Claim::Call { .. } | Claim::New { .. } | Claim::Prototype { .. } => true,
        }
    }

    /// The first object of the constructor in the link `k`.
    fn first(&self, k: u32) -> Option<FirstObject> {
        let f = Some(self.is(k)).filter(|&f| f != 0)?;
        construct_ic::first_object(self.rt, f)
    }

    /// The same, if it is the one of `made`.
    fn made(&self, k: u32, made: Made) -> Option<FirstObject> {
        let o = self.first(k)?;
        let own = |f: u64| Some(object::function_info(f).function_id);
        // A row of a prototype names no initializer.
        let same = o.initializer.and_then(own) == made.initializer || o.prototype.is_some();
        (o.capacity == made.capacity && same).then_some(o)
    }

    /// Takes the values since the count `mark` away.
    fn back(&mut self, mark: usize) {
        for set in self.trail.drain(mark..) {
            match set {
                Set::Value(k) => self.value[k as usize] = 0,
                Set::First(k) => self.first[k as usize] = 0,
            }
        }
    }

    /// Tries `x` for the link `k`, with all that it needs.
    fn attempt(&mut self, k: u32, x: u64) -> bool {
        let mark = self.trail.len();
        let good = self.is(k) == 0 && self.bind(k, x);
        if !good {
            self.back(mark);
        }
        good
    }

    /// Looks for a shape for the row `r`.
    fn shapes(&mut self, r: &Row) {
        match r.claim {
            Claim::Own { shape, .. }
            | Claim::Proto { shape, .. }
            | Claim::Missing { shape, .. }
            | Claim::Add { shape, .. } => {
                if self.is(shape) != 0 {
                    return;
                }
                let info = self.unit.infos.get(r.function as usize);
                let Some(v) = info.and_then(feedback::vector) else {
                    return;
                };
                for x in claim::keys(v, r.slot) {
                    let live = is_cell_bits(x) && shape::is_shape(x);
                    if live && self.attempt(shape, x) {
                        return;
                    }
                }
            }
            Claim::Lexical { shape, .. } => {
                let x = shape::shape_of(self.rt.root(Root::Lexical));
                self.attempt(shape, x);
            }
            Claim::Global { shape, .. } => {
                let x = shape::shape_of(self.rt.global());
                self.attempt(shape, x);
            }
            Claim::New {
                function, first, ..
            } => {
                // One that has its function already (rule N5).
                if let Some(o) = self.first(function) {
                    self.attempt(first, o.shape);
                }
            }
            Claim::Prototype {
                function, value, ..
            } => {
                if let Some(p) = self.first(function).and_then(|o| o.prototype) {
                    self.attempt(value, p);
                }
            }
            Claim::OfString { holder, place, .. } => {
                let found = self.site(r);
                let chain = found.and_then(|(name, _)| claim::of_string(self.rt, name, place));
                if let Some(c) = chain.filter(|c| c.valid.is_some()) {
                    self.attempt(holder, c.holder);
                }
            }
            Claim::Call { .. } => {}
        }
    }

    /// True if the site of `r` has no entry in its inline cache, or its shape has a link and the rest of the row has
    /// none (rules N8 and N9). Else the site met another shape than the one of the row: a wrong guess.
    fn did_not_run(&self, r: &Row) -> bool {
        let has_shape = match r.claim {
            Claim::Own { .. } | Claim::Lexical { .. } | Claim::Global { .. } => false,
            Claim::Proto { shape, .. }
            | Claim::Missing { shape, .. }
            | Claim::Add { shape, .. } => self.is(shape) != 0,
            Claim::OfString { .. } => true,
            Claim::Call { .. } | Claim::New { .. } | Claim::Prototype { .. } => return false,
        };
        let v = (self.unit.infos.get(r.function as usize)).and_then(feedback::vector);
        has_shape
            || v.is_none_or(|v| crate::ic::state(v, r.slot) == crate::ic::State::Uninitialized)
    }

    /// The constructor of the row `r`: the closure that its site ran last, or the one that it can have now.
    fn constructor(
        &self,
        r: &Row,
        function: u32,
        closures: &BTreeMap<u32, u64>,
        frame: Option<*mut u64>,
    ) -> Option<u64> {
        let info = self.unit.infos.get(function as usize)?;
        let v = feedback::vector(self.unit.infos.get(r.function as usize)?)?;
        let last = (r.slot < feedback::slot_count(v)).then(|| feedback::key(v, r.slot));
        last.filter(|&f| is_closure(self.rt, f, info))
            .or_else(|| self.callee(r, function, closures, frame))
    }

    /// The function of the call row `r`: the one builtin, or the closure that the site can have now.
    /// `closures`: a closure of each function whose link has one.
    fn callee(
        &self,
        r: &Row,
        what: u32,
        closures: &BTreeMap<u32, u64>,
        frame: Option<*mut u64>,
    ) -> Option<u64> {
        let rt = self.rt;
        if what & BUILTIN != 0 {
            let id = crate::builtins::id_of(rt, u16::try_from(what & !BUILTIN).ok()?)?;
            return crate::builtins::existing_function(rt, id);
        }
        let callee = self.unit.infos.get(what as usize)?;
        let site = self.unit.infos.get(r.function as usize)?;
        crate::facts_export::live::closure_at(
            rt,
            site,
            closures.get(&r.function).copied(),
            frame,
            r.slot,
            callee,
        )
    }
}

/// What [`link`] found.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Found {
    /// A link has another value now.
    pub changed: bool,
    /// A site that did not run yet, or not with its shape, left a link with no value, and the code can have asked
    /// for it at the exit: it is one of a row of the slot that failed. At the call of a small function, which has no
    /// row of this kind, it is one of a row of another function.
    pub waits: bool,
}

/// Finds the links of the optimized code of `fi` that has the words `words` anew, after an exit at the slot
/// `failed`. `first` is the count of the slots of `fi`, `fp` its frame. No GC point.
#[cold]
#[inline(never)]
pub(crate) fn link(
    rt: &Runtime,
    unit: &LoadedUnit,
    fi: &FunctionInfo,
    words: &[u32],
    first: usize,
    failed: Option<u32>,
    fp: *mut u64,
) -> Found {
    let (Some((kinds, _)), Some(rows), Some(v)) = (parts(words), rows(words), feedback::vector(fi))
    else {
        return Found::default();
    };
    let n = kinds.len();
    if feedback::slot_count(v) as usize != first + n {
        return Found::default();
    }
    let word = |k: usize| feedback::value(v, (first + k) as u32);
    let mut of = vec![Vec::new(); n];
    let mut names = BTreeMap::new();
    for (i, r) in rows.iter().enumerate() {
        let all = match r.claim {
            Claim::Own { shape, .. } | Claim::Lexical { shape, .. } => [Some(shape), None, None],
            Claim::Proto {
                shape,
                holder,
                valid,
                ..
            } => [Some(shape), Some(holder), Some(valid)],
            Claim::OfString { holder, valid, .. } => [Some(holder), Some(valid), None],
            Claim::Missing { shape, valid } => [Some(shape), Some(valid), None],
            Claim::Add {
                shape, to, valid, ..
            } => [Some(shape), Some(to), valid],
            Claim::Global { shape, lexical, .. } => [Some(shape), Some(lexical), None],
            Claim::Call { function, .. } => [Some(function), None, None],
            Claim::New {
                function, first, ..
            } => [Some(function), Some(first), None],
            Claim::Prototype {
                function, value, ..
            } => [Some(function), Some(value), None],
        };
        for k in all.into_iter().flatten() {
            of[k as usize].push(i);
        }
        let Some(info) = unit.infos.get(r.function as usize) else {
            return Found::default();
        };
        if !info.code.is_null() {
            names
                .entry(r.function)
                .or_insert_with(|| claim::names(info));
        }
    }
    let mut s = Search {
        rt,
        unit,
        kinds,
        rows: &rows,
        of,
        names,
        value: vec![0; n],
        first: vec![0; n],
        trail: Vec::new(),
        strict: false,
    };
    // Rule N5: these stay.
    let mut closures = BTreeMap::from([(fi.function_id, FrameRef(fp).callee())]);
    for r in &rows {
        let (function, what) = match r.claim {
            Claim::Call { function, what } => (function, what),
            Claim::New { function, made, .. } => (function, made.function),
            _ => continue,
        };
        let f = word(function as usize);
        if f != v {
            s.value[function as usize] = f;
            closures.insert(what, f);
        }
    }
    // A constructor brings the shapes of its objects with it. Before the sites: the code makes such objects with no
    // check of a shape, and a site whose facts had a second, equal shape would give that one the live shape.
    for r in &rows {
        if let Claim::New { function, made, .. } = r.claim {
            if s.is(function) != 0 {
                s.shapes(r);
                continue;
            }
            let frame = (r.function == fi.function_id).then_some(fp);
            let found = s.constructor(r, made.function, &closures, frame);
            if let Some(f) = found.filter(|&f| s.attempt(function, f)) {
                closures.insert(made.function, f);
            }
        }
    }
    // The site that failed first: its cache has the shape of now.
    let own = |r: &&Row| r.function == fi.function_id && Some(r.slot) == failed;
    let (now, later): (Vec<&Row>, Vec<&Row>) = rows.iter().partition(own);
    // Rule N11.
    for strict in [true, false] {
        s.strict = strict;
        for r in now.iter().chain(&later) {
            s.shapes(r);
        }
    }
    // What had a value and got none: a cache may have lost its entry.
    for k in 0..n {
        let old = word(k);
        if kinds[k] != is::CELL && s.value[k] == 0 && old != UNDEFINED {
            s.attempt(k as u32, old);
        }
    }
    for r in &rows {
        if let Claim::Call { function, what } = r.claim
            && s.is(function) == 0
            && let Some(f) = s.callee(
                r,
                what,
                &closures,
                (r.function == fi.function_id).then_some(fp),
            )
        {
            s.value[function as usize] = f;
            closures.insert(what, f);
        }
    }
    let lacks = |i: usize| (0..n).any(|k| s.value[k] == 0 && s.of[k].contains(&i));
    let at_slot = rows.iter().any(|r| own(&r));
    let asked = |r: &Row| own(&r) || !at_slot && r.function != fi.function_id;
    let waits = (0..rows.len()).any(|i| asked(&rows[i]) && lacks(i) && s.did_not_run(&rows[i]));
    let mut changed = false;
    for (k, &x) in s.value.iter().enumerate() {
        let x = if x == 0 { empty(words, k, v) } else { x };
        if x != word(k) {
            feedback::set_value(rt, v, (first + k) as u32, x);
            changed = true;
        }
    }
    Found { changed, waits }
}

/// True if `f` is a function cell of `info` in the realm that runs.
pub(crate) fn is_closure(rt: &Runtime, f: u64, info: &FunctionInfo) -> bool {
    is_cell_bits(f)
        && kind::is_function(f)
        && core::ptr::eq(object::function_info(f), info)
        && object::function_realm(f) == rt.root(Root::Realm)
}

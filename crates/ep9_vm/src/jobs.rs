//! The microtask job queue and the per-isolate Promise state (owner P4-PROMISE; RT-9). The
//! promise algorithms themselves are `Cx` methods in `abi/jobs.rs`; this file holds the state
//! they share and the layouts of their heap records.
//!
//! ```text
//! Runtime::jobs: JobState
//!   roots (a heap root source, as symbol.rs):  queue head ──> job ──> job ──> ... <── queue tail
//!                                              rejected head ──> record <─> ... <── rejected tail (both ways)
//!                                              async modules: ELEMENTS [n, MODULE ..] (module.rs)
//!                                              async waiters: record ──> record ──> ... (TA-4)
//!                                              then key: the atom `then`, cached
//!                                              promise cache: shapes of the current realm's
//!                                              %Promise% ([`PromiseCache`])
//!                                              settling_derived: a mark, not a root ([`js_on_stack`])
//!                                              resuming_await: a mark, no root ([`js_on_stack`])
//!                                              closure slots: (address, length) -> FunctionInfo
//!   agent:    the waiter-list agent (`ep9_platform::waiters::Agent`: inbox, [[CanBlock]])
//!   closures: one FunctionInfo per (behaviour, name, length), boxed, never freed
//!   tracker:  IsolateConfig::promise_rejection_tracker
//!
//! a Promise    SLOT_OBJECT, ObjectClass::Promise, slots [`promise`]
//! a record     SLOT_OBJECT, ObjectClass::PromiseReaction, null prototype; JS never sees one:
//!              the state of a pair of resolving functions ([`resolving`]), the state of a
//!              capability executor ([`executor`]), an entry of the rejected list
//!              ([`rejected`]), an async waiter ([`async_waiter`]), or closure data of the
//!              builtins
//! a reaction   an ELEMENTS list of [`reaction::COUNT`] (one cell; JS never sees one); when its
//!              promise settles it becomes its own job (REACTION-IS-JOB)
//! a job        such a reaction, or an ELEMENTS list of [`job::COUNT`] (one cell; JS never
//!              sees one)
//! ```
//!
//! Every list is a chain of heap records (plan rule 8): no Rust `Vec` or `VecDeque` holds a
//! Value. The roots are `Cell<u64>`s that a root source traces, and a store into one takes no
//! barrier (E3); a store into a record goes through `object::slot_set` or `object::list_set`
//! (barriered).
//!
//! A reaction holds both halves of one `then` (§27.2.5.4.1 PerformPromiseThen appends a
//! fulfill and a reject reaction together, so one list of pairs keeps both lists' order).

use core::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use ep9_heap::{CellPtr, Heap, Tracer};

use crate::abi::{HostFn, ObjectClass, PromiseRejectionTracker};
use crate::builtins::{self, BuiltinId, IntrinsicId};
use crate::frame::{NULL, TRUE, UNDEFINED, int32_bits};
use crate::kinds::{self as kind, cell_kind};
use crate::runtime::{Atom, Runtime};
use crate::unit::FunctionInfo;
use crate::{object, shape};

/// The internal slots of a Promise object (§27.2.6 table 89).
pub(crate) mod promise {
    /// `[[PromiseState]]`: an int32, [`PENDING`], [`FULFILLED`] or [`REJECTED`].
    pub const STATE: usize = 0;
    /// `[[PromiseResult]]`.
    pub const RESULT: usize = 1;
    /// `[[PromiseFulfillReactions]]` and `[[PromiseRejectReactions]]`: the first reaction of
    /// the chain ([`super::Reaction`]; undefined: none).
    pub const REACTIONS: usize = 2;
    /// After a rejection with no handler: the promise's entry in the rejected list (undefined:
    /// none), so a handler unlinks it in O(1). It shares the slot of [`REACTIONS`], which a
    /// settled promise no longer uses (`settle` clears it before it sets this).
    pub const REJECTED_ENTRY: usize = 2;
    /// The last reaction (undefined: none), for the append.
    pub const REACTIONS_TAIL: usize = 3;
    /// `[[PromiseIsHandled]]`: a boolean.
    pub const IS_HANDLED: usize = 4;
    pub const COUNT: usize = 5;
    pub const PENDING: i32 = 0;
    pub const FULFILLED: i32 = 1;
    pub const REJECTED: i32 = 2;
}

/// The fields of a promise ([`promise`]) behind one check of its cells (PROMISE-DIRECT): a
/// step of `abi/jobs.rs` reads and writes several fields of one promise, and
/// `object::slot_get` and `object::slot_set` check the object, its slots cell, the count and
/// the class at each of them.
#[derive(Clone, Copy)]
pub(crate) struct PromiseFields {
    promise: u64,
    /// The slots cell, if [`PromiseFields::of`] found the cells of a promise.
    slots: Option<CellPtr>,
}

impl PromiseFields {
    /// The fields of `p`. The direct path needs a SLOT_OBJECT of class Promise (so no engine
    /// object of `array_buffer.rs`, which has another class) whose slots word is an ELEMENTS
    /// cell of at least [`promise::COUNT`] entries. An embedder makes such objects too, with
    /// any slot count and any slot values: for every other `p` each access goes through the
    /// checked functions of `object.rs`, which panic as before. A promise keeps its slots
    /// cell, so the check holds while `p` lives. Not a GC point.
    #[inline]
    pub fn of(p: u64) -> PromiseFields {
        let mut slots = None;
        if object::slot_class(p) == Some(ObjectClass::Promise.id()) {
            let s = object::rd(object::cell(p), object::slot_obj::SLOTS);
            if cell_kind(s) == kind::ELEMENTS.get() && object::list_len(s) >= promise::COUNT {
                slots = Some(object::cell(s));
            }
        }
        PromiseFields { promise: p, slots }
    }

    /// Field `i`, a constant of [`promise`].
    #[inline(always)]
    pub fn get(self, i: usize) -> u64 {
        debug_assert!(i < promise::COUNT);
        match self.slots {
            Some(c) => object::rd(c, object::elems::DATA + 8 * i),
            None => self.get_checked(i),
        }
    }

    /// Stores field `i`, a constant of [`promise`] (barriered).
    #[inline(always)]
    pub fn set(self, rt: &Runtime, i: usize, v: u64) {
        debug_assert!(i < promise::COUNT);
        match self.slots {
            Some(c) => object::wr(&rt.heap, c, object::elems::DATA + 8 * i, v),
            None => self.set_checked(rt, i, v),
        }
    }

    #[cold]
    #[inline(never)]
    fn get_checked(self, i: usize) -> u64 {
        object::slot_get(self.promise, i)
    }

    #[cold]
    #[inline(never)]
    fn set_checked(self, rt: &Runtime, i: usize, v: u64) {
        object::slot_set(rt, self.promise, i, v);
    }

    /// `[[PromiseState]]`: an int32. Panics in every build if it is not one (an object of class
    /// Promise that an embedder made and did not fill).
    #[inline]
    pub fn state(self) -> i32 {
        crate::runtime::val(self.get(promise::STATE))
            .as_int32()
            .expect("[[PromiseState]] is an int32")
    }

    /// `[[PromiseIsHandled]]`.
    #[inline(always)]
    pub fn is_handled(self) -> bool {
        self.get(promise::IS_HANDLED) == TRUE
    }
}

/// A PromiseReaction Record pair (§27.2.1.2): the capability (undefined in all three slots
/// for none) and the two handlers (undefined = empty). The reaction of an `await`
/// (`Cx::perform_await`, ASYNC-AWAIT-FAST) has no capability, and both handler slots hold the
/// async function or async generator object in place of the two closures of Await: the job
/// resumes that object itself (`Cx::resume_await`). JS never sees a reaction, and such an
/// object is not callable, so no other reaction holds one there. The reaction of a fast
/// `finally` (`Cx::promise_finally_fast`, PROMISE-FINALLY-FAST) has the promise of the call in
/// PROMISE, the realm record in RESOLVE, the int32 [`reaction::FINALLY`] in REJECT, and
/// onFinally in both handler slots: its job runs `Cx::finally_reaction_job`. The reaction of an
/// element of a fast `Promise.all` (`Cx::promise_then_element`, PROMISE-ALL-FAST) has no
/// promise: the index of the element (an int32) in RESOLVE and the int32 [`reaction::ELEMENT`]
/// in REJECT.
///
/// The fields are the entries of an ELEMENTS list (one cell, as a job; REACTION-ONE-CELL, R35
/// B4). [`Reaction`] makes and reads it.
pub(crate) mod reaction {
    /// The int32 [`PENDING`]: the tag that tells a reaction from a job and from any other
    /// value that an embedder stores into a slot of a promise
    /// ([`super::Reaction::from_field`]). In a job: its kind, the same entry as
    /// [`super::job::KIND`].
    pub const KIND: usize = 0;
    /// The value of [`KIND`]: no job kind.
    pub const PENDING: i32 = -1;
    /// `[[Capability]].[[Promise]]` (undefined: no capability).
    pub const PROMISE: usize = 1;
    /// `[[Capability]].[[Resolve]]`.
    pub const RESOLVE: usize = 2;
    /// `[[Capability]].[[Reject]]`, or the int32 [`FINALLY`] or [`ELEMENT`].
    pub const REJECT: usize = 3;
    /// The value of [`REJECT`] in the reaction of a fast `finally` (a reject function is an
    /// object, and the realm record of PROMISE-SPECIES-FAST is no int32).
    pub const FINALLY: i32 = 1;
    /// The value of [`REJECT`] in the reaction of an element of a fast `Promise.all`.
    pub const ELEMENT: i32 = 2;
    /// The next reaction of the promise (undefined: last). In a job: the next job of the
    /// queue, the same entry as [`super::job::NEXT`].
    pub const NEXT: usize = 4;
    /// `[[Handler]]` of the Fulfill reaction (undefined: empty).
    pub const ON_FULFILLED: usize = 5;
    /// `[[Handler]]` of the Reject reaction (undefined: empty).
    pub const ON_REJECTED: usize = 6;
    /// In a job: `[[Handler]]` of the half that the job runs.
    pub const HANDLER: usize = ON_FULFILLED;
    /// In a job: its argument (the value or the reason).
    pub const ARGUMENT: usize = ON_REJECTED;
    pub const COUNT: usize = 7;
    const _: () = assert!(KIND == super::job::KIND && NEXT == super::job::NEXT);
}

/// A reaction cell: an ELEMENTS list with the fields of [`reaction`].
///
/// REACTION-IS-JOB (R35 B5; V8 `MorphAndEnqueuePromiseReaction`, promise-abstract-operations.tq):
/// when the promise settles, the cell gets the kind of a job, the handler of its half and the
/// argument, and goes into the queue itself. The number of jobs and their order are those of
/// TriggerPromiseReactions (§27.2.1.8); only the second cell is gone.
///
/// ```text
///   KIND      PROMISE RESOLVE REJECT  NEXT            ON_FULFILLED  ON_REJECTED
///   PENDING   ...     ...     ...     next reaction   f             r             in the promise
///   job kind  ...     ...     ...     next job        f or r        value/reason  in the queue
/// ```
#[derive(Clone, Copy)]
pub(crate) struct Reaction(u64);

impl Reaction {
    /// A new reaction with `capability` = `[promise, resolve, reject]` and the two handlers.
    /// GC point.
    pub fn new(rt: &Runtime, capability: [u64; 3], on_fulfilled: u64, on_rejected: u64) -> Self {
        Self::make(rt, reaction::PENDING, capability, on_fulfilled, on_rejected)
    }

    /// The job of a new reaction of a promise that is settled already: [`Reaction::new`] and
    /// [`Reaction::into_job`] in one step, with the handler of the half that runs. GC point.
    pub fn new_job(
        rt: &Runtime,
        capability: [u64; 3],
        reject: bool,
        handler: u64,
        argument: u64,
    ) -> Self {
        Self::make(rt, job::reaction(reject), capability, handler, argument)
    }

    /// A cell with these fields, in the order of the constants of [`reaction`].
    #[inline]
    fn make(rt: &Runtime, kind: i32, capability: [u64; 3], handler: u64, last: u64) -> Self {
        let [promise, resolve, reject] = capability;
        let kind = int32_bits(kind);
        let fields: [u64; reaction::COUNT] =
            [kind, promise, resolve, reject, UNDEFINED, handler, last];
        Reaction(object::new_list_of(rt, fields))
    }

    /// Makes this reaction the job of its Fulfill half, or of its Reject half with `reject`,
    /// with `argument`. The caller has read [`reaction::NEXT`]: the queue uses it now. The
    /// cell may be old, so each store has its barrier. Not a GC point.
    pub fn into_job(self, rt: &Runtime, reject: bool, argument: u64) {
        let handler = self.get(if reject {
            reaction::ON_REJECTED
        } else {
            reaction::ON_FULFILLED
        });
        self.set(rt, reaction::HANDLER, handler);
        self.set(rt, reaction::ARGUMENT, argument);
        self.set(rt, reaction::KIND, int32_bits(job::reaction(reject)));
    }

    /// The reaction that the queued job `j` of kind [`job::reaction`] is.
    pub fn from_job(j: u64) -> Reaction {
        debug_assert!(object::list_len(j) == reaction::COUNT);
        Reaction(j)
    }

    /// The reaction that a field holds (a promise's REACTIONS or REACTIONS_TAIL, or NEXT), or
    /// `None` for undefined. An embedder can write the slots of a promise (`Cx::set_slot`), so
    /// every other value panics in every build: a field of a reaction is then always inside
    /// its cell. Not a GC point.
    #[inline]
    pub fn from_field(v: u64) -> Option<Reaction> {
        if v == UNDEFINED {
            return None;
        }
        if cell_kind(v) != kind::ELEMENTS.get()
            || object::list_len(v) != reaction::COUNT
            || Reaction(v).get(reaction::KIND) != int32_bits(reaction::PENDING)
        {
            forged_reaction();
        }
        Some(Reaction(v))
    }

    pub fn bits(self) -> u64 {
        self.0
    }

    /// Field `i`, a constant of [`reaction`].
    #[inline(always)]
    pub fn get(self, i: usize) -> u64 {
        debug_assert!(i < reaction::COUNT);
        object::rd(object::cell(self.0), object::elems::DATA + 8 * i)
    }

    /// Stores field `i`, a constant of [`reaction`] (barriered).
    #[inline(always)]
    pub fn set(self, rt: &Runtime, i: usize, v: u64) {
        debug_assert!(i < reaction::COUNT);
        let off = object::elems::DATA + 8 * i;
        object::wr(&rt.heap, object::cell(self.0), off, v);
    }
}

#[cold]
#[inline(never)]
fn forged_reaction() -> ! {
    panic!("a forged promise reaction: a slot of a promise holds a value that the VM did not store")
}

/// A queued job (HostEnqueuePromiseJob, §9.5.5): its kind, three operands and the next job,
/// the entries of an ELEMENTS list (one cell, `object::list_get`; ASYNC-AWAIT-FAST: a job is
/// made at each `await` step, and a slot object would be two cells).
pub(crate) mod job {
    /// An int32: [`FULFILL_REACTION`], [`REJECT_REACTION`], [`THENABLE`], [`CALLBACK`],
    /// [`AWAIT`], [`FINALLY`] or [`SETTLE`].
    pub const KIND: usize = 0;
    pub const A: usize = 1;
    pub const B: usize = 2;
    pub const C: usize = 3;
    /// The next job of the queue (undefined: last).
    pub const NEXT: usize = 4;
    pub const COUNT: usize = 5;
    // `Cx::enqueue` stores KIND, A, B and C as entries 0-3.
    const _: () = assert!(KIND == 0 && A == 1 && B == 2 && C == 3);
    /// NewPromiseReactionJob (§27.2.2.1) for the Fulfill reaction. The job is the reaction cell
    /// itself ([`super::Reaction::into_job`]), with the fields of [`super::reaction`].
    pub const FULFILL_REACTION: i32 = 0;
    /// NewPromiseResolveThenableJob (§27.2.2.2): A = the promise to resolve, B = the thenable,
    /// C = its `then`.
    pub const THENABLE: i32 = 1;
    /// An embedder job (`Cx::enqueue_job`): A = the callback, B = its argument.
    pub const CALLBACK: i32 = 2;
    /// The reaction job of an `await` of a settled promise (`Cx::perform_await`,
    /// ASYNC-AWAIT-FAST): A = the async function or async generator object to resume, B = the
    /// argument, C = true for the Reject reaction. No reaction record: PerformPromiseThen
    /// would enqueue its job at once, and nothing else reads it.
    pub const AWAIT: i32 = 3;
    /// The second and third job of a fast `finally` in one (`Cx::finally_value_job`,
    /// PROMISE-FINALLY-FAST): A = the promise that `finally` gave, B = the value that passes
    /// through, C = the realm record of `finally`. The 2 jobs of the spec steps are always next
    /// to each other in the queue, so no job can run between them. One interrupt budget unit
    /// fewer per `finally` (not visible to JS).
    pub const FINALLY: i32 = 4;
    /// The last job of a fast `finally`: A, B and C as for [`FINALLY`]. It resolves A with B in
    /// the realm C (`Cx::settle_derived`).
    pub const SETTLE: i32 = 5;
    /// [`FULFILL_REACTION`] for the Reject reaction.
    pub const REJECT_REACTION: i32 = 6;

    /// The kind of a reaction job.
    pub(crate) const fn reaction(reject: bool) -> i32 {
        if reject {
            REJECT_REACTION
        } else {
            FULFILL_REACTION
        }
    }
}

/// GUARD-CACHE: where the lookups of the plain-promise guards were proved in the current realm
/// (`Cx::promise_constructor_is_intrinsic`, `Cx::promise_species_is_intrinsic`,
/// `Cx::promise_then_is_intrinsic`). Those guards read `constructor`, `then` and `@@species` at
/// each `then`, `await` and `Promise.resolve`.
///
/// ```text
///   a promise x          shape == plain       ──> no own property, and its prototype is
///   %Promise.prototype%  shape == proto_shape ──> field `constructor`, field `then`
///   %Promise%            shape == ctor_shape  ──> field `@@species` (an accessor pair)
/// ```
///
/// Why a hit gives what the lookup gives: a fast shape names the keys of its objects, their
/// fields and their attributes, and none of these ever changes in it (shape.rs "Entries below
/// the length never change"): an add, a delete, new attributes and a new prototype give the
/// object another shape. A store of a value keeps the shape, so a hit loads the value again and
/// compares it. No fuse and no validity cell is read. In dictionary mode a shape says nothing:
/// the cache then has no place, and the guards look the keys up.
///
/// The shapes and the 2 objects are roots, so no new cell takes the address of one of them. They
/// are the current realm's: each realm switch empties the cache ([`clear_realm_caches`]), so it
/// keeps no other realm alive. The functions are not traced: %Promise% is one of the 2
/// objects, and the table of the builtins holds the other 2 (`builtins::existing_function`).
pub(crate) struct PromiseCache {
    /// The shape of a new promise whose prototype is %Promise.prototype% (undefined: not known).
    first_shape: Cell<u64>,
    /// The shape of the last promise whose guards held by lookup and that has no own property,
    /// or `first_shape` (a promise can be made before the cache was emptied, so a guard cannot
    /// wait for the next new promise).
    plain: Cell<u64>,
    proto: Cell<u64>,
    /// The shape of `proto` at the last fill (undefined: no fill).
    proto_shape: Cell<u64>,
    constructor: Cell<Place>,
    then: Cell<Place>,
    ctor: Cell<u64>,
    ctor_shape: Cell<u64>,
    species: Cell<Place>,
    /// The builtin that `species` was filled for.
    species_id: Cell<Option<BuiltinId>>,
}

/// A field of a fast shape, and the function that the guard wants in it.
#[derive(Clone, Copy)]
struct Place {
    field: usize,
    /// [`Place::NONE`] has 0 here, which no field holds.
    want: u64,
}

impl Place {
    const NONE: Place = Place { field: 0, want: 0 };
}

impl PromiseCache {
    const fn new() -> PromiseCache {
        PromiseCache {
            first_shape: Cell::new(UNDEFINED),
            plain: Cell::new(UNDEFINED),
            proto: Cell::new(UNDEFINED),
            proto_shape: Cell::new(UNDEFINED),
            constructor: Cell::new(Place::NONE),
            then: Cell::new(Place::NONE),
            ctor: Cell::new(UNDEFINED),
            ctor_shape: Cell::new(UNDEFINED),
            species: Cell::new(Place::NONE),
            species_id: Cell::new(None),
        }
    }

    /// The cells that hold a cell of the heap.
    fn roots(&self) -> [&Cell<u64>; 6] {
        [
            &self.first_shape,
            &self.plain,
            &self.proto,
            &self.proto_shape,
            &self.ctor,
            &self.ctor_shape,
        ]
    }

    /// Empties the cache: no test hits.
    fn clear(&self) {
        for c in self.roots() {
            c.set(UNDEFINED);
        }
        for p in [&self.constructor, &self.then, &self.species] {
            p.set(Place::NONE);
        }
    }

    /// Finds the 3 places in the current realm. The guards call it when their lookups held. It
    /// looks nothing up if it did so for the same 2 shapes before (a key with no place then has
    /// none now). Not a GC point.
    #[cold]
    #[inline(never)]
    pub fn fill(&self, rt: &Runtime) {
        let proto = builtins::intrinsic(rt, IntrinsicId::PromisePrototype);
        let ctor = builtins::intrinsic(rt, IntrinsicId::Promise);
        if !kind::is_object(proto) || !kind::is_object(ctor) {
            return;
        }
        let (ps, cs) = (shape::shape_of(proto), shape::shape_of(ctor));
        if ps == self.proto_shape.get() && cs == self.ctor_shape.get() {
            return;
        }
        let place = |s: u64, key: u64, accessor: bool, want: Option<u64>| {
            let found = match want {
                Some(_) if key != UNDEFINED && !shape::is_dictionary(s) => {
                    crate::shape_cache::lookup(rt, s, key, crate::key::Probe::Bits)
                }
                _ => None,
            };
            match found {
                Some(f) if (f.details.attrs() & object::attr::ACCESSOR != 0) == accessor => Place {
                    field: f.index,
                    want: want.unwrap_or_default(),
                },
                _ => Place::NONE,
            }
        };
        let ids = builtins::promise_ids(rt);
        let function = |id: Option<BuiltinId>| builtins::existing_function(rt, id?);
        let species = crate::symbol::well_known(rt, crate::symbol::WellKnownSymbol::Species);
        let constructor = rt.atom(Atom::Constructor);
        self.proto.set(proto);
        self.proto_shape.set(ps);
        self.constructor
            .set(place(ps, constructor, false, Some(ctor)));
        let then = function(ids.map(|i| i.1));
        self.then.set(place(ps, rt.jobs.then_key(), false, then));
        self.ctor.set(ctor);
        self.ctor_shape.set(cs);
        let getter = function(ids.map(|i| i.0));
        self.species.set(place(cs, species, true, getter));
        self.species_id.set(ids.map(|i| i.0));
    }

    /// The shape of a new promise of the current realm's %Promise%, if it is known.
    #[inline]
    pub fn first_shape(&self) -> Option<u64> {
        Some(self.first_shape.get()).filter(|&s| s != UNDEFINED)
    }

    /// The shape of a new promise with the prototype `proto` (an object or null): the cached one,
    /// or `shape::initial_shape`, which fills the cache if `proto` is %Promise.prototype% of
    /// the current realm (SHAPE-CACHE, R35 B7). GC point.
    #[inline]
    pub fn shape_for(&self, rt: &Runtime, proto: u64) -> u64 {
        if let Some(s) = self.first_shape()
            && shape::proto(s) == proto
        {
            return s;
        }
        let s = shape::initial_shape(rt, proto, kind::SLOT_OBJECT, 0);
        if proto == builtins::intrinsic(rt, IntrinsicId::PromisePrototype) {
            self.first_shape.set(s);
            self.plain.set(s);
        }
        s
    }

    /// Notes the shape `s` of a promise whose prototype is the current realm's
    /// %Promise.prototype%, if the promise has no own property. Not a unique shape (the promise
    /// is the prototype of an object): it holds its promise, and this cache is a root.
    pub fn note_plain(&self, s: u64) {
        use shape::flag::{DICTIONARY, UNIQUE};
        if shape::flags(s) & (DICTIONARY | UNIQUE) == 0 && shape::count(s) == 0 {
            self.plain.set(s);
        }
    }

    /// True if the promise `p` has the shape of a promise that has no own property and the
    /// prototype %Promise.prototype% of the current realm. False says nothing here and in the
    /// next tests: the caller looks the property up.
    #[inline]
    pub fn is_plain(&self, p: u64) -> bool {
        shape::shape_of(p) == self.plain.get()
    }

    /// True if %Promise.prototype% has the data property `constructor` with the value %Promise%.
    #[inline]
    pub fn constructor_holds(&self) -> bool {
        Self::load(&self.proto, &self.proto_shape, &self.constructor).is_some_and(|(v, f)| v == f)
    }

    /// True if %Promise.prototype% has the data property `then` with the function that the
    /// tables install there.
    #[inline]
    pub fn then_holds(&self) -> bool {
        Self::load(&self.proto, &self.proto_shape, &self.then).is_some_and(|(v, f)| v == f)
    }

    /// True if %Promise% has the accessor `@@species` whose getter is the builtin `id`.
    #[inline]
    pub fn species_holds(&self, id: BuiltinId) -> bool {
        self.species_id.get() == Some(id)
            && Self::load(&self.ctor, &self.ctor_shape, &self.species)
                .is_some_and(|(pair, f)| crate::accessor::getter(pair) == f)
    }

    /// True if `v` is the function that the tables install as `Promise.prototype.then` (whatever
    /// the property holds now).
    #[inline]
    pub fn is_builtin_then(&self, v: u64) -> bool {
        self.then.get().want == v
    }

    /// (the value in the field `at` of `o`, the function that the guard wants there), or `None`
    /// with no place, or if the shape of `o` is not `shape` any more.
    #[inline(always)]
    fn load(o: &Cell<u64>, shape: &Cell<u64>, at: &Cell<Place>) -> Option<(u64, u64)> {
        let (o, s, at) = (o.get(), shape.get(), at.get());
        if at.want == 0 || shape::shape_of(o) != s {
            return None;
        }
        Some((crate::props::field_get(o, s, at.field), at.want))
    }
}

/// The state that a pair of resolving functions shares (CreateResolvingFunctions,
/// §27.2.1.3): the promise and `[[AlreadyResolved]]`.
pub(crate) mod resolving {
    pub const PROMISE: usize = 0;
    /// A boolean.
    pub const ALREADY_RESOLVED: usize = 1;
    pub const COUNT: usize = 2;
}

/// The state of a GetCapabilitiesExecutor function (NewPromiseCapability, §27.2.1.5).
pub(crate) mod executor {
    pub const RESOLVE: usize = 0;
    pub const REJECT: usize = 1;
    pub const COUNT: usize = 2;
}

/// An entry of the rejected list: a promise that was rejected while it had no handler
/// (HostPromiseRejectionTracker "reject"), and its neighbours. The list is doubly linked and
/// the promise points back at its entry ([`promise::REJECTED_ENTRY`]), so "handle" unlinks
/// the entry in O(1).
pub(crate) mod rejected {
    pub const PROMISE: usize = 0;
    /// The previous entry (undefined: first).
    pub const PREV: usize = 1;
    /// The next entry (undefined: last).
    pub const NEXT: usize = 2;
    pub const COUNT: usize = 3;
}

/// An async waiter of `Atomics.waitAsync` (TypedArray TA-4; `abi/typed.rs`): the promise of
/// the waiter with this id in the isolate's [`ep9_platform::waiters::Agent`]. The waiter list
/// holds the id only (Rust values); the promise lives here, in a chain from
/// [`JobState::async_waiters`], until a notify or the timeout resolves it.
pub(crate) mod async_waiter {
    /// The waiter id (a Number).
    pub const ID: usize = 0;
    /// The promise of the `{ async: true, value: promise }` result.
    pub const PROMISE: usize = 1;
    /// The next record of the chain (undefined: last).
    pub const NEXT: usize = 2;
    pub const COUNT: usize = 3;
}

/// The roots of the job state: the two lists (head and tail each), the list of the modules
/// whose async evaluation may still be pending (`module.rs`), the chain of async waiters and
/// the cached atom `then` ([`JobState::then_key`]).
/// Also state that is not a root (the trace skips it): the marks `settling_derived` (set by
/// each caller of `JobState::set_settling_derived`) and `resuming_await`, and the closure
/// slots (ASYNC-AWAIT-FAST). They sit here, behind the `Rc`, so `Runtime` keeps its size and
/// the offsets that handler code reads in it.
struct JobRoots {
    queue_head: Cell<u64>,
    queue_tail: Cell<u64>,
    rejected_head: Cell<u64>,
    rejected_tail: Cell<u64>,
    async_modules: Cell<u64>,
    async_waiters: Cell<u64>,
    /// The atom `then`, or undefined before its first use.
    then_key: Cell<u64>,
    promise_cache: PromiseCache,
    /// The shape of a GENERATOR object with a null prototype ([`generator_shape`]), or undefined
    /// before its first use.
    generator_shape: Cell<u64>,
    /// True while fast steps run in place of a host function that the spec steps call: in a
    /// job or not, each caller of `set_settling_derived` (`Cx::settle_derived` of
    /// PROMISE-SPECIES-FAST is one). It stands for that host frame, so [`js_on_stack`] is true
    /// there as in the call (a tracker hook gets the Error of a checkpoint with JS on the
    /// stack). It sits here, behind the `Rc`, for the reason in the doc of this struct.
    settling_derived: Cell<bool>,
    /// True while a reaction job resumes an async function or an async generator after an
    /// `await` with no closure (`Cx::resume_await`): it stands for the host frame of the
    /// closure that the job called before, so [`js_on_stack`] is true there as it was (a
    /// tracker hook that the resume runs gets the Error of a checkpoint with JS on the stack).
    resuming_await: Cell<bool>,
    /// The closure slots: the FunctionInfo of a built-in closure by its behaviour's address
    /// and its length, in a slot that a hash of the two picks ([`JobState::closure_info`]).
    closure_slots: [Cell<ClosureSlot>; CLOSURE_SLOTS],
}

/// The number of closure slots (a power of 2). Each one is 24 bytes.
const CLOSURE_SLOTS: usize = 64;

/// One closure slot: the behaviour's address and the `length` of a built-in closure, and its
/// FunctionInfo (a box of [`JobState`]'s map; null: an empty slot). The name is the
/// FunctionInfo's, compared at each hit.
#[derive(Clone, Copy)]
struct ClosureSlot {
    behaviour: usize,
    length: u32,
    info: *const FunctionInfo,
}

impl ClosureSlot {
    const EMPTY: ClosureSlot = ClosureSlot {
        behaviour: 0,
        length: 0,
        info: core::ptr::null(),
    };
}

/// The closure slot of a behaviour's address and a length (Fibonacci hashing of both).
fn closure_slot_index(behaviour: usize, length: u32) -> usize {
    let k = (behaviour as u64) ^ (u64::from(length) << 56);
    (k.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> (64 - CLOSURE_SLOTS.trailing_zeros())) as usize
}

impl JobRoots {
    fn trace(&self, t: &mut Tracer<'_>) {
        t.visit_bits(self.async_modules.get());
        t.visit_bits(self.async_waiters.get());
        t.visit_bits(self.then_key.get());
        for c in self.promise_cache.roots() {
            t.visit_bits(c.get());
        }
        t.visit_bits(self.generator_shape.get());
        #[cfg(test)]
        if NEGATIVE_CONTROL_UNTRACED_QUEUE.with(Cell::get) {
            return;
        }
        t.visit_bits(self.queue_head.get());
        t.visit_bits(self.queue_tail.get());
        t.visit_bits(self.rejected_head.get());
        t.visit_bits(self.rejected_tail.get());
    }
}

#[cfg(test)]
thread_local! {
    /// Test-only negative control (`tests::jobs`): the root source skips the lists, so the
    /// queued jobs are not roots.
    pub(crate) static NEGATIVE_CONTROL_UNTRACED_QUEUE: Cell<bool> = const { Cell::new(false) };
}

/// The key of a built-in closure's FunctionInfo: the behaviour's address, its `length` and
/// its name.
type ClosureKey = (usize, u32, String);

/// Per-isolate job and Promise state (`Runtime::jobs`).
pub(crate) struct JobState {
    roots: Rc<JobRoots>,
    /// The FunctionInfos of built-in closures (`Cx::new_builtin_closure`): one per behaviour,
    /// name and length, boxed so function cells can point at them; never freed while the
    /// isolate lives (`realm::new_host_function` would leak one per call).
    closures: RefCell<HashMap<ClosureKey, Box<FunctionInfo>>>,
    /// The embedder's HostPromiseRejectionTracker hook.
    tracker: Cell<Option<PromiseRejectionTracker>>,
    /// The isolate's agent of the process waiter list (TypedArray TA-4): its async waiters (ids
    /// and deadlines), its inbox and `[[CanBlock]]`. Rust values only; its drop removes the
    /// isolate's async waiters from the list.
    agent: ep9_platform::waiters::Agent,
}

impl JobState {
    /// The empty state, with its root source registered on `heap`. Runs in `Runtime::new`.
    pub fn new(heap: &Heap) -> JobState {
        let roots = Rc::new(JobRoots {
            queue_head: Cell::new(UNDEFINED),
            queue_tail: Cell::new(UNDEFINED),
            rejected_head: Cell::new(UNDEFINED),
            rejected_tail: Cell::new(UNDEFINED),
            async_modules: Cell::new(UNDEFINED),
            async_waiters: Cell::new(UNDEFINED),
            then_key: Cell::new(UNDEFINED),
            promise_cache: PromiseCache::new(),
            generator_shape: Cell::new(UNDEFINED),
            settling_derived: Cell::new(false),
            resuming_await: Cell::new(false),
            closure_slots: [const { Cell::new(ClosureSlot::EMPTY) }; CLOSURE_SLOTS],
        });
        let source = Rc::clone(&roots);
        heap.add_root_source(move |t| source.trace(t));
        JobState {
            roots,
            closures: RefCell::new(HashMap::new()),
            tracker: Cell::new(None),
            agent: ep9_platform::waiters::Agent::new(),
        }
    }

    /// The first record of the async-waiter chain ([`async_waiter`]), or undefined.
    pub fn async_waiters(&self) -> u64 {
        self.roots.async_waiters.get()
    }

    pub fn set_async_waiters(&self, v: u64) {
        self.roots.async_waiters.set(v);
    }

    /// The atom `then` (a root), or undefined before `Cx::then_key` filled it.
    pub fn then_key(&self) -> u64 {
        self.roots.then_key.get()
    }

    /// Sets the atom `then`. The cache has no place for a key that was not there.
    pub fn set_then_key(&self, v: u64) {
        self.roots.then_key.set(v);
        self.roots.promise_cache.clear();
    }

    pub fn promise_cache(&self) -> &PromiseCache {
        &self.roots.promise_cache
    }

    /// The isolate's waiter-list agent.
    pub fn agent(&self) -> &ep9_platform::waiters::Agent {
        &self.agent
    }

    pub fn queue_head(&self) -> u64 {
        self.roots.queue_head.get()
    }

    pub fn set_queue_head(&self, v: u64) {
        self.roots.queue_head.set(v);
    }

    pub fn queue_tail(&self) -> u64 {
        self.roots.queue_tail.get()
    }

    pub fn set_queue_tail(&self, v: u64) {
        self.roots.queue_tail.set(v);
    }

    /// Appends the job cell `j` to the queue: every kind has its NEXT at [`job::NEXT`]. Not a
    /// GC point.
    pub fn push(&self, rt: &Runtime, j: u64) {
        let tail = self.queue_tail();
        if tail == UNDEFINED {
            self.set_queue_head(j);
        } else {
            object::list_set(rt, tail, job::NEXT, j);
        }
        self.set_queue_tail(j);
    }

    /// Drops every queued job (a termination: no job runs after it, as V8 drops its
    /// microtask queue then).
    pub fn clear_queue(&self) {
        self.set_queue_head(UNDEFINED);
        self.set_queue_tail(UNDEFINED);
    }

    pub fn rejected_head(&self) -> u64 {
        self.roots.rejected_head.get()
    }

    pub fn set_rejected_head(&self, v: u64) {
        self.roots.rejected_head.set(v);
    }

    pub fn rejected_tail(&self) -> u64 {
        self.roots.rejected_tail.get()
    }

    pub fn set_rejected_tail(&self, v: u64) {
        self.roots.rejected_tail.set(v);
    }

    /// The modules that took the async path of Evaluate since the last termination
    /// (`module::note_async_module`): an ELEMENTS list `[n, m1 .. mn]`, or undefined. A
    /// termination drops the job queue, so it makes the pending ones aborted
    /// (`module::abort_async_modules`).
    pub fn async_modules(&self) -> u64 {
        self.roots.async_modules.get()
    }

    pub fn set_async_modules(&self, v: u64) {
        self.roots.async_modules.set(v);
    }

    pub fn tracker(&self) -> Option<PromiseRejectionTracker> {
        self.tracker.get()
    }

    pub fn set_tracker(&self, t: Option<PromiseRejectionTracker>) {
        self.tracker.set(t);
    }

    /// Sets the mark `settling_derived` (in the roots) to `on`; gives the value it had. Each
    /// caller puts that value back after its steps, also on an `Err` path (the mark may be on).
    pub fn set_settling_derived(&self, on: bool) -> bool {
        self.roots.settling_derived.replace(on)
    }

    /// The FunctionInfo of the built-in closure `behaviour` with `name` and `length` (made on
    /// first use; the box never moves or goes while the isolate lives). First its closure
    /// slot: a hit needs the same address and length, and the same name text. Else the map
    /// (a `String` key, made only here), which then fills the slot.
    pub fn closure_info(&self, behaviour: HostFn, name: &str, length: u32) -> *const FunctionInfo {
        let slot = &self.roots.closure_slots[closure_slot_index(behaviour as usize, length)];
        let s = slot.get();
        if s.behaviour == behaviour as usize && s.length == length && !s.info.is_null() {
            // SAFETY: a slot's info is a box of `closures`, which lives as long as the isolate.
            if unsafe { &*s.info }.name == name {
                return s.info;
            }
        }
        let key = (behaviour as usize, length, name.to_string());
        let mut map = self.closures.borrow_mut();
        let info: *const FunctionInfo = &**map
            .entry(key)
            .or_insert_with(|| Box::new(FunctionInfo::host(behaviour, name, length, false)));
        slot.set(ClosureSlot {
            behaviour: behaviour as usize,
            length,
            info,
        });
        info
    }

    /// Sets the mark `resuming_await` (in the roots) to `on`; gives the value it had
    /// (`Cx::resume_await` puts it back after the resume, on its `Err` path too).
    pub fn set_resuming_await(&self, on: bool) -> bool {
        self.roots.resuming_await.replace(on)
    }
}

/// The shape of a new GENERATOR object with the prototype `proto` (`shape::initial_shape`).
/// Each call of an async function makes one with a null prototype, so that shape is cached
/// (SHAPE-CACHE, R35 B7). It hangs on the PROTO_INFO of null, a root of the isolate, so it is
/// of no realm. GC point.
pub(crate) fn generator_shape(rt: &Runtime, proto: u64) -> u64 {
    let cached = &rt.jobs.roots.generator_shape;
    if proto == NULL && cached.get() != UNDEFINED {
        return cached.get();
    }
    let s = shape::initial_shape(rt, proto, kind::GENERATOR, 0);
    if proto == NULL {
        cached.set(s);
    }
    s
}

/// Empties the caches of the current realm: the promise cache ([`PromiseCache`]) and the
/// function shape caches (`shape::clear_realm_caches`, which has the reason). The 2 realm
/// switches call it. Not a GC point.
pub(crate) fn clear_realm_caches(rt: &Runtime) {
    rt.jobs.roots.promise_cache.clear();
    shape::clear_realm_caches(rt);
}

/// True if JS is on the VM stack, or fast steps run in place of a host function that the spec
/// steps call (the mark `settling_derived`: `Cx::settle_derived` and each other caller of
/// `JobState::set_settling_derived`), or a reaction job resumes an async function or an async
/// generator after an `await` (`Cx::resume_await`): each mark stands for that host frame.
/// The test of the steps that need an empty JS stack (`Cx::perform_microtask_checkpoint`,
/// `Cx::cleanup_finalization_registries`, and the checkpoint of a module run).
pub(crate) fn js_on_stack(rt: &Runtime) -> bool {
    !rt.stack().fp().is_null()
        || rt.jobs.roots.settling_derived.get()
        || rt.jobs.roots.resuming_await.get()
}

// ---- WeakRef (M4-P4 WEAKREF): ClearKeptObjects and the cleanup-job hook ----------------------
//
// The WeakRef state is not here: the kept list, the registry chain and the cleanup flag are
// `Runtime::kept_objects` (`weakref.rs`), heap cells behind their own root source. The job
// loop runs the two job-end steps through `Cx` (`abi/weakref.rs`), in the order of
// 07-runtime.md "Job order" (promise jobs, then ClearKeptObjects, then the
// FinalizationRegistry cleanup). As HTML's microtask checkpoint and node v24.22.1, a target
// stays alive through every job of one checkpoint:
//
//   queue empty ──> Cx::clear_kept_objects                (ClearKeptObjects, §9.10.1), then
//                   Cx::cleanup_finalization_registries   (the cleanup jobs, §9.5.4, §9.13.1);
//                   the jobs a callback queued run next, in the same checkpoint
//
// A GC only notes that a target died (the weak source of `weakref.rs`); no callback and no JS
// runs during a GC. The cleanup jobs are not records in this queue: a callback runs when the
// hook finds a registry with an empty cell.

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
//!                                              home realm: the realm of the derived promises
//!                                              ([`Derived`])
//!                                              resuming_await: a mark, no root ([`js_on_stack`])
//!                                              closure slots: (address, length) -> FunctionInfo
//!   agent:    the waiter-list agent (`ep9_platform::waiters::Agent`: inbox, [[CanBlock]])
//!   closures: one FunctionInfo per (behaviour, name, length), boxed, never freed
//!   tracker:  IsolateConfig::promise_rejection_tracker
//!
//! a Promise    SLOT_OBJECT, ObjectClass::Promise, slots [`promise`]: 3
//! a derived    the same with 6 slots ([`Derived`]): a promise that `then` made. It is its own
//! promise      reaction, its own jobs and its own reaction on a thenable (SELF-REACTION)
//! a record     SLOT_OBJECT, ObjectClass::PromiseReaction, null prototype; JS never sees one:
//!              the state of a pair of resolving functions ([`resolving`]), the state of a
//!              capability executor ([`executor`]), an entry of the rejected list
//!              ([`rejected`]), an async waiter ([`async_waiter`]), or closure data of the
//!              builtins
//! a reaction   an ELEMENTS list of [`reaction::COUNT`] (one cell; JS never sees one); when its
//!              promise settles it becomes its own job (REACTION-IS-JOB)
//! a job        such a reaction, or an ELEMENTS list of [`job::COUNT`] (one cell; JS never
//!              sees one)
//! an entry     what stands in a reaction list or in the queue: a derived promise, a reaction or
//!              a job ([`Entry`])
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
use crate::frame::{NULL, UNDEFINED, int32_bits};
use crate::kinds::{self as kind, cell_kind};
use crate::runtime::{Atom, Runtime};
use crate::unit::FunctionInfo;
use crate::{object, shape};

/// The internal slots of a Promise object (§27.2.6 table 89).
///
/// ```text
///                  0 FLAGS   1 RESULT   2 REACTIONS          3 NEXT   4 HANDLER    5 ARGUMENT
///   a promise      state     value      the newest entry
///   a derived one  + role    value      the newest entry     next     onFulfilled  onRejected   WAIT
///                                                            entry    handler      argument     a reaction job
///                                                                     thenable     its `then`   THENABLE
/// ```
pub(crate) mod promise {
    /// An int32: the `[[PromiseState]]` in [`STATE_MASK`] ([`PENDING`], [`FULFILLED`] or
    /// [`REJECTED`]), `[[PromiseIsHandled]]` ([`HANDLED`]), and the role of a derived promise
    /// ([`ROLE_MASK`]).
    pub const FLAGS: usize = 0;
    /// `[[PromiseResult]]`.
    pub const RESULT: usize = 1;
    /// `[[PromiseFulfillReactions]]` and `[[PromiseRejectReactions]]`: the NEWEST entry of the
    /// chain ([`super::Entry`]; undefined: none). Each entry's NEXT is the one that was added
    /// before it (V8 `reactions_or_result`, which is reversed too), so an append reads no other
    /// entry; `settle` turns the chain round.
    pub const REACTIONS: usize = 2;
    /// After a rejection with no handler: the promise's entry in the rejected list (undefined:
    /// none), so a handler unlinks it in O(1). It shares the slot of [`REACTIONS`], which a
    /// settled promise no longer uses (`settle` clears it before it sets this).
    pub const REJECTED_ENTRY: usize = 2;
    pub const COUNT: usize = 3;
    /// A derived promise ([`super::Derived`]): the next entry of the list or of the queue that it
    /// stands in (undefined: last), the entry [`super::job::NEXT`] of a cell.
    pub const NEXT: usize = 3;
    /// A derived promise: see the table.
    pub const HANDLER: usize = 4;
    /// A derived promise: see the table.
    pub const ARGUMENT: usize = 5;
    pub const DERIVED_COUNT: usize = 6;

    pub const PENDING: i32 = 0;
    pub const FULFILLED: i32 = 1;
    pub const REJECTED: i32 = 2;
    /// The bits of the state in [`FLAGS`].
    pub const STATE_MASK: i32 = 3;
    /// `[[PromiseIsHandled]]` in [`FLAGS`].
    pub const HANDLED: i32 = 1 << 2;
    /// What a derived promise is for a list or for the queue now, in [`FLAGS`].
    pub const ROLE_MASK: i32 = 7 << 4;
    /// In no list and in no queue.
    pub const NONE: i32 = 0;
    /// The reaction of a pending promise, in its list. With HANDLER and ARGUMENT undefined it
    /// only passes that promise's result on.
    pub const WAIT: i32 = 1 << 4;
    /// In the queue: NewPromiseReactionJob for the Fulfill half ([`super::job::FULFILL_REACTION`]).
    pub const FULFILL: i32 = 2 << 4;
    /// In the queue: the same for the Reject half.
    pub const REJECT: i32 = 3 << 4;
    /// In the queue: NewPromiseResolveThenableJob of the promise itself
    /// ([`super::job::THENABLE`]).
    pub const THENABLE: i32 = 4 << 4;
    /// The role of a reaction job.
    pub(crate) const fn reaction(reject: bool) -> i32 {
        if reject { REJECT } else { FULFILL }
    }
}

/// The slots cell of the promise `p` if it has the cells of a promise with at least `count`
/// slots: a SLOT_OBJECT of class Promise (so no engine object of `array_buffer.rs`, which has
/// another class) whose slots word is an ELEMENTS cell of that length. Any Value. An object keeps
/// its slots cell and the cell its length, so the answer holds while `p` lives. Not a GC point.
#[inline]
fn promise_slots(p: u64, count: usize) -> Option<CellPtr> {
    if object::slot_class(p) != Some(ObjectClass::Promise.id()) {
        return None;
    }
    let s = object::rd(object::cell(p), object::slot_obj::SLOTS);
    (cell_kind(s) == kind::ELEMENTS.get() && object::list_len(s) >= count).then(|| object::cell(s))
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
    /// The fields of `p`. The direct path needs the cells of a promise ([`promise_slots`]). An
    /// embedder makes such objects too, with any slot count and any slot values: for a promise
    /// with too few slots each access goes through the checked functions of `object.rs`, which
    /// panic as before. Panics in every build if `p` is no promise: the flags have more than the
    /// state, so a word of another object (a buffer's table index 5) can look like a settled
    /// promise. Not a GC point.
    #[inline]
    pub fn of(p: u64) -> PromiseFields {
        let slots = promise_slots(p, promise::COUNT);
        if slots.is_none() {
            check_class(p);
        }
        PromiseFields { promise: p, slots }
    }

    /// Field `i`, a constant of [`promise`] below [`promise::COUNT`].
    #[inline(always)]
    pub fn get(self, i: usize) -> u64 {
        debug_assert!(i < promise::COUNT);
        match self.slots {
            Some(c) => object::rd(c, object::elems::DATA + 8 * i),
            None => self.get_checked(i),
        }
    }

    /// Stores field `i`, a constant of [`promise`] below [`promise::COUNT`] (barriered).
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

    /// [`promise::FLAGS`]. Panics in every build if it is not an int32 (an object of class
    /// Promise that an embedder made and did not fill).
    #[inline]
    fn flags(self) -> i32 {
        crate::runtime::val(self.get(promise::FLAGS))
            .as_int32()
            .expect("[[PromiseState]] is an int32")
    }

    /// `[[PromiseState]]`. Panics in every build if the slot holds none of the 3 states.
    #[inline]
    pub fn state(self) -> i32 {
        let s = self.flags() & promise::STATE_MASK;
        if s == promise::STATE_MASK {
            forged_state();
        }
        s
    }

    /// Makes the state of a pending promise `state`; the other flags stay.
    #[inline]
    pub fn set_state(self, rt: &Runtime, state: i32) {
        let f = self.flags() & !promise::STATE_MASK | state;
        self.set(rt, promise::FLAGS, int32_bits(f));
    }

    /// The newest entry of the list of a pending promise, or undefined, for the NEXT of a new
    /// entry. Panics for a value that is no entry ([`Entry::from_field`]).
    #[inline]
    pub fn newest(self) -> u64 {
        Entry::from_field(self.get(promise::REACTIONS)).map_or(UNDEFINED, Entry::bits)
    }

    /// `[[PromiseIsHandled]]`: false too if the slot holds no int32.
    #[inline]
    pub fn is_handled(self) -> bool {
        crate::runtime::val(self.get(promise::FLAGS))
            .as_int32()
            .is_some_and(|f| f & promise::HANDLED != 0)
    }

    /// Sets `[[PromiseIsHandled]]` to true. It reads the flags again: a tracker hook may have run
    /// since the caller's last read.
    #[inline]
    pub fn set_handled(self, rt: &Runtime) {
        let f = self.flags();
        if f & promise::HANDLED == 0 {
            self.set(rt, promise::FLAGS, int32_bits(f | promise::HANDLED));
        }
    }
}

#[cold]
#[inline(never)]
fn check_class(p: u64) {
    let is_promise = object::slot_class(p) == Some(ObjectClass::Promise.id());
    assert!(
        is_promise,
        "a promise operation on an object that is no promise"
    );
}

#[cold]
#[inline(never)]
fn forged_state() -> ! {
    panic!("a forged promise state: the slot holds a value that the VM did not store")
}

/// A derived promise: the promise that `then` made for a promise of the home realm
/// (`Cx::perform_promise_then_derived`), with [`promise::DERIVED_COUNT`] slots.
///
/// SELF-REACTION. Only one reaction ever resolves such a promise d, and d waits for one thing at a
/// time. So d stands in the lists itself: no reaction cell and no job cell.
///
/// ```text
///   d = p.then(f, r)
///     p pending  ──> WAIT in p's list ──p settles──> FULFILL or REJECT in the queue
///     p settled  ──────────────────────────────────> FULFILL or REJECT in the queue
///   the job      NONE; calls f or r (undefined: passes the argument on), then resolves d:
///     a plain value              ──> d is settled
///     an object with a `then`    ──> THENABLE in the queue
///   the job      NONE; the thenable is a plain promise t ──> WAIT in t's list, or in the queue
///                (`Cx::thenable_job_shortcut`), with no handlers; else the spec steps
/// ```
///
/// - d is in one list or in the queue at most: only the steps of the job that took d out of the
///   queue put it into the next place (a [`Derived`] that they pass on), never a step that only
///   knows the promise.
/// - The capability is d with the resolving functions of the home realm
///   ([`JobState::home_realm`]), which are not made (PROMISE-SPECIES-FAST).
/// - A job clears NEXT, HANDLER and ARGUMENT when it starts, so a settled promise keeps no handler
///   and no neighbour alive.
/// - An embedder can write each slot (`Cx::set_slot`). So a value that leads to a load or a store
///   is tested at each use: an entry of a list by [`Entry::from_field`], the head of the queue by
///   `Cx::dequeue`. A handler that is not callable gives the TypeError of its call.
#[derive(Clone, Copy)]
pub(crate) struct Derived {
    promise: u64,
    /// Its slots cell, of [`promise::DERIVED_COUNT`] entries at least.
    slots: CellPtr,
}

impl Derived {
    /// `v` as a derived promise, if it has the cells of one. Any Value. Not a GC point.
    #[inline]
    pub fn of(v: u64) -> Option<Derived> {
        let slots = promise_slots(v, promise::DERIVED_COUNT)?;
        Some(Derived { promise: v, slots })
    }

    /// A new pending promise of the shape `s` (`PromiseCache::shape_for`) in the role `role`, with
    /// its NEXT, HANDLER and ARGUMENT: its bits. The caller links it. GC point.
    pub fn alloc(rt: &Runtime, s: u64, role: i32, next: u64, handler: u64, argument: u64) -> u64 {
        // The order of the constants of `promise`.
        let fields: [u64; promise::DERIVED_COUNT] = [
            int32_bits(promise::PENDING | role),
            UNDEFINED,
            UNDEFINED,
            next,
            handler,
            argument,
        ];
        object::new_slot_object_from(rt, s, ObjectClass::Promise.id(), fields)
    }

    pub fn promise(self) -> u64 {
        self.promise
    }

    #[inline(always)]
    fn get(self, i: usize) -> u64 {
        debug_assert!(i < promise::DERIVED_COUNT);
        object::rd(self.slots, object::elems::DATA + 8 * i)
    }

    #[inline(always)]
    fn set(self, rt: &Runtime, i: usize, v: u64) {
        debug_assert!(i < promise::DERIVED_COUNT);
        object::wr(&rt.heap, self.slots, object::elems::DATA + 8 * i, v);
    }

    /// The flags; 0 for a value that is no int32, which is no role.
    #[inline]
    fn flags(self) -> i32 {
        crate::runtime::val(self.get(promise::FLAGS))
            .as_int32()
            .unwrap_or(0)
    }

    #[inline]
    fn role(self) -> i32 {
        self.flags() & promise::ROLE_MASK
    }

    #[inline]
    fn set_role(self, rt: &Runtime, role: i32) {
        let f = self.flags() & !promise::ROLE_MASK | role;
        self.set(rt, promise::FLAGS, int32_bits(f));
    }

    /// The start of its job: gives (role, HANDLER, ARGUMENT) and clears them. The promise is old if
    /// it waited for long, and a minor GC keeps what a remembered old cell holds.
    pub fn start(self, rt: &Runtime) -> (i32, u64, u64) {
        let job = (
            self.role(),
            self.get(promise::HANDLER),
            self.get(promise::ARGUMENT),
        );
        self.set_role(rt, promise::NONE);
        self.set(rt, promise::HANDLER, UNDEFINED);
        self.set(rt, promise::ARGUMENT, UNDEFINED);
        job
    }

    /// The next role of a promise whose job runs ([`Derived::start`] gave its fields). The caller
    /// links it. Not a GC point.
    pub fn restart(self, rt: &Runtime, role: i32, next: u64, handler: u64, argument: u64) {
        debug_assert!(self.role() == promise::NONE && self.get(promise::NEXT) == UNDEFINED);
        self.set(rt, promise::NEXT, next);
        self.set(rt, promise::HANDLER, handler);
        self.set(rt, promise::ARGUMENT, argument);
        self.set_role(rt, role);
    }
}

/// A list with the entries of a job ([`job`]): an ELEMENTS cell of [`job::COUNT`] entries at least,
/// which [`Entry::from_queue`] and [`Entry::from_field`] tested. A list keeps its length.
#[derive(Clone, Copy)]
pub(crate) struct JobCell(u64);

impl JobCell {
    /// Entry `i`, a constant of [`job`].
    #[inline(always)]
    pub fn get(self, i: usize) -> u64 {
        debug_assert!(i < job::COUNT && object::list_len(self.0) >= job::COUNT);
        object::rd(object::cell(self.0), object::elems::DATA + 8 * i)
    }

    /// Stores entry `i`, a constant of [`job`] (barriered).
    #[inline(always)]
    fn set(self, rt: &Runtime, i: usize, v: u64) {
        debug_assert!(i < job::COUNT && object::list_len(self.0) >= job::COUNT);
        let off = object::elems::DATA + 8 * i;
        object::wr(&rt.heap, object::cell(self.0), off, v);
    }
}

/// An entry of the reaction list of a promise, or of the job queue: 2 forms, each with a NEXT.
#[derive(Clone, Copy)]
pub(crate) enum Entry {
    /// A [`Reaction`] or a job. In a reaction list: a reaction.
    Cell(JobCell),
    /// A derived promise.
    Derived(Derived),
}

impl Entry {
    /// The entry that a field of a reaction list holds (a promise's REACTIONS, or the NEXT of an
    /// entry), or `None` for undefined. An embedder can write the slots of a promise
    /// (`Cx::set_slot`), so every value that is no pending reaction ([`reaction::PENDING`]) and no
    /// derived promise in the role WAIT panics in every build: a field of an entry is then always
    /// inside its cell. Not a GC point.
    #[inline]
    pub fn from_field(v: u64) -> Option<Entry> {
        if v == UNDEFINED {
            return None;
        }
        if cell_kind(v) == kind::ELEMENTS.get() {
            if object::list_len(v) != reaction::COUNT
                || Reaction(v).get(reaction::KIND) != int32_bits(reaction::PENDING)
            {
                forged_reaction();
            }
            return Some(Entry::Cell(JobCell(v)));
        }
        match Derived::of(v) {
            Some(d) if d.role() == promise::WAIT => Some(Entry::Derived(d)),
            _ => forged_reaction(),
        }
    }

    /// The job at the head of the queue: a list with the entries of a job, or a derived promise. The
    /// NEXT of a derived promise is a slot, so this panics for any other value in every build.
    /// `Cx::run_job` tests the kind. Not a GC point.
    #[inline]
    pub fn from_queue(v: u64) -> Entry {
        if cell_kind(v) == kind::ELEMENTS.get() {
            if object::list_len(v) < job::COUNT {
                forged_reaction();
            }
            return Entry::Cell(JobCell(v));
        }
        match Derived::of(v) {
            Some(d) => Entry::Derived(d),
            None => forged_reaction(),
        }
    }

    #[inline(always)]
    pub fn bits(self) -> u64 {
        match self {
            Entry::Cell(c) => c.0,
            Entry::Derived(d) => d.promise,
        }
    }

    #[inline(always)]
    pub fn next(self) -> u64 {
        match self {
            Entry::Cell(c) => c.get(job::NEXT),
            Entry::Derived(d) => d.get(promise::NEXT),
        }
    }

    #[inline(always)]
    pub fn set_next(self, rt: &Runtime, v: u64) {
        match self {
            Entry::Cell(c) => c.set(rt, job::NEXT, v),
            Entry::Derived(d) => d.set(rt, promise::NEXT, v),
        }
    }

    /// Gives the NEXT of this entry and sets it to undefined, which is no cell (E1: no barrier).
    #[inline(always)]
    pub fn take_next(self) -> u64 {
        let (c, i) = match self {
            Entry::Cell(c) => (object::cell(c.0), job::NEXT),
            Entry::Derived(d) => (d.slots, promise::NEXT),
        };
        let off = object::elems::DATA + 8 * i;
        let next = object::rd(c, off);
        object::init(c, off, UNDEFINED);
        next
    }

    /// Makes this entry of a list the job of its Fulfill half, or of its Reject half with
    /// `reject`, with `argument`. Its NEXT stays. The entry may be old, so each store of a cell
    /// has its barrier. Not a GC point.
    #[inline]
    pub fn into_job(self, rt: &Runtime, reject: bool, argument: u64) {
        match self {
            Entry::Cell(c) => Reaction::from_job(c).into_job(rt, reject, argument),
            Entry::Derived(d) => {
                // HANDLER holds onFulfilled, and ARGUMENT onRejected, while it waits.
                if reject {
                    d.set(rt, promise::HANDLER, d.get(promise::ARGUMENT));
                }
                d.set(rt, promise::ARGUMENT, argument);
                d.set_role(rt, promise::reaction(reject));
            }
        }
    }

    /// Makes the entry of a thenable job that runs a reaction on the thenable, with no handlers
    /// (`Cx::wait_for`): in the list of the thenable before `next` (`half` = `None`), or as the job
    /// of its Fulfill or Reject half (`Some(reject)`) with `argument`. A cell takes `home`, the
    /// realm record of its capability; a derived promise has the home realm. The caller links it.
    /// Not a GC point.
    pub fn restart(self, rt: &Runtime, half: Option<bool>, home: u64, next: u64, argument: u64) {
        match self {
            Entry::Cell(c) => {
                let kind = half.map_or(reaction::PENDING, job::reaction);
                Reaction::from_job(c).restart(rt, kind, home, next, argument);
            }
            Entry::Derived(d) => {
                let role = half.map_or(promise::WAIT, promise::reaction);
                d.restart(rt, role, next, UNDEFINED, argument);
            }
        }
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
    /// ([`super::Entry::from_field`]). In a job: its kind, the same entry as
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
    /// The next entry of the list of the promise (undefined: last). In a job: the next job of
    /// the queue, the same entry as [`super::job::NEXT`].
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
///   PENDING   ...     ...     ...     next entry      f             r             in the promise
///   job kind  ...     ...     ...     next job        f or r        value/reason  in the queue
/// ```
#[derive(Clone, Copy)]
pub(crate) struct Reaction(u64);

impl Reaction {
    /// A new cell with these fields, in the order of the constants of [`reaction`]: a pending
    /// reaction (`kind` = [`reaction::PENDING`]) with the 2 handlers, or the job of a reaction of
    /// a promise that is settled already (`kind` = [`job::reaction`]) with the handler of its half
    /// and the argument. `capability` = `[promise, resolve, reject]`, `next` = its NEXT. GC point.
    #[inline]
    pub fn make(
        rt: &Runtime,
        kind: i32,
        capability: [u64; 3],
        next: u64,
        handler: u64,
        last: u64,
    ) -> Self {
        let [promise, resolve, reject] = capability;
        let kind = int32_bits(kind);
        let fields: [u64; reaction::COUNT] = [kind, promise, resolve, reject, next, handler, last];
        Reaction(object::new_list_of(rt, fields))
    }

    /// Makes this reaction the job of its Fulfill half, or of its Reject half with `reject`,
    /// with `argument`. The cell may be old, so each store has its barrier. Not a GC point.
    fn into_job(self, rt: &Runtime, reject: bool, argument: u64) {
        // HANDLER is the slot of ON_FULFILLED: the Fulfill half has its handler there already.
        if reject {
            self.set(rt, reaction::HANDLER, self.get(reaction::ON_REJECTED));
        }
        self.set(rt, reaction::ARGUMENT, argument);
        self.set(rt, reaction::KIND, int32_bits(job::reaction(reject)));
    }

    /// The cell of a THENABLE job that runs, as the reaction that its shortcut adds
    /// (JOB-CELL-REUSE; `Cx::promise_resolve_thenable_job_in`): the capability is its promise A
    /// ([`reaction::PROMISE`] is the same entry) with the realm record `home`, and it has no
    /// handlers. `kind` and `last` are those of [`Reaction::make`]. The caller owns the cell: it
    /// left the queue, and nothing else holds it. Not a GC point.
    pub fn restart(self, rt: &Runtime, kind: i32, home: u64, next: u64, last: u64) {
        const { assert!(reaction::PROMISE == job::A) }
        debug_assert!(self.get(reaction::NEXT) == UNDEFINED);
        debug_assert!(self.get(reaction::ON_FULFILLED) == UNDEFINED);
        self.set(rt, reaction::KIND, int32_bits(kind));
        self.set(rt, reaction::RESOLVE, home);
        self.set(rt, reaction::REJECT, home);
        self.set(rt, reaction::NEXT, next);
        self.set(rt, reaction::ON_REJECTED, last);
    }

    /// The reaction that `j` is: a job of kind [`job::reaction`] or [`job::THENABLE`], or an entry of
    /// a reaction list. Panics in every build if the list has another length.
    #[inline]
    pub fn from_job(j: JobCell) -> Reaction {
        if object::list_len(j.0) != reaction::COUNT {
            forged_reaction();
        }
        Reaction(j.0)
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
/// made at each `await` step, and a slot object would be two cells). A derived promise in the
/// queue is a job too, with no such list ([`Entry`]).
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
    /// C = its `then`. Its list has [`super::reaction::COUNT`] entries: the job of the shortcut
    /// makes it the reaction on the thenable ([`super::Reaction::restart`]).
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

    /// The function that the tables install as `Promise.prototype.then`, if the property holds it
    /// now ([`PromiseCache::then_holds`]).
    #[inline]
    pub fn builtin_then(&self) -> Option<u64> {
        Self::load(&self.proto, &self.proto_shape, &self.then)
            .filter(|(v, f)| v == f)
            .map(|(v, _)| v)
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
    /// [`JobState::home_realm`].
    home_realm: Cell<u64>,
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
        t.visit_bits(self.home_realm.get());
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
            home_realm: Cell::new(UNDEFINED),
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

    /// The realm of the derived promises ([`Derived`]): the first realm of the isolate, or
    /// undefined before it made one. `then` makes them only in the realm of the tables' functions
    /// (`Cx::promise_species_is_intrinsic`), so one realm is enough, and a derived promise needs
    /// no slot for it. An embedder's call in another realm takes a reaction cell: this root must
    /// not keep a realm that can be collected.
    pub fn home_realm(&self) -> u64 {
        self.roots.home_realm.get()
    }

    /// True if `realm`, the current realm, is the home realm. The first call in the realm that
    /// `is_first` takes makes it so.
    #[inline]
    pub fn is_home_realm(&self, realm: u64, is_first: impl FnOnce() -> bool) -> bool {
        let home = &self.roots.home_realm;
        if home.get() == UNDEFINED && is_first() {
            home.set(realm);
        }
        home.get() == realm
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

    /// Appends the job `j` to the queue ([`Entry`]). Not a GC point.
    pub fn push(&self, rt: &Runtime, j: u64) {
        self.splice(rt, j, j);
    }

    /// Appends the jobs `first` .. `last`, which their NEXT entries link. Not a GC point.
    pub fn splice(&self, rt: &Runtime, first: u64, last: u64) {
        let tail = self.queue_tail();
        if tail == UNDEFINED {
            self.set_queue_head(first);
        } else {
            Entry::from_queue(tail).set_next(rt, first);
        }
        self.set_queue_tail(last);
    }

    /// Drops every queued job (a termination: no job runs after it, as V8 drops its
    /// microtask queue then). It cuts the chain: JS can hold a derived promise that stood in it,
    /// and its NEXT would keep the jobs behind it. Not a GC point.
    pub fn clear_queue(&self) {
        let mut j = self.queue_head();
        self.set_queue_head(UNDEFINED);
        self.set_queue_tail(UNDEFINED);
        #[cfg(test)]
        if NEGATIVE_CONTROL_UNTRACED_QUEUE.with(Cell::get) {
            // The jobs may be freed cells.
            j = UNDEFINED;
        }
        while j != UNDEFINED {
            j = Entry::from_queue(j).take_next();
        }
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
/// shape caches (`shape::clear_realm_caches`, which has the reason). The 2 realm switches call
/// it. Not a GC point.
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

//! The microtask job queue and the per-isolate Promise state (owner P4-PROMISE; RT-9). The
//! promise algorithms themselves are `Cx` methods in `abi/jobs.rs`; this file holds the state
//! they share and the layouts of their heap records.
//!
//! ```text
//! Runtime::jobs: JobState
//!   roots (a heap root source, as symbol.rs):  the queue: job, job, job ..  ([`JobQueue`])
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
//!                                              context, direct, attention: ASYNC-CONTEXT below
//!   agent:    the waiter-list agent (`ep9_platform::waiters::Agent`: inbox, [[CanBlock]])
//!   closures: one FunctionInfo per (behaviour, name, length), boxed, never freed
//!   tracker:  IsolateConfig::promise_rejection_tracker
//!
//! a Promise    SLOT_OBJECT, ObjectClass::Promise, slots [`promise`]: 3
//! a derived    the same with 6 slots ([`Derived`]): a promise that `then` made. It is its own
//! promise      reaction and its own reaction on a thenable (SELF-REACTION)
//! a record     SLOT_OBJECT, ObjectClass::PromiseReaction, null prototype; JS never sees one:
//!              the state of a pair of resolving functions ([`resolving`]), the state of a
//!              capability executor ([`executor`]), an entry of the rejected list
//!              ([`rejected`]), an async waiter ([`async_waiter`]), or closure data of the
//!              builtins
//! a reaction   an ELEMENTS list of [`reaction::COUNT`] (one cell; JS never sees one)
//! an entry     what stands in a reaction list: a derived promise, a reaction, or an async function
//!              or async generator object that waits in an `await` ([`Entry`]); a wait of a host
//!              flow ([`HostWait`]); a reaction that was made in an async context ([`Rare`])
//! a job        4 words of the queue, no cell ([`Job`])
//! ```
//!
//! Every list but the queue is a chain of heap records (plan rule 8): no Rust `Vec` holds a Value.
//! The queue is Rust memory that a root source traces, as the VM stack is. The other roots are
//! `Cell<u64>`s that the same source traces. A store into a root takes no barrier (E3); a store
//! into a record goes through `object::slot_set` or `object::list_set` (barriered).
//!
//! A reaction holds both halves of one `then` (§27.2.5.4.1 PerformPromiseThen appends a
//! fulfill and a reject reaction together, so one list of pairs keeps both lists' order).
//!
//! ASYNC-CONTEXT. One value of the isolate ([`JobState::context`]; undefined: none) goes with each reaction
//! and each job from the place that makes it to the place that runs it (V8: the
//! ContinuationPreservedEmbedderData). `node:async_hooks` keeps the stores of a program there.
//!
//! ```text
//!   no context (the usual world)      the forms above, and no test more: `direct` stands in place of the switch
//!                                     of the fast paths, `attention` in place of the count of the async waiters
//!   context c, await p                the same entry with the same NEXT; c is in `genf::RESUME_MODE` of the object,
//!                                     which is free while it waits ([`Waiting::context`]: a cell there says it)
//!   context c, p.then(f)              the same entry, alone in the list of p: its NEXT is the mark [`IN_CONTEXT`],
//!                                     and c is in its RESULT, which is free while it is pending
//!   behind another entry of p         `then`, and an object that a program can hold: a reaction cell with one
//!                                     field more, c ([`reaction::CONTEXT`])
//!   its job, and each job made in c   two places of the queue: [Context c] [the job]
//!   the job loop                      [Context c] is a rare kind: c is set until a job comes with no context
//!
//!   the list of p ──> newer entries ──> d, in c     d.NEXT = the mark, never a cell: a loop that knows nothing of
//!                                                   contexts takes d, makes its job, and finds the mark
//!                                                   where the next entry would be (`Cx::trigger_rest`)
//! ```

mod ring;

use core::cell::{Cell, RefCell, UnsafeCell};
use core::hash::{BuildHasherDefault, Hasher};
use std::collections::HashMap;
use std::rc::Rc;

use ep9_bytecode::same_text;
use ep9_heap::{CellPtr, Heap, RootPass, Tracer};

use crate::abi::{HostFn, HostStep, ObjectClass, PromiseHook, PromiseRejectionTracker};
use crate::builtins::{self, BuiltinId, IntrinsicId};
use crate::frame::{NULL, UNDEFINED, int32_bits};
use crate::kinds::{self as kind, cell_kind};
use crate::runtime::{Atom, Runtime, val};
use crate::unit::FunctionInfo;
use crate::{object, shape};
use ring::Ring;

/// The internal slots of a Promise object (§27.2.6 table 89).
///
/// ```text
///                  0 FLAGS   1 RESULT   2 REACTIONS          3 NEXT   4 HANDLER    5 ARGUMENT
///   a promise      state     value      the newest entry
///   a derived one  + role    value      the newest entry     next     onFulfilled  onRejected   WAIT
///                                                            entry
/// ```
pub(crate) mod promise {
    /// An int32: the `[[PromiseState]]` in [`STATE_MASK`] ([`PENDING`], [`FULFILLED`] or
    /// [`REJECTED`]), `[[PromiseIsHandled]]` ([`HANDLED`]), `[[AlreadyResolved]]` of its first
    /// resolving functions ([`RESOLVED`]), and the role of a derived promise ([`ROLE_MASK`]).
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
    /// A derived promise ([`super::Derived`]): the next entry of the list that it stands in
    /// (undefined: last), the entry [`super::reaction::NEXT`] of a cell.
    pub const NEXT: usize = 3;
    /// A derived promise that waits: onFulfilled (undefined: empty).
    pub const HANDLER: usize = 4;
    /// A derived promise that waits: onRejected (undefined: empty).
    pub const ARGUMENT: usize = 5;
    pub const DERIVED_COUNT: usize = 6;

    pub const PENDING: i32 = 0;
    pub const FULFILLED: i32 = 1;
    pub const REJECTED: i32 = 2;
    /// The bits of the state in [`FLAGS`].
    pub const STATE_MASK: i32 = 3;
    /// `[[PromiseIsHandled]]` in [`FLAGS`].
    pub const HANDLED: i32 = 1 << 2;
    /// `[[AlreadyResolved]]` of the first pair of resolving functions, in [`FLAGS`]
    /// (`Cx::resolving_function`): the promise itself is what the two functions share. Any later pair
    /// of the same promise has a record ([`super::resolving`]).
    pub const RESOLVED: i32 = 1 << 3;
    /// What a derived promise is for a list now, in [`FLAGS`].
    pub const ROLE_MASK: i32 = 1 << 4;
    /// In no list.
    pub const NONE: i32 = 0;
    /// The reaction of a pending promise, in its list. With HANDLER and ARGUMENT undefined it
    /// only passes that promise's result on.
    pub const WAIT: i32 = 1 << 4;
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

    /// The fields of `p` if it has the cells of a promise. Any Value. Not a GC point.
    #[inline(always)]
    pub fn find(p: u64) -> Option<PromiseFields> {
        let slots = promise_slots(p, promise::COUNT)?;
        Some(PromiseFields {
            promise: p,
            slots: Some(slots),
        })
    }

    /// `[[PromiseResult]]` of a fulfilled promise, whose `[[PromiseIsHandled]]` it makes true.
    /// `None` for any other state, and nothing done.
    #[inline(always)]
    pub fn fulfilled_and_handled(self) -> Option<u64> {
        let (c, f) = (self.slots?, self.get(promise::FLAGS));
        let any = promise::HANDLED | promise::RESOLVED | promise::ROLE_MASK;
        if f & !flag_bits(any) != int32_bits(promise::FULFILLED) {
            return None;
        }
        if f & flag_bits(promise::HANDLED) == 0 {
            put_plain(c, promise::FLAGS, f | flag_bits(promise::HANDLED));
        }
        Some(self.get(promise::RESULT))
    }

    /// Fulfills the pending promise with `v` and gives its reactions ([`promise::REACTIONS`]). Not a
    /// GC point.
    #[inline(always)]
    pub fn fulfill(self, rt: &Runtime, v: u64) -> u64 {
        debug_assert!(self.known_state() == Some(promise::PENDING));
        let reactions = self.get(promise::REACTIONS);
        self.set(rt, promise::RESULT, v);
        let Some(c) = self.slots else {
            self.set_checked(rt, promise::REACTIONS, UNDEFINED);
            self.set_state(rt, promise::FULFILLED);
            return reactions;
        };
        put_plain(c, promise::REACTIONS, UNDEFINED);
        let f = self.get(promise::FLAGS) | flag_bits(promise::FULFILLED);
        put_plain(c, promise::FLAGS, f);
        reactions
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

    /// [`PromiseFields::state`] if the flags are an int32 with one of the 3 states.
    #[inline(always)]
    pub fn known_state(self) -> Option<i32> {
        let s = crate::runtime::val(self.get(promise::FLAGS)).as_int32()? & promise::STATE_MASK;
        (s != promise::STATE_MASK).then_some(s)
    }

    /// True if [`promise::RESOLVED`] is not set: no first resolving function was called.
    #[inline]
    pub fn is_unresolved(self) -> bool {
        self.flags() & promise::RESOLVED == 0
    }

    /// The steps 4 and 5 of the first resolving functions (§27.2.1.3.1, §27.2.1.3.2): sets
    /// `[[AlreadyResolved]]`; false if it was set. Not a GC point.
    #[inline]
    pub fn take_resolve(self, rt: &Runtime) -> bool {
        let f = self.flags();
        if f & promise::RESOLVED != 0 {
            return false;
        }
        self.set(rt, promise::FLAGS, int32_bits(f | promise::RESOLVED));
        true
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

/// The bits of [`promise::FLAGS`] in the int32 Value that holds them.
#[inline(always)]
const fn flag_bits(flags: i32) -> u64 {
    flags as u32 as u64
}

/// Stores `v`, which is no cell, in slot `i` of the slots cell `c` (E1: no barrier).
#[inline(always)]
fn put_plain(c: CellPtr, i: usize, v: u64) {
    debug_assert!(!kind::is_cell_bits(v));
    // SAFETY: `c` is a live ELEMENTS cell (crate invariant) and `i` is below its length (the types
    // of this file check it when they are made).
    unsafe { c.slot(object::elems::DATA + 8 * i) }.init(crate::runtime::val(v));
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
/// time. So d stands in the lists itself, with no reaction cell.
///
/// ```text
///   d = p.then(f, r)
///     p pending  ──> WAIT in p's list ──p settles──> a job that calls f or r, or with none of
///     p settled  ──────────────────────────────────> them a job that resolves d
///   that job     resolves d with what the handler gave:
///     a plain value              ──> d is settled
///     an object with a `then`    ──> a THENABLE job
///   that job     the thenable is a plain promise t: pending ──> d is WAIT in t's list; settled
///                ──> a job that resolves d (`Cx::thenable_job_shortcut`); else the spec steps
/// ```
///
/// - d is in one list at most, and never in a list while a job for it is queued: only the steps
///   of the job that will settle d put it into a list again ([`Job::own`]), never a step that only
///   knows the promise.
/// - The capability is d with the resolving functions of the home realm
///   ([`JobState::home_realm`]), which are not made (PROMISE-SPECIES-FAST).
/// - d gives NEXT, HANDLER and ARGUMENT away when it leaves a list, so a settled promise keeps no
///   handler and no neighbour alive.
/// - An embedder can write each slot (`Cx::set_slot`). So a value that leads to a load or a store
///   is tested at each use ([`Entry::from_field`]). A handler that is not callable gives the
///   TypeError of its call.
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

    /// The derived promise of a job that is the only thing that will settle it ([`Job::own`]). Only
    /// a derived promise gets such a job, and a cell never changes its kind, its class, its slots
    /// cell or its length, so nothing is tested again.
    #[inline(always)]
    pub fn of_own_job(d: u64) -> Derived {
        debug_assert!(Derived::of(d).is_some());
        let slots = object::cell(object::rd(object::cell(d), object::slot_obj::SLOTS));
        Derived { promise: d, slots }
    }

    /// Fulfills it with `v` and gives its reactions ([`promise::REACTIONS`]). `None`, and nothing
    /// done, if its flags are not those of a pending promise in no list. Not a GC point.
    #[inline(always)]
    pub fn fulfill(self, rt: &Runtime, v: u64) -> Option<u64> {
        let f = self.get(promise::FLAGS);
        if f & !flag_bits(promise::HANDLED) != int32_bits(promise::PENDING | promise::NONE) {
            return None;
        }
        let reactions = self.get(promise::REACTIONS);
        let off = object::elems::DATA + 8 * promise::RESULT;
        object::wr(&rt.heap, self.slots, off, v);
        put_plain(self.slots, promise::REACTIONS, UNDEFINED);
        put_plain(
            self.slots,
            promise::FLAGS,
            f | flag_bits(promise::FULFILLED),
        );
        Some(reactions)
    }

    /// A new pending promise of the shape `s` (`PromiseCache::shape_for`) in the role `role`, with
    /// its NEXT, HANDLER and ARGUMENT: its bits. The caller links it. GC point.
    #[inline(always)]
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
        object::slot_object_in_place(rt, s, ObjectClass::Promise.id(), fields)
    }

    #[inline(always)]
    fn get(self, i: usize) -> u64 {
        debug_assert!(i < promise::DERIVED_COUNT);
        object::rd(self.slots, object::elems::DATA + 8 * i)
    }

    /// Stores a value that is no cell in slot `i` (E1: no barrier).
    #[inline(always)]
    fn set_plain(self, i: usize, v: u64) {
        debug_assert!(i < promise::DERIVED_COUNT);
        put_plain(self.slots, i, v);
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
    fn set_role(self, role: i32) {
        let f = self.flags() & !promise::ROLE_MASK | role;
        self.set_plain(promise::FLAGS, int32_bits(f));
    }

    /// Takes it out of the list that settles (the caller has read its NEXT); gives the handler of
    /// the Fulfill half, or of the Reject half with `reject`. Not a GC point.
    #[inline]
    fn leave(self, reject: bool) -> u64 {
        let handler = self.get(if reject {
            promise::ARGUMENT
        } else {
            promise::HANDLER
        });
        self.clear();
        self.set_role(promise::NONE);
        handler
    }

    #[inline]
    fn clear(self) {
        for i in [promise::NEXT, promise::HANDLER, promise::ARGUMENT] {
            self.set_plain(i, UNDEFINED);
        }
    }

    /// Makes it a reaction with no handlers, in the role WAIT before the entry `next`. The caller
    /// links it. Not a GC point.
    pub fn wait(self, rt: &Runtime, next: u64) {
        debug_assert!(self.role() == promise::NONE);
        self.clear();
        let off = object::elems::DATA + 8 * promise::NEXT;
        object::wr(&rt.heap, self.slots, off, next);
        self.set_role(promise::WAIT);
    }

    /// [`Derived::wait`] in the context `context`, as the only entry of the list.
    pub fn wait_in_context(self, rt: &Runtime, context: u64) {
        self.wait(rt, IN_CONTEXT);
        self.hold_context(rt, context);
    }

    /// [`Derived::alloc`] in the role WAIT, as the only entry of a list, in the context `context`. GC point.
    pub fn alloc_in_context(
        rt: &Runtime,
        s: u64,
        context: u64,
        handler: u64,
        argument: u64,
    ) -> u64 {
        let d = Derived::alloc(rt, s, promise::WAIT, IN_CONTEXT, handler, argument);
        Derived::of_own_job(d).hold_context(rt, context);
        d
    }

    /// [`take_context`] gives it back.
    fn hold_context(self, rt: &Runtime, context: u64) {
        let off = object::elems::DATA + 8 * promise::RESULT;
        object::wr(&rt.heap, self.slots, off, context);
    }
}

/// An entry of the reaction list of a promise: 3 forms, each with a NEXT.
///
/// AWAIT-SELF. The object of an async function or an async generator waits for one promise at a time,
/// so it stands in the list itself, with no reaction cell. Its NEXT is the place of the sent value
/// (`genf::REGS_INPUT`), which nothing uses between the `await` and the resume: the job writes the
/// value there. An object that a program can hold stands there only as the oldest entry: with an entry
/// behind it, it would keep that waiter alive (`Cx::await_pending`).
///
/// ```text
///   await p, p pending      REGS[0] = the entry before it, or null    (undefined: it does not wait)
///   p settles               REGS[0] = undefined, an AWAIT job
///   the job                 REGS[0] = the value; the frame runs; ResumeGenerator makes it undefined
/// ```
#[derive(Clone, Copy)]
pub(crate) enum Entry {
    /// A reaction cell.
    Cell(Reaction),
    /// A derived promise.
    Derived(Derived),
    /// An async function object or an async generator object.
    Await(Waiting),
    /// An object that waits in a context, or another list: a wait of a host flow (`Cx::await_host`), a reaction
    /// with a context, or forged. [`Rare::of`] tests it, away from the loops that settle a promise of the program.
    Rare(u64),
}

/// The NEXT of a derived promise that was made in a context and is the oldest entry of its list (ASYNC-CONTEXT): it
/// holds the context itself ([`take_context`]). The Value `false`.
pub(crate) const IN_CONTEXT: u64 = crate::frame::FALSE;

/// The context in the derived promise `d` that had the NEXT [`IN_CONTEXT`]. It goes out of there. Panics in every
/// build if there is none. Not a GC point.
pub(crate) fn take_context(d: u64) -> u64 {
    let Some(d) = Derived::of(d) else {
        forged_reaction()
    };
    let context = d.get(promise::RESULT);
    d.set_plain(promise::RESULT, UNDEFINED);
    if !kind::is_cell_bits(context) {
        forged_reaction();
    }
    context
}

/// An [`Entry::Rare`].
#[derive(Clone, Copy)]
pub(crate) enum Rare {
    /// An object that waits in a context ([`Waiting::context`]).
    Await(Waiting),
    Host(HostWait),
    /// A reaction cell of [`reaction::COUNT_IN_CONTEXT`] fields.
    Context(Reaction),
    /// [`IN_CONTEXT`]: no entry, but a word on the one before it.
    Mark,
}

impl Rare {
    /// The object, the ELEMENTS list or the mark `v`. Panics in every build for a list that is no entry.
    #[cold]
    #[inline(never)]
    pub fn of(v: u64) -> Rare {
        if v == IN_CONTEXT {
            return Rare::Mark;
        }
        if let Some(g) = Waiting::of(v) {
            return Rare::Await(g);
        }
        let r = Reaction(v);
        if object::list_len(v) == reaction::COUNT_IN_CONTEXT
            && r.get(reaction::KIND) == int32_bits(reaction::PENDING)
            && kind::is_cell_bits(r.context())
        {
            return Rare::Context(r);
        }
        Rare::Host(HostWait::of(v))
    }

    #[cold]
    #[inline(never)]
    fn next(v: u64) -> u64 {
        match Rare::of(v) {
            Rare::Await(g) => g.next(),
            Rare::Host(w) => w.get(host_wait::NEXT),
            Rare::Context(r) => r.get(reaction::NEXT),
            Rare::Mark => UNDEFINED,
        }
    }
}

/// An async function or async generator object that stands in a reaction list ([`Entry::Await`]).
#[derive(Clone, Copy)]
pub(crate) struct Waiting {
    object: u64,
    /// Its REGS cell.
    regs: CellPtr,
}

impl Waiting {
    const NEXT: usize = object::elems::DATA + 8 * object::genf::REGS_INPUT;

    /// The REGS cell of `g`, if `g` is an object that an `await` suspends and has one. Any Value.
    #[inline(always)]
    fn regs(g: u64) -> Option<CellPtr> {
        crate::generator::await_object(g)?;
        let regs = object::gen_get(g, object::genf::REGS);
        // Undefined once the body ended. A REGS cell has the place of the sent value always.
        (cell_kind(regs) == kind::ELEMENTS.get()).then(|| object::cell(regs))
    }

    /// `g` as an entry that waits. Any Value. Not a GC point.
    #[inline(always)]
    fn of(g: u64) -> Option<Waiting> {
        let regs = Waiting::regs(g)?;
        (object::rd(regs, Waiting::NEXT) != UNDEFINED).then_some(Waiting { object: g, regs })
    }

    /// Makes `g` an entry before the entry `next` (undefined: none); the caller links it. False, and
    /// nothing done, if it has no saved values or waits already (only bytecode that the front end
    /// does not make can do that). Not a GC point.
    #[inline(always)]
    pub fn start(rt: &Runtime, g: u64, next: u64) -> bool {
        let Some(regs) = Waiting::regs(g) else {
            return false;
        };
        if object::rd(regs, Waiting::NEXT) != UNDEFINED {
            return false;
        }
        let next = if next == UNDEFINED { NULL } else { next };
        object::wr(&rt.heap, regs, Waiting::NEXT, next);
        true
    }

    /// [`Waiting::start`] in the context `context` (ASYNC-CONTEXT). Nothing reads the resume mode before the resume
    /// writes it.
    pub fn start_in_context(rt: &Runtime, g: u64, next: u64, context: u64) -> bool {
        let starts = Waiting::start(rt, g, next);
        if starts {
            object::gen_set(rt, g, object::genf::RESUME_MODE, context);
        }
        starts
    }

    /// The context that it waits in, a cell; `None`: it waits in none, and the place holds the int32 of the last resume.
    #[inline(always)]
    fn context(self) -> Option<u64> {
        let word = object::gen_get(self.object, object::genf::RESUME_MODE);
        kind::is_cell_bits(word).then_some(word)
    }

    /// `v` if it is an object that waits in a context, with no entry before it. Any Value. Not a GC point.
    #[inline(always)]
    pub fn alone_in_context(v: u64) -> Option<Waiting> {
        Waiting::of(v).filter(|g| g.context().is_some() && g.next() == UNDEFINED)
    }

    /// The job of an object that waits in a context ([`Rare::Await`]) and the context, which goes out of the object. The
    /// caller has read its NEXT. Not a GC point.
    pub fn into_job_and_context(self, rt: &Runtime, reject: bool, v: u64) -> (Job, u64) {
        let Some(context) = self.context() else {
            forged_reaction()
        };
        let mode = int32_bits(object::genf::RESUME_NEXT);
        object::init(object::cell(self.object), object::genf::RESUME_MODE, mode);
        (Entry::Await(self).into_job(rt, reject, v), context)
    }

    #[inline(always)]
    fn next(self) -> u64 {
        match object::rd(self.regs, Waiting::NEXT) {
            NULL => UNDEFINED,
            next => next,
        }
    }
}

impl Entry {
    /// The entry that a field of a reaction list holds (a promise's REACTIONS, or the NEXT of an
    /// entry), or `None` for undefined. An embedder can write the slots of a promise
    /// (`Cx::set_slot`), so every value that is no pending reaction ([`reaction::PENDING`]), no
    /// object that waits ([`Waiting`]) and no derived promise in the role WAIT panics in every build:
    /// a field of an entry is then always inside its cell. An object that waits in a context, any other list and
    /// [`IN_CONTEXT`] come back as [`Entry::Rare`], and each use of it makes the same test. Not a GC point.
    #[inline(always)]
    pub fn from_field(v: u64) -> Option<Entry> {
        if v == UNDEFINED {
            return None;
        }
        if cell_kind(v) == kind::ELEMENTS.get() {
            if object::list_len(v) != reaction::COUNT
                || Reaction(v).get(reaction::KIND) != int32_bits(reaction::PENDING)
            {
                return Some(Entry::Rare(v));
            }
            return Some(Entry::Cell(Reaction(v)));
        }
        match Derived::of(v) {
            Some(d) if d.role() == promise::WAIT => Some(Entry::Derived(d)),
            Some(_) => forged_reaction(),
            None => match Waiting::of(v) {
                Some(g) if g.context().is_none() => Some(Entry::Await(g)),
                _ => Some(Entry::rare(v)),
            },
        }
    }

    /// The rare values of [`Entry::from_field`] that are no list. By itself: the loops keep the short tests in line.
    #[cold]
    #[inline(never)]
    fn rare(v: u64) -> Entry {
        if v != IN_CONTEXT && Waiting::of(v).is_none() {
            forged_reaction();
        }
        Entry::Rare(v)
    }

    #[inline(always)]
    pub fn bits(self) -> u64 {
        match self {
            Entry::Cell(c) => c.0,
            Entry::Derived(d) => d.promise,
            Entry::Await(g) => g.object,
            Entry::Rare(v) => {
                Rare::of(v);
                v
            }
        }
    }

    #[inline(always)]
    pub fn next(self) -> u64 {
        match self {
            Entry::Cell(c) => c.get(reaction::NEXT),
            Entry::Derived(d) => d.get(promise::NEXT),
            Entry::Await(g) => g.next(),
            Entry::Rare(v) => Rare::next(v),
        }
    }

    /// Takes this entry out of the list that settles (the caller has read its NEXT) and gives the
    /// job of its Fulfill half, or of its Reject half with `reject`, with the value or reason `v`.
    /// The entry keeps no neighbour: it can be an old dead cell soon, and a minor GC keeps what an
    /// old cell that it remembers holds. The rare entries have [`HostWait::into_job`],
    /// [`Waiting::into_job_and_context`] and [`Reaction::into_job`]: the callers take them out before. In line in the
    /// loop over a list and where one promise is fulfilled ([`Entry::into_job`] is a call). Not a GC point.
    #[inline(always)]
    pub fn job_in_place(self, rt: &Runtime, reject: bool, v: u64) -> Job {
        match self {
            Entry::Derived(d) => {
                let handler = d.leave(reject);
                Job::of_derived(rt, d.promise, handler, reject, v)
            }
            Entry::Await(g) => {
                // Undefined is no cell: no barrier (E1).
                object::init(g.regs, Waiting::NEXT, UNDEFINED);
                Job {
                    reject,
                    ..Job::new(JobKind::Await, g.object, v, UNDEFINED)
                }
            }
            Entry::Cell(r) => r.into_job(reject, v),
            Entry::Rare(_) => forged_reaction(),
        }
    }

    /// [`Entry::job_in_place`] by itself, for the job loop behind the call of a handler (`Cx::trigger_fulfilled`).
    #[inline(never)]
    pub fn into_job(self, rt: &Runtime, reject: bool, v: u64) -> Job {
        self.job_in_place(rt, reject, v)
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
/// element of `Promise.all`, `allSettled`, `any` or `race` (`Cx::promise_combinator`,
/// COMBINATOR-DIRECT; `Cx::promise_then_element`) has no promise: the index of the element (an int32)
/// in RESOLVE, the int32 [`reaction::ELEMENT`] in REJECT, and in each handler slot a target. The job
/// does the steps itself (`Cx::element_job`):
///
/// ```text
///   the record of the call ([`AllRecord`])   stores what the element gives at its index
///   the promise of the call                  resolves or rejects it: its first resolving functions
///   a function                               calls it: a resolving function of the call
/// ```
///
/// The fields are the entries of an ELEMENTS list (one cell, as a job; REACTION-ONE-CELL, R35
/// B4). [`Reaction`] makes and reads it.
pub(crate) mod reaction {
    /// The int32 [`PENDING`], or [`LEFT`]: the tag that tells a reaction in a list from any other
    /// value that an embedder stores into a slot of a promise ([`super::Entry::from_field`]).
    pub const KIND: usize = 0;
    /// The value of [`KIND`] in the list of a pending promise.
    pub const PENDING: i32 = -1;
    /// The value of [`KIND`] in no list: its job is queued, or ran.
    pub const LEFT: i32 = 0;
    /// `[[Capability]].[[Promise]]` (undefined: no capability).
    pub const PROMISE: usize = 1;
    /// `[[Capability]].[[Resolve]]`.
    pub const RESOLVE: usize = 2;
    /// `[[Capability]].[[Reject]]`, or the int32 [`FINALLY`] or [`ELEMENT`].
    pub const REJECT: usize = 3;
    /// The value of [`REJECT`] in the reaction of a fast `finally` (a reject function is an
    /// object, and the realm record of PROMISE-SPECIES-FAST is no int32).
    pub const FINALLY: i32 = 1;
    /// The value of [`REJECT`] in the reaction of an element of `Promise.all`, `allSettled`, `any` or
    /// `race`.
    pub const ELEMENT: i32 = 2;
    /// The value of [`REJECT`] in the reaction of a step of an async-from-sync iterator
    /// (`Cx::sync_step`): PROMISE is the promise of the step, RESOLVE its `done` (a boolean), and both
    /// handler slots hold the sync iterator that a rejection closes, or undefined.
    pub const SYNC_STEP: i32 = 3;
    /// The value of [`REJECT`] in the reaction of a wait of a host flow (`Cx::await_host`) that was made in a
    /// context: PROMISE and RESOLVE are the operands `a` and `c` of its job ([`super::JobKind::Host`]).
    pub const HOST_WAIT: i32 = 4;
    /// The next entry of the list of the promise (undefined: last).
    pub const NEXT: usize = 4;
    /// `[[Handler]]` of the Fulfill reaction (undefined: empty).
    pub const ON_FULFILLED: usize = 5;
    /// `[[Handler]]` of the Reject reaction (undefined: empty).
    pub const ON_REJECTED: usize = 6;
    pub const COUNT: usize = 7;
    /// The context of the reaction, a cell: only in a list of [`COUNT_IN_CONTEXT`] fields.
    pub const CONTEXT: usize = 7;
    pub const COUNT_IN_CONTEXT: usize = 8;
}

/// A reaction cell: an ELEMENTS list with the fields of [`reaction`].
#[derive(Clone, Copy)]
pub(crate) struct Reaction(u64);

impl Reaction {
    /// A new cell with these fields: in a list before the entry `next` (`kind` =
    /// [`reaction::PENDING`]), or the reaction of a promise that is settled already, for its job
    /// ([`reaction::LEFT`]). `capability` = `[promise, resolve, reject]`, `handlers` =
    /// `[onFulfilled, onRejected]`. GC point.
    #[inline]
    pub fn make(
        rt: &Runtime,
        kind: i32,
        capability: [u64; 3],
        next: u64,
        handlers: [u64; 2],
    ) -> Self {
        // The order of the constants of `reaction`.
        let [promise, resolve, reject] = capability;
        let [f, r] = handlers;
        let fields: [u64; reaction::COUNT] =
            [int32_bits(kind), promise, resolve, reject, next, f, r];
        Reaction(object::new_list_of(rt, fields))
    }

    /// [`Reaction::make`] of a reaction that stands in a list, with the context `context`. GC point.
    pub fn make_in_context(
        rt: &Runtime,
        context: u64,
        capability: [u64; 3],
        next: u64,
        handlers: [u64; 2],
    ) -> Self {
        let [promise, resolve, reject] = capability;
        let [f, r] = handlers;
        let kind = int32_bits(reaction::PENDING);
        let fields: [u64; reaction::COUNT_IN_CONTEXT] =
            [kind, promise, resolve, reject, next, f, r, context];
        Reaction(object::new_list_of(rt, fields))
    }

    /// The reaction of a job ([`JobKind::Cell`]).
    pub fn of_job(cell: u64) -> Reaction {
        debug_assert!(object::list_len(cell) >= reaction::COUNT);
        Reaction(cell)
    }

    /// The job of one half of this reaction, which leaves its list ([`Entry::job_in_place`]). Not a GC
    /// point.
    #[inline(always)]
    pub fn into_job(self, reject: bool, v: u64) -> Job {
        self.set_plain(reaction::NEXT, UNDEFINED);
        self.set_plain(reaction::KIND, int32_bits(reaction::LEFT));
        let cap = [reaction::PROMISE, reaction::RESOLVE, reaction::REJECT].map(|i| self.get(i));
        let handler = self.get(if reject {
            reaction::ON_REJECTED
        } else {
            reaction::ON_FULFILLED
        });
        Job::of_reaction(cap, handler, reject, v, || self.0)
    }

    /// The context of a reaction that was made in one ([`Rare::Context`]).
    pub fn context(self) -> u64 {
        object::rd(
            object::cell(self.0),
            object::elems::DATA + 8 * reaction::CONTEXT,
        )
    }

    /// [`Reaction::into_job`] of a reaction with a context: also a wait of a host flow. Not a GC point.
    #[inline(never)]
    pub fn into_job_of_context(self, reject: bool, v: u64) -> Job {
        if self.get(reaction::REJECT) != int32_bits(reaction::HOST_WAIT) {
            return self.into_job(reject, v);
        }
        self.set_plain(reaction::NEXT, UNDEFINED);
        self.set_plain(reaction::KIND, int32_bits(reaction::LEFT));
        let (state, step) = (self.get(reaction::PROMISE), self.get(reaction::RESOLVE));
        Job::host(state, v, step, reject)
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

    /// Stores a value that is no cell in field `i` (E1: no barrier).
    #[inline(always)]
    fn set_plain(self, i: usize, v: u64) {
        debug_assert!(i < reaction::COUNT);
        put_plain(object::cell(self.0), i, v);
    }
}

/// The slots of the record of one call of `Promise.all`, `allSettled` or `any`
/// (`Cx::new_promise_list`): a slot object of class PromiseReaction with a null prototype. JS never
/// sees it. `ep9_builtins` reads and writes [`all_record::REMAINING`] for the elements that run the
/// spec steps.
pub(crate) mod all_record {
    /// `[[RemainingElements]]`: a Number.
    pub const REMAINING: usize = 0;
    /// `[[Values]]` or `[[Errors]]`: the internal list array.
    pub const LIST: usize = 1;
    /// `[[Capability]].[[Resolve]]`, or the promise of the capability itself, whose first resolving
    /// functions stand for it (COMBINATOR-DIRECT, `Cx::promise_combinator`).
    pub const RESOLVE: usize = 2;
    /// What an element stores: the int32 [`VALUES`], [`RESULTS`] or [`ERRORS`].
    pub const KIND: usize = 3;
    pub const COUNT: usize = 4;

    /// `Promise.all`: the values.
    pub const VALUES: i32 = 0;
    /// `Promise.allSettled`: a result object for each value and each reason.
    pub const RESULTS: i32 = 1;
    /// `Promise.any`: the reasons. The last one rejects with an AggregateError of them.
    pub const ERRORS: i32 = 2;
}

/// The slots of a record ([`all_record`]) behind one check of its cells, as [`PromiseFields`].
#[derive(Clone, Copy)]
pub(crate) struct AllRecord(CellPtr);

impl AllRecord {
    /// The slots of `o`, or `None` for a value that is no such record. Not a GC point.
    #[inline]
    pub fn find(o: u64) -> Option<AllRecord> {
        if object::slot_class(o) != Some(ObjectClass::PromiseReaction.id()) {
            return None;
        }
        let s = object::rd(object::cell(o), object::slot_obj::SLOTS);
        (cell_kind(s) == kind::ELEMENTS.get() && object::list_len(s) == all_record::COUNT)
            .then(|| AllRecord(object::cell(s)))
    }

    /// [`AllRecord::find`] for the record that a reaction holds. Panics in every build for any other
    /// value.
    #[inline]
    pub fn of(o: u64) -> AllRecord {
        AllRecord::find(o).unwrap_or_else(|| forged_reaction())
    }

    /// Slot `i`, a constant of [`all_record`].
    #[inline(always)]
    pub fn get(self, i: usize) -> u64 {
        debug_assert!(i < all_record::COUNT);
        object::rd(self.0, object::elems::DATA + 8 * i)
    }

    /// `[[RemainingElements]]` + `by`, stored; true if it is 0 now.
    #[inline]
    pub fn count(self, by: i32) -> bool {
        let old = crate::runtime::val(self.get(all_record::REMAINING));
        let new = match old.as_int32().and_then(|n| n.checked_add(by)) {
            Some(n) => int32_bits(n),
            None => crate::conv::num(old.as_number().unwrap_or(0.0) + f64::from(by)),
        };
        // A Number is no cell: no barrier (E1).
        let at = object::elems::DATA + 8 * all_record::REMAINING;
        object::init(self.0, at, new);
        new == int32_bits(0)
    }
}

/// What waits for a pending promise ([`sole_reaction`]).
pub(crate) enum Waiter {
    /// The object of an async function or an async generator, in an `await`.
    Await(u64),
    /// A promise that the reaction settles.
    Promise(u64),
    /// Element `index` of a `Promise.all`, `allSettled` or `any` ([`all_record::KIND`]) and its promise, or
    /// undefined.
    Element { kind: i32, index: u32, promise: u64 },
    /// A host flow with this state (`Cx::await_host`).
    Host(u64),
}

/// The promise that the function `f` resolves, if it is the first resolve function of one
/// (`Cx::resolving_function`): `new Promise((resolve, reject) => other.then(resolve, reject))`. Any Value.
fn resolved_by(rt: &Runtime, f: u64) -> Option<u64> {
    let info = rt.jobs.roots.resolvers[Resolver::Resolve as usize].get();
    (kind::is_function(f) && core::ptr::eq(object::function_info(f), info))
        .then(|| object::function_context(f))
}

/// The one reaction of the pending promise `p`. `None`: `p` is no pending promise, or it has no reaction,
/// more than one, or one that a program made itself. Any Value. Not a GC point.
pub(crate) fn sole_reaction(rt: &Runtime, p: u64) -> Option<Waiter> {
    let fields = PromiseFields::find(p)?;
    if fields.known_state() != Some(promise::PENDING) {
        return None;
    }
    let entry = Entry::from_field(fields.newest())?;
    if entry.next() != UNDEFINED && entry.next() != IN_CONTEXT {
        return None;
    }
    let is_promise = |v: u64| PromiseFields::find(v).is_some();
    let r = match entry {
        Entry::Derived(d) => {
            let next = resolved_by(rt, d.get(promise::HANDLER));
            return Some(Waiter::Promise(next.unwrap_or(d.promise)));
        }
        Entry::Await(g) => return Some(Waiter::Await(g.object)),
        Entry::Rare(v) => match Rare::of(v) {
            Rare::Await(g) => return Some(Waiter::Await(g.object)),
            Rare::Host(w) => return Some(Waiter::Host(w.get(host_wait::STATE))),
            Rare::Context(r) => r,
            Rare::Mark => return None,
        },
        Entry::Cell(r) => r,
    };
    if r.get(reaction::REJECT) == int32_bits(reaction::HOST_WAIT) {
        let state = r.get(reaction::PROMISE);
        return Some(Waiter::Host(match kind::is_array(state) {
            true => state,
            false => HostWait::of_job(state).get(host_wait::STATE),
        }));
    }
    let handler = r.get(reaction::ON_FULFILLED);
    if r.get(reaction::REJECT) == int32_bits(reaction::ELEMENT) {
        // (`any` keeps the reasons, the others the values)
        let record = AllRecord::find(handler);
        if let Some(all) = record.or_else(|| AllRecord::find(r.get(reaction::ON_REJECTED))) {
            let target = all.get(all_record::RESOLVE);
            return Some(Waiter::Element {
                kind: crate::runtime::val(all.get(all_record::KIND)).as_int32()?,
                index: crate::runtime::val(r.get(reaction::RESOLVE)).as_int32()? as u32,
                promise: if is_promise(target) {
                    target
                } else {
                    UNDEFINED
                },
            });
        }
        return is_promise(handler).then_some(Waiter::Promise(handler));
    }
    if let Some(next) = resolved_by(rt, handler) {
        return Some(Waiter::Promise(next));
    }
    let target = r.get(reaction::PROMISE);
    if target == UNDEFINED && crate::generator::await_object(handler).is_some() {
        return Some(Waiter::Await(handler));
    }
    is_promise(target).then_some(Waiter::Promise(target))
}

#[cold]
#[inline(never)]
fn forged_reaction() -> ! {
    panic!("a forged promise reaction: a slot of a promise holds a value that the VM did not store")
}

/// What a [`Job`] does. The operands of each kind (`v` = the value or the reason):
///
/// ```text
///   Reaction         a derived promise d, its handler, v       NewPromiseReactionJob (§27.2.2.1)
///   Cell             a reaction cell, -, v                     the same, all other reactions
///   Settle           a promise, v, a realm record              the same with no handler, or the last
///                                                              job of a fast `finally`: resolves
///                                                              or rejects the promise in the realm
///   Thenable         a promise, the thenable, its `then`       NewPromiseResolveThenableJob
///   Await            an async function or generator object, v  an `await` (ASYNC-AWAIT-FAST)
///   Element          a target, v, index                        an element of `Promise.all`,
///                                                              `allSettled`, `any` or `race`
///   SyncStep         a promise, v, `done`                      a step of `for await` over a sync
///     with `reject`  a promise, v, the iterator or undefined   iterator (SYNC-STEP)
///   Finally          a promise, v, a realm record              jobs 2 and 3 of a fast `finally`
///   Callback         the callback, its argument                an embedder's job (`Cx::enqueue_job`)
///   Host             a state, v, the place of the step         a step of a host flow (`Cx::await_host`)
///     another realm  a wait ([`HostWait`]), v, undefined
///   Context          a context, -, -                           the context of the job behind it
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum JobKind {
    Reaction,
    Cell,
    Settle,
    Thenable,
    Await,
    Element,
    SyncStep,
    /// The second and third job of a fast `finally` in one (`Cx::finally_value_job`,
    /// PROMISE-FINALLY-FAST). The 2 jobs of the spec steps are always next to each other in the
    /// queue, so no job can run between them. One interrupt budget unit fewer per `finally` (not
    /// visible to JS).
    Finally,
    Callback,
    Host,
    /// No job: the context of the next one (ASYNC-CONTEXT).
    Context,
}

/// A queued job (HostEnqueuePromiseJob, §9.5.5): its kind and 3 operands, in the queue itself
/// (JOB-RING). A job is no heap cell, and a job that only passes on what it holds reads no promise:
/// the cells of a promise that left a list 10,000 jobs ago are cold.
///
/// ```text
///   d = p.then(f), f gives a settled promise t     the jobs            touch d
///     p settles                                    Reaction d, f, v    yes (it leaves the list)
///     f(v) gives t                                 Thenable d, t, then no
///     t is a plain promise, settled with w         Settle d, w         no
///     d is settled with w                          -                   yes
/// ```
#[derive(Clone, Copy, Debug)]
pub(crate) struct Job {
    pub kind: JobKind,
    /// The Reject half of a reaction.
    pub reject: bool,
    /// `a` is a derived promise that stands in no list, and this job is the only thing that will
    /// settle it: so it may be a reaction itself again ([`Derived::wait`]).
    pub own: bool,
    /// A GC has visited this entry of the queue ([`JobRoots::trace`]).
    pub seen: bool,
    /// Always a cell ([`JobState::queue_head`]).
    pub a: u64,
    pub b: u64,
    pub c: u64,
}

impl Job {
    pub fn new(kind: JobKind, a: u64, b: u64, c: u64) -> Job {
        debug_assert!(kind::is_cell_bits(a));
        Job {
            kind,
            reject: false,
            own: false,
            seen: false,
            a,
            b,
            c,
        }
    }

    /// The Job of NewPromiseResolveThenableJob(`promise`, `thenable`, `then`) (§27.2.2.2).
    #[inline(always)]
    pub fn thenable(promise: u64, thenable: u64, then: u64, own: bool) -> Job {
        Job {
            own,
            ..Job::new(JobKind::Thenable, promise, thenable, then)
        }
    }

    /// The place before a job that runs in the context `context`.
    pub fn context(context: u64) -> Job {
        Job::new(JobKind::Context, context, UNDEFINED, UNDEFINED)
    }

    /// Resolves the promise `p` with `v` in the realm `home`, or rejects it with `reject`.
    pub fn settle(p: u64, v: u64, home: u64, reject: bool, own: bool) -> Job {
        Job {
            reject,
            own,
            ..Job::new(JobKind::Settle, p, v, home)
        }
    }

    /// The reaction job of the derived promise `d`, which is in no list. Its capability is `d` in
    /// the home realm.
    #[inline]
    pub fn of_derived(rt: &Runtime, d: u64, handler: u64, reject: bool, v: u64) -> Job {
        if handler == UNDEFINED {
            return Job::settle(d, v, rt.jobs.home_realm(), reject, true);
        }
        Job {
            reject,
            own: true,
            ..Job::new(JobKind::Reaction, d, handler, v)
        }
    }

    /// The job of one half of a reaction with the capability `cap` ([`reaction::PROMISE`],
    /// `RESOLVE` and `REJECT`), the handler of that half and the value or reason `v`. `cell` gives
    /// the reaction cell; only a job that needs all its fields takes one.
    #[inline]
    pub fn of_reaction(
        cap: [u64; 3],
        handler: u64,
        reject: bool,
        v: u64,
        cell: impl FnOnce() -> u64,
    ) -> Job {
        let [promise, resolve, last] = cap;
        let job = if promise == UNDEFINED && last == int32_bits(reaction::ELEMENT) {
            // `resolve` is the index.
            Job::new(JobKind::Element, handler, v, resolve)
        } else if last == int32_bits(reaction::SYNC_STEP) {
            // `resolve` is `done`; `handler` is no function, but the iterator.
            Job::new(
                JobKind::SyncStep,
                promise,
                v,
                if reject { handler } else { resolve },
            )
        } else if promise == UNDEFINED && crate::generator::await_object(handler).is_some() {
            Job::new(JobKind::Await, handler, v, UNDEFINED)
        } else if resolve == UNDEFINED && crate::generator::await_object(handler).is_some() {
            // (`Cx::await_hooked`)
            Job::new(JobKind::Await, handler, v, promise)
        } else if handler == UNDEFINED && crate::realm::is_realm(resolve) {
            Job::new(JobKind::Settle, promise, v, resolve)
        } else {
            Job::new(JobKind::Cell, cell(), UNDEFINED, v)
        };
        Job { reject, ..job }
    }
}

/// The job queue: first in, first out. Rust memory, which the root source of [`JobRoots`] traces at
/// each GC (V8 `MicrotaskQueue` is such a ring too). No closure of [`JobQueue::with`] calls anything
/// that can run a GC or use the queue, so its `&mut` never meets another reference.
///
/// The bytes of the ring count as heap bytes (`Heap::commit_outside`): a script that queues jobs
/// without end finds the heap limit of the embedder and its near-limit callback, as one that
/// fills the heap does (H23).
///
/// ```text
///   pop <── [seen][seen][seen][new][new] <── push        a job never changes in the queue
///           `- a minor GC skips these     `- and visits these, which are `seen` then
/// ```
struct JobQueue {
    ring: UnsafeCell<Ring>,
    /// The bytes of the ring that the heap counts.
    counted: Cell<usize>,
}

impl JobQueue {
    /// The places that an empty queue keeps at the end of a checkpoint (512 KiB).
    const KEEP: usize = 1 << 14;
    /// The places of the first ring, and the least that a ring grows by.
    const FIRST: usize = 64;

    /// So many jobs wait that the cells of the next ones left the caches since they were queued
    /// (est.: a job of doxbee-promise allocates about 120 bytes, and 10,000 of them wait there).
    const COLD: usize = 1 << 11;

    /// LOOK-AHEAD: asks the CPU for the cells that the 16th job from now touches first, and for
    /// what the 8th one finds behind them. Hints only: no store, and every cell that this reads is
    /// alive, because the queue holds it.
    ///
    /// ```text
    ///   16 jobs ahead    the promise (its slots cell lies right before it), the function or the
    ///                    thenable
    ///    8 jobs ahead    Reaction: the context of the function     Settle: the promise that waits
    ///                                                              for this one
    /// ```
    ///
    /// Only on Apple CPUs ([`JobState::pop`]). Their last-level cache is small, so a queue of 10,000
    /// jobs is read from the memory; the hints take about a third of the time of doxbee-promise away
    /// there. On the x64 and arm64 servers that were measured they give nothing or cost up to 2%.
    #[inline]
    fn look_ahead(q: &Ring) {
        use ep9_platform::prefetch::prefetch_line;
        // `v` is any Value: only a cell has lines to load.
        let cell = |v: u64, before: usize, after: usize| {
            if kind::is_cell_bits(v) {
                prefetch_line(v as usize - before);
                prefetch_line(v as usize + after);
            }
        };
        if let Some(n) = q.get(15)
            && n.kind != JobKind::Await
        {
            cell(n.a, 64, 0);
            match n.kind {
                JobKind::Reaction => cell(n.b, 0, 64),
                _ => cell(n.b, 64, 0),
            }
        }
        match q.get(7) {
            Some(n) if n.kind == JobKind::Reaction && cell_kind(n.b) == kind::FUNCTION.get() => {
                cell(object::rd(object::cell(n.b), object::fun::CONTEXT), 0, 64);
            }
            Some(n) if n.kind == JobKind::Settle => {
                if let Some(s) = promise_slots(n.a, promise::COUNT) {
                    let next = object::rd(s, object::elems::DATA + 8 * promise::REACTIONS);
                    cell(next, 64, 0);
                }
            }
            _ => {}
        }
    }

    const fn new() -> JobQueue {
        JobQueue {
            ring: UnsafeCell::new(Ring::new()),
            counted: Cell::new(0),
        }
    }

    #[inline(always)]
    fn jobs(&self) -> &Ring {
        // SAFETY: one thread (`UnsafeCell` is not Sync), and `with` ends before any other use.
        unsafe { &*self.ring.get() }
    }

    #[inline(always)]
    fn with<R>(&self, f: impl FnOnce(&mut Ring) -> R) -> R {
        // SAFETY: as in `jobs`; `f` is a closure of this file that only moves or visits jobs.
        f(unsafe { &mut *self.ring.get() })
    }

    /// Doubles the places of the full ring; near the heap limit it adds an eighth. With no room for
    /// that, after a GC and the near-limit callback, the program ends as in `Runtime::alloc` (H23).
    /// GC point.
    #[cold]
    #[inline(never)]
    fn grow(&self, heap: &Heap) {
        const SIZE: usize = size_of::<Job>();
        let places = self.jobs().capacity();
        let more = [places, places / 8].map(|n| n.max(Self::FIRST) * SIZE);
        let bytes = heap.commit_outside(more[0], more[1]);
        if bytes == 0 {
            panic!("ep9: heap limit reached");
        }
        self.counted.set(self.counted.get() + bytes);
        self.with(|q| q.grow(bytes / SIZE));
    }

    /// Gives the memory of a long ring back, if it is empty. Not a GC point.
    #[cold]
    #[inline(never)]
    fn shrink(&self, heap: &Heap) {
        self.with(|q| q.shrink(Self::KEEP));
        let keep = (self.jobs().capacity() * size_of::<Job>()).min(self.counted.get());
        heap.release_outside(self.counted.replace(keep) - keep);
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
///   %Promise%            shape == ctor_shape  ──> field `@@species` (an accessor pair),
///                                                 field `resolve`
/// ```
///
/// Why a hit gives what the lookup gives: a fast shape names the keys of its objects, their
/// fields and their attributes, and none of these ever changes in it (shape.rs "Entries below
/// the length never change"): an add, a delete, new attributes and a new prototype give the
/// object another shape. A store of a value keeps the shape, so a hit loads the value again and
/// compares it. For `@@species` the value is the accessor pair: a pair never changes
/// (accessor.rs), so the same pair has the same getter. No fuse and no validity cell is read. In
/// dictionary mode a shape says nothing: the cache then has no place, and the guards look the keys
/// up.
///
/// The shapes, the 2 objects and the pair are roots, so no new cell takes the address of one of
/// them. They are the current realm's: each realm switch empties the cache
/// ([`clear_realm_caches`]), so it keeps no other realm alive. The functions are not traced:
/// %Promise% is one of the 2 objects, and the table of the builtins holds the other 2
/// (`builtins::existing_function`).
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
    resolve: Cell<Place>,
    /// The accessor pair that `species` wants (undefined: no place).
    species_pair: Cell<u64>,
    /// The builtin that `species` was filled for: the getter of that pair.
    species_id: Cell<Option<BuiltinId>>,
}

/// A field of a fast shape, and the value that the guard wants in it.
#[derive(Clone, Copy)]
struct Place {
    /// Where the objects of the shape have the field (`props::field_place`): a byte offset in the
    /// object, or with `far` in its SLOTS cell.
    offset: u32,
    far: bool,
    /// [`Place::NONE`] has 0 here, which no field holds.
    want: u64,
}

impl Place {
    const NONE: Place = Place {
        offset: 0,
        far: false,
        want: 0,
    };
}

/// True if the object `o` has the shape `s` (undefined: false). It compares the ShapeId in the
/// header of `o` only: a shape is its cage base and its id.
#[inline(always)]
fn has_shape(o: u64, s: u64) -> bool {
    // An id is the offset of a cell, so it has no bit of a tag.
    const { assert!(!(UNDEFINED as u32).is_multiple_of(16)) };
    // SAFETY: a cell value the VM holds is live (crate invariant, object.rs).
    let id = unsafe { object::cell(o).header() }.shape_id().get();
    id == s as u32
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
            resolve: Cell::new(Place::NONE),
            species_pair: Cell::new(UNDEFINED),
            species_id: Cell::new(None),
        }
    }

    /// The cells that hold a cell of the heap.
    fn roots(&self) -> [&Cell<u64>; 7] {
        [
            &self.first_shape,
            &self.plain,
            &self.proto,
            &self.proto_shape,
            &self.ctor,
            &self.ctor_shape,
            &self.species_pair,
        ]
    }

    /// Empties the cache: no test hits.
    fn clear(&self) {
        for c in self.roots() {
            c.set(UNDEFINED);
        }
        for p in [&self.constructor, &self.then, &self.species, &self.resolve] {
            p.set(Place::NONE);
        }
    }

    /// Finds the 4 places in the current realm. The guards call it when their lookups held. It
    /// looks nothing up if it did so for the same 2 shapes before (a key with no place then has
    /// none now), but for an `@@species` with another pair since. Not a GC point.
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
            let species = self.species.get().want == 0
                || Self::holds(&self.ctor, &self.ctor_shape, &self.species);
            if species {
                return;
            }
        }
        // The place of `key` in the object `o` of the fast shape `s`, with the value that the guard
        // wants. An accessor is wanted if its getter is `f`; `want` is its pair then.
        let place = |o: u64, s: u64, key: u64, accessor: bool, f: Option<u64>| {
            let Some(f) = f.filter(|_| key != UNDEFINED && !shape::is_dictionary(s)) else {
                return Place::NONE;
            };
            let Some(e) = crate::shape_cache::lookup(rt, s, key, crate::key::Probe::Bits) else {
                return Place::NONE;
            };
            if (e.details.attrs() & object::attr::ACCESSOR != 0) != accessor {
                return Place::NONE;
            }
            let want = if accessor {
                let pair = crate::props::field_get(o, s, e.index);
                if crate::accessor::getter(pair) != f {
                    return Place::NONE;
                }
                pair
            } else {
                f
            };
            let (far, offset) = crate::props::field_place(s, e.index);
            Place {
                offset: offset as u32,
                far,
                want,
            }
        };
        let ids = builtins::promise_ids(rt);
        let function = |id: Option<BuiltinId>| builtins::existing_function(rt, id?);
        let species = crate::symbol::well_known(rt, crate::symbol::WellKnownSymbol::Species);
        let constructor = rt.atom(Atom::Constructor);
        self.proto.set(proto);
        self.proto_shape.set(ps);
        self.constructor
            .set(place(proto, ps, constructor, false, Some(ctor)));
        let then = function(ids.map(|i| i.1));
        self.then
            .set(place(proto, ps, rt.jobs.then_key(), false, then));
        self.ctor.set(ctor);
        self.ctor_shape.set(cs);
        let resolve = function(builtins::promise_resolve_id(rt));
        let key = rt.jobs.resolve_key();
        self.resolve.set(place(ctor, cs, key, false, resolve));
        let getter = function(ids.map(|i| i.0));
        let species = place(ctor, cs, species, true, getter);
        self.species.set(species);
        let pair = if species.want == 0 {
            UNDEFINED
        } else {
            species.want
        };
        self.species_pair.set(pair);
        self.species_id.set(ids.map(|i| i.0));
    }

    /// The accessor pair that a hit of `@@species` compares with.
    #[cfg(test)]
    pub fn species_pair(&self) -> u64 {
        self.species_pair.get()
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
            // (with a promise hook each promise takes the way of the first one)
            if !rt.jobs.is_hooked() {
                self.first_shape.set(s);
            }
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
    #[inline(always)]
    pub fn is_plain(&self, p: u64) -> bool {
        has_shape(p, self.plain.get())
    }

    /// True if SpeciesConstructor(`p`, %Promise%) is %Promise% with no JS run, for the promise `p`:
    /// [`PromiseCache::is_plain`], [`PromiseCache::constructor_holds`], and `@@species` has the
    /// getter that the tables install there. The two objects of the last two tests are the same in
    /// every job, so they are in the cache of the CPU.
    #[inline(always)]
    pub fn species_path_holds(&self, p: u64) -> bool {
        self.is_plain(p)
            && self.constructor_holds()
            && Self::holds(&self.ctor, &self.ctor_shape, &self.species)
    }

    /// True if %Promise.prototype% has the data property `constructor` with the value %Promise%.
    #[inline(always)]
    pub fn constructor_holds(&self) -> bool {
        Self::holds(&self.proto, &self.proto_shape, &self.constructor)
    }

    /// True if %Promise.prototype% has the data property `then` with the function that the
    /// tables install there.
    #[inline(always)]
    pub fn then_holds(&self) -> bool {
        Self::holds(&self.proto, &self.proto_shape, &self.then)
    }

    /// True if %Promise% has the data property `resolve` with the function that the tables install
    /// there.
    #[inline(always)]
    pub fn resolve_holds(&self) -> bool {
        Self::holds(&self.ctor, &self.ctor_shape, &self.resolve)
    }

    /// True if the places are those of the getter `id` (the tables install one).
    #[inline(always)]
    pub fn is_for_species(&self, id: BuiltinId) -> bool {
        self.species_id.get() == Some(id)
    }

    /// True if %Promise% has the accessor `@@species` whose getter is the builtin `id`.
    #[cfg(test)]
    pub fn species_holds(&self, id: BuiltinId) -> bool {
        self.is_for_species(id) && Self::holds(&self.ctor, &self.ctor_shape, &self.species)
    }

    /// The function that the tables install as `Promise.prototype.then`, if the property holds it
    /// now ([`PromiseCache::then_holds`]).
    #[inline]
    pub fn builtin_then(&self) -> Option<u64> {
        self.then_holds().then(|| self.then.get().want)
    }

    /// True if `v` is the accessor pair of the last fill, whose getter is the function that the tables
    /// install as `Promise[@@species]`. A pair never changes.
    #[inline]
    pub fn is_species_pair(&self, v: u64) -> bool {
        self.species.get().want == v
    }

    /// True if `v` is the function that the tables install as `Promise.prototype.then` (whatever
    /// the property holds now).
    #[inline]
    pub fn is_builtin_then(&self, v: u64) -> bool {
        self.then.get().want == v
    }

    /// True if the field `at` of `o` holds the value that the guard wants. False with no place, and if
    /// the shape of `o` is not `shape` any more.
    #[inline(always)]
    fn holds(o: &Cell<u64>, shape: &Cell<u64>, at: &Cell<Place>) -> bool {
        let (o, at) = (o.get(), at.get());
        if at.want == 0 || !has_shape(o, shape.get()) {
            return false;
        }
        let c = object::cell(o);
        let c = if at.far {
            object::cell(object::rd(c, object::obj::SLOTS))
        } else {
            c
        };
        object::rd(c, at.offset as usize) == at.want
    }
}

/// NO-THEN: shapes whose objects have no property `then`, own or inherited. A promise that is
/// resolved with an object reads its `then` (§27.2.1.3.2 step 9): most objects have none, and the
/// lookup walks the whole prototype chain to find that out.
///
/// ```text
///   object o ──word0──> shape S == an entry's    its own keys have no `then`
///                       CELL of the entry valid  no object on its prototype chain got a property
///                                                since the walk that found none (validity.rs)
/// ```
///
/// Both together say that Get(`o`, "then") gives undefined and runs no JS. The walk that fills an
/// entry (`property::stored_get`) refuses an object that answers keys in its own way (a proxy, a
/// view, a namespace) anywhere on the chain; the kind of an object is a part of its shape. An entry
/// is of no realm.
///
/// The table is no root: each GC empties it ([`JobRoots::trace`]), so it keeps no
/// object alive and never names a shape that died.
struct NoThen([NoThenEntry; NO_THEN]);

/// The number of entries (a power of 2). The id of the shape picks one.
const NO_THEN: usize = 8;

struct NoThenEntry {
    /// The shape, or undefined.
    shape: Cell<u64>,
    /// The validity cell of the prototype of `shape`.
    chain: Cell<u64>,
    /// The id of the last shape that was looked up here with no hit. The second lookup of a shape
    /// fills the entry, so shapes that take turns in one entry cost no walk each time.
    seen: Cell<u32>,
    /// The id of the last shape that the walk refused: no walk for it again before the next GC. Its
    /// objects take the Get, which is right for every object.
    refused: Cell<u32>,
}

impl NoThen {
    const fn new() -> NoThen {
        NoThen(
            [const {
                NoThenEntry {
                    shape: Cell::new(UNDEFINED),
                    chain: Cell::new(UNDEFINED),
                    seen: Cell::new(0),
                    refused: Cell::new(0),
                }
            }; NO_THEN],
        )
    }

    fn clear(&self) {
        for e in &self.0 {
            e.shape.set(UNDEFINED);
            e.chain.set(UNDEFINED);
            e.seen.set(0);
            e.refused.set(0);
        }
    }

    /// The entry for the object `o`, and the id of its shape.
    #[inline(always)]
    fn entry(&self, o: u64) -> (&NoThenEntry, u32) {
        // SAFETY: a cell value the VM holds is live (crate invariant, object.rs).
        let id = unsafe { object::cell(o).header() }.shape_id().get();
        (&self.0[(id >> 4) as usize % NO_THEN], id)
    }
}

/// The plain objects that the promise functions give out: always the same keys in the same order,
/// so each has one shape in a realm (KEPT-SHAPES, as `shape::iter_result_shape`).
#[derive(Clone, Copy)]
pub(crate) enum PromiseObject {
    /// `{ promise, resolve, reject }` of `Promise.withResolvers` (§27.2.4.10).
    Resolvers = 0,
    /// `{ status, value }` of `Promise.allSettled` (§27.2.4.2.2).
    Fulfilled = 1,
    /// `{ status, reason }` of `Promise.allSettled` (§27.2.4.2.3).
    Rejected = 2,
}

impl PromiseObject {
    const COUNT: usize = 3;

    /// The keys, in order.
    pub fn keys(self) -> &'static [&'static str] {
        match self {
            PromiseObject::Resolvers => &["promise", "resolve", "reject"],
            PromiseObject::Fulfilled => &["status", "value"],
            PromiseObject::Rejected => &["status", "reason"],
        }
    }
}

/// The state that a pair of resolving functions shares (CreateResolvingFunctions,
/// §27.2.1.3): the promise and `[[AlreadyResolved]]`. The first pair of a promise needs none
/// ([`promise::RESOLVED`]).
pub(crate) mod resolving {
    pub const PROMISE: usize = 0;
    /// A boolean.
    pub const ALREADY_RESOLVED: usize = 1;
    pub const COUNT: usize = 2;
}

/// The number of slots of the record of a GetCapabilitiesExecutor function (NewPromiseCapability,
/// §27.2.1.5): `[[Resolve]]` and `[[Reject]]`.
pub(crate) const EXECUTOR_SLOTS: usize = 2;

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
    /// ASYNC-CONTEXT: only in the entry of a promise that was rejected in a context.
    pub const CONTEXT: usize = 3;
    pub const COUNT_IN_CONTEXT: usize = 4;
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

/// The roots of the job state: the queue, the rejected list (head and tail), the list of the modules
/// whose async evaluation may still be pending (`module.rs`), the chain of async waiters and
/// the cached atom `then` ([`JobState::then_key`]).
/// Also state that is not a root (the trace skips it): the marks `settling_derived` (set by
/// each caller of `JobState::set_settling_derived`) and `resuming_await`, and the closure
/// slots (ASYNC-AWAIT-FAST). They sit here, behind the `Rc`, so `Runtime` keeps its size and
/// the offsets that handler code reads in it.
struct JobRoots {
    queue: JobQueue,
    rejected_head: Cell<u64>,
    rejected_tail: Cell<u64>,
    async_modules: Cell<u64>,
    async_waiters: Cell<u64>,
    /// The atom `then`, or undefined before its first use.
    then_key: Cell<u64>,
    /// The atom `resolve`, or undefined before its first use ([`JobState::resolve_key`]).
    resolve_key: Cell<u64>,
    /// [`JobState::home_realm`].
    home_realm: Cell<u64>,
    promise_cache: PromiseCache,
    no_then: NoThen,
    /// The shape of a GENERATOR object with a null prototype ([`generator_shape`]), or undefined
    /// before its first use.
    generator_shape: Cell<u64>,
    /// The shape of a record of the promise functions ([`record_shape`]), or undefined before its
    /// first use.
    record_shape: Cell<u64>,
    /// The kept shapes of the current realm by [`PromiseObject`] ([`kept_shape`]): undefined, a
    /// shape, or an int32 (the objects until the next try to make it).
    kept_shapes: [Cell<u64>; PromiseObject::COUNT],
    /// The strings `fulfilled` and `rejected` ([`JobState::status`]), or undefined before their
    /// first use.
    statuses: [Cell<u64>; 2],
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
    /// What the reaction job that runs now settles ([`JobState::running`]): a promise, a reaction cell or
    /// undefined.
    running: Cell<u64>,
    /// The closure slots: the FunctionInfo of a built-in closure by its behaviour's address
    /// and its length, in a slot that a hash of the two picks ([`JobState::closure_info`]).
    closure_slots: [Cell<ClosureSlot>; CLOSURE_SLOTS],
    /// The FunctionInfos of the functions of a capability by [`Resolver`]
    /// ([`JobState::resolver_info`]); null before their first use. No root.
    resolvers: [Cell<*const FunctionInfo>; 3],
    /// The context of the code that runs now, a cell (undefined: none). A root.
    context: Cell<u64>,
    /// The promise of the job that set the promise hook ([`JobState::take_hooking_promise`]), or undefined. A root.
    hooking: Cell<u64>,
}

/// The bits of [`JobState::attention`].
pub(crate) mod attention {
    /// The context is not undefined.
    pub const CONTEXT: u32 = 1;
    /// A waiter of `Atomics.waitAsync` was made (`Cx::atomics_wait_async`).
    pub const WAITERS: u32 = 1 << 1;
    /// There is a promise hook (`abi/promise_hooks.rs`).
    pub const HOOK: u32 = 1 << 2;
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
        self.no_then.clear();
        t.visit_bits(self.async_modules.get());
        t.visit_bits(self.async_waiters.get());
        t.visit_bits(self.then_key.get());
        t.visit_bits(self.resolve_key.get());
        t.visit_bits(self.home_realm.get());
        t.visit_bits(self.running.get());
        t.visit_bits(self.context.get());
        t.visit_bits(self.hooking.get());
        for c in self.promise_cache.roots() {
            t.visit_bits(c.get());
        }
        t.visit_bits(self.generator_shape.get());
        t.visit_bits(self.record_shape.get());
        for c in self.kept_shapes.iter().chain(&self.statuses) {
            t.visit_bits(c.get());
        }
        #[cfg(test)]
        if NEGATIVE_CONTROL_UNTRACED_QUEUE.with(Cell::get) {
            return;
        }
        self.queue.with(|q| trace_jobs(q, t));
        t.visit_bits(self.rejected_head.get());
        t.visit_bits(self.rejected_tail.get());
    }
}

/// Visits the operands of the queued jobs. A minor GC leaves out the jobs that a GC visited before:
/// a job never changes in the queue, so its cells were marked then and are old ([`RootPass::Minor`]).
/// They stand before all the others: a push adds at the end, and `JobState::reverse_last` makes the
/// jobs that it moves new again.
fn trace_jobs(q: &mut Ring, t: &mut Tracer<'_>) {
    let pass = t.root_pass();
    let old = if pass == RootPass::Minor {
        q.first_new()
    } else {
        0
    };
    if t.checks_roots() {
        for j in (0..old).filter_map(|i| q.get(i)) {
            for v in [j.a, j.b, j.c] {
                t.check_old_bits(v);
            }
        }
    }
    for j in q.rest_mut(old).into_iter().flatten() {
        t.visit_bits(j.a);
        t.visit_bits(j.b);
        t.visit_bits(j.c);
        j.seen |= pass != RootPass::Verify;
    }
}

#[cfg(test)]
thread_local! {
    /// Test-only negative control (`tests::jobs`): the root source skips the lists, so the
    /// queued jobs are not roots.
    pub(crate) static NEGATIVE_CONTROL_UNTRACED_QUEUE: Cell<bool> = const { Cell::new(false) };
}

/// The key of a built-in closure's FunctionInfo: the behaviour's address, its `length` and
/// its name (`None` for the empty one, so a lookup compares no empty text, `same_text`).
type ClosureKey = (usize, u32, Option<String>);

/// The hasher of `JobState::closures`: a multiply for each 8 bytes. The keys are the host functions of
/// this program and their names, not data of a script, so it needs no secret. Each start of a runtime
/// fills the table, and SipHash was half of that work.
#[derive(Default)]
struct ClosureHasher(u64);

impl Hasher for ClosureHasher {
    fn write(&mut self, bytes: &[u8]) {
        for part in bytes.chunks(8) {
            let mut word = [0; 8];
            word[..part.len()].copy_from_slice(part);
            self.write_u64(u64::from_le_bytes(word));
        }
    }

    fn write_u64(&mut self, word: u64) {
        self.0 = (self.0.rotate_left(5) ^ word).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }

    fn write_usize(&mut self, word: usize) {
        self.write_u64(word as u64);
    }

    fn write_u32(&mut self, word: u32) {
        self.write_u64(u64::from(word));
    }

    fn write_u8(&mut self, word: u8) {
        self.write_u64(u64::from(word));
    }

    fn finish(&self) -> u64 {
        self.0 ^ self.0 >> 32
    }
}

/// Per-isolate job and Promise state (`Runtime::jobs`).
pub(crate) struct JobState {
    roots: Rc<JobRoots>,
    /// The FunctionInfos of built-in closures (`Cx::new_builtin_closure`): one per behaviour,
    /// name and length, boxed so function cells can point at them; never freed while the
    /// isolate lives (`realm::new_host_function` would leak one per call).
    closures: RefCell<HashMap<ClosureKey, Box<FunctionInfo>, BuildHasherDefault<ClosureHasher>>>,
    /// The steps of the host flows (`Cx::await_host`).
    steps: HostSteps,
    /// The embedder's HostPromiseRejectionTracker hook.
    tracker: Cell<Option<PromiseRejectionTracker>>,
    /// The embedder's promise hook (`abi/promise_hooks.rs`).
    hook: Cell<Option<PromiseHook>>,
    /// The hook heard that the promise of the job that set it is settled ([`JobState::take_hooking_promise`]).
    heard: Cell<bool>,
    /// [`JobState::is_direct`].
    direct: Cell<bool>,
    /// [`JobState::direct_realm`]: undefined, or the home realm, which is a root.
    direct_realm: Cell<u64>,
    /// Bits of [`attention`]: why the job loop has something to do after a job.
    attention: Cell<u32>,
    /// The isolate's agent of the process waiter list (TypedArray TA-4): its async waiters (ids
    /// and deadlines), its inbox and `[[CanBlock]]`. Rust values only; its drop removes the
    /// isolate's async waiters from the list.
    agent: ep9_platform::waiters::Agent,
}

impl JobState {
    /// The empty state, with its root source registered on `heap`. Runs in `Runtime::new`.
    pub fn new(heap: &Heap) -> JobState {
        let roots = Rc::new(JobRoots {
            queue: JobQueue::new(),
            rejected_head: Cell::new(UNDEFINED),
            rejected_tail: Cell::new(UNDEFINED),
            async_modules: Cell::new(UNDEFINED),
            async_waiters: Cell::new(UNDEFINED),
            then_key: Cell::new(UNDEFINED),
            resolve_key: Cell::new(UNDEFINED),
            home_realm: Cell::new(UNDEFINED),
            promise_cache: PromiseCache::new(),
            no_then: NoThen::new(),
            generator_shape: Cell::new(UNDEFINED),
            record_shape: Cell::new(UNDEFINED),
            kept_shapes: [const { Cell::new(UNDEFINED) }; PromiseObject::COUNT],
            statuses: [const { Cell::new(UNDEFINED) }; 2],
            settling_derived: Cell::new(false),
            resuming_await: Cell::new(false),
            running: Cell::new(UNDEFINED),
            closure_slots: [const { Cell::new(ClosureSlot::EMPTY) }; CLOSURE_SLOTS],
            resolvers: [const { Cell::new(core::ptr::null()) }; 3],
            context: Cell::new(UNDEFINED),
            hooking: Cell::new(UNDEFINED),
        });
        let source = Rc::clone(&roots);
        heap.add_root_source(move |t| source.trace(t));
        JobState {
            roots,
            closures: RefCell::default(),
            steps: HostSteps::default(),
            tracker: Cell::new(None),
            hook: Cell::new(None),
            heard: Cell::new(false),
            direct: Cell::new(true),
            direct_realm: Cell::new(UNDEFINED),
            attention: Cell::new(0),
            agent: ep9_platform::waiters::Agent::new(),
        }
    }

    /// The context of the code that runs now (ASYNC-CONTEXT), or undefined.
    #[inline(always)]
    pub fn context(&self) -> u64 {
        self.roots.context.get()
    }

    /// Makes `v` the context: a cell, or undefined for none. Gives the one before. Not a GC point.
    #[inline]
    pub fn set_context(&self, rt: &Runtime, v: u64) -> u64 {
        debug_assert!(v == UNDEFINED || kind::is_cell_bits(v));
        let old = self.roots.context.replace(v);
        if (old == UNDEFINED) != (v == UNDEFINED) {
            self.note(attention::CONTEXT, v != UNDEFINED);
            self.renew_direct(rt);
        }
        old
    }

    /// True if the fast paths are on ([`crate::call::human_fast_paths`]) and there is no context and no promise
    /// hook: a reaction and a job that is made now needs no place for one. The short ways of `then`, `await` and their jobs test it.
    #[inline(always)]
    pub fn is_direct(&self) -> bool {
        self.direct.get()
    }

    /// Finds [`JobState::is_direct`] again, after a change of what it says.
    pub fn renew_direct(&self, rt: &Runtime) {
        let direct =
            self.context() == UNDEFINED && !self.is_hooked() && crate::call::human_fast_paths(rt);
        self.direct.set(direct);
        self.renew_direct_realm();
    }

    /// Bits of [`attention`], or 0: then the job loop goes on with the next job.
    #[inline(always)]
    pub fn attention(&self) -> u32 {
        self.attention.get()
    }

    /// True if there is a promise hook (`abi/promise_hooks.rs`): then no promise may be left out.
    #[inline(always)]
    pub fn is_hooked(&self) -> bool {
        self.attention() & attention::HOOK != 0
    }

    pub fn promise_hook(&self) -> Option<PromiseHook> {
        self.hook.get()
    }

    /// `Cx::set_promise_hook`. Not a GC point.
    pub fn set_promise_hook(&self, rt: &Runtime, hook: Option<PromiseHook>) {
        self.hook.set(hook);
        if hook.is_some() == self.is_hooked() {
            return;
        }
        self.note(attention::HOOK, hook.is_some());
        self.renew_direct(rt);
        self.roots.promise_cache.first_shape.set(UNDEFINED);
        let runs = hook.is_some() && !self.is_resuming_await();
        self.roots
            .hooking
            .set(if runs { self.running() } else { UNDEFINED });
    }

    /// The promise that the job settles which set the hook, or anything else for none, and whether the hook heard that it
    /// is settled. Once.
    pub fn take_hooking_promise(&self) -> (u64, bool) {
        (self.roots.hooking.replace(UNDEFINED), self.heard.take())
    }

    /// The hook hears that `p` is about to be settled.
    pub fn hears_of(&self, p: u64) {
        if self.roots.hooking.get() == p {
            self.heard.set(true);
        }
    }

    /// Sets a bit of [`attention`], or takes it away.
    pub fn note(&self, bit: u32, on: bool) {
        let others = self.attention.get() & !bit;
        self.attention.set(others | if on { bit } else { 0 });
    }

    /// The first record of the async-waiter chain ([`async_waiter`]), or undefined.
    pub fn async_waiters(&self) -> u64 {
        self.roots.async_waiters.get()
    }

    pub fn set_async_waiters(&self, v: u64) {
        self.note(attention::WAITERS, v != UNDEFINED);
        self.roots.async_waiters.set(v);
    }

    /// The atom `then` (a root), or undefined before `Cx::then_key` filled it.
    pub fn then_key(&self) -> u64 {
        self.roots.then_key.get()
    }

    /// True if Get(`o`, "then") of the object `o` gives undefined and runs no JS ([`NoThen`]).
    /// False says nothing. Not a GC point.
    #[inline(always)]
    pub fn has_no_then(&self, o: u64) -> bool {
        let (e, id) = self.roots.no_then.entry(o);
        id == e.shape.get() as u32 && crate::validity::valid_cell(e.chain.get())
    }

    /// Notes that Get(`o`, "then") gave undefined. At the second note of one shape it walks the
    /// chain and fills the entry, if the storage alone says that no object there has the key. GC
    /// point: `o` lives in a Rust local (CSS).
    #[cold]
    #[inline(never)]
    pub fn note_no_then(&self, rt: &Runtime, o: u64) {
        let (e, id) = self.roots.no_then.entry(o);
        if e.seen.replace(id) != id || e.refused.get() == id {
            return;
        }
        let s = shape::shape_of(o);
        if let Some(chain) = self.chain_with_no_then(rt, o, s) {
            e.shape.set(s);
            e.chain.set(chain);
        } else {
            e.refused.set(id);
        }
    }

    /// The validity cell of the prototype of `o`, whose shape is `s`, if no object of the shape `s`
    /// has a property `then`, own or inherited. GC point.
    fn chain_with_no_then(&self, rt: &Runtime, o: u64, s: u64) -> Option<u64> {
        use shape::flag::{DICTIONARY, UNIQUE};
        if shape::flags(s) & (DICTIONARY | UNIQUE) != 0 {
            return None;
        }
        // The cell first: from here on a change of the chain makes it invalid.
        let chain = crate::validity::cell_for(rt, shape::proto(s))?;
        let key = self.then_key();
        // `(undefined, 0)` is no property at all, or one that is undefined and fixed (not writable,
        // enumerable or configurable). A fixed one on the prototype stays undefined. A fixed one of
        // `o` itself says nothing for the next object of this shape, whose `then` may be a function.
        let none = crate::property::stored_get(rt, o, key) == Some((UNDEFINED, 0))
            && crate::props::own_get_with(rt, o, key, crate::key::Probe::Bits).is_none();
        none.then_some(chain)
    }

    /// True if the table refused the shape of `o` since the last GC.
    #[cfg(test)]
    pub fn refuses(&self, o: u64) -> bool {
        let (e, id) = self.roots.no_then.entry(o);
        e.refused.get() == id
    }

    /// Sets the atom `then`. The cache has no place for a key that was not there.
    pub fn set_then_key(&self, v: u64) {
        self.roots.then_key.set(v);
        self.roots.promise_cache.clear();
    }

    /// The atom `resolve` (a root), or undefined before `Cx::resolve_key` filled it.
    pub fn resolve_key(&self) -> u64 {
        self.roots.resolve_key.get()
    }

    /// Sets the atom `resolve`, as [`JobState::set_then_key`].
    pub fn set_resolve_key(&self, v: u64) {
        self.roots.resolve_key.set(v);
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
            self.renew_direct_realm();
        }
        home.get() == realm
    }

    /// [`JobState::home_realm`] while [`JobState::is_direct`] is true, else undefined, which is no realm: one test
    /// for the two.
    #[inline(always)]
    pub fn direct_realm(&self) -> u64 {
        self.direct_realm.get()
    }

    fn renew_direct_realm(&self) {
        let home = self.home_realm();
        let realm = if self.is_direct() { home } else { UNDEFINED };
        self.direct_realm.set(realm);
    }

    /// The isolate's waiter-list agent.
    pub fn agent(&self) -> &ep9_platform::waiters::Agent {
        &self.agent
    }

    /// True if the first job of the queue has a context: a [`JobKind::Context`].
    #[inline]
    pub fn context_comes(&self) -> bool {
        let q = self.roots.queue.jobs();
        q.get(0).is_some_and(|j| j.kind == JobKind::Context)
    }

    /// What the last job works on (its operand `a`), or undefined for an empty queue.
    pub fn queue_tail(&self) -> u64 {
        let q = self.roots.queue.jobs();
        let last = q.len().checked_sub(1).and_then(|i| q.get(i));
        last.map_or(UNDEFINED, |j| j.a)
    }

    /// What the first job works on (its operand `a`), or undefined for an empty queue.
    pub fn queue_head(&self) -> u64 {
        self.roots.queue.jobs().get(0).map_or(UNDEFINED, |j| j.a)
    }

    /// The queued jobs, first to last.
    #[cfg(test)]
    pub fn queued(&self) -> Vec<Job> {
        let q = self.roots.queue.jobs();
        (0..q.len()).filter_map(|i| q.get(i).copied()).collect()
    }

    /// The places of the queue's ring.
    #[cfg(test)]
    pub fn queue_capacity(&self) -> usize {
        self.roots.queue.jobs().capacity()
    }

    /// The bytes of the queue's ring that the heap counts.
    #[cfg(test)]
    pub fn queue_counted(&self) -> usize {
        self.roots.queue.counted.get()
    }

    /// A weak reference on the roots, with the ring in them.
    #[cfg(test)]
    pub fn weak_roots(&self) -> std::rc::Weak<dyn core::any::Any> {
        let roots: Rc<dyn core::any::Any> = Rc::clone(&self.roots) as _;
        Rc::downgrade(&roots)
    }

    /// The number of queued jobs.
    #[inline]
    pub fn queue_len(&self) -> usize {
        self.roots.queue.jobs().len()
    }

    /// Appends a job to the queue. GC point, when a queue that grows finds the heap at its limit
    /// (or under GC-stress): the caller holds what it needs after it in Rust locals (CSS), and
    /// makes no store without a barrier into a cell that it made before.
    #[inline(always)]
    pub fn push(&self, heap: &Heap, j: Job) {
        let q = &self.roots.queue;
        if q.jobs().len() == q.jobs().capacity() {
            // `j` is in registers or on the stack, so a GC keeps its cells.
            q.grow(heap);
        }
        q.with(|q| {
            // SAFETY: a full ring got a free place from `grow`, which ends the program if it
            // cannot.
            unsafe { core::hint::assert_unchecked(q.len() < q.capacity()) };
            q.push(j);
        });
    }

    /// Turns the last `n` jobs of the queue round. The next GC visits each of them (a GC in one of
    /// their pushes has seen the first ones only). Not a GC point.
    #[cold]
    #[inline(never)]
    pub fn reverse_last(&self, n: usize) {
        self.roots.queue.with(|q| {
            let first = q.len() - n;
            for i in 0..n / 2 {
                q.swap(first + i, first + n - 1 - i);
            }
            let moved = q.rest_mut(first).into_iter().flatten();
            moved.for_each(|j| j.seen = false);
        });
    }

    /// Takes the first job of the queue. Not a GC point: the caller holds its operands in Rust
    /// locals (CSS).
    #[inline]
    pub fn pop(&self) -> Option<Job> {
        self.roots.queue.with(|q| {
            let j = q.pop();
            if cfg!(target_vendor = "apple") && q.len() >= JobQueue::COLD {
                JobQueue::look_ahead(q);
            }
            j
        })
    }

    /// Drops every queued job (a termination: no job runs after it, as V8 drops its
    /// microtask queue then). Not a GC point.
    pub fn clear_queue(&self) {
        self.roots.queue.with(Ring::clear);
    }

    /// Gives the memory of a long queue back, if the queue is empty now. Not a GC point.
    #[inline]
    pub fn trim_queue(&self, heap: &Heap) {
        let q = &self.roots.queue;
        if q.jobs().capacity() > JobQueue::KEEP && q.jobs().is_empty() {
            q.shrink(heap);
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
            // The resolving functions of a promise have no name: `same_text`.
            if same_text(unsafe { &*s.info }.name.as_str(), name) {
                return s.info;
            }
        }
        let text = (!name.is_empty()).then(|| name.to_string());
        let key = (behaviour as usize, length, text);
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

    /// The FunctionInfo of `which`: [`JobState::closure_info`] of its `behaviour`, looked up once.
    #[inline(always)]
    pub fn resolver_info(&self, which: Resolver, behaviour: HostFn) -> *const FunctionInfo {
        let kept = self.roots.resolvers[which as usize].get();
        if kept.is_null() {
            return self.first_resolver_info(which, behaviour);
        }
        kept
    }

    #[cold]
    #[inline(never)]
    fn first_resolver_info(&self, which: Resolver, behaviour: HostFn) -> *const FunctionInfo {
        let info = self.closure_info(behaviour, "", which.length() as u32);
        self.roots.resolvers[which as usize].set(info);
        info
    }

    /// The string `fulfilled` or `rejected`. GC point at its first use.
    pub fn status(&self, rt: &Runtime, fulfilled: bool) -> u64 {
        let (s, text) = if fulfilled {
            (&self.roots.statuses[0], "fulfilled")
        } else {
            (&self.roots.statuses[1], "rejected")
        };
        if s.get() == UNDEFINED {
            s.set(crate::atoms::intern_str(rt, text));
        }
        s.get()
    }

    /// Sets the mark `resuming_await` (in the roots) to `on`; gives the value it had
    /// (`Cx::resume_await` puts it back after the resume, on its `Err` path too).
    pub fn set_resuming_await(&self, on: bool) -> bool {
        self.roots.resuming_await.replace(on)
    }

    /// Whether a job that goes on after an `await` runs now.
    pub fn is_resuming_await(&self) -> bool {
        self.roots.resuming_await.get()
    }

    /// The promise that the job that runs now settles: that of a reaction job with a handler. Undefined for
    /// any other job and for none. The async lines of a stack trace start there (`stack_frames.rs`).
    pub fn running(&self) -> u64 {
        let v = self.roots.running.get();
        if cell_kind(v) == kind::ELEMENTS.get() {
            Reaction::of_job(v).get(reaction::PROMISE)
        } else {
            v
        }
    }

    /// What [`JobState::set_running`] got last.
    pub fn running_word(&self) -> u64 {
        self.roots.running.get()
    }

    /// Whether that job is the first one of a fast `finally`.
    pub fn runs_finally(&self) -> bool {
        let v = self.roots.running.get();
        cell_kind(v) == kind::ELEMENTS.get()
            && Reaction::of_job(v).get(reaction::REJECT) == int32_bits(reaction::FINALLY)
    }

    /// Notes the job that starts: the derived promise or the reaction cell that it has.
    #[inline(always)]
    pub fn set_running(&self, promise: u64) {
        self.roots.running.set(promise);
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

/// The shape of a record of the promise functions: a SLOT_OBJECT with a null prototype. It hangs
/// where [`generator_shape`] does, so it is of no realm. GC point.
#[inline]
pub(crate) fn record_shape(rt: &Runtime) -> u64 {
    let cached = &rt.jobs.roots.record_shape;
    if cached.get() == UNDEFINED {
        cached.set(shape::initial_shape(rt, NULL, kind::SLOT_OBJECT, 0));
    }
    cached.get()
}

/// The functions of a promise capability that have a kept FunctionInfo and the empty name.
#[derive(Clone, Copy)]
pub(crate) enum Resolver {
    /// The first resolve function of a promise (`Cx::resolving_function`).
    Resolve = 0,
    /// Its first reject function.
    Reject = 1,
    /// A GetCapabilitiesExecutor function (NewPromiseCapability, §27.2.1.5).
    Executor = 2,
}

impl Resolver {
    /// Its `length`.
    const fn length(self) -> i32 {
        match self {
            Resolver::Resolve | Resolver::Reject => 1,
            Resolver::Executor => 2,
        }
    }
}

/// The shape of [`resolver_closure`]. GC point.
#[inline(always)]
pub(crate) fn resolver_shape(rt: &Runtime) -> u64 {
    match shape::made_function_shape(rt) {
        Some(s) => s,
        None => shape::function_shape(rt),
    }
}

/// A new built-in closure `which` of the shape `s` ([`resolver_shape`]) for its FunctionInfo `info`,
/// with `data` as what it captures: `object::new_function` inside its caller. GC point.
#[inline(always)]
pub(crate) fn resolver_closure(
    rt: &Runtime,
    s: u64,
    (which, info): (Resolver, *const FunctionInfo),
    data: u64,
) -> u64 {
    use crate::external_ref::ExternalRef;
    use object::{fun, obj};
    // GC point: `s` and `data` live in Rust locals (CSS).
    let slots = obj::FIXED + 8 * fun::FIXED;
    let c = rt.alloc(kind::FUNCTION, slots + 8 * usize::from(fun::CAPACITY));
    // The size function reads the in-object count: set it before the next GC point.
    // SAFETY: `c` is the new live cell.
    let header = unsafe { c.header() };
    header.set_flags(u16::from(fun::CAPACITY));
    ep9_heap::set_shape(
        header,
        rt.heap.shape_id_of(object::cell(s)),
        rt.heap.barrier(),
    );
    let put = crate::arguments::InitStores::new();
    put.init(c, fun::INFO, ExternalRef::new(info).to_word());
    put.init(c, fun::CONTEXT, data);
    put.init(c, fun::REALM, rt.root(crate::runtime::Root::Realm));
    put.init(c, slots, int32_bits(which.length()));
    put.init(c, slots + 8, rt.atom(Atom::Empty));
    c.to_value().to_bits()
}

/// The shape of the objects `o` of the current realm: OBJECT, %Object.prototype%, one in-object
/// slot for each key, in order, each a data property {w, e, c} that takes any Value. `None` if the
/// shape tree has no free place; then the next [`shape::ITER_RESULT_RETRY`] objects do not try
/// again. GC point.
#[inline]
pub(crate) fn kept_shape(rt: &Runtime, o: PromiseObject) -> Option<u64> {
    let s = rt.jobs.roots.kept_shapes[o as usize].get();
    if kind::is_cell_bits(s) {
        return Some(s);
    }
    make_kept_shape(rt, o)
}

#[cold]
#[inline(never)]
fn make_kept_shape(rt: &Runtime, o: PromiseObject) -> Option<u64> {
    let slot = &rt.jobs.roots.kept_shapes[o as usize];
    if let Some(left) = crate::runtime::val(slot.get()).as_int32()
        && left > 0
    {
        slot.set(int32_bits(left - 1));
        return None;
    }
    let proto = rt.root(crate::runtime::Root::ObjectPrototype);
    // GC points: `s` lives in a Rust local (CSS).
    let mut s = shape::initial_shape(rt, proto, kind::OBJECT, o.keys().len() as u8);
    for k in o.keys() {
        match shape::add(
            rt,
            s,
            crate::atoms::intern_str(rt, k),
            object::attr::DEFAULT,
        ) {
            shape::Added::Shape(c) => s = c,
            shape::Added::Dictionary => {
                slot.set(int32_bits(shape::ITER_RESULT_RETRY));
                return None;
            }
        }
    }
    crate::field_rep::widen_all(rt, s);
    slot.set(s);
    Some(s)
}

/// Empties the caches of the current realm: the promise cache ([`PromiseCache`]), the kept shapes
/// ([`kept_shape`]) and the shape caches (`shape::clear_realm_caches`, which has the reason). The 2
/// realm switches call it. Not a GC point.
pub(crate) fn clear_realm_caches(rt: &Runtime) {
    rt.jobs.roots.promise_cache.clear();
    for s in &rt.jobs.roots.kept_shapes {
        s.set(UNDEFINED);
    }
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

// ---- the startup snapshot (`snapshot/`) ---------------------------------------------------------

impl JobState {
    /// True if no job, promise or cache changed a word since [`JobState::new`]: an image needs none.
    /// (The closure infos and their slots are Rust memory that a new isolate makes at the first use.)
    pub(crate) fn is_new(&self) -> bool {
        let JobRoots {
            queue,
            rejected_head,
            rejected_tail,
            async_modules,
            async_waiters,
            then_key,
            resolve_key,
            home_realm,
            promise_cache,
            no_then,
            generator_shape,
            record_shape,
            kept_shapes,
            statuses,
            settling_derived,
            resuming_await,
            running,
            closure_slots: _,
            resolvers: _,
            context,
            hooking,
        } = &*self.roots;
        let words = [
            rejected_head,
            rejected_tail,
            async_modules,
            async_waiters,
            then_key,
            resolve_key,
            home_realm,
            generator_shape,
            record_shape,
            running,
            context,
            &self.direct_realm,
            hooking,
        ];
        let words = words.into_iter().chain(kept_shapes).chain(statuses);
        words
            .chain(promise_cache.roots())
            .chain(no_then.0.iter().map(|e| &e.shape))
            .all(|w| w.get() == UNDEFINED)
            && queue.with(|q| q.is_empty())
            && !settling_derived.get()
            && !resuming_await.get()
            && self.attention.get() == 0
            && self.closures.borrow().is_empty()
            && self.steps.is_new()
    }
}

// ---- the waits of host flows (`abi/host_flow.rs`) ------------------------------------------------

/// The fields of a [`HostWait`]: an ELEMENTS list of [`host_wait::COUNT`] (48 bytes).
pub(crate) mod host_wait {
    /// The place of the step in [`super::HostSteps`]: an int32.
    pub const STEP: usize = 0;
    /// The state: an Array.
    pub const STATE: usize = 1;
    /// The realm that was current at the wait: the step runs there.
    pub const REALM: usize = 2;
    /// The next entry of the list of the promise (undefined: last), or the int32 [`super::reaction::LEFT`]
    /// in no list: a wait gives one job.
    pub const NEXT: usize = 3;
    pub const COUNT: usize = 4;
}

/// A wait of a host flow for a promise, with no closure and no capability (HOST-AWAIT): an entry of
/// the list of a pending promise, or the operand of a job in a realm that is not the home realm.
///
/// ```text
///   await_host(p, step, state)
///     p pending               a wait in the list of p ──p settles──> a job
///     p settled, no promise   a job at once, with no cell
///   the job                   step(cx, state, v, rejected) in the realm of the wait
/// ```
#[derive(Clone, Copy)]
pub(crate) struct HostWait(u64);

impl HostWait {
    /// The [`host_wait::NEXT`] of a wait that a job takes and that stands in no list.
    pub const LEFT: u64 = int32_bits(reaction::LEFT);

    /// A new wait before the entry `next` (undefined: none), or [`HostWait::LEFT`]. GC point.
    #[inline]
    pub fn make(rt: &Runtime, step: u64, state: u64, realm: u64, next: u64) -> HostWait {
        // The order of the constants of `host_wait`.
        let fields: [u64; host_wait::COUNT] = [step, state, realm, next];
        HostWait(object::new_list_of(rt, fields))
    }

    /// The ELEMENTS list `v` as a wait. Panics in every build for any other list, as each forged entry
    /// does ([`Entry::from_field`]).
    #[cold]
    #[inline(never)]
    pub fn of(v: u64) -> HostWait {
        let w = HostWait(v);
        if object::list_len(v) != host_wait::COUNT
            || !val(w.get(host_wait::STEP)).is_int32()
            || !kind::is_array(w.get(host_wait::STATE))
            || !crate::realm::is_realm(w.get(host_wait::REALM))
            || w.get(host_wait::NEXT) == HostWait::LEFT
        {
            forged_reaction();
        }
        w
    }

    /// The wait of a job ([`JobKind::Host`]).
    pub fn of_job(cell: u64) -> HostWait {
        debug_assert!(object::list_len(cell) == host_wait::COUNT);
        HostWait(cell)
    }

    pub fn bits(self) -> u64 {
        self.0
    }

    /// Field `i`, a constant of [`host_wait`].
    #[inline(always)]
    pub fn get(self, i: usize) -> u64 {
        debug_assert!(i < host_wait::COUNT);
        object::rd(object::cell(self.0), object::elems::DATA + 8 * i)
    }

    /// The job of this wait, which leaves its list. Not a GC point.
    #[inline(never)]
    pub fn into_job(self, rt: &Runtime, reject: bool, v: u64) -> Job {
        // It keeps no neighbour (as each entry: `Entry::into_job`).
        put_plain(object::cell(self.0), host_wait::NEXT, HostWait::LEFT);
        let [step, state, realm] =
            [host_wait::STEP, host_wait::STATE, host_wait::REALM].map(|i| self.get(i));
        if realm == rt.jobs.home_realm() {
            Job::host(state, v, step, reject)
        } else {
            Job::host(self.0, v, UNDEFINED, reject)
        }
    }
}

impl Job {
    /// The step `step` of the flow with the state `state`, in the home realm. With `step` undefined
    /// `state` is a wait, which has the step, the state and the realm.
    #[inline(always)]
    pub fn host(state: u64, v: u64, step: u64, reject: bool) -> Job {
        Job {
            reject,
            ..Job::new(JobKind::Host, state, v, step)
        }
    }
}

/// The steps that the host flows of this isolate use, in the order of their first use. A cell and a job have
/// the place of a step here, an int32: no address of code is in a heap cell (H13: a snapshot can write each
/// word), and a word that no step gave is no step.
#[derive(Default)]
pub(crate) struct HostSteps {
    list: RefCell<Vec<HostStep>>,
    places: RefCell<HashMap<usize, i32, BuildHasherDefault<ClosureHasher>>>,
    /// The step of the last wait and its place: a flow waits again and again with one step.
    last: Cell<Option<(HostStep, i32)>>,
}

impl HostSteps {
    /// The place of `step`, as an int32.
    #[inline(always)]
    pub fn place(&self, step: HostStep) -> u64 {
        match self.last.get() {
            Some((last, i)) if address(last) == address(step) => int32_bits(i),
            _ => int32_bits(self.find(step)),
        }
    }

    #[inline(never)]
    fn find(&self, step: HostStep) -> i32 {
        let i = *self
            .places
            .borrow_mut()
            .entry(address(step))
            .or_insert_with(|| {
                let mut list = self.list.borrow_mut();
                list.push(step);
                list.len() as i32 - 1
            });
        self.last.set(Some((step, i)));
        i
    }

    /// The step at the place `word`. Panics in every build for any other word: it comes from a forged
    /// reaction ([`Entry::from_field`]).
    #[inline(always)]
    pub fn at(&self, word: u64) -> HostStep {
        match self.last.get() {
            Some((last, i)) if int32_bits(i) == word => last,
            _ => self.read(word),
        }
    }

    /// True if no host waited so far.
    fn is_new(&self) -> bool {
        self.last.get().is_none()
            && self.list.borrow().is_empty()
            && self.places.borrow().is_empty()
    }

    #[inline(never)]
    fn read(&self, word: u64) -> HostStep {
        let place = val(word).as_int32().and_then(|i| usize::try_from(i).ok());
        let step = place.and_then(|i| self.list.borrow().get(i).copied());
        step.unwrap_or_else(|| forged_reaction())
    }
}

fn address(step: HostStep) -> usize {
    (step as *const ()).addr()
}

impl JobState {
    #[inline(always)]
    pub fn steps(&self) -> &HostSteps {
        &self.steps
    }

    /// The state of the host flow whose step runs now (`Cx::host_step_job`), or `None`.
    #[inline]
    pub fn running_flow(&self) -> Option<u64> {
        Some(self.roots.running.get()).filter(|&v| kind::is_array(v))
    }
}

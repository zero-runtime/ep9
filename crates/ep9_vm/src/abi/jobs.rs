//! Jobs and promises on the builtin ABI (owner P4-PROMISE; RT-9, H20): the job queue
//! (`enqueue_job`, `perform_microtask_checkpoint`), built-in closures (`new_builtin_closure`,
//! `closure_data`), the Promise abstract operations of §27.2.1-§27.2.5 and
//! HostPromiseRejectionTracker. `ep9_builtins` (`promise.rs`) builds the Promise constructor
//! and its methods on these; the VM finds `%Promise%` through `IntrinsicId::Promise`, so
//! VM code (month 3: async functions) uses them without `ep9_builtins`.
//!
//! ```text
//! new Promise(executor)          new_promise + create_resolving_functions, Call(executor)
//! resolve(x) (a closure)         x a thenable? enqueue a THENABLE job : fulfill_promise
//! p.then(f, r)                   perform_promise_then: pending? append a reaction
//!                                                      : enqueue a REACTION job
//!                                perform_promise_then_derived: the new promise is that reaction
//!                                                      itself (`jobs::Derived`)
//! fulfill_promise / reject_promise   state, result, then one REACTION job per reaction
//! perform_microtask_checkpoint   run the queue in order until it is empty (one interrupt
//!                                budget unit per job; termination stops it and clears it),
//!                                then the FinalizationRegistry cleanup until none is pending
//!                                (one budget unit per callback), then ClearKeptObjects
//! ```
//!
//! | Method | Spec |
//! |---|---|
//! | `enqueue_job(callback, argument)` | HostEnqueuePromiseJob (§9.5.5) of a job that calls `callback(argument)` |
//! | `perform_microtask_checkpoint()` | runs every queued job (HTML "perform a microtask checkpoint"); only with no JS on the stack |
//! | `new_builtin_closure(behaviour, name, length, data)`, `closure_data(f)` | CreateBuiltinFunction (§10.3.4) of an Abstract Closure: `data` is what it captures |
//! | `is_promise(v)` | IsPromise (§27.2.1.6) |
//! | `new_promise(proto)` | the object of `new Promise` steps 3-7 (state pending) |
//! | `promise_state(p)`, `promise_result(p)` | `[[PromiseState]]`, `[[PromiseResult]]` |
//! | `create_resolving_functions(p)` | CreateResolvingFunctions (§27.2.1.3) |
//! | `fulfill_promise(p, v)`, `reject_promise(p, r)` | FulfillPromise (§27.2.1.4), RejectPromise (§27.2.1.7) |
//! | `new_promise_capability(c)` | NewPromiseCapability (§27.2.1.5) |
//! | `promise_resolve(c, x)`, `promise_reject(c, r)` | PromiseResolve (§27.2.4.7.1); Promise.reject steps 2-4 (§27.2.4.6) |
//! | `perform_promise_then(p, f, r, capability)`, `promise_finally_fast(p, f)` | PerformPromiseThen (§27.2.5.4.1); `finally` of a plain promise (§27.2.5.3) |
//! | `new_error_object(proto, message)` | an Error instance (`[[ErrorData]]`) with a stack, for `AggregateError` |
//! | `catch_exception(t)` | the `[[Value]]` of a throw completion, taken (a `catch`; a termination passes on) |
//!
//! Errors from a job: a reaction job turns a throw of its handler into a rejection; a throw
//! that still leaves a job (a capability's `resolve` or `reject`, an embedder callback) stops
//! the checkpoint with that exception pending, and the jobs behind it stay queued.

use ep9_value::{JsResult, Throw};

mod combinators;
mod species;

pub use combinators::{PromiseCombination, PromiseCombinator, PromiseListState};

use super::promise_hooks::PromiseEvent;
use super::{
    Cx, HostFn, IteratorRecord, JsFunction, JsKey, JsObject, JsString, JsValue, Local, ObjectClass,
};
use crate::builtins::{self, BuiltinId, IntrinsicId};
use crate::conv::describe;
use crate::error;
use crate::frame::{NULL, UNDEFINED};
use crate::jobs::{
    self, AllRecord, Derived, Entry, Job, JobKind, PromiseFields, PromiseObject, Rare, Reaction,
    Resolver, Waiting, all_record, attention, promise, reaction, rejected, resolving,
};
use crate::object::{self, attr};
use crate::runtime::{Atom, ErrorKind};
use crate::{
    accessor, atoms, call, elements, key::Probe, kinds, property, props, realm, shape, symbol,
};

/// The state of a promise (`[[PromiseState]]`, §27.2.6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromiseState {
    Pending,
    Fulfilled,
    Rejected,
}

/// The operation of HostPromiseRejectionTracker (§27.2.1.9).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromiseRejectionOperation {
    /// A promise was rejected while it had no handler.
    Reject,
    /// A handler was added to a rejected promise that had none.
    Handle,
}

/// An embedder's HostPromiseRejectionTracker (`IsolateConfig::promise_rejection_tracker`):
/// called with the promise and the operation. It cannot throw (a pending exception is dropped),
/// and must not run a microtask checkpoint: in a host call or a reaction job that gives an Error.
/// The VM keeps its own list of unhandled rejections (`Isolate::take_unhandled_rejections`).
pub type PromiseRejectionTracker =
    for<'s> fn(&mut Cx<'s>, Local<'s, JsObject>, PromiseRejectionOperation);

/// A PromiseCapability Record (§27.2.1.1). Holds `Local`s, so it is stack-only (H20 R2).
#[derive(Clone, Copy, Debug)]
pub struct PromiseCapability<'s> {
    pub promise: Local<'s, JsObject>,
    pub resolve: Local<'s>,
    pub reject: Local<'s>,
}

/// The place of a `throw` statement: [`Cx::thrown_at`].
#[derive(Clone, Copy, Debug)]
pub struct ThrownAt(Option<crate::runtime::Site>);

impl<'s> Cx<'s> {
    // ---- records -------------------------------------------------------------------------

    /// A new internal record (a PromiseReaction-class object, null prototype) of `n` slots.
    fn record(&mut self, n: usize) -> Local<'s, JsObject> {
        self.new_object_with_slots(Local::null(), ObjectClass::PromiseReaction, n)
    }

    /// Slot `i` of a record or a promise (no class check: VM-made objects only).
    fn rec_get(&self, o: Local<'s, JsObject>, i: usize) -> Local<'s> {
        Self::local(object::slot_get(o.bits(), i))
    }

    fn rec_set(&mut self, o: Local<'s, JsObject>, i: usize, v: impl Into<Local<'s>>) {
        object::slot_set(self.rt(), o.bits(), i, v.into().bits());
    }

    /// Catches the throw completion `t`: takes its pending exception and returns the thrown
    /// value (the `[[Value]]` of a `Completion(...)` the spec then handles, as a JS `catch`
    /// does). While the isolate terminates it gives `Err(t)` back: a termination cannot be
    /// caught.
    pub fn catch_exception(&mut self, t: Throw) -> JsResult<Local<'s>> {
        let rt = self.rt();
        if rt.terminating.get() {
            return Err(t);
        }
        let e = rt.take_pending();
        rt.shared.throw_site.take();
        crate::debug::caught(rt);
        debug_assert!(e != 0, "a throw completion without a pending exception");
        Ok(Self::local(if e == 0 { UNDEFINED } else { e }))
    }

    /// Where a `throw` statement threw the pending exception, before [`Cx::catch_exception`] takes it: nothing for
    /// an error of the engine or of a host function. ([`Exception::location`](crate::Exception) of an Error is the
    /// place where it was made.) Not a GC point.
    pub fn thrown_at(&self) -> ThrownAt {
        ThrownAt(self.rt().shared.throw_site.get())
    }

    /// [`Cx::throw`] of a value that was caught, with its place.
    pub fn throw_again(&mut self, v: impl Into<Local<'s>>, at: ThrownAt) -> Throw {
        let rt = self.rt();
        rt.throw_value(v.into().bits());
        rt.shared.throw_site.set(at.0);
        Throw
    }

    /// The file, the line and the column of `at`.
    pub fn thrown_place(&self, at: ThrownAt) -> Option<crate::SourceLocation> {
        let site = at.0?;
        // SAFETY: sites name units of this isolate, which live until it drops.
        let unit = unsafe { &*self.rt().unit(site.unit) };
        let (line, column) = unit.line_column(site.offset)?;
        Some(crate::SourceLocation {
            file: unit.file.clone(),
            line,
            column,
        })
    }

    // ---- built-in closures ------------------------------------------------------------------

    /// CreateBuiltinFunction (§10.3.4) of an Abstract Closure: a new function object that runs
    /// `behaviour` (a host function), with the `name` and `length` properties, no `prototype`
    /// and no `[[Construct]]`, and `data` as what the closure captures ([`Cx::closure_data`]
    /// of `args.callee()` reads it back). One FunctionInfo per behaviour, name and length per
    /// isolate. GC point.
    pub fn new_builtin_closure(
        &mut self,
        behaviour: HostFn,
        name: &str,
        length: u32,
        data: impl Into<Local<'s>>,
    ) -> Local<'s, JsFunction> {
        let data = data.into();
        let rt = self.rt();
        let info = rt.jobs.closure_info(behaviour, name, length);
        // A host function's context word is not read by calls (host frames get no context),
        // so it holds the closure data; the function cell traces it.
        Self::local(object::new_function(rt, info, data.bits()))
    }

    /// The data of a built-in closure made by [`Cx::new_builtin_closure`] (undefined for any
    /// other value).
    pub fn closure_data(&self, f: impl Into<Local<'s>>) -> Local<'s> {
        let f = f.into().bits();
        if !kinds::is_function(f) || object::function_info(f).host.is_none() {
            return Local::undefined();
        }
        Self::local(object::function_context(f))
    }

    // ---- the job queue --------------------------------------------------------------------

    /// Appends `job` to the queue (HostEnqueuePromiseJob, §9.5.5). GC point (`JobState::push`).
    #[inline(always)]
    pub(super) fn push_job(&self, job: Job) {
        let rt = self.rt();
        rt.jobs.push(&rt.heap, job);
    }

    /// [`Cx::push_job`] of a job that the code that runs now makes, in a context with the context
    /// (`jobs.rs`, ASYNC-CONTEXT). The job of a reaction that waited has the one of the reaction. GC point.
    #[inline(always)]
    pub(super) fn push_new_job(&self, job: Job) {
        if !self.rt().jobs.is_direct() {
            // (a call that takes no job: one would put each job on the stack first)
            self.push_context();
        }
        self.push_job(job);
    }

    /// The place before a job that runs in the context of now, if there is one. GC point.
    #[cold]
    #[inline(never)]
    fn push_context(&self) {
        let context = self.rt().jobs.context();
        if context != UNDEFINED {
            self.push_job(Job::context(context));
        }
    }

    /// HostEnqueuePromiseJob (§9.5.5) for an embedder: a job that calls `callback` with
    /// `this` undefined and the one argument `argument`. Runs at the next microtask checkpoint,
    /// after the jobs queued before it. TypeError if `callback` is not callable.
    pub fn enqueue_job(
        &mut self,
        callback: impl Into<Local<'s>>,
        argument: impl Into<Local<'s>>,
    ) -> JsResult<()> {
        let (f, a) = (callback.into(), argument.into());
        if !f.is_callable() {
            let msg = format!("{} is not a function", describe(f.bits()));
            return Err(self.throw_type_error(&msg));
        }
        let job = Job::new(JobKind::Callback, f.bits(), a.bits(), UNDEFINED);
        self.push_new_job(job);
        Ok(())
    }

    /// Performs a microtask checkpoint: runs the queued jobs in order, and the jobs they
    /// queue, until the queue is empty. Each time the queue is empty it runs ClearKeptObjects
    /// and then the FinalizationRegistry cleanup jobs (`abi/weakref.rs`, M4-P4); the jobs a
    /// cleanup callback queues run in the same checkpoint, and a callback that throws stops it
    /// like a job that throws. A GC during a callback may find more dead targets: their
    /// callbacks run in the same checkpoint too, until no cleanup is pending, with no round
    /// cap (M4-P4 P4-ORCH-8; node `--expose-gc` runs them all). Each job and each cleanup
    /// callback (a JS or a builtin function) takes one interrupt budget unit and polls
    /// (M2-P2-POLL), and the cleanup list walks poll every 1,024 cells (`weakref::walk_step`),
    /// so an interrupt callback runs and `TerminateHandle` stops a job loop, a cleanup chain
    /// or a long walk; a termination also clears the queue, and the cells not yet served stay
    /// pending for a later checkpoint. A job that throws stops the checkpoint with its
    /// exception pending (`Err`); the jobs behind it stay queued. Every exit, `Err` too, runs
    /// ClearKeptObjects once more (M5-P1 GC5), so a WeakRef that a callback or a stopped job
    /// made keeps its target only to the end of the checkpoint (§9.10; Codex C2-2). The `Ok`
    /// exit then drops from the rejected list any promise that got a handler.
    ///
    /// Only with no JS on the stack (the spec runs it when the execution context stack is
    /// empty): `Isolate::with_cx_checkpoint` runs it after its scope, and an embedder inside
    /// `Isolate::with_cx` may call it there. From a host function it throws an Error and runs
    /// nothing, as from a step of a host flow and from a tracker hook in a job (`js_on_stack`).
    ///
    /// Each job runs in its own context ([`Cx::async_context`]), a cleanup callback in none. After `Ok` the
    /// context of the caller is there again. After a throw the one of the job that threw stays, for the report of
    /// the error: the caller puts its own back ([`Cx::swap_async_context`]).
    pub fn perform_microtask_checkpoint(&mut self) -> JsResult<()> {
        let rt = self.rt();
        if crate::jobs::js_on_stack(rt) {
            return Err(self.throw_error(
                ErrorKind::Error,
                "a microtask checkpoint needs an empty JS stack",
            ));
        }
        // (`outer` lives in a Rust local: CSS)
        let outer = rt.jobs.set_context(rt, UNDEFINED);
        self.run_checkpoint()?;
        rt.jobs.set_context(rt, outer);
        Ok(())
    }

    /// [`Cx::perform_microtask_checkpoint`], with the context of the caller there again after a throw too.
    pub(crate) fn checkpoint_in_own_context(&mut self) -> JsResult<()> {
        let outer = self.async_context();
        let r = self.perform_microtask_checkpoint();
        self.swap_async_context(outer);
        r
    }

    /// The steps of [`Cx::perform_microtask_checkpoint`], with no context.
    fn run_checkpoint(&mut self) -> JsResult<()> {
        let rt = self.rt();
        self.queue_head_after_async_waiters();
        loop {
            let ran = if crate::debug::connected(rt) || rt.jobs.is_hooked() {
                self.run_jobs_watched()
            } else {
                self.run_jobs()
            };
            rt.jobs.set_running(UNDEFINED);
            if let Err(t) = ran {
                return Err(self.checkpoint_exit(t));
            }
            // The queue is empty: ClearKeptObjects, then the FinalizationRegistry cleanup
            // jobs (07-runtime.md "Job order"; `abi/weakref.rs`), as HTML's microtask
            // checkpoint and node do: a target stays alive through every job of the
            // checkpoint. A callback may queue jobs: they run in this checkpoint. Each
            // callback takes a budget unit and polls (`cleanup_finalization_registries`).
            self.clear_kept_objects();
            if let Err(t) = self.cleanup_finalization_registries() {
                if rt.terminating.get() {
                    self.clear_queue();
                }
                return Err(self.checkpoint_exit(t));
            }
            if rt.jobs.queue_len() == 0 {
                // A GC inside a callback set the cleanup flag again: serve those cells now. No
                // round cap (P4-ORCH-8): a chain of callbacks that always kills a new target runs
                // as long as a JS loop does, and the poll of each callback stops it as a loop's
                // back edge does (R-GC-P4-3, Codex B1-2).
                if !rt.kept_objects.is_pending() {
                    break;
                }
                self.queue_head_after_async_waiters();
            }
            // Else a callback queued jobs. The first of them runs before the async waiters that
            // ended in a callback are served, which is node's order too: `run_jobs` looks for
            // waiters after a job, not before the first one.
        }
        // ClearKeptObjects at the end of the checkpoint, after the cleanup callbacks and the
        // jobs they queued: a callback may have made a WeakRef (AddToKeptObjects) and queued
        // nothing (Codex C2-2). Not a GC point. The `Err` exits run it in `checkpoint_exit`.
        self.clear_kept_objects();
        self.prune_rejected();
        rt.jobs.trim_queue(&rt.heap);
        Ok(())
    }

    /// The `Err` exit of [`Cx::perform_microtask_checkpoint`] (a job or a cleanup callback
    /// threw, or a poll stopped it): ClearKeptObjects, as the `Ok` exit runs it, then `t`.
    /// Without it the kept list held every target that the checkpoint's jobs made or read
    /// until the next checkpoint that ends `Ok` (DL M4-P4-OPEN (3); M5-P1 GC5). The jobs
    /// behind a throw stay queued: they run in a later checkpoint, as later jobs (§9.10.1).
    /// Not a GC point.
    fn checkpoint_exit(&mut self, t: Throw) -> Throw {
        self.clear_kept_objects();
        t
    }

    /// Drops every queued job (a termination: no job runs after it, as V8 drops its
    /// microtask queue then), and gives the memory of a long queue back.
    fn clear_queue(&mut self) {
        let rt = self.rt();
        rt.jobs.clear_queue();
        rt.jobs.trim_queue(&rt.heap);
    }

    /// Runs the queued jobs, and the jobs they queue, until the queue is empty: per job a poll, the
    /// job, then the async waiters that ended meanwhile. `Err`: a poll or a job stopped it; the
    /// queue is empty if the isolate terminates.
    ///
    /// JOB-LANE. Three kinds of jobs make up a chain of plain promises. Their common cases run
    /// here, with no call but the one of the handler:
    ///
    /// ```text
    ///   Reaction d, f, v   f is a function                r = f(v)
    ///                        r is no thenable               d is fulfilled with r (fulfill_own)
    ///                        r is a plain promise           a Thenable job d, r, then
    ///   Thenable d, t, _   t is a plain promise
    ///                        that is fulfilled              a Settle job d, the value of t
    ///                        that is pending                d stands in the list of t (wait_for)
    ///   Settle   d, v      v is no thenable               d is fulfilled with v (fulfill_own)
    ///   fulfill_own        one derived promise waits      its job, with the handler or without
    /// ```
    ///
    /// Each case tests what it needs before it changes anything, and gives every other job to the
    /// general steps ([`Cx::run_job`]): the same jobs in the same order. No case calls a tracker
    /// hook, so none needs the mark `settling_derived`. GC point; runs JS.
    ///
    /// The cases are in line only in a build with optimizations. In a debug build each value of a
    /// case has its own place in the frame of the loop, where the conservative scan finds it until
    /// the next job of the same kind: a program whose timers run only `await` jobs kept the last
    /// handler, and all that it holds, for ever.
    ///
    /// Never in line: some places of its frame are written by one kind of job only. In the frame of
    /// the checkpoint such a place kept the value of the last `await` job while a program ran only
    /// timers (Windows). A frame of its own is dead when the checkpoint calls its next functions.
    #[inline(never)]
    fn run_jobs(&mut self) -> JsResult<()> {
        let rt = self.rt();
        while rt.jobs.queue_len() != 0 {
            if let Err(t) = self.poll_interrupt() {
                self.clear_queue();
                return Err(t);
            }
            // QUIET-GC: exactly one job is queued, so little is alive. It stays queued: a root.
            if rt.jobs.queue_len() == 1 {
                rt.heap.quiet_point();
            }
            let Some(j) = rt.jobs.pop() else { break };
            let r = match j.kind {
                JobKind::Reaction => self.reaction_job(j),
                JobKind::Settle if self.settle_job(&j) => Ok(()),
                JobKind::Thenable if self.thenable_job(&j) => Ok(()),
                JobKind::Await => self.await_job_in_place(&j),
                JobKind::Element => {
                    rt.jobs.set_running(UNDEFINED);
                    self.element_job(j.a, Self::local(j.b), j.c, j.reject)
                }
                JobKind::Context => {
                    // (the job of this context is the next one)
                    rt.jobs.set_context(rt, j.a);
                    continue;
                }
                _ => self.run_job(j),
            };
            if let Err(t) = r {
                if rt.terminating.get() {
                    self.clear_queue();
                }
                return Err(t);
            }
            if rt.jobs.attention() != 0 {
                self.after_job();
                if rt.jobs.is_hooked() {
                    return self.run_jobs_watched();
                }
            }
        }
        Ok(())
    }

    /// The end of a job that ran in a context or set one, that has async waiters behind it or a promise hook. GC
    /// point; may run JS (the hook).
    #[cold]
    #[inline(never)]
    fn after_job(&mut self) {
        let rt = self.rt();
        let more = rt.jobs.attention() != attention::CONTEXT;
        if more && rt.jobs.is_hooked() {
            self.end_of_hooking_job();
        }
        // (a job that has a context sets it: often the same one)
        if more || !rt.jobs.context_comes() {
            rt.jobs.set_context(rt, UNDEFINED);
        }
        if more {
            self.queue_head_after_async_waiters();
        }
    }

    /// The steps 7-16 of the resolve function (§27.2.1.3.2) of the derived promise `d` with `v`,
    /// for the job that will settle it ([`Job::own`]), if they fulfill it. False, and nothing done,
    /// if `v` is an object that may have a `then` or if the flags of `d` are not those of a pending
    /// promise in no list. GC point (the queue).
    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    fn fulfill_own<const IN_LINE: bool>(&mut self, d: u64, v: u64) -> bool {
        if kinds::is_object(v) && (v == d || !self.has_no_then(v)) {
            return false;
        }
        let rt = self.rt();
        let Some(reactions) = Derived::of_own_job(d).fulfill(rt, v) else {
            return false;
        };
        self.trigger_fulfilled::<IN_LINE>(reactions, v);
        true
    }

    /// [`Cx::trigger_reactions`] of a promise that is fulfilled with `v` now: a list of one derived
    /// promise or one object of an `await` in place. The job of the entry is made in line, but behind the call of
    /// a handler (not `IN_LINE`): there it would cost the job loop registers. GC point.
    #[inline(always)]
    fn trigger_fulfilled<const IN_LINE: bool>(&mut self, reactions: u64, v: u64) {
        let Some(e) = Entry::from_field(reactions) else {
            return;
        };
        let alone = match e {
            Entry::Derived(_) | Entry::Await(_) => e.next() == UNDEFINED,
            Entry::Cell(_) => false,
            Entry::Rare(_) => {
                core::hint::cold_path();
                return self.trigger_rest(reactions, 0, false, Self::local(v));
            }
        };
        if !alone {
            return self.trigger_list(reactions, v);
        }
        self.push_job(if IN_LINE {
            e.job_in_place(self.rt(), false, v)
        } else {
            e.into_job(self.rt(), false, v)
        });
    }

    /// [`Cx::trigger_reactions`] of a fulfilled promise, for the lists that [`Cx::fulfill_own`]
    /// does not take in place. GC point.
    #[inline(never)]
    fn trigger_list(&mut self, reactions: u64, value: u64) {
        self.trigger_reactions(reactions, false, Self::local(value));
    }

    /// The common case of a job of [`JobKind::Settle`]; false, and nothing done, for any other.
    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    fn settle_job(&mut self, j: &Job) -> bool {
        // The realm `j.c` matters only for a `then` that runs and for a rejection.
        j.own && !j.reject && self.fulfill_own::<true>(j.a, j.b)
    }

    /// The common case of a job of [`JobKind::Thenable`]: [`Cx::thenable_job_shortcut`] holds, by
    /// the places of the last lookup, and the thenable is not rejected (then a tracker hook may
    /// run). False, and nothing done, for any other. GC point (the queue).
    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    fn thenable_job(&mut self, j: &Job) -> bool {
        let rt = self.rt();
        let (cache, home) = (rt.jobs.promise_cache(), self.cx.realm);
        if !j.own
            || !cache.is_builtin_then(j.c)
            || !cache.species_path_holds(j.b)
            || rt.jobs.direct_realm() != home
        {
            return false;
        }
        // The function `then` of the cache is of the current realm, so the job's realm is `home`.
        let Some(t) = PromiseFields::find(j.b) else {
            return false;
        };
        if let Some(v) = t.fulfilled_and_handled() {
            self.push_job(Job::settle(j.a, v, home, false, true));
        } else if t.known_state() == Some(promise::PENDING) {
            self.wait_for(Self::local(j.b), Self::local(j.a), true);
        } else {
            return false;
        }
        call::fast_hit!(21);
        true
    }

    /// A job of [`JobKind::Reaction`].
    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    fn reaction_job(&mut self, j: Job) -> JsResult<()> {
        let rt = self.rt();
        let (d, f, home) = (j.a, j.b, self.cx.realm);
        rt.jobs.set_running(d);
        if !kinds::is_function(f) || rt.jobs.home_realm() != home {
            return self.derived_job(Self::local(d), Self::local(f), Self::local(j.c));
        }
        // NewPromiseReactionJob: the call makes the realm of the handler the current one, and
        // `home` again after it.
        let r = super::callback::call_in_place(self.cx, f, UNDEFINED, [j.c]);
        let v = match r {
            Ok(v) => v,
            Err(t) => {
                let e = self.catch_exception(t)?;
                return self.settle_derived(Self::local(d), home, false, e, true);
            }
        };
        if self.fulfill_own::<false>(d, v) {
            return Ok(());
        }
        // The steps 7-15 of the resolve function (`resolve_promise`) for a plain promise.
        if v != d
            && let Some(v) = Self::local::<JsValue>(v).as_object()
            && (self.rt().jobs.is_direct() || self.in_plain_context())
            && let Some(then) = self.plain_then(v)
        {
            self.push_new_job(Job::thenable(d, v.bits(), then.bits(), true));
            return Ok(());
        }
        self.settle_derived(Self::local(d), home, true, Self::local(v), true)
    }

    /// Runs a job that left the queue (`jobs::JobKind` has the operands of each kind). It reads no
    /// cell itself: the steps of the kind load what they need.
    #[inline(never)]
    fn run_job(&mut self, j: Job) -> JsResult<()> {
        // `b` and `c` as Values; `a` as the promise that most kinds have there.
        let (p, b, c) = (
            Self::local::<JsObject>(j.a),
            Self::local(j.b),
            Self::local(j.c),
        );
        self.rt().jobs.set_running(match j.kind {
            JobKind::Reaction | JobKind::Cell => j.a,
            _ => UNDEFINED,
        });
        match j.kind {
            JobKind::Reaction => self.derived_job(p, b, c),
            JobKind::Cell => self.promise_reaction_job(Reaction::of_job(j.a), c, j.reject),
            JobKind::Settle => self.settle_derived(p, j.c, !j.reject, b, j.own),
            JobKind::Thenable => self.promise_resolve_thenable_job(p, b, c, j.own),
            JobKind::Await => self.await_job(j.a, b, j.reject),
            JobKind::Element => self.element_job(j.a, b, j.c, j.reject),
            JobKind::SyncStep => self.sync_step_job(&j),
            JobKind::Finally => self.finally_value_job(p, b, j.c),
            JobKind::Callback => self.call(p, Local::undefined(), &[b]).map(|_| ()),
            JobKind::Host => self.host_step_job(&j),
            // (the loops take it)
            JobKind::Context => unreachable!("a context is no job"),
        }
    }

    /// The reaction job of a derived promise `d` with a handler (`jobs::Derived`): its capability is
    /// `d` itself with the resolving functions of the home realm. The steps, the realms and the
    /// errors are those of the same job with a cell. (With no handler: `JobKind::Settle`.)
    fn derived_job(
        &mut self,
        d: Local<'s, JsObject>,
        handler: Local<'s>,
        argument: Local<'s>,
    ) -> JsResult<()> {
        debug_assert!(!handler.is_undefined());
        // NewPromiseReactionJob step 3 and the Job's steps d-f, as `promise_reaction_job` runs them.
        let saved = self.cx.realm;
        let handler_realm = realm::get_function_realm(self.rt(), handler.bits());
        if handler_realm != saved {
            realm::switch(self.cx, handler_realm);
        }
        let r = self.call(handler, Local::undefined(), &[argument]);
        if handler_realm != saved {
            realm::switch(self.cx, saved);
        }
        let (normal, value) = match r {
            Ok(v) => (true, v),
            Err(t) => (false, self.catch_exception(t)?),
        };
        // Steps h-i.
        let home = self.rt().jobs.home_realm();
        self.settle_derived(d, home, normal, value, true)
    }

    /// The Job of NewPromiseReactionJob (§27.2.2.1) for the Fulfill or the Reject half of the
    /// reaction cell `r`. Steps 2-4: the job's realm is GetFunctionRealm(handler) when the handler
    /// is not empty (else null: the current realm), so the job runs there (`realm::switch`), and an error that it makes before the handler
    /// runs (a RangeError of `call::call_with` while it pushes a bound handler's arguments) is
    /// that realm's (X-R2-1). The realm of the checkpoint is current again after the job, also
    /// after a throw.
    fn promise_reaction_job(
        &mut self,
        r: Reaction,
        argument: Local<'s>,
        reject: bool,
    ) -> JsResult<()> {
        if r.get(reaction::REJECT) == crate::frame::int32_bits(reaction::FINALLY) {
            // The reaction of a fast `finally` (`Cx::promise_finally_fast`): its job runs in
            // the realm of `finally`, not in the realm of onFinally.
            return self.finally_reaction_job(r, argument, reject);
        }
        // Job steps b-c. Let type be reaction.[[Type]]; let handler be reaction.[[Handler]].
        let handler = Self::local::<JsValue>(r.get(if reject {
            reaction::ON_REJECTED
        } else {
            reaction::ON_FULFILLED
        }));
        // NewPromiseReactionJob step 3. handlerRealm = GetFunctionRealm(handler) (v0 has no
        // Proxy, so it does not throw); an empty handler gives null: the current realm.
        let saved = self.cx.realm;
        let handler_realm = if handler.is_undefined() {
            saved
        } else {
            crate::realm::get_function_realm(self.rt(), handler.bits())
        };
        if handler_realm == saved {
            return self.promise_reaction_job_in(r, handler, argument, reject);
        }
        crate::realm::switch(self.cx, handler_realm);
        let res = self.promise_reaction_job_in(r, handler, argument, reject);
        crate::realm::switch(self.cx, saved);
        res
    }

    /// Steps a-i of the Job of NewPromiseReactionJob, in the job's realm.
    fn promise_reaction_job_in(
        &mut self,
        r: Reaction,
        handler: Local<'s>,
        argument: Local<'s>,
        reject: bool,
    ) -> JsResult<()> {
        // a. Let promiseCapability be reaction.[[Capability]].
        let cap_promise = Self::local::<JsValue>(r.get(reaction::PROMISE));
        // d-f. handlerResult: the argument as a normal (Fulfill) or throw (Reject) completion
        // when the handler is empty, else Completion(HostCallJobCallback(handler, undefined,
        // « argument »)).
        let (normal, value) = if handler.is_undefined() {
            (!reject, argument)
        } else {
            match self.call(handler, Local::undefined(), &[argument]) {
                Ok(v) => (true, v),
                Err(t) => (false, self.catch_exception(t)?),
            }
        };
        // g. If promiseCapability is undefined, then (assert: handlerResult is not abrupt)
        // return empty.
        if cap_promise.is_undefined() {
            debug_assert!(normal, "a reaction without a capability got a throw");
            return Ok(());
        }
        // h-i. Call(promiseCapability.[[Reject]] or .[[Resolve]], undefined, « value »).
        let f = Self::local::<JsValue>(r.get(if normal {
            reaction::RESOLVE
        } else {
            reaction::REJECT
        }));
        if realm::is_realm(f.bits()) {
            // The capability of `perform_promise_then_derived` in a realm that is not the home
            // realm: no functions were made.
            let d = cap_promise.as_object().expect("a promise");
            return self.settle_derived(d, f.bits(), normal, value, false);
        }
        self.call(f, Local::undefined(), &[value]).map(|_| ())
    }

    /// The function that a reaction of a fast `Promise.all` stands for threw `reason`: the promise
    /// of the built-in `then` that PROMISE-ALL-FAST does not make would be rejected here with no
    /// handler, so the tracker hook hears it.
    fn reject_unseen(&mut self, reason: Local<'s>) {
        let outer = self.rt().jobs.set_settling_derived(true);
        let p = self.new_intrinsic_promise();
        self.reject_promise(p, reason);
        self.rt().jobs.set_settling_derived(outer);
    }

    /// Steps h-i of a reaction job whose capability has no functions (PROMISE-SPECIES-FAST; its
    /// makers are [`Cx::perform_promise_then_derived`] and the shortcut of a thenable job): what
    /// the call of its resolve function (§27.2.1.3.2 steps 7-16) or reject function
    /// (§27.2.1.3.1 steps 7-8) does on its promise `d`, in `home`,
    /// the realm the functions would belong to, as a host function runs in its own realm (H20
    /// R5): a self-resolution's TypeError is that realm's. `[[AlreadyResolved]]` is false: no
    /// JS holds the functions, a reaction belongs to one promise, and a promise settles once,
    /// so this job is their one call. The mark `settling_derived` stands for the functions'
    /// host frame while the steps run (`jobs::js_on_stack`): a tracker hook that they run gets
    /// the checkpoint's Error, as in the call of the functions (review L2-B1). `own`: see
    /// `jobs::Job::own`. GC point.
    fn settle_derived(
        &mut self,
        d: Local<'s, JsObject>,
        home: u64,
        normal: bool,
        value: Local<'s>,
        own: bool,
    ) -> JsResult<()> {
        let saved = self.cx.realm;
        if home != saved {
            realm::switch(self.cx, home);
        }
        let outer = self.rt().jobs.set_settling_derived(true);
        let r = if normal {
            self.resolve_promise(d, value, own)
        } else {
            self.reject_promise(d, value);
            Ok(())
        };
        // Also after an `Err` (a termination in a `then` getter of `value`).
        self.rt().jobs.set_settling_derived(outer);
        if home != saved {
            realm::switch(self.cx, saved);
        }
        r
    }

    /// The Job of NewPromiseResolveThenableJob (§27.2.2.2). Steps 2-5: the job's realm is
    /// GetFunctionRealm(then), so it runs there (`realm::switch`), and the resolving functions
    /// of step a are that realm's (X-REALM3). The realm of the checkpoint is current again
    /// after the job, also after a throw. `own`: see `jobs::Job::own`.
    fn promise_resolve_thenable_job(
        &mut self,
        promise: Local<'s, JsObject>,
        thenable: Local<'s>,
        then: Local<'s>,
        own: bool,
    ) -> JsResult<()> {
        let then_realm = crate::realm::get_function_realm(self.rt(), then.bits());
        let saved = self.cx.realm;
        if then_realm == saved {
            return self.promise_resolve_thenable_job_in(promise, thenable, then, own);
        }
        crate::realm::switch(self.cx, then_realm);
        let r = self.promise_resolve_thenable_job_in(promise, thenable, then, own);
        crate::realm::switch(self.cx, saved);
        r
    }

    /// Steps a-c of the Job of NewPromiseResolveThenableJob, in the job's realm. With
    /// THENABLE-JOB-SHORTCUT ([`Cx::thenable_job_shortcut`]) the steps of a native promise
    /// and the builtin `then` add one reaction, with `promise` and the realm record as its
    /// capability (the form of [`Cx::perform_promise_then_derived`]): the reaction job settles
    /// `promise` itself (`settle_derived`).
    fn promise_resolve_thenable_job_in(
        &mut self,
        promise: Local<'s, JsObject>,
        thenable: Local<'s>,
        then: Local<'s>,
        own: bool,
    ) -> JsResult<()> {
        if let Some(t) = self.thenable_job_shortcut(thenable, then) {
            call::fast_hit!(21);
            // The realm of `then` (the job's realm): the realm of the resolving functions
            // that the spec steps make, so a self-resolution's TypeError is that realm's.
            let home = self.cx.realm;
            // A derived promise settles in the home realm only.
            let own = own && self.rt().jobs.home_realm() == home;
            // The mark stands for the host frame of `then`: a tracker hook "handle" (a
            // rejected `t` with no handler) gets the checkpoint's Error, as in the call.
            let outer = self.rt().jobs.set_settling_derived(true);
            if self.rt().jobs.context() == UNDEFINED {
                self.wait_for(t, promise, own);
            } else if !own || !self.wait_in_context(t, promise) {
                let none = Self::local(UNDEFINED);
                self.add_reaction(t, none, none, [promise.bits(), home, home]);
            }
            self.rt().jobs.set_settling_derived(outer);
            return Ok(());
        }
        // a. Let resolvingFunctions be CreateResolvingFunctions(promiseToResolve). A promise whose
        // first functions were called has a pair with a record.
        let (resolve, reject): (Local<'s>, Local<'s>) =
            if PromiseFields::of(promise.bits()).is_unresolved() {
                let cap = self.first_capability(promise);
                (cap.resolve, cap.reject)
            } else {
                let (resolve, reject) = self.create_resolving_functions(promise);
                (resolve.into(), reject.into())
            };
        // b. Let thenCallResult be Completion(HostCallJobCallback(then, thenable, « resolve,
        // reject »)).
        let args = [resolve.bits(), reject.bits()];
        match super::callback::call_in_place(self.cx, then.bits(), thenable.bits(), args) {
            Ok(_) => Ok(()),
            // c. If thenCallResult is an abrupt completion, return ? Call(reject, undefined,
            // « thenCallResult.[[Value]] »).
            Err(t) => {
                let e = self.catch_exception(t)?;
                self.call(reject, Local::undefined(), &[e]).map(|_| ())
            }
        }
    }

    /// The guard of THENABLE-JOB-SHORTCUT (R35 B1; V8 13.8 `promise-jobs.tq:28-30`, `:58-60`:
    /// "exactly the same (observable) steps"): `thenable` as a promise if the steps a-c of the
    /// Job of NewPromiseResolveThenableJob (§27.2.2.2) may run as one PerformPromiseThen
    /// (§27.2.5.4.1) of `thenable` with empty handlers and a capability of `promise` itself.
    /// Each of these holds:
    ///
    /// - the human fast paths are on (`Cx::set_human_fast_paths`);
    /// - `thenable` is a promise;
    /// - `then` is the function that the tables install as `Promise.prototype.then`, of the
    ///   current realm (the job runs in the realm of `then`, so it is the realm of the builtin
    ///   call too);
    /// - [`Cx::promise_species_is_intrinsic`] holds for `thenable` with the getter that the
    ///   tables install as `Promise[@@species]`: SpeciesConstructor gives %Promise% with no JS
    ///   run (PROMISE-SPECIES-FAST).
    ///
    /// Then the call of `then` (step b) runs no JS: it makes a new promise d' that nobody
    /// reads, and its PerformPromiseThen adds one reaction with the resolving functions of step
    /// a as handlers (§27.2.5.4 steps 3-5). Only that reaction holds the functions, so their
    /// `[[AlreadyResolved]]` is false at their one call, and they run in the realm of `then`.
    /// The shortcut adds one reaction at the same place (pending: the tail of the list; settled:
    /// a REACTION job now), with empty handlers and the capability `{ promise, realm, realm }`:
    /// its job passes the value or reason through and runs the steps of the resolve or reject
    /// function on `promise` in that realm (`settle_derived`). So the jobs, their order, the
    /// settle of `promise` and the tracker hook "handle" of a rejected `thenable` with no
    /// handler are the same; d' and the functions are not made, and step c cannot happen (the
    /// builtin `then` does not throw here). The caller sets the mark `settling_derived` around
    /// the reaction: it stands for the host frame of `then`, where the hook ran (a wider use of
    /// the mark than `settle_derived`'s).
    ///
    /// The ids of `then` and of the getter come from the table data (`builtins::promise_ids`,
    /// once per table), not from fixed ids: a function that an embedder table puts at the
    /// stock ids (10.10, 10.9) but not at those keys is not `then` here, and the job calls it.
    /// The guard trusts the 2 functions at those keys to run the steps of §27.2.5.4 and
    /// §27.2.4.9, as [`Cx::new_promise_capability`] trusts the table's %Promise%. False in a
    /// realm after the first (`builtins::existing_function` knows the first realm's functions
    /// only, as for [`Cx::promise_species_is_intrinsic`]), and with tables that install no such
    /// keys (no ids). Not a GC point; runs no JS.
    fn thenable_job_shortcut(
        &self,
        thenable: Local<'s>,
        then: Local<'s>,
    ) -> Option<Local<'s, JsObject>> {
        let rt = self.rt();
        if !call::human_fast_paths(rt) || rt.jobs.is_hooked() {
            return None;
        }
        let t = thenable.as_object().filter(|&t| self.is_promise(t))?;
        let cache = rt.jobs.promise_cache();
        if cache.is_builtin_then(then.bits()) && cache.species_path_holds(t.bits()) {
            return Some(t);
        }
        let (species, then_id) = builtins::promise_ids(rt)?;
        if builtins::existing_function(rt, then_id) != Some(then.bits()) {
            return None;
        }
        self.promise_species_is_intrinsic(t, species).then_some(t)
    }

    // ---- promises -------------------------------------------------------------------------

    /// IsPromise (§27.2.1.6): an object with a `[[PromiseState]]` slot. Never throws.
    pub fn is_promise(&self, v: impl Into<Local<'s>>) -> bool {
        object::slot_class(v.into().bits()) == Some(ObjectClass::Promise.id())
    }

    /// A new pending promise with prototype `proto` (`new Promise` steps 3-7, §27.2.3.1:
    /// state pending, no reactions, not handled); `proto` is an object or null. GC point.
    pub fn new_promise(&mut self, proto: impl Into<Local<'s>>) -> Local<'s, JsObject> {
        let (rt, proto) = (self.rt(), proto.into().bits());
        assert!(
            proto == NULL || kinds::is_object(proto),
            "a prototype is an object or null"
        );
        let s = rt.jobs.promise_cache().shape_for(rt, proto);
        let p = self.new_promise_of_shape(s, promise::PENDING, Local::undefined());
        if rt.jobs.is_hooked() {
            self.promise_event(PromiseEvent::Init, p, Local::undefined());
        }
        p
    }

    /// `new Promise(executor)` with the NewTarget `new_target` (§27.2.3.1 steps 3-11); `executor`
    /// is callable. GC point; runs JS (the executor, a `prototype` getter of the NewTarget).
    pub fn construct_promise(
        &mut self,
        new_target: impl Into<Local<'s, JsObject>>,
        executor: impl Into<Local<'s>>,
    ) -> JsResult<Local<'s, JsObject>> {
        let (nt, executor) = (new_target.into(), executor.into());
        // 3-7. OrdinaryCreateFromConstructor(NewTarget, "%Promise.prototype%"), pending. No Get for
        // %Promise% of the current realm: its `prototype` is a data property that is neither
        // writable nor configurable.
        let p = if nt.bits() == builtins::intrinsic(self.rt(), IntrinsicId::Promise) {
            self.next_intrinsic_promise()
        } else {
            let proto = self.get_prototype_from_constructor(nt, IntrinsicId::PromisePrototype)?;
            self.new_promise(proto)
        };
        // 8. Let resolvingFunctions be CreateResolvingFunctions(promise).
        let resolve = self.resolving_function(p, Resolver::Resolve);
        // 9. Let completion be Completion(Call(executor, undefined, « resolve, reject »)). An
        // executor that cannot see a second argument gets none.
        let this = Local::undefined();
        let f = self.callback(executor, this);
        let completion = if call::human_fast_paths(self.rt()) && sees_one_argument(executor.bits())
        {
            self.call_back(&f, [resolve])
        } else {
            let reject = self.first_reject_function(p);
            self.call_back(&f, [resolve, reject])
        };
        // 10. If completion is an abrupt completion, then
        //     a. Perform ? Call(resolvingFunctions.[[Reject]], undefined, « completion.[[Value]]
        //   »).
        if let Err(t) = completion {
            let e = self.catch_exception(t)?;
            // The mark stands for the host frame of the reject function.
            let outer = self.rt().jobs.set_settling_derived(true);
            self.reject_first(p, e);
            self.rt().jobs.set_settling_derived(outer);
        }
        // 11. Return promise.
        Ok(p)
    }

    /// The first resolve function of the promise `p`, or its first reject function
    /// (CreateResolvingFunctions, §27.2.1.3): a closure over `p` alone. (Or the executor of a
    /// capability, over its record `p`.) Their
    /// `[[AlreadyResolved]]` is a flag of `p` (`jobs::promise::RESOLVED`), so each promise has one
    /// such pair at most: the functions that its constructor or its capability gives, or those of the
    /// first thenable job of a promise that has none. GC point.
    #[inline(always)]
    fn resolving_function(&mut self, p: Local<'s, JsObject>, which: Resolver) -> Local<'s> {
        // GC points: `p` lives in a Rust local (CSS).
        let s = jobs::resolver_shape(self.rt());
        self.resolving_function_of(s, p, which)
    }

    /// [`Cx::resolving_function`] of the shape `s` (`jobs::resolver_shape`). GC point.
    #[inline(always)]
    fn resolving_function_of(
        &mut self,
        s: u64,
        p: Local<'s, JsObject>,
        which: Resolver,
    ) -> Local<'s> {
        let rt = self.rt();
        let behaviour: HostFn = match which {
            Resolver::Resolve => first_resolve,
            Resolver::Reject => first_reject,
            Resolver::Executor => capability_executor,
        };
        let info = rt.jobs.resolver_info(which, behaviour);
        Self::local(jobs::resolver_closure(rt, s, (which, info), p.bits()))
    }

    /// The capability of the promise `p` with its first resolving functions
    /// ([`Cx::resolving_function`]). GC point.
    pub(super) fn first_capability(&mut self, p: Local<'s, JsObject>) -> PromiseCapability<'s> {
        // GC points: the shape, then each function; `p` and the first function live in Rust locals.
        let s = jobs::resolver_shape(self.rt());
        PromiseCapability {
            promise: p,
            resolve: self.resolving_function_of(s, p, Resolver::Resolve),
            reject: self.resolving_function_of(s, p, Resolver::Reject),
        }
    }

    /// The reject function of [`Cx::resolving_function`], out of line. GC point.
    #[inline(never)]
    fn first_reject_function(&mut self, p: Local<'s, JsObject>) -> Local<'s> {
        self.resolving_function(p, Resolver::Reject)
    }

    /// The steps of the first resolve function of `p` with `v` (§27.2.1.3.2). GC point; may run JS (a
    /// `then` getter).
    #[inline]
    fn resolve_first(&mut self, p: Local<'s, JsObject>, v: Local<'s>) -> JsResult<()> {
        if !PromiseFields::of(p.bits()).take_resolve(self.rt())
            || self.fulfill_in_place(p.bits(), v.bits())
        {
            return Ok(());
        }
        self.resolve_promise(p, v, false)
    }

    /// The steps of the first reject function of `p` with `reason` (§27.2.1.3.1). GC point.
    fn reject_first(&mut self, p: Local<'s, JsObject>, reason: Local<'s>) {
        if PromiseFields::of(p.bits()).take_resolve(self.rt()) {
            self.reject_promise(p, reason);
        }
    }

    /// Promise.withResolvers (§27.2.4.10) for the constructor `c`. GC point; runs JS if `c` is not
    /// %Promise%.
    pub fn promise_with_resolvers(
        &mut self,
        c: impl Into<Local<'s>>,
    ) -> JsResult<Local<'s, JsObject>> {
        let c = c.into();
        // 1-2. Let promiseCapability be ? NewPromiseCapability(C).
        let cap = if self.promise_capability_is_intrinsic(c) {
            let p = self.next_intrinsic_promise();
            self.first_capability(p)
        } else {
            self.new_promise_capability(c)?
        };
        // 3-7. An ordinary object with promise, resolve and reject.
        let values = [cap.promise.value(), cap.resolve, cap.reject];
        self.promise_object(PromiseObject::Resolvers, values)
    }

    /// The object of `Promise.allSettled` for an element (§27.2.4.2.2, §27.2.4.2.3):
    /// `{ status: "fulfilled", value }`, or `{ status: "rejected", reason: value }`. GC point.
    pub fn settled_result(
        &mut self,
        fulfilled: bool,
        value: impl Into<Local<'s>>,
    ) -> JsResult<Local<'s, JsObject>> {
        let (rt, value) = (self.rt(), value.into());
        let status = Self::local(rt.jobs.status(rt, fulfilled));
        let o = if fulfilled {
            PromiseObject::Fulfilled
        } else {
            PromiseObject::Rejected
        };
        self.promise_object(o, [status, value])
    }

    /// The object `o` with `values` for its keys, in order: what CreateDataPropertyOrThrow of each
    /// key on a new ordinary object of the current realm gives (KEPT-SHAPES,
    /// `jobs::PromiseObject`). GC point; runs no JS.
    fn promise_object<const N: usize>(
        &mut self,
        o: PromiseObject,
        values: [Local<'s>; N],
    ) -> JsResult<Local<'s, JsObject>> {
        assert!(N == o.keys().len(), "a value for each key");
        let rt = self.rt();
        if call::human_fast_paths(rt)
            && let Some(s) = jobs::kept_shape(rt, o)
        {
            // The last GC point: the values and `s` live in Rust locals (CSS). The fields take any
            // Value, so a store needs no field hook.
            let c = object::alloc_from_shape(rt, kinds::OBJECT, s);
            for (i, v) in values.into_iter().enumerate() {
                object::init(c, object::obj::FIXED + 8 * i, v.bits());
            }
            return Ok(Self::local(c.to_value().to_bits()));
        }
        let obj = self.new_object();
        for (k, v) in o.keys().iter().zip(values) {
            self.create_data_property_or_throw(obj, *k, v)?;
        }
        Ok(obj)
    }

    /// The record that a pair of resolving functions shares, with `[[AlreadyResolved]]` false. GC
    /// point.
    fn resolving_record(&mut self, promise: Local<'s, JsObject>) -> Local<'s, JsObject> {
        // The order of the constants of `resolving`.
        let fields: [u64; resolving::COUNT] = [promise.bits(), crate::conv::boolean(false)];
        let rt = self.rt();
        let s = jobs::record_shape(rt);
        let class = ObjectClass::PromiseReaction.id();
        Self::local(object::new_slot_object_from(rt, s, class, fields))
    }

    /// A new promise of the shape `s` (`PromiseCache::shape_for`) with this state and result, no
    /// reactions, not handled. GC point.
    #[inline(always)]
    pub(super) fn new_promise_of_shape(
        &mut self,
        s: u64,
        state: i32,
        result: Local<'s>,
    ) -> Local<'s, JsObject> {
        // The order of the constants of `promise`.
        let fields: [u64; promise::COUNT] =
            [crate::frame::int32_bits(state), result.bits(), UNDEFINED];
        let class = ObjectClass::Promise.id();
        Self::local(object::slot_object_in_place(self.rt(), s, class, fields))
    }

    /// The bits of `p` if it is a promise, else a TypeError.
    fn require_promise(&mut self, p: Local<'s>) -> JsResult<Local<'s, JsObject>> {
        match p.as_object() {
            Some(o) if self.is_promise(o) => Ok(o),
            _ => {
                let msg = format!("{} is not a promise", describe(p.bits()));
                Err(self.throw_type_error(&msg))
            }
        }
    }

    fn state_of(&self, p: Local<'s, JsObject>) -> i32 {
        PromiseFields::of(p.bits()).state()
    }

    /// `[[PromiseState]]` of the promise `p`; TypeError if `p` is not a promise.
    pub fn promise_state(&mut self, p: impl Into<Local<'s>>) -> JsResult<PromiseState> {
        let p = self.require_promise(p.into())?;
        Ok(match self.state_of(p) {
            promise::PENDING => PromiseState::Pending,
            promise::FULFILLED => PromiseState::Fulfilled,
            _ => PromiseState::Rejected,
        })
    }

    /// `[[PromiseResult]]` of the promise `p` (undefined while pending); TypeError if `p` is
    /// not a promise.
    pub fn promise_result(&mut self, p: impl Into<Local<'s>>) -> JsResult<Local<'s>> {
        let p = self.require_promise(p.into())?;
        // (a pending one can have a context there: `jobs::IN_CONTEXT`)
        Ok(match self.state_of(p) {
            promise::PENDING => Local::undefined(),
            _ => self.rec_get(p, promise::RESULT),
        })
    }

    /// `[[PromiseIsHandled]]` of the promise `p`; TypeError if `p` is not a promise.
    pub fn promise_is_handled(&mut self, p: impl Into<Local<'s>>) -> JsResult<bool> {
        let p = self.require_promise(p.into())?;
        Ok(PromiseFields::of(p.bits()).is_handled())
    }

    /// CreateResolvingFunctions(promise) (§27.2.1.3): the resolve and reject functions
    /// (length 1, name "", not constructors) that share one `[[AlreadyResolved]]`. GC point.
    pub fn create_resolving_functions(
        &mut self,
        promise: Local<'s, JsObject>,
    ) -> (Local<'s, JsFunction>, Local<'s, JsFunction>) {
        let state = self.resolving_record(promise);
        let resolve = self.new_builtin_closure(resolve_function, "", 1, state);
        let reject = self.new_builtin_closure(reject_function, "", 1, state);
        (resolve, reject)
    }

    /// The steps of a promise resolve function after its `[[AlreadyResolved]]` check
    /// (§27.2.1.3.2 steps 7-16): resolves `promise` with `resolution`. `own`: `promise` is a
    /// derived promise and its own job runs these steps (`jobs::Job::own`). Every other caller
    /// gives false, also for a derived promise (an embedder can make the resolving functions of one
    /// that waits).
    fn resolve_promise(
        &mut self,
        promise: Local<'s, JsObject>,
        resolution: Local<'s>,
        own: bool,
    ) -> JsResult<()> {
        // 8. If resolution is not an Object, then fulfill (before step 7: the promise is one).
        let Some(thenable) = resolution.as_object() else {
            self.fulfill_promise(promise, resolution);
            return Ok(());
        };
        // 7. If SameValue(resolution, promise) is true, then reject with a TypeError.
        if thenable.is_same_bits(&promise) {
            let e = error::new_error(
                self.cx,
                ErrorKind::TypeError,
                "Chaining cycle detected for promise #<Promise>",
            );
            self.reject_promise(promise, Self::local::<super::JsValue>(e));
            return Ok(());
        }
        // 9. Let then be Completion(Get(resolution, "then")).
        let then = match self.plain_then(thenable) {
            Some(then) => then,
            None if self.has_no_then(thenable.bits()) => Self::local(UNDEFINED),
            None => {
                let key = self.then_key();
                let then = match self.stored_then(thenable.bits()) {
                    Some(then) => Ok(Self::local(then)),
                    None => self.get(thenable, key),
                };
                match then {
                    Ok(v) => {
                        if v.bits() == UNDEFINED && call::human_fast_paths(self.rt()) {
                            self.rt().jobs.note_no_then(self.rt(), thenable.bits());
                        }
                        v
                    }
                    // 10. If then is an abrupt completion, then reject with then.[[Value]].
                    Err(t) => {
                        let e = self.catch_exception(t)?;
                        self.reject_promise(promise, e);
                        return Ok(());
                    }
                }
            }
        };
        // 12. If IsCallable(thenAction) is false, then fulfill.
        if !then.is_callable() {
            self.fulfill_promise(promise, resolution);
            return Ok(());
        }
        // 13-15. HostMakeJobCallback(thenAction); NewPromiseResolveThenableJob(promise,
        // resolution, thenJobCallback); HostEnqueuePromiseJob.
        self.enqueue_thenable_job(promise, resolution, then, own);
        Ok(())
    }

    /// Enqueues the Job of NewPromiseResolveThenableJob(`promise`, `thenable`, `then`)
    /// (§27.2.2.2). GC point.
    #[inline(always)]
    fn enqueue_thenable_job(
        &mut self,
        promise: Local<'s, JsObject>,
        thenable: Local<'s>,
        then: Local<'s>,
        own: bool,
    ) {
        let job = Job::thenable(promise.bits(), thenable.bits(), then.bits(), own);
        self.push_new_job(job);
    }

    /// The value of Get(`o`, "then") if the Get reads the built-in `then` with no JS run
    /// (THEN-GET-FAST): the human fast paths are on, `o` has no own property and the prototype
    /// %Promise.prototype% of the current realm, and that has the data property `then` with the
    /// function of the tables (`jobs::PromiseCache`). `None` says nothing: the caller runs the
    /// Get. FASTDIFF row `promise-then-get`. Not a GC point.
    #[inline(always)]
    fn plain_then(&self, o: Local<'s, JsObject>) -> Option<Local<'s>> {
        let rt = self.rt();
        let cache = rt.jobs.promise_cache();
        if !call::human_fast_paths(rt) || !cache.is_plain(o.bits()) {
            return None;
        }
        let then = cache.builtin_then()?;
        call::fast_hit!(38);
        Some(Self::local(then))
    }

    /// True if the object `o` has no `then` and a Get runs no JS, by `jobs::NoThen`, with the human
    /// fast paths on. False says nothing. FASTDIFF row `promise-then-get`. Not a GC point.
    #[inline(always)]
    pub(crate) fn has_no_then(&self, o: u64) -> bool {
        let rt = self.rt();
        let none = rt.jobs.has_no_then(o) && call::human_fast_paths(rt);
        if none {
            call::fast_hit!(38);
        }
        none
    }

    /// The steps of a promise resolve function after its `[[AlreadyResolved]]` check
    /// (§27.2.1.3.2 steps 7-16), for a VM-made pending promise that one resolve at most
    /// reaches: an async function's own promise (§27.7.5.2 AsyncBlockStart step 3.f;
    /// `interp/slow/async_fn.rs`). A thenable takes a job; a throw of its `then` getter
    /// rejects. GC point; may run JS (the getter).
    pub(crate) fn resolve_promise_once(
        &mut self,
        promise: Local<'s, JsObject>,
        resolution: Local<'s>,
    ) -> JsResult<()> {
        debug_assert!(self.is_promise(promise) && self.state_of(promise) == promise::PENDING);
        self.resolve_promise(promise, resolution, false)
    }

    /// FulfillPromise(promise, value) (§27.2.1.4). `promise` is pending. GC point (the queue).
    pub fn fulfill_promise(&mut self, promise: Local<'s, JsObject>, value: impl Into<Local<'s>>) {
        self.settle(promise, promise::FULFILLED, value.into());
    }

    /// RejectPromise(promise, reason) (§27.2.1.7), with HostPromiseRejectionTracker(promise,
    /// "reject") when it has no handler. `promise` is pending. GC point.
    pub fn reject_promise(&mut self, promise: Local<'s, JsObject>, reason: impl Into<Local<'s>>) {
        self.settle(promise, promise::REJECTED, reason.into());
    }

    /// The shared steps of FulfillPromise and RejectPromise, then TriggerPromiseReactions
    /// (§27.2.1.8). GC point: what is left of the list hangs on a Rust local (CSS).
    fn settle(&mut self, p: Local<'s, JsObject>, state: i32, value: Local<'s>) {
        debug_assert!(self.is_promise(p) && self.state_of(p) == promise::PENDING);
        let (rt, fields) = (self.rt(), PromiseFields::of(p.bits()));
        if rt.jobs.is_hooked() {
            self.promise_event(PromiseEvent::Resolve, p, Local::undefined());
        }
        // 2. Let reactions be promise.[[PromiseFulfillReactions]] (or Reject).
        let reactions = fields.get(promise::REACTIONS);
        // 3-6. Result, both reaction lists cleared, state.
        fields.set(rt, promise::RESULT, value.bits());
        fields.set(rt, promise::REACTIONS, UNDEFINED);
        fields.set_state(rt, state);
        let reject = state == promise::REJECTED;
        // RejectPromise 7. If promise.[[PromiseIsHandled]] is false, perform
        // HostPromiseRejectionTracker(promise, "reject").
        if reject && !fields.is_handled() {
            self.track_rejection(p, PromiseRejectionOperation::Reject);
        }
        self.trigger_reactions(reactions, reject, value);
    }

    /// TriggerPromiseReactions (§27.2.1.8) of the list `reactions` of a promise that is settled now
    /// (undefined: none): one job per reaction, in list order. The list runs from the newest entry
    /// to the oldest, so the jobs of a longer list are turned round. GC point.
    ///
    /// ```text
    ///   REACTIONS ──> c ──> b ──> a            queue: .. a b c
    /// ```
    #[inline(always)]
    fn trigger_reactions(&mut self, reactions: u64, reject: bool, value: Local<'s>) {
        let rt = self.rt();
        let (mut v, mut n) = (reactions, 0);
        while let Some(entry) = Entry::from_field(v) {
            if let Entry::Rare(_) = entry {
                return self.trigger_rest(v, n, reject, value);
            }
            v = entry.next();
            self.push_job(entry.job_in_place(rt, reject, value.bits()));
            n += 1;
        }
        if n > 1 {
            rt.jobs.reverse_last(n);
        }
    }

    /// The rest of [`Cx::trigger_reactions`] from the entry `v` on, the first rare one (`jobs::Rare`) in the list,
    /// behind `n` other entries. By itself: a call for each entry in the usual loop would cost it the
    /// registers. GC point.
    ///
    /// A reaction with a context makes 2 places of the queue, first the job and then the context: the list
    /// is turned round at the end. The usual list in a context has one object that waits: its places come in
    /// their order at once.
    #[cold]
    #[inline(never)]
    fn trigger_rest(&mut self, mut v: u64, mut n: usize, reject: bool, value: Local<'s>) {
        let rt = self.rt();
        if n == 0
            && let Some(g) = Waiting::alone_in_context(v)
        {
            let (job, context) = g.into_job_and_context(rt, reject, value.bits());
            self.push_job(Job::context(context));
            return self.push_job(job);
        }
        while let Some(entry) = Entry::from_field(v) {
            v = entry.next();
            let job = match entry {
                Entry::Rare(w) => match Rare::of(w) {
                    Rare::Await(g) => {
                        let (job, context) = g.into_job_and_context(rt, reject, value.bits());
                        self.push_job(job);
                        n += 1;
                        Job::context(context)
                    }
                    Rare::Host(w) => w.into_job(rt, reject, value.bits()),
                    Rare::Context(r) => {
                        self.push_job(r.into_job_of_context(reject, value.bits()));
                        n += 1;
                        Job::context(r.context())
                    }
                    // (it is the job of the entry before)
                    Rare::Mark => Job::context(crate::jobs::take_context(rt.jobs.queue_tail())),
                },
                _ => entry.into_job(rt, reject, value.bits()),
            };
            self.push_job(job);
            n += 1;
        }
        if n > 1 {
            rt.jobs.reverse_last(n);
        }
    }

    /// HostPromiseRejectionTracker(promise, operation) (§27.2.1.9): "reject" appends the
    /// promise to the rejected list (`Isolate::take_unhandled_rejections` reads it) and
    /// "handle" unlinks it at once (O(1), through [`promise::REJECTED_ENTRY`]), as node drops
    /// a handled promise from its list; then the embedder's hook runs.
    pub(super) fn track_rejection(
        &mut self,
        p: Local<'s, JsObject>,
        op: PromiseRejectionOperation,
    ) {
        let rt = self.rt();
        match op {
            PromiseRejectionOperation::Reject => {
                let context = self.async_context();
                let e = if context.is_undefined() {
                    self.record(rejected::COUNT)
                } else {
                    let e = self.record(rejected::COUNT_IN_CONTEXT);
                    self.rec_set(e, rejected::CONTEXT, context);
                    e
                };
                let tail = Self::local::<super::JsValue>(rt.jobs.rejected_tail());
                self.rec_set(e, rejected::PROMISE, p);
                self.rec_set(e, rejected::PREV, tail);
                self.rec_set(e, rejected::NEXT, Local::undefined());
                match tail.as_object() {
                    None => rt.jobs.set_rejected_head(e.bits()),
                    Some(t) => self.rec_set(t, rejected::NEXT, e),
                }
                rt.jobs.set_rejected_tail(e.bits());
                self.rec_set(p, promise::REJECTED_ENTRY, e);
            }
            PromiseRejectionOperation::Handle => {
                // No entry if `take_unhandled` took it already.
                if let Some(e) = self.rec_get(p, promise::REJECTED_ENTRY).as_object() {
                    self.unlink_rejected(e);
                }
            }
        }
        if let Some(hook) = rt.jobs.tracker() {
            hook(self, p, op);
            // The hook cannot throw (the host operation returns unused).
            if rt.pending() != 0 && !rt.terminating.get() {
                rt.take_pending();
                rt.shared.throw_site.take();
            }
        }
    }

    /// Unlinks the entry `e` from the rejected list, and clears its promise's back-link.
    fn unlink_rejected(&mut self, e: Local<'s, JsObject>) {
        let rt = self.rt();
        let prev = self.rec_get(e, rejected::PREV);
        let next = self.rec_get(e, rejected::NEXT);
        match prev.as_object() {
            None => rt.jobs.set_rejected_head(next.bits()),
            Some(pr) => self.rec_set(pr, rejected::NEXT, next),
        }
        match next.as_object() {
            None => rt.jobs.set_rejected_tail(prev.bits()),
            Some(nx) => self.rec_set(nx, rejected::PREV, prev),
        }
        let p = self
            .rec_get(e, rejected::PROMISE)
            .as_object()
            .expect("a promise");
        self.rec_set(p, promise::REJECTED_ENTRY, Local::undefined());
    }

    /// Drops the entries of the rejected list whose promise got a handler. "handle" unlinks
    /// its entry already, so this finds one only if `[[PromiseIsHandled]]` was set some other
    /// way.
    fn prune_rejected(&mut self) {
        let rt = self.rt();
        let mut e = Self::local::<super::JsValue>(rt.jobs.rejected_head());
        while let Some(rec) = e.as_object() {
            let next = self.rec_get(rec, rejected::NEXT);
            let p = self
                .rec_get(rec, rejected::PROMISE)
                .as_object()
                .expect("a promise");
            if PromiseFields::of(p.bits()).is_handled() {
                self.unlink_rejected(rec);
            }
            e = next;
        }
    }

    /// Calls `each` with every rejected promise that still has no handler, its reason and the context that it
    /// was rejected in, in rejection order; the rejected list is emptied. Used by `Isolate::take_unhandled_rejections`
    /// and [`Cx::take_rejected_promises`].
    pub(crate) fn take_unhandled(
        &mut self,
        mut each: impl FnMut(Local<'s, JsObject>, Local<'s>, Local<'s>),
    ) {
        let rt = self.rt();
        let mut e = Self::local::<super::JsValue>(rt.jobs.rejected_head());
        rt.jobs.set_rejected_head(UNDEFINED);
        rt.jobs.set_rejected_tail(UNDEFINED);
        while let Some(rec) = e.as_object() {
            let p = self
                .rec_get(rec, rejected::PROMISE)
                .as_object()
                .expect("a promise");
            // The entry leaves the list: a later "handle" finds no back-link.
            self.rec_set(p, promise::REJECTED_ENTRY, Local::undefined());
            if !PromiseFields::of(p.bits()).is_handled() {
                let context = match object::slot_count(rec.bits()) {
                    rejected::COUNT_IN_CONTEXT => self.rec_get(rec, rejected::CONTEXT),
                    _ => Local::undefined(),
                };
                each(p, self.rec_get(p, promise::RESULT), context);
            }
            e = self.rec_get(rec, rejected::NEXT);
        }
    }

    /// The first reason that [`Cx::take_unhandled`] would give.
    pub(crate) fn first_unhandled(&self) -> Option<Local<'s>> {
        let mut e = Self::local::<super::JsValue>(self.rt().jobs.rejected_head());
        while let Some(rec) = e.as_object() {
            let p = self.rec_get(rec, rejected::PROMISE).as_object()?;
            if !PromiseFields::of(p.bits()).is_handled() {
                return Some(self.rec_get(p, promise::RESULT));
            }
            e = self.rec_get(rec, rejected::NEXT);
        }
        None
    }

    /// NewPromiseCapability(C) (§27.2.1.5). TypeError if `c` is not a constructor, or if it
    /// did not call the executor with two callable functions. For `%Promise%` itself the
    /// promise and its resolving functions are made directly: the executor is not observable,
    /// and `%Promise%.prototype` is a non-configurable, non-writable data property.
    pub fn new_promise_capability(
        &mut self,
        c: impl Into<Local<'s>>,
    ) -> JsResult<PromiseCapability<'s>> {
        let c = c.into();
        // %Promise% is a constructor.
        let ctor = builtins::intrinsic(self.rt(), IntrinsicId::Promise);
        if kinds::is_object(ctor) && c.bits() == ctor {
            let p = self.new_intrinsic_promise();
            return Ok(self.first_capability(p));
        }
        // 1. If IsConstructor(C) is false, throw a TypeError exception.
        if !self.is_constructor(c) {
            let msg = format!("{} is not a constructor", self.shown(c));
            return Err(self.throw_type_error(&msg));
        }
        // 2-4. The executor closure and its record { [[Resolve]], [[Reject]] }.
        let state = self.new_promise_record([Local::undefined(); jobs::EXECUTOR_SLOTS]);
        let exec = self.resolving_function(state, Resolver::Executor);
        // 5. Let promise be ? Construct(C, « executor »).
        let p = self.construct(c, &[exec], c)?;
        // 6-7. resolve and reject must be callable.
        let [resolve, reject] = self.promise_record(state);
        if !resolve.is_callable() || !reject.is_callable() {
            return Err(self.throw_type_error("Promise resolve or reject function is not callable"));
        }
        // 8. Return the PromiseCapability Record.
        Ok(PromiseCapability {
            promise: p,
            resolve,
            reject,
        })
    }

    /// PromiseResolve(C, x) (§27.2.4.7.1): `x` if it is a promise whose `constructor` is `c`,
    /// else a new promise of `c` resolved with `x`.
    ///
    /// PROMISE-RESOLVE-FAST (R35 B2; V8 13.8 `promise-resolve.tq:27-77`), with the human fast
    /// paths on: step 1.a reads no `constructor` when
    /// `Cx::promise_constructor_is_intrinsic` holds for `x` (the Get would give the current
    /// realm's %Promise% and run no JS). For `c` = the current realm's %Promise%, steps 2-4
    /// make the new promise as `new Promise` does and run the steps of its resolve function
    /// on it in place (`resolve_promise`): no capability record, no 2 closures, no call. The
    /// capability of the spec steps has the same promise, its `[[AlreadyResolved]]` is false
    /// at that one call, and its functions are of the current realm (the %Promise% branch of
    /// [`Cx::new_promise_capability`]), so a thenable `x` gets the same `then` Get and the
    /// same THENABLE job. The mark `settling_derived` stands for the host frame of the
    /// resolve function while the steps run (`jobs::js_on_stack`): a tracker hook that an
    /// embedder's call with no JS frame runs gets the checkpoint's Error, as in the call. GC
    /// point; may run JS (a `constructor` getter of `x`, a `then` getter of `x`).
    pub fn promise_resolve(
        &mut self,
        c: impl Into<Local<'s, JsObject>>,
        x: impl Into<Local<'s>>,
    ) -> JsResult<Local<'s>> {
        let (c, x) = (c.into(), x.into());
        // 1. If IsPromise(x) is true, then
        if let Some(xo) = x.as_object()
            && self.is_promise(xo)
        {
            // a. Let xConstructor be ? Get(x, "constructor").
            let xc = if self.promise_constructor_is_intrinsic(xo) {
                call::fast_hit!(22);
                Self::local::<JsValue>(builtins::intrinsic(self.rt(), IntrinsicId::Promise))
            } else {
                let key = self.atom(Atom::Constructor);
                self.get(xo, key)?
            };
            // b. If SameValue(xConstructor, C) is true, return x.
            if self.same_value(xc, c) {
                return Ok(x);
            }
        }
        if self.promise_capability_is_intrinsic(c.value()) {
            call::fast_hit!(22);
            if x.as_object().is_none() {
                // Step 8 of the resolve function: FulfillPromise of a promise that has no
                // reactions. It is made fulfilled.
                return Ok(self.new_intrinsic_promise_in(promise::FULFILLED, x).into());
            }
            let p = self.new_intrinsic_promise();
            let outer = self.rt().jobs.set_settling_derived(true);
            let r = self.resolve_promise(p, x, false);
            // Also after an `Err` (a termination in a `then` getter of `x`).
            self.rt().jobs.set_settling_derived(outer);
            r?;
            return Ok(p.into());
        }
        // 2. Let promiseCapability be ? NewPromiseCapability(C).
        let cap = self.new_promise_capability(c)?;
        // 3. Perform ? Call(promiseCapability.[[Resolve]], undefined, « x »).
        self.call(cap.resolve, Local::undefined(), &[x])?;
        // 4. Return promiseCapability.[[Promise]].
        Ok(cap.promise.into())
    }

    /// Promise.reject ( r ) steps 2-4 (§27.2.4.6) for `c`, its this value: NewPromiseCapability
    /// of `c`, a call of the capability's reject function with `r`, and its promise. TypeError
    /// if `c` is not a constructor, or if it did not call the executor with two callable
    /// functions.
    ///
    /// PROMISE-RESOLVE-FAST (R35 B2; V8 13.8 `promise-abstract-operations.tq:522-525`): for
    /// `c` = the current realm's %Promise% with the human fast paths on, a new promise made as
    /// `new Promise` makes it and rejected in place (`reject_promise`, with the tracker hook
    /// "reject"): no capability record, no 2 closures, no call, as in
    /// [`Cx::promise_resolve`], with the same mark `settling_derived`. GC point; may run JS
    /// (another `c`: its construct and the executor's caller).
    pub fn promise_reject(
        &mut self,
        c: impl Into<Local<'s>>,
        r: impl Into<Local<'s>>,
    ) -> JsResult<Local<'s>> {
        let (c, r) = (c.into(), r.into());
        if self.promise_capability_is_intrinsic(c) {
            call::fast_hit!(22);
            let p = self.new_intrinsic_promise();
            let outer = self.rt().jobs.set_settling_derived(true);
            self.reject_promise(p, r);
            self.rt().jobs.set_settling_derived(outer);
            return Ok(p.into());
        }
        // 2. Let promiseCapability be ? NewPromiseCapability(C).
        let cap = self.new_promise_capability(c)?;
        // 3. Perform ? Call(promiseCapability.[[Reject]], undefined, « r »).
        self.call(cap.reject, Local::undefined(), &[r])?;
        // 4. Return promiseCapability.[[Promise]].
        Ok(cap.promise.into())
    }

    /// The guard of step 1.a of PROMISE-RESOLVE-FAST ([`Cx::promise_resolve`]): true if
    /// Get(`x`, "constructor") of the promise `x` gives the current realm's %Promise% with no JS
    /// run. The human fast paths are on, and the `[[Prototype]]` of `x` is the current realm's
    /// %Promise.prototype% with no own `constructor` (a promise is an ordinary object, so the
    /// Get reads the prototype's), and %Promise.prototype% has an own data property
    /// `constructor` whose value is the current realm's %Promise%. These are the first 2
    /// checks of [`Cx::promise_species_is_intrinsic`], copied: a change of one guard does not
    /// move the other. It reads the property at each call (no fuse). False for any other `x`:
    /// a subclass instance, a promise of another realm, one with its own `constructor`; and
    /// with the fast paths off. The places that it found serve the next call
    /// (`jobs::PromiseCache`). Not a GC point; runs no JS.
    #[inline]
    fn promise_constructor_is_intrinsic(&self, x: Local<'s, JsObject>) -> bool {
        debug_assert!(self.is_promise(x));
        let rt = self.rt();
        let cache = rt.jobs.promise_cache();
        call::human_fast_paths(rt)
            && (cache.is_plain(x.bits()) && cache.constructor_holds()
                || self.promise_constructor_by_lookup(x))
    }

    /// The lookups of [`Cx::promise_constructor_is_intrinsic`]. Out of line: the test of the cache
    /// needs few registers.
    #[inline(never)]
    fn promise_constructor_by_lookup(&self, x: Local<'s, JsObject>) -> bool {
        let rt = self.rt();
        let cache = rt.jobs.promise_cache();
        let proto = builtins::intrinsic(rt, IntrinsicId::PromisePrototype);
        let ctor = builtins::intrinsic(rt, IntrinsicId::Promise);
        let s = shape::shape_of(x.bits());
        if !kinds::is_object(proto) || !kinds::is_object(ctor) || shape::proto(s) != proto {
            return false;
        }
        // Atoms compare by bits (`key::probe`).
        let constructor = rt.atom(Atom::Constructor);
        if (shape::is_dictionary(s) || shape::count(s) != 0)
            && props::own_get_with(rt, x.bits(), constructor, Probe::Bits).is_some()
        {
            return false;
        }
        let holds = matches!(
            props::own_get_with(rt, proto, constructor, Probe::Bits),
            Some((v, a)) if a & attr::ACCESSOR == 0 && v == ctor
        );
        if holds {
            cache.note_plain(s);
            cache.fill(rt);
        }
        holds
    }

    /// True if the human fast paths are on and `c` is the current realm's %Promise%: the test
    /// of the %Promise% branch of [`Cx::new_promise_capability`], which makes the promise and
    /// its functions in the current realm (PROMISE-RESOLVE-FAST, steps 2-4 of
    /// [`Cx::promise_resolve`] and [`Cx::promise_reject`]). Not a GC point.
    fn promise_capability_is_intrinsic(&self, c: Local<'s>) -> bool {
        let rt = self.rt();
        let ctor = builtins::intrinsic(rt, IntrinsicId::Promise);
        call::human_fast_paths(rt) && kinds::is_object(ctor) && c.bits() == ctor
    }

    /// PerformPromiseThen(promise, onFulfilled, onRejected, resultCapability) (§27.2.5.4.1):
    /// `resultCapability.[[Promise]]`, or undefined without a capability. A handler that is not
    /// callable is empty. GC point; runs no JS (the embedder's tracker hook aside).
    pub fn perform_promise_then(
        &mut self,
        p: Local<'s, JsObject>,
        on_fulfilled: impl Into<Local<'s>>,
        on_rejected: impl Into<Local<'s>>,
        capability: Option<PromiseCapability<'s>>,
    ) -> Local<'s> {
        let (f, r) = (or_empty(on_fulfilled.into()), or_empty(on_rejected.into()));
        // 13-14. The capability's promise, or undefined.
        let (cap, promise) = match capability {
            Some(c) => (
                [c.promise.bits(), c.resolve.bits(), c.reject.bits()],
                c.promise.into(),
            ),
            None => ([UNDEFINED; 3], Local::undefined()),
        };
        self.add_reaction(p, f, r, cap);
        promise
    }

    /// The steps of [`Cx::perform_promise_then`] after its handlers are callable or empty:
    /// `f` and `r` go into the reaction's handler slots as they are (for an `await`, both are
    /// the object that the job resumes: [`Cx::perform_await`]). `cap` is the capability, its
    /// promise, resolve and reject, or what a fast path keeps there (`jobs::reaction`). GC
    /// point; runs no JS (the embedder's tracker hook aside).
    pub(super) fn add_reaction(
        &mut self,
        p: Local<'s, JsObject>,
        f: Local<'s>,
        r: Local<'s>,
        cap: [u64; 3],
    ) {
        debug_assert!(self.is_promise(p));
        let (rt, fields) = (self.rt(), PromiseFields::of(p.bits()));
        match fields.state() {
            // 1-9. Pending: append the reactions.
            promise::PENDING => {
                let next = fields.newest();
                let handlers = [f.bits(), r.bits()];
                let rec = match rt.jobs.context() {
                    UNDEFINED => Reaction::make(rt, reaction::PENDING, cap, next, handlers),
                    context => Reaction::make_in_context(rt, context, cap, next, handlers),
                };
                fields.set(rt, promise::REACTIONS, rec.bits());
            }
            // 10-11. Fulfilled or rejected: a job for the reaction of that half. Rejected: "handle"
            // first if the promise had no handler.
            state => {
                let reject = state == promise::REJECTED;
                let v = fields.get(promise::RESULT);
                if reject && !fields.is_handled() {
                    self.track_rejection(p, PromiseRejectionOperation::Handle);
                }
                let handlers = [f.bits(), r.bits()];
                let handler = handlers[usize::from(reject)];
                let j = Job::of_reaction(cap, handler, reject, v, || {
                    Reaction::make(rt, reaction::LEFT, cap, UNDEFINED, handlers).bits()
                });
                self.push_new_job(j);
            }
        }
        // 12. Set promise.[[PromiseIsHandled]] to true.
        fields.set_handled(rt);
    }

    /// [`Cx::add_reaction`] to `t` with no handlers, for the thenable job of `promise` that runs: the
    /// capability is `promise` with the current realm. With `own` (`jobs::Job::own`) `promise` itself
    /// is the reaction in the list of a pending `t`, else a cell. Only with no context. GC point.
    fn wait_for(&mut self, t: Local<'s, JsObject>, promise: Local<'s, JsObject>, own: bool) {
        let (rt, fields, home) = (self.rt(), PromiseFields::of(t.bits()), self.cx.realm);
        debug_assert!(rt.jobs.context() == UNDEFINED);
        match fields.state() {
            promise::PENDING => {
                let next = fields.newest();
                let e = match Derived::of(promise.bits()).filter(|_| own) {
                    Some(d) => {
                        d.wait(rt, next);
                        promise.bits()
                    }
                    None => {
                        let cap = [promise.bits(), home, home];
                        Reaction::make(rt, reaction::PENDING, cap, next, [UNDEFINED; 2]).bits()
                    }
                };
                fields.set(rt, promise::REACTIONS, e);
            }
            state => {
                let reject = state == promise::REJECTED;
                let v = fields.get(promise::RESULT);
                if reject && !fields.is_handled() {
                    self.track_rejection(t, PromiseRejectionOperation::Handle);
                }
                self.push_job(Job::settle(promise.bits(), v, home, reject, own));
            }
        }
        fields.set_handled(rt);
    }

    // ---- PROMISE-SPECIES-FAST ------------------------------------------------------------
    //
    // V8 promise-then.tq: `IsPromiseSpeciesLookupChainIntact`, then `NewJSPromise`. `then` on
    // an ordinary promise makes its new promise with no Get, no species getter call and no
    // resolving functions:
    //
    //   promise_species_is_intrinsic(p, species)   the guard: SpeciesConstructor(p, %Promise%)
    //                                              would give %Promise% with no JS run; it
    //                                              reads the 2 properties at each call (no fuse)
    //   perform_promise_then_derived(p, f, r)      a new %Promise% promise d, which is its own
    //                                              reaction (`jobs::Derived`); d's resolving
    //                                              functions are not made (no JS sees them)
    //   the job of d (derived_job, settle_derived) the resolving functions' steps on d, in
    //                                              that realm (a self-resolution's TypeError
    //                                              is that realm's)

    /// The guard of PROMISE-SPECIES-FAST (the section comment above): true if
    /// SpeciesConstructor(`p`, %Promise%) (§7.3.22), step 3 of Promise.prototype.then
    /// (§27.2.5.4), gives the current realm's %Promise% with no JS run and nothing else
    /// observable, so steps 3-5 may run as [`Cx::perform_promise_then_derived`]. Each of these
    /// holds:
    ///
    /// - `p` is a promise whose `[[Prototype]]` is the current realm's %Promise.prototype%,
    ///   with no own `constructor` (a promise is an ordinary object, so step 1, Get(`p`,
    ///   "constructor"), reads the prototype's);
    /// - %Promise.prototype% has an own data property `constructor` whose value is the current
    ///   realm's %Promise% (step 1 gives it; steps 2-3 pass);
    /// - %Promise% has an own `@@species` accessor whose getter is the builtin `species` of the
    ///   current realm, `get Promise [ @@species ]`, which returns its this value (step 4 gives
    ///   %Promise%; steps 5-6 return it, a constructor).
    ///
    /// It reads both properties at each call: no fuse keeps them (the static fuse "Promise.then
    /// lookup" has no pop site; H31). False with the human fast paths off
    /// (`Cx::set_human_fast_paths`), in a realm after the first (no builtin function object
    /// is `species` there, as for [`Cx::is_builtin`]), and for any other `p`: a subclass
    /// instance, a promise of another realm, one with its own `constructor`. The places that it
    /// found serve the next call, which loads the 2 values again (`jobs::PromiseCache`). Not a
    /// GC point; runs no JS.
    #[inline]
    pub fn promise_species_is_intrinsic(
        &self,
        p: impl Into<Local<'s, JsObject>>,
        species: BuiltinId,
    ) -> bool {
        let p = p.into();
        let rt = self.rt();
        let cache = rt.jobs.promise_cache();
        call::human_fast_paths(rt)
            && self.is_promise(p)
            && (cache.is_for_species(species) && cache.species_path_holds(p.bits())
                || self.promise_species_by_lookup(p, species))
    }

    /// The lookups of [`Cx::promise_species_is_intrinsic`]. Out of line: the test of the cache needs
    /// few registers.
    #[inline(never)]
    fn promise_species_by_lookup(&self, p: Local<'s, JsObject>, species: BuiltinId) -> bool {
        let rt = self.rt();
        let cache = rt.jobs.promise_cache();
        let proto = builtins::intrinsic(rt, IntrinsicId::PromisePrototype);
        let ctor = builtins::intrinsic(rt, IntrinsicId::Promise);
        let s = shape::shape_of(p.bits());
        if !kinds::is_object(proto) || !kinds::is_object(ctor) || shape::proto(s) != proto {
            return false;
        }
        // Atoms and symbols compare by bits (`key::probe`).
        let constructor = rt.atom(Atom::Constructor);
        if (shape::is_dictionary(s) || shape::count(s) != 0)
            && props::own_get_with(rt, p.bits(), constructor, Probe::Bits).is_some()
        {
            return false;
        }
        match props::own_get_with(rt, proto, constructor, Probe::Bits) {
            Some((v, a)) if a & attr::ACCESSOR == 0 && v == ctor => {}
            _ => return false,
        }
        let key = symbol::well_known(rt, symbol::WellKnownSymbol::Species);
        let holds = match props::own_get_with(rt, ctor, key, Probe::Bits) {
            Some((pair, a)) if a & attr::ACCESSOR != 0 => {
                builtins::existing_function(rt, species) == Some(accessor::getter(pair))
            }
            _ => false,
        };
        if holds {
            cache.note_plain(s);
            cache.fill(rt);
        }
        holds
    }

    /// PerformPromiseThen(`p`, `on_fulfilled`, `on_rejected`, resultCapability)
    /// (§27.2.5.4.1) with resultCapability = ! NewPromiseCapability(%Promise%) of the current
    /// realm: Promise.prototype.then steps 4-5 once [`Cx::promise_species_is_intrinsic`]
    /// holds. Gives the new promise, made as `new Promise` makes it (V8 `NewJSPromise`). Its
    /// resolving functions are not made: only the reaction would hold them, so no JS can see
    /// or call them, and the reaction job runs their steps itself, in the current realm (the
    /// realm the functions would belong to). The new promise is that reaction itself
    /// (`jobs::Derived`); in a context (`jobs.rs`, ASYNC-CONTEXT), with a promise hook and in a realm that is
    /// not the home realm (`JobState::home_realm`) the reaction is a cell with the promise and the realm record. Panics if the realm has no
    /// %Promise.prototype%. GC point; runs no JS (the embedder's tracker hook aside).
    pub fn perform_promise_then_derived(
        &mut self,
        p: Local<'s, JsObject>,
        on_fulfilled: impl Into<Local<'s>>,
        on_rejected: impl Into<Local<'s>>,
    ) -> Local<'s, JsObject> {
        call::fast_hit!(12);
        debug_assert!(self.is_promise(p));
        let (f, r) = (or_empty(on_fulfilled.into()), or_empty(on_rejected.into()));
        let (rt, home) = (self.rt(), self.cx.realm);
        let is_home = rt
            .jobs
            .is_home_realm(home, || builtins::is_first_realm(rt, home));
        if !is_home || !rt.jobs.is_direct() {
            if is_home && let Some(d) = self.then_in_context(p, f, r) {
                return d;
            }
            // The realm record stands in for both functions: a reaction job tells it from a
            // function (`realm::is_realm`) and runs `settle_derived`. It never reaches JS.
            let d = if rt.jobs.is_hooked() {
                let none = Local::undefined();
                self.first_intrinsic_promise(promise::PENDING, none, p.value())
            } else {
                self.new_intrinsic_promise()
            };
            self.add_reaction(p, f, r, [d.bits(), home, home]);
            return d;
        }
        // The steps of `add_reaction`, with the new promise as the reaction.
        let s = self.intrinsic_promise_shape();
        let fields = PromiseFields::of(p.bits());
        let d = match fields.state() {
            promise::PENDING => {
                let next = fields.newest();
                let d = Derived::alloc(rt, s, promise::WAIT, next, f.bits(), r.bits());
                fields.set(rt, promise::REACTIONS, d);
                d
            }
            state => {
                let reject = state == promise::REJECTED;
                let v = fields.get(promise::RESULT);
                let handler = if reject { r } else { f }.bits();
                let d = Derived::alloc(rt, s, promise::NONE, UNDEFINED, UNDEFINED, UNDEFINED);
                if reject && !fields.is_handled() {
                    self.track_rejection(p, PromiseRejectionOperation::Handle);
                }
                self.push_job(Job::of_derived(rt, d, handler, reject, v));
                d
            }
        };
        fields.set_handled(rt);
        Self::local(d)
    }

    /// True in a context while the forms with no cell of the fast paths may be used: they are on and there is no
    /// promise hook.
    #[cold]
    #[inline(never)]
    fn in_plain_context(&self) -> bool {
        let rt = self.rt();
        rt.jobs.context() != UNDEFINED && call::human_fast_paths(rt) && !rt.jobs.is_hooked()
    }

    /// [`Cx::perform_promise_then_derived`] in a context, in the home realm: the new promise is the reaction here too
    /// (`jobs::IN_CONTEXT`), if it is the first one of `p`. `None`, and nothing done, for the other cases. GC point; runs
    /// no JS (the tracker hook aside).
    fn then_in_context(
        &mut self,
        p: Local<'s, JsObject>,
        f: Local<'s>,
        r: Local<'s>,
    ) -> Option<Local<'s, JsObject>> {
        if !self.in_plain_context() {
            return None;
        }
        let (rt, fields) = (self.rt(), PromiseFields::of(p.bits()));
        let s = self.intrinsic_promise_shape();
        let d = match fields.state() {
            promise::PENDING if fields.newest() != UNDEFINED => return None,
            promise::PENDING => {
                let context = rt.jobs.context();
                let d = Derived::alloc_in_context(rt, s, context, f.bits(), r.bits());
                fields.set(rt, promise::REACTIONS, d);
                d
            }
            state => {
                let reject = state == promise::REJECTED;
                let v = fields.get(promise::RESULT);
                let handler = if reject { r } else { f }.bits();
                let d = Derived::alloc(rt, s, promise::NONE, UNDEFINED, UNDEFINED, UNDEFINED);
                if reject && !fields.is_handled() {
                    self.track_rejection(p, PromiseRejectionOperation::Handle);
                }
                self.push_new_job(Job::of_derived(rt, d, handler, reject, v));
                d
            }
        };
        fields.set_handled(rt);
        Some(Self::local(d))
    }

    /// [`Cx::then_in_place`] in a context.
    #[cold]
    #[inline(never)]
    fn then_in_place_in_context(&mut self, p: u64, f: u64, r: u64) -> Option<u64> {
        let (rt, fields) = (self.rt(), PromiseFields::find(p)?);
        if rt.jobs.home_realm() != self.cx.realm
            || fields.known_state()? == promise::REJECTED && !fields.is_handled()
        {
            return None;
        }
        let [f, r] = [f, r].map(|v| or_empty(Self::local(v)));
        let d = self.then_in_context(Self::local(p), f, r)?;
        call::fast_hit!(12);
        Some(d.bits())
    }

    /// `wait_for` in a context, with `own`. False, and nothing done, if `t` is pending and has an entry already. GC
    /// point.
    fn wait_in_context(&mut self, t: Local<'s, JsObject>, promise: Local<'s, JsObject>) -> bool {
        let (rt, fields, home) = (self.rt(), PromiseFields::of(t.bits()), self.cx.realm);
        match fields.state() {
            promise::PENDING => {
                let Some(d) = Derived::of(promise.bits()) else {
                    return false;
                };
                if fields.newest() != UNDEFINED {
                    return false;
                }
                d.wait_in_context(rt, rt.jobs.context());
                fields.set(rt, promise::REACTIONS, promise.bits());
            }
            state => {
                let reject = state == promise::REJECTED;
                let v = fields.get(promise::RESULT);
                if reject && !fields.is_handled() {
                    self.track_rejection(t, PromiseRejectionOperation::Handle);
                }
                self.push_new_job(Job::settle(promise.bits(), v, home, reject, true));
            }
        }
        fields.set_handled(rt);
        true
    }

    /// THEN-DIRECT: `p.then(f, r)` (§27.2.5.4) in one step, for the leaf forms of `then` and
    /// `catch` (`leaf.rs`). `None`, and nothing done, unless each of these holds:
    ///
    /// - `p` has the cells of a promise, and it is not a rejected one with no handler yet (its
    ///   reaction would call the tracker hook);
    /// - [`Cx::promise_species_is_intrinsic`] holds by the places of the last lookup, with the
    ///   human fast paths on;
    /// - there is no context, and the current realm is the home realm and made a promise before
    ///   (`JobState::direct_realm`).
    ///
    /// Then the steps are those of [`Cx::perform_promise_then_derived`]. GC point; runs no JS.
    #[inline(always)]
    pub(crate) fn then_in_place(&mut self, p: u64, f: u64, r: u64) -> Option<u64> {
        let rt = self.rt();
        let cache = rt.jobs.promise_cache();
        // First of all: `p` may be any Value here (`then.call(null)`).
        let fields = PromiseFields::find(p)?;
        // The places are those of the ids of the tables (`PromiseCache::fill`), so a species that
        // holds is the function that the builtin `then` asks for.
        if !cache.species_path_holds(p) {
            return None;
        }
        if rt.jobs.direct_realm() != self.cx.realm {
            return self.then_in_place_in_context(p, f, r);
        }
        let shape = cache.first_shape()?;
        let state = fields.known_state()?;
        if state == promise::REJECTED && !fields.is_handled() {
            return None;
        }
        call::fast_hit!(12);
        let or_empty = |v: u64| or_empty(Self::local::<JsValue>(v)).bits();
        let (f, r) = (or_empty(f), or_empty(r));
        let d = if state == promise::PENDING {
            let next = fields.newest();
            let d = Derived::alloc(rt, shape, promise::WAIT, next, f, r);
            fields.set(rt, promise::REACTIONS, d);
            d
        } else {
            let reject = state == promise::REJECTED;
            let v = fields.get(promise::RESULT);
            let handler = if reject { r } else { f };
            let d = Derived::alloc(rt, shape, promise::NONE, UNDEFINED, UNDEFINED, UNDEFINED);
            self.push_job(Job::of_derived(rt, d, handler, reject, v));
            d
        };
        fields.set_handled(rt);
        Some(d)
    }

    /// A new promise of the current realm's %Promise% that is fulfilled with `x`, which is no
    /// object or one with no `then`: PromiseResolve(%Promise%, `x`), for the leaf form of
    /// `Promise.resolve`. `None` before the first promise of the realm. GC point; runs no JS.
    #[inline(always)]
    pub(crate) fn resolved_in_place(&mut self, x: u64) -> Option<u64> {
        let s = self.rt().jobs.promise_cache().first_shape()?;
        call::fast_hit!(22);
        Some(
            self.new_promise_of_shape(s, promise::FULFILLED, Self::local(x))
                .bits(),
        )
    }

    // ---- PROMISE-FINALLY-FAST ------------------------------------------------------------
    //
    // Promise.prototype.finally (§27.2.5.3) of a plain promise makes 2 closures (thenFinally,
    // catchFinally), and thenFinally makes a third one and 2 promises that no JS can see. The
    // fast form makes none of them while `then` and the species path are the built-in ones.
    // Each job tests them again at the place where the spec steps read them:
    //
    //   spec steps, p fulfilled with v              fast form
    //   call   Invoke(p, "then", 2 closures) -> d   1 reaction { d, realm, FINALLY }, handlers f, f
    //   job 1  thenFinally: f(), q = a promise of   finally_reaction_job: f(); the result is no
    //          the result, d2 = q.then(thunk),        object, `then` and the species intact: a
    //          resolve d with d2                      FINALLY job; else finally_steps
    //   job 2  thunk: resolve d2 with v (Get of     finally_value_job: the Get of `then` of v;
    //          `then` of v)                           the species intact: a SETTLE job; else d2
    //   job 3  d2.then(resolve d, reject d)           is made here and job 3 runs as written
    //   job 4  resolve d with v (a second Get)      SETTLE: settle_derived
    //
    // Job 1 enqueues job 2 and then job 3, so they are next to each other in the queue and no
    // job can run between them: one job does both. A job that the callback or the Get queues
    // keeps its place. A rejected p, a callback that throws and a result that is an object run
    // the spec steps from job 1 on: the tracker hook hears "reject" and "handle" of d2, and a
    // `then` of the result is called.

    /// The atom `then`, interned at its first use and then read from a root of the job state.
    /// GC point (that first use).
    fn then_key(&mut self) -> Local<'s, JsKey> {
        let rt = self.rt();
        if rt.jobs.then_key() == UNDEFINED {
            rt.jobs.set_then_key(atoms::intern_str(rt, "then"));
        }
        Self::local(rt.jobs.then_key())
    }

    /// The atom `resolve`, as [`Cx::then_key`]. GC point (its first use).
    fn resolve_key(&mut self) -> Local<'s, JsKey> {
        let rt = self.rt();
        if rt.jobs.resolve_key() == UNDEFINED {
            rt.jobs.set_resolve_key(atoms::intern_str(rt, "resolve"));
        }
        Self::local(rt.jobs.resolve_key())
    }

    /// True if %Promise.prototype% of the current realm has an own data property `then`
    /// (`key` is that atom) whose value is the function that the tables install there
    /// (`builtins::promise_ids`; it is trusted to run the steps of §27.2.5.4, as in
    /// [`Cx::thenable_job_shortcut`]). It reads the property at each call (no fuse), in the
    /// place that the last lookup found (`jobs::PromiseCache`). False in a realm after the first
    /// (`builtins::existing_function`). Not a GC point; runs no JS.
    #[inline]
    fn promise_then_is_intrinsic(&self, key: Local<'s, JsKey>) -> bool {
        self.rt().jobs.promise_cache().then_holds() || self.promise_then_by_lookup(key)
    }

    /// The lookups of [`Cx::promise_then_is_intrinsic`].
    #[inline(never)]
    fn promise_then_by_lookup(&self, key: Local<'s, JsKey>) -> bool {
        let rt = self.rt();
        let Some((_, then_id)) = builtins::promise_ids(rt) else {
            return false;
        };
        let proto = builtins::intrinsic(rt, IntrinsicId::PromisePrototype);
        let holds = matches!(
            props::own_get_with(rt, proto, key.bits(), Probe::Bits),
            Some((v, a)) if a & attr::ACCESSOR == 0
                && builtins::existing_function(rt, then_id) == Some(v)
        );
        if holds {
            rt.jobs.promise_cache().fill(rt);
        }
        holds
    }

    /// True if Invoke(`p`, "then", ..) calls the built-in `then` and its SpeciesConstructor gives
    /// %Promise%, with no JS run before the call and in it, for the promise `p`. Each of these
    /// holds:
    ///
    /// - [`Cx::promise_species_is_intrinsic`] holds for `p` (it also tests the switch of the
    ///   human fast paths);
    /// - `p` has no own `then`, and %Promise.prototype% has the built-in one.
    ///
    /// False in a realm after the first, as for [`Cx::promise_species_is_intrinsic`], and with a promise hook (the
    /// caller leaves a promise out). GC point (the first use of the atom `then`); runs no JS.
    fn promise_then_is_plain(&mut self, p: Local<'s, JsObject>) -> bool {
        let Some((species, _)) = builtins::promise_ids(self.rt()) else {
            return false;
        };
        if self.rt().jobs.is_hooked() || !self.promise_species_is_intrinsic(p, species) {
            return false;
        }
        let key = self.then_key();
        let s = shape::shape_of(p.bits());
        if (shape::is_dictionary(s) || shape::count(s) != 0)
            && props::own_get_with(self.rt(), p.bits(), key.bits(), Probe::Bits).is_some()
        {
            return false;
        }
        self.promise_then_is_intrinsic(key)
    }

    /// Promise.prototype.finally (§27.2.5.3) steps 3-7 for a plain promise `p` and a callable
    /// `on_finally`, with no closure (PROMISE-FINALLY-FAST): the new promise, or `None` if the
    /// caller must run the spec steps (then nothing observable happened). It takes the fast
    /// form only if `on_finally` is callable and `Cx::promise_then_is_plain` holds for `p`:
    /// step 3 and the `then` call read `constructor` and `@@species` with no JS run, and the
    /// Invoke of step 7 calls the built-in `then`.
    ///
    /// The jobs of the reaction test `then` and the species again, where the spec steps read
    /// them: user code may change them after this call. GC point; runs no JS (the embedder's tracker hook
    /// aside: "handle" of a rejected `p`, with the mark `settling_derived` on for the host
    /// frame of `then`).
    pub fn promise_finally_fast(
        &mut self,
        p: Local<'s, JsObject>,
        on_finally: impl Into<Local<'s>>,
    ) -> Option<Local<'s, JsObject>> {
        let f = on_finally.into();
        if !f.is_callable() {
            return None;
        }
        if !self.promise_then_is_plain(p) {
            return None;
        }
        call::fast_hit!(23);
        let d = self.new_intrinsic_promise();
        // JS never sees the record, so it never sees the realm or the int32.
        let finally = crate::frame::int32_bits(reaction::FINALLY);
        let cap = [d.bits(), self.cx.realm, finally];
        let outer = self.rt().jobs.set_settling_derived(true);
        self.add_reaction(p, f, f, cap);
        self.rt().jobs.set_settling_derived(outer);
        Some(d)
    }

    /// Runs `steps`, the steps of a built-in function of the realm `home` that the spec steps
    /// of `finally` call and the fast form does not make: in `home`, with the mark
    /// `settling_derived` on in place of that function's host frame (`jobs::js_on_stack`: a
    /// tracker hook gets the checkpoint's Error). The mark and the realm of the checkpoint come
    /// back also after an `Err` (a termination).
    fn in_finally_frame(
        &mut self,
        home: u64,
        steps: impl FnOnce(&mut Self) -> JsResult<()>,
    ) -> JsResult<()> {
        let saved = self.cx.realm;
        if home != saved {
            realm::switch(self.cx, home);
        }
        let outer = self.rt().jobs.set_settling_derived(true);
        let r = steps(self);
        self.rt().jobs.set_settling_derived(outer);
        if home != saved {
            realm::switch(self.cx, saved);
        }
        r
    }

    /// Job 1 of a fast `finally`: the Job of NewPromiseReactionJob (§27.2.2.1) whose handler is
    /// thenFinally, or catchFinally with `reject` (§27.2.5.3 steps 6.a, 6.c). It runs in the
    /// realm of `finally`, the realm of the 2 closures: a TypeError of the call of onFinally is
    /// that realm's. GC point; runs JS.
    fn finally_reaction_job(
        &mut self,
        r: Reaction,
        argument: Local<'s>,
        reject: bool,
    ) -> JsResult<()> {
        let home = r.get(reaction::RESOLVE);
        self.in_finally_frame(home, |cx| {
            cx.finally_reaction_job_in(r, home, argument, reject)
        })
    }

    /// The steps of [`Cx::finally_reaction_job`], in the realm `home`.
    fn finally_reaction_job_in(
        &mut self,
        r: Reaction,
        home: u64,
        argument: Local<'s>,
        reject: bool,
    ) -> JsResult<()> {
        let d = Self::local::<JsValue>(r.get(reaction::PROMISE))
            .as_object()
            .expect("a derived promise");
        let on_finally = Self::local::<JsValue>(r.get(reaction::ON_FULFILLED));
        // i. Let result be ? Call(onFinally, undefined).
        let res = match self.call(on_finally, Local::undefined(), &[]) {
            Ok(v) => {
                if !reject && v.as_object().is_none() && self.finally_is_plain(d) {
                    // PromiseResolve gives a new promise fulfilled with the result, the
                    // built-in `then` gives d2, and the resolve function of `d` reads the same
                    // `then` of d2: no JS runs. Jobs 2 and 3 are one FINALLY job.
                    call::fast_hit!(23);
                    let job = Job::new(JobKind::Finally, d.bits(), argument.bits(), home);
                    self.push_new_job(job);
                    return Ok(());
                }
                self.finally_steps(v, argument, reject)
            }
            Err(t) => Err(t),
        };
        // Steps h-i of the job: resolve or reject `d` with the completion.
        let (normal, value) = match res {
            Ok(v) => (true, v),
            Err(t) => (false, self.catch_exception(t)?),
        };
        self.settle_derived(d, home, normal, value, false)
    }

    /// True if the reads that the spec steps do on a new promise of the current realm's
    /// %Promise% (Get of `then`, then SpeciesConstructor) give the built-in functions with no JS
    /// run. `d`, the promise that `finally` gave, stands for that new promise: an own
    /// `constructor` on `d`, or another prototype, only sends the job to the spec steps. GC
    /// point (the first use of the atom `then`); runs no JS.
    fn finally_is_plain(&mut self, d: Local<'s, JsObject>) -> bool {
        let key = self.then_key();
        !self.rt().jobs.is_hooked()
            && self.promise_then_is_intrinsic(key)
            && self.finally_species_is_intrinsic(d)
    }

    /// The species half of [`Cx::finally_is_plain`]. Not a GC point; runs no JS.
    fn finally_species_is_intrinsic(&self, d: Local<'s, JsObject>) -> bool {
        builtins::promise_ids(self.rt())
            .is_some_and(|(species, _)| self.promise_species_is_intrinsic(d, species))
    }

    /// Steps ii-v of thenFinally (§27.2.5.3 step 6.a), or of catchFinally with `reject` (step
    /// 6.c), as written, with C = the current realm's %Promise%: `result` is what onFinally
    /// gave, `argument` the value or the reason. GC point; may run JS.
    fn finally_steps(
        &mut self,
        result: Local<'s>,
        argument: Local<'s>,
        reject: bool,
    ) -> JsResult<Local<'s>> {
        // ii. Let p be ? PromiseResolve(C, result).
        let c = self.intrinsic(IntrinsicId::Promise);
        let p = self.promise_resolve(c, result)?;
        // iii-iv. returnValue or throwReason: a closure over the argument.
        let behaviour: HostFn = if reject { throw_reason } else { return_value };
        let f = self.new_builtin_closure(behaviour, "", 0, argument);
        // v. Return ? Invoke(p, "then", « f »).
        let key = self.then_key();
        let then = self.get(p.as_object().expect("a promise"), key)?;
        self.call(then, p, &[f.into()])
    }

    /// Jobs 2 and 3 of a fast `finally` (`jobs::JobKind::Finally`), in the realm `home` of
    /// `finally`. GC point; may run JS (a `then` getter of `v`, or a patched species path).
    fn finally_value_job(
        &mut self,
        d: Local<'s, JsObject>,
        v: Local<'s>,
        home: u64,
    ) -> JsResult<()> {
        self.in_finally_frame(home, |cx| cx.finally_value_job_in(d, v, home))
    }

    /// The steps of [`Cx::finally_value_job`], in the realm `home`. The promise d2 that the spec
    /// steps made in job 1 is made here, and only if something needs it.
    fn finally_value_job_in(
        &mut self,
        d: Local<'s, JsObject>,
        v: Local<'s>,
        home: u64,
    ) -> JsResult<()> {
        // Job 2. returnValue gives `v`, and the job resolves d2 with it (§27.2.1.3.2 steps
        // 8-15; `v` is not d2, which no JS can see): an object is asked for its `then`, once.
        let mut d2 = None;
        if let Some(o) = v.as_object() {
            let key = self.then_key();
            match self.get(o, key) {
                Ok(then) if then.is_callable() => {
                    let q = self.new_intrinsic_promise();
                    self.enqueue_thenable_job(q, v, then, false);
                    d2 = Some(q);
                }
                Ok(_) => {}
                Err(t) => {
                    let e = self.catch_exception(t)?;
                    let q = self.new_intrinsic_promise();
                    self.reject_promise(q, e);
                    d2 = Some(q);
                }
            }
        }
        // Job 3. The built-in `then` of job 1 on d2, with the resolving functions of `d`. The
        // job does not read `then` of %Promise.prototype% again: the spec steps read it in job 1.
        // The species path is read now, after the Get of job 2.
        if d2.is_none() && self.finally_species_is_intrinsic(d) {
            call::fast_hit!(23);
            let job = Job::settle(d.bits(), v.bits(), home, false, false);
            self.push_new_job(job);
            return Ok(());
        }
        let q = d2.unwrap_or_else(|| {
            let q = self.new_intrinsic_promise();
            self.fulfill_promise(q, v);
            q
        });
        let rt = self.rt();
        let then = builtins::promise_ids(rt)
            .and_then(|(_, then_id)| builtins::existing_function(rt, then_id))
            .expect("job 1 found the built-in then in this realm");
        self.promise_resolve_thenable_job_in(d, q.into(), Self::local::<JsValue>(then), false)
    }

    /// A new pending promise of the current realm's %Promise%. Panics if the realm has no
    /// %Promise.prototype%. GC point.
    fn new_intrinsic_promise(&mut self) -> Local<'s, JsObject> {
        self.new_intrinsic_promise_in(promise::PENDING, Local::undefined())
    }

    /// [`Cx::new_intrinsic_promise`] with this state and result (`Cx::new_promise_of_shape`).
    fn new_intrinsic_promise_in(&mut self, state: i32, result: Local<'s>) -> Local<'s, JsObject> {
        match self.rt().jobs.promise_cache().first_shape() {
            Some(s) => self.new_promise_of_shape(s, state, result),
            None => self.first_intrinsic_promise(state, result, Local::undefined()),
        }
    }

    /// The shape of a new promise of the current realm's %Promise%. Panics if the realm has no
    /// %Promise.prototype%. GC point.
    #[inline]
    pub(super) fn intrinsic_promise_shape(&mut self) -> u64 {
        if let Some(s) = self.rt().jobs.promise_cache().first_shape() {
            return s;
        }
        let proto = self.intrinsic(IntrinsicId::PromisePrototype).bits();
        let rt = self.rt();
        rt.jobs.promise_cache().shape_for(rt, proto)
    }

    // ---- errors ---------------------------------------------------------------------------

    /// A new Error instance (an object with `[[ErrorData]]`, §20.5.1.1) with prototype
    /// `proto`, an own `message` {w, c} when `message` is given, and an own `stack` captured
    /// now (as the native error constructors make them). For constructors such as
    /// `AggregateError` (§20.5.7.1). GC point.
    pub fn new_error_object(
        &mut self,
        proto: impl Into<Local<'s, JsObject>>,
        message: Option<Local<'s, JsString>>,
    ) -> Local<'s, JsObject> {
        let p = proto.into().bits();
        debug_assert!(p == NULL || kinds::is_object(p));
        let skip = crate::stack_frames::Skip::constructor(self.rt(), UNDEFINED);
        let e = error::new_error_below(self.cx, p, message.map(|m| m.bits()), skip);
        Self::local(e)
    }

    // ---- ASYNC-AWAIT-FAST ----------------------------------------------------------------
    //
    // Await (§6.2.3.1) makes two closures that resume the async context, and PerformPromiseThen
    // puts them in a reaction. Only that reaction holds them, so no JS can see or call them,
    // and each is called once at most (a promise settles once). So the async function or async
    // generator object stands in for them, and the job resumes it (V8 `Await` with
    // `bypass_closures`, builtins-async-gen.cc, and `ResumeGenerator` in
    // promise-reaction-job.tq):
    //
    //   await v      PromiseResolve(%Promise%, v) as before; then perform_await(promise, g):
    //                  pending promise   g itself in the promise's list (`jobs::Waiting`);
    //                                    settle enqueues its AWAIT job
    //                  settled promise   an AWAIT job (g, value, reject) at once, with no
    //                                    reaction record (no one else would read it)
    //   the job      await_job: the realm of g's function (the closures' realm), then
    //                resume_await: what the closure's call did (resume g, next or throw),
    //                with the mark `resuming_await` in place of the closure's host frame
    //
    // With the human fast paths off (`Cx::set_human_fast_paths`), Await makes the closures.

    /// Await (§6.2.3.1) steps 3-7 with no closures: PerformPromiseThen(`promise`, onFulfilled,
    /// onRejected) (§27.2.5.4.1) for the closures that would resume `g`, an async function or
    /// async generator object (`interp/slow/async_fn.rs`, `async_gen.rs`). Pending: `g` itself in the
    /// list of `promise` (AWAIT-SELF, `jobs::Entry`). Fulfilled or rejected: steps 10-11
    /// enqueue the job of the reaction at once, so it is an AWAIT job (`jobs::JobKind::Await`)
    /// with no record; a rejected `promise` with no handler gets "handle" first (step 11.b).
    /// Step 12 in all three cases. The job runs [`Cx::await_job`]. GC point; runs no JS (the
    /// embedder's tracker hook aside, as for the closures).
    pub(crate) fn perform_await(&mut self, promise: Local<'s, JsObject>, g: u64) {
        debug_assert!(crate::generator::await_object(g).is_some());
        debug_assert!(self.is_promise(promise));
        let (rt, fields) = (self.rt(), PromiseFields::of(promise.bits()));
        let state = fields.state();
        if state == promise::PENDING {
            // 1-9 and 12.
            if rt.jobs.context() == UNDEFINED {
                self.await_pending(promise, g);
            } else {
                self.await_pending_in_context(promise, g);
            }
            return;
        }
        // 10-11. The job of the reaction of `state`, with its argument.
        let v = Self::local::<JsValue>(fields.get(promise::RESULT));
        let reject = state == promise::REJECTED;
        if reject && !fields.is_handled() {
            self.track_rejection(promise, PromiseRejectionOperation::Handle);
        }
        let job = Job::new(JobKind::Await, g, v.bits(), UNDEFINED);
        self.push_new_job(Job { reject, ..job });
        // 12. Set promise.[[PromiseIsHandled]] to true.
        fields.set_handled(rt);
    }

    /// [`Cx::perform_await`] of the pending `promise`: `g` becomes the newest entry of its list
    /// (`jobs::Waiting`). Two kinds of objects get a reaction cell with `g` in both handler slots:
    ///
    /// - behind an older entry, one that a program can hold (`generator::is_reachable_by_programs`):
    ///   its NEXT would keep the older waiters alive with all their locals, also when nothing
    ///   reaches the promise;
    /// - one that waits already (no bytecode of the front end does that).
    ///
    /// GC point (the cell); runs no JS.
    #[inline(always)]
    fn await_pending(&mut self, promise: Local<'s, JsObject>, g: u64) {
        let (rt, fields) = (self.rt(), PromiseFields::of(promise.bits()));
        let next = fields.newest();
        let alone = next == UNDEFINED || !crate::generator::is_reachable_by_programs(g);
        if alone && Waiting::start(rt, g, next) {
            fields.set(rt, promise::REACTIONS, g);
            fields.set_handled(rt);
        } else {
            let g = Self::local::<JsValue>(g);
            self.add_reaction(promise, g, g, [UNDEFINED; 3]);
        }
    }

    /// [`Cx::await_pending`] in a context, which `g` keeps itself, or its reaction cell. GC point (the cell); runs no JS.
    fn await_pending_in_context(&mut self, promise: Local<'s, JsObject>, g: u64) {
        let (rt, fields) = (self.rt(), PromiseFields::of(promise.bits()));
        let next = fields.newest();
        let alone = next == UNDEFINED || !crate::generator::is_reachable_by_programs(g);
        if alone && Waiting::start_in_context(rt, g, next, rt.jobs.context()) {
            fields.set(rt, promise::REACTIONS, g);
            fields.set_handled(rt);
        } else {
            let g = Self::local::<JsValue>(g);
            self.add_reaction(promise, g, g, [UNDEFINED; 3]);
        }
    }

    /// AWAIT-DIRECT: `await v` (§6.2.3.1 steps 2-7) in the async function object `g` in one step.
    /// False, and nothing done, unless the human fast paths are on and `v` is one of these:
    ///
    /// ```text
    ///   no object, or an object that is      PromiseResolve makes a promise that is fulfilled with v and
    ///   no promise and has no `then`         that nobody else can see: only its job is made
    ///   a plain promise, fulfilled           PromiseResolve gives v: the job, with its value
    ///   a plain promise, pending             a reaction in its list
    ///   another object, if a Get of `then`   [`Cx::await_thenable`]
    ///   runs no JS
    /// ```
    ///
    /// A plain promise: the shape and the `constructor` of [`Cx::promise_constructor_is_intrinsic`],
    /// by the places of the last lookup. A rejected one may call a tracker hook, so it takes the
    /// general steps. The caller tested `g`. In a context: [`Cx::await_in_context`]. GC point; runs no JS.
    #[inline(always)]
    pub(crate) fn await_in_place(&mut self, g: u64, v: u64) -> bool {
        debug_assert!(crate::generator::await_object(g).is_some());
        let rt = self.rt();
        if !rt.jobs.is_direct() {
            return self.await_in_context(g, v);
        }
        let value = if !kinds::is_object(v) {
            v
        } else if let Some(p) = PromiseFields::find(v) {
            let cache = rt.jobs.promise_cache();
            if !cache.is_plain(v) || !cache.constructor_holds() {
                return false;
            }
            if let Some(value) = p.fulfilled_and_handled() {
                value
            } else if p.known_state() == Some(promise::PENDING) {
                call::fast_hit!(22);
                call::fast_hit!(19);
                self.await_pending(Self::local(v), g);
                return true;
            } else {
                return false;
            }
        } else if self.is_promise(Self::local::<JsValue>(v)) {
            return false;
        } else if self.has_no_then(v) {
            v
        } else {
            return self.await_thenable(g, v);
        };
        call::fast_hit!(22);
        call::fast_hit!(19);
        self.push_job(Job::new(JobKind::Await, g, value, UNDEFINED));
        true
    }

    /// [`Cx::await_in_place`] in a context, for a value with no `then` and for a plain promise that is not
    /// rejected. GC point; runs no JS.
    #[cold]
    #[inline(never)]
    fn await_in_context(&mut self, g: u64, v: u64) -> bool {
        let rt = self.rt();
        if !call::human_fast_paths(rt) || rt.jobs.is_hooked() {
            return false;
        }
        if let Some(value) = self.awaited_now(v) {
            self.push_new_job(Job::new(JobKind::Await, g, value, UNDEFINED));
        } else if self.is_plain_pending(v) {
            self.await_pending_in_context(Self::local(v), g);
        } else {
            return false;
        }
        call::fast_hit!(22);
        call::fast_hit!(19);
        true
    }

    /// True if PromiseResolve gives `v` itself with no JS run, a pending promise. Any Value.
    fn is_plain_pending(&self, v: u64) -> bool {
        let cache = self.rt().jobs.promise_cache();
        PromiseFields::find(v).is_some_and(|p| p.known_state() == Some(promise::PENDING))
            && cache.is_plain(v)
            && cache.constructor_holds()
    }

    /// [`Cx::await_in_place`] of an object `v` that is no promise and may have a `then`: false, and
    /// nothing done, if the Get of `then` may run JS. A callable `then` gets its job, as in the resolve
    /// function of the promise that PromiseResolve makes, and `g` waits for that promise. GC point;
    /// runs no JS.
    #[inline(never)]
    fn await_thenable(&mut self, g: u64, v: u64) -> bool {
        let Some(then) = self.stored_then(v) else {
            return false;
        };
        let rt = self.rt();
        if then == UNDEFINED {
            rt.jobs.note_no_then(rt, v);
        }
        let then = Self::local::<JsValue>(then);
        if then.is_callable() {
            let Some(p) = self.pending_in_place() else {
                return false;
            };
            let p = Self::local::<JsObject>(p);
            self.enqueue_thenable_job(p, Self::local(v), then, false);
            self.await_pending(p, g);
        } else {
            self.push_job(Job::new(JobKind::Await, g, v, UNDEFINED));
        }
        call::fast_hit!(22);
        call::fast_hit!(19);
        true
    }

    /// The steps of the resolve function (§27.2.1.3.2 steps 7-16) of the promise `p` with `v`, if `p`
    /// is pending and they fulfill it: `v` is no object, or one with no `then`. False, and nothing
    /// done, for any other `p` and `v` and with a promise hook. `p` is a promise that only this step settles (an async
    /// function's own). GC point; runs no JS.
    #[inline(always)]
    pub(crate) fn fulfill_in_place(&mut self, p: u64, v: u64) -> bool {
        // (the hints keep the usual way in line in its callers)
        let Some(fields) = PromiseFields::find(p) else {
            core::hint::cold_path();
            return false;
        };
        if fields.known_state() != Some(promise::PENDING)
            || self.rt().jobs.is_hooked()
            || kinds::is_object(v) && (v == p || !self.has_no_then(v))
        {
            core::hint::cold_path();
            return false;
        }
        let reactions = fields.fulfill(self.rt(), v);
        self.trigger_fulfilled::<true>(reactions, v);
        true
    }

    /// [`Cx::new_intrinsic_promise`] inside its caller, but for the first one of a realm. GC point.
    #[inline(always)]
    fn next_intrinsic_promise(&mut self) -> Local<'s, JsObject> {
        match self.pending_in_place() {
            Some(p) => Self::local(p),
            None => self.new_intrinsic_promise(),
        }
    }

    /// A new pending promise of the current realm's %Promise%, if the realm made one before. GC
    /// point.
    #[inline(always)]
    pub(crate) fn pending_in_place(&mut self) -> Option<u64> {
        let s = self.rt().jobs.promise_cache().first_shape()?;
        let p = self.new_promise_of_shape(s, promise::PENDING, Local::undefined());
        Some(p.bits())
    }

    // ---- SYNC-STEP ---------------------------------------------------------------------------
    //
    // A step of `for await` over a sync iterator (AsyncFromSyncIteratorContinuation, §27.1.6.4) makes a
    // capability (2 functions), a promise of the value and the 2 closures `unwrap` and
    // `closeIterator`. No JS sees one of them: the promise of the step is all that the caller gets.
    // Here the reaction, or the job of a value that is no promise, names the step
    // (`reaction::SYNC_STEP`), and the job does the steps of the closures and of the resolving
    // functions. Only in the home realm, with the human fast paths on.

    /// Steps 6, 9, 11 to 14 of AsyncFromSyncIteratorContinuation (§27.1.6.4) for the promise `p`,
    /// which only this step settles: `value` and `done` are those of the iterator's result, `iter` the
    /// iterator that a rejection of `value` closes, or undefined. `Err`: PromiseResolve threw (step 7),
    /// and nothing else was done. GC point; may run JS (a `constructor` or `then` getter of `value`).
    pub(crate) fn sync_step(&mut self, p: u64, value: u64, done: bool, iter: u64) -> JsResult<()> {
        let (v, done) = (Self::local::<JsValue>(value), crate::conv::boolean(done));
        if !kinds::is_object(value) || self.has_no_then(value) && !self.is_promise(v) {
            // PromiseResolve gives a new promise that is fulfilled with `value`.
            self.push_new_job(Job::new(JobKind::SyncStep, p, value, done));
            return Ok(());
        }
        let ctor = self.intrinsic(IntrinsicId::Promise);
        let wrapper = self.promise_resolve(ctor, v)?;
        let wrapper = wrapper.as_object().expect("a promise");
        let iter = Self::local::<JsValue>(iter);
        let cap = [p, done, crate::frame::int32_bits(reaction::SYNC_STEP)];
        self.add_reaction(wrapper, iter, iter, cap);
        Ok(())
    }

    /// The job of a step ([`Cx::sync_step`]). Fulfilled: `unwrap` makes the iterator result, and the
    /// resolve function of the step's promise gets it. Rejected: `closeIterator` closes the iterator
    /// and throws the reason, and the reject function gets it. All of them are of the home realm. GC
    /// point; may run JS (`return` of the iterator, a `then` getter on %Object.prototype%).
    fn sync_step_job(&mut self, j: &Job) -> JsResult<()> {
        let home = self.rt().jobs.home_realm();
        if !j.reject && home == self.cx.realm {
            let r = object::new_iter_result(self.rt(), j.b, j.c == crate::frame::TRUE);
            if self.fulfill_in_place(j.a, r) {
                return Ok(());
            }
            return self.in_finally_frame(home, |cx| {
                cx.resolve_promise_once(Self::local(j.a), Self::local(r))
            });
        }
        let (p, v) = (Self::local::<JsObject>(j.a), Self::local::<JsValue>(j.b));
        self.in_finally_frame(home, |cx| {
            if !j.reject {
                let r = object::new_iter_result(cx.rt(), j.b, j.c == crate::frame::TRUE);
                return cx.resolve_promise_once(p, Self::local(r));
            }
            if j.c != UNDEFINED {
                crate::generator::sync_iterator_close(cx.cx, j.c, true)?;
            }
            cx.reject_promise(p, v);
            Ok(())
        })
    }

    /// True if the steps that need the home realm and its built-in promises, and leave some of the promises out, may
    /// start: the current realm is the home realm, the human fast paths are on and there is no promise hook. Not a GC
    /// point.
    pub(crate) fn in_home_realm(&self) -> bool {
        let (rt, home) = (self.rt(), self.cx.realm);
        call::human_fast_paths(rt)
            && !rt.jobs.is_hooked()
            && rt
                .jobs
                .is_home_realm(home, || builtins::is_first_realm(rt, home))
    }

    /// The usual job of an `await` in an async function: [`Cx::await_job`] with the frame of the
    /// function pushed from here (`generator::run_async_function`), else the general steps. GC
    /// point; runs JS.
    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    fn await_job_in_place(&mut self, j: &Job) -> JsResult<()> {
        use crate::object::genf;
        let mode = if j.reject {
            genf::RESUME_THROW
        } else {
            genf::RESUME_NEXT
        };
        // The mark of `resume_await`.
        let outer = self.rt().jobs.set_resuming_await(true);
        let r = crate::generator::run_async_function(self.cx, j.a, mode, j.b);
        let r = match r {
            Some(r) if crate::generator::async_function_ran(j.a, r) => Ok(()),
            Some(r) => crate::interp::slow::async_fn::resume_failed(self, j.a, r),
            None => {
                self.rt().jobs.set_resuming_await(outer);
                return self.await_job(j.a, Self::local(j.b), j.reject);
            }
        };
        self.rt().jobs.set_resuming_await(outer);
        r
    }

    /// The Job of NewPromiseReactionJob (§27.2.2.1) for a reaction of [`Cx::perform_await`]:
    /// an AWAIT job, or a REACTION job whose handler is `g`. Steps 2-4: the job's realm is
    /// GetFunctionRealm of the closure, the realm that was current at the `await`: the realm
    /// of `g`'s function, which runs the `await` (a bytecode frame runs in its function's
    /// realm; `call::call_function_object`, `call::run_resumed`). Then steps a-i, which are
    /// the closure's call ([`Cx::resume_await`]; no capability, so step g returns). The realm
    /// of the checkpoint is current again after the job, also after a throw.
    fn await_job(&mut self, g: u64, argument: Local<'s>, reject: bool) -> JsResult<()> {
        debug_assert!(crate::generator::await_object(g).is_some());
        let saved = self.cx.realm;
        let home = object::function_realm(object::gen_get(g, object::genf::FUNCTION));
        if home == saved {
            return self.resume_await(g, argument, reject);
        }
        crate::realm::switch(self.cx, home);
        let res = self.resume_await(g, argument, reject);
        crate::realm::switch(self.cx, saved);
        res
    }

    /// The call of the onFulfilled or onRejected closure of an Await (§6.2.3.1 steps 3.a-f,
    /// 5.a-f) from [`Cx::await_job`]: resumes `g` with a normal completion of `argument`
    /// (Fulfill) or a throw completion of it (Reject), as the closure did
    /// (`async_fn::resume_after_await`, `async_gen::resume_after_await`), and gives what the
    /// closure's call gave: `Ok`, or the `Err` of a termination. The mark `resuming_await`
    /// stands for the closure's host frame while it runs (`jobs::js_on_stack`): a tracker hook
    /// that the resume runs with no frame on the VM stack (the rejection of an async
    /// function's promise when its frame cannot be pushed; an async generator's requests after
    /// its frame) gets the checkpoint's Error, as in the closure's call. GC point; runs JS.
    fn resume_await(&mut self, g: u64, argument: Local<'s>, reject: bool) -> JsResult<()> {
        use crate::interp::slow::{async_fn, async_gen};
        use crate::object::genf;
        let mode = if reject {
            genf::RESUME_THROW
        } else {
            genf::RESUME_NEXT
        };
        let outer = self.rt().jobs.set_resuming_await(true);
        let r = if crate::generator::is_async_generator(g) {
            async_gen::resume_after_await(self, g, mode, argument.bits())
        } else {
            async_fn::resume_after_await(self, g, mode, argument.bits())
        };
        // Also after an `Err` (a termination).
        self.rt().jobs.set_resuming_await(outer);
        r
    }
}

/// A handler of PerformPromiseThen (§27.2.5.4.1 steps 3-6): `v`, or undefined (empty) if it is
/// not callable.
fn or_empty(v: Local<'_>) -> Local<'_> {
    if v.is_callable() {
        v
    } else {
        Local::undefined()
    }
}

// ---- the closures' behaviours -------------------------------------------------------------

/// True if a call of `f` with two arguments gives what a call with the first one gives, by the form
/// of its parameters: an arrow function with bytecode, a simple parameter list and at most one
/// parameter. Not a GC point.
fn sees_one_argument(f: u64) -> bool {
    if !kinds::is_function(f) {
        return false;
    }
    let fi = object::function_info(f);
    let arrow = fi.flags & crate::function_info::fi_flags::ARROW != 0;
    arrow
        && fi.parameter_count <= 1
        && fi.loaded_unit().is_some_and(|u| {
            let flags = u.unit.functions[fi.function_id as usize].flags;
            flags.contains(ep9_bytecode::FunctionFlags::SIMPLE_PARAMETERS)
        })
}

/// The record of a resolving function (its closure data).
fn resolving_state<'s>(cx: &Cx<'s>, f: Local<'s, JsFunction>) -> Local<'s, JsObject> {
    cx.closure_data(f)
        .as_object()
        .expect("a resolving function has its record")
}

/// Takes `[[AlreadyResolved]]` of the record: true if it was set (step 4), else sets it
/// (step 5).
fn already_resolved<'s>(cx: &mut Cx<'s>, state: Local<'s, JsObject>) -> bool {
    if cx.rec_get(state, resolving::ALREADY_RESOLVED).as_bool() == Some(true) {
        return true;
    }
    cx.rec_set(state, resolving::ALREADY_RESOLVED, Local::boolean(true));
    false
}

/// The promise of a first resolving function (its closure data).
#[inline]
fn first_promise<'s>(args: &super::Args<'s>) -> Local<'s, JsObject> {
    // `first_resolve` and `first_reject` run for closures of `Cx::resolving_function` only.
    Cx::local::<JsValue>(object::function_context(args.callee().bits()))
        .as_object()
        .expect("a resolving function has its promise")
}

/// The first resolve function of a promise (§27.2.1.3.2, [`Cx::resolving_function`]).
fn first_resolve<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: super::Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    cx.resolve_first(first_promise(&args), args.get(0))?;
    Ok(Local::undefined())
}

/// The first reject function of a promise (§27.2.1.3.1, [`Cx::resolving_function`]).
fn first_reject<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: super::Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    cx.reject_first(first_promise(&args), args.get(0));
    Ok(Local::undefined())
}

/// A promise resolve function (§27.2.1.3.2) with a record.
fn resolve_function<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: super::Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let state = resolving_state(cx, args.callee());
    if !already_resolved(cx, state) {
        let p = cx
            .rec_get(state, resolving::PROMISE)
            .as_object()
            .expect("a promise");
        cx.resolve_promise(p, args.get(0), false)?;
    }
    Ok(Local::undefined())
}

/// A promise reject function (§27.2.1.3.1) with a record.
fn reject_function<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: super::Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let state = resolving_state(cx, args.callee());
    if !already_resolved(cx, state) {
        let p = cx
            .rec_get(state, resolving::PROMISE)
            .as_object()
            .expect("a promise");
        cx.reject_promise(p, args.get(0));
    }
    Ok(Local::undefined())
}

/// returnValue (§27.2.5.3 step 6.a.iii), made by [`Cx::finally_steps`]: the captured value.
fn return_value<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: super::Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(cx.closure_data(args.callee()))
}

/// throwReason (§27.2.5.3 step 6.c.iii), made by [`Cx::finally_steps`]: throws the captured
/// reason.
fn throw_reason<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: super::Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let reason = cx.closure_data(args.callee());
    Err(cx.throw(reason))
}

/// A GetCapabilitiesExecutor function (NewPromiseCapability step 2, §27.2.1.5).
fn capability_executor<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: super::Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let state = cx
        .closure_data(args.callee())
        .as_object()
        .expect("an executor has its record");
    // a-b. If resolvingFunctions.[[Resolve]] or [[Reject]] is not undefined, throw a
    // TypeError exception.
    let [resolve, reject]: [Local<'s>; jobs::EXECUTOR_SLOTS] = cx.promise_record(state);
    if !resolve.is_undefined() || !reject.is_undefined() {
        return Err(cx.throw_type_error(
            "Promise executor has already been invoked with non-undefined arguments",
        ));
    }
    // c-d. Set them.
    cx.set_promise_record(state, [args.get(0), args.get(1)]);
    Ok(Local::undefined())
}

// ---- the debugger (`debug/`) and the promise hook -----------------------------------------------------------------------

impl Cx<'_> {
    /// [`Cx::run_jobs`] while a debugger is connected or a promise hook is set: the general steps for each job. The
    /// debugger knows the promise that a throw in the job rejects, and the hook hears of the start and the end.
    #[cold]
    #[inline(never)]
    fn run_jobs_watched(&mut self) -> JsResult<()> {
        let rt = self.rt();
        while rt.jobs.queue_len() != 0 {
            if let Err(t) = self.poll_interrupt() {
                self.clear_queue();
                return Err(t);
            }
            let Some(mut j) = rt.jobs.pop() else { break };
            if j.kind == JobKind::Context {
                rt.jobs.set_context(rt, j.a);
                let Some(next) = rt.jobs.pop() else { break };
                j = next;
            }
            crate::debug::job_runs(
                rt,
                match j.kind {
                    JobKind::Reaction => j.a,
                    JobKind::Cell => Reaction::of_job(j.a).get(reaction::PROMISE),
                    JobKind::Host => super::host_flow::promise_of_job(&j),
                    _ => UNDEFINED,
                },
            );
            let p = Self::promise_of_job(&j).filter(|_| rt.jobs.is_hooked());
            if let Some(p) = p {
                self.promise_event(PromiseEvent::Before, p, Local::undefined());
            }
            let r = match self.stopped_by_hook() {
                Ok(()) => self.run_job(j),
                stopped => stopped,
            };
            crate::debug::job_runs(rt, UNDEFINED);
            if j.kind == JobKind::Await && j.c != UNDEFINED && r.is_ok() {
                // (`Cx::await_hooked`)
                self.fulfill_promise(Self::local(j.c), Local::undefined());
            }
            // (also if the job set the hook)
            let p = p.or_else(|| Self::promise_of_job(&j).filter(|_| rt.jobs.is_hooked()));
            rt.jobs.take_hooking_promise();
            if let Some(p) = p.filter(|_| r.is_ok()) {
                self.promise_event(PromiseEvent::After, p, Local::undefined());
            }
            if let Err(t) = r.and_then(|()| self.stopped_by_hook()) {
                if rt.terminating.get() {
                    self.clear_queue();
                }
                return Err(t);
            }
            if rt.jobs.attention() != 0 {
                self.after_job();
            }
        }
        Ok(())
    }
}

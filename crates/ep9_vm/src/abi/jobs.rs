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

use super::{
    Cx, HostFn, IteratorRecord, JsFunction, JsKey, JsObject, JsString, JsValue, Local, ObjectClass,
};
use crate::builtins::{self, BuiltinId, IntrinsicId};
use crate::conv::describe;
use crate::error;
use crate::frame::{NULL, UNDEFINED};
use crate::jobs::{
    self, AllRecord, Derived, Entry, Job, JobKind, PromiseFields, PromiseObject, Reaction,
    all_record, executor, promise, reaction, rejected, resolving,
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
        debug_assert!(e != 0, "a throw completion without a pending exception");
        Ok(Self::local(if e == 0 { UNDEFINED } else { e }))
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
    fn push_job(&self, job: Job) {
        let rt = self.rt();
        rt.jobs.push(&rt.heap, job);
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
        self.push_job(job);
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
    /// nothing, as from a tracker hook run by `settle_derived` or `resume_await` (`js_on_stack`).
    pub fn perform_microtask_checkpoint(&mut self) -> JsResult<()> {
        let rt = self.rt();
        if crate::jobs::js_on_stack(rt) {
            return Err(self.throw_error(
                ErrorKind::Error,
                "a microtask checkpoint needs an empty JS stack",
            ));
        }
        self.queue_head_after_async_waiters();
        loop {
            if let Err(t) = self.run_jobs() {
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
                JobKind::Await => self.await_job(j.a, Self::local(j.b), j.reject),
                JobKind::Element if !j.reject => {
                    self.element_job(j.a, Self::local(j.b), Self::local(j.c))
                }
                _ => self.run_job(j),
            };
            if let Err(t) = r {
                if rt.terminating.get() {
                    self.clear_queue();
                }
                return Err(t);
            }
            if rt.jobs.agent().pending() != 0 {
                self.queue_head_after_async_waiters();
            }
        }
        Ok(())
    }

    /// The steps 7-16 of the resolve function (§27.2.1.3.2) of the derived promise `d` with `v`,
    /// for the job that will settle it ([`Job::own`]), if they fulfill it. False, and nothing done,
    /// if `v` is an object that may have a `then` or if the flags of `d` are not those of a pending
    /// promise in no list. GC point (the queue).
    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    fn fulfill_own(&mut self, d: u64, v: u64) -> bool {
        if kinds::is_object(v) && (v == d || !self.has_no_then(v)) {
            return false;
        }
        let rt = self.rt();
        let Some(reactions) = Derived::of_own_job(d).fulfill(rt, v) else {
            return false;
        };
        if reactions != UNDEFINED {
            match Entry::from_field(reactions) {
                Some(Entry::Derived(e)) if e.is_last() => {
                    self.push_job(Entry::Derived(e).into_job(rt, false, v));
                }
                _ => self.trigger_list(reactions, v),
            }
        }
        true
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
        j.own && !j.reject && self.fulfill_own(j.a, j.b)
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
            || !call::human_fast_paths(rt)
            || !cache.is_builtin_then(j.c)
            || !cache.species_path_holds(j.b)
            || rt.jobs.home_realm() != home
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
        if self.fulfill_own(d, v) {
            return Ok(());
        }
        // The steps 7-15 of the resolve function (`resolve_promise`) for a plain promise.
        if v != d
            && let Some(v) = Self::local::<JsValue>(v).as_object()
            && let Some(then) = self.plain_then(v)
        {
            self.enqueue_thenable_job(Self::local(d), v.into(), then, true);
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
        match j.kind {
            JobKind::Reaction => self.derived_job(p, b, c),
            JobKind::Cell => self.promise_reaction_job(Reaction::of_job(j.a), c, j.reject),
            JobKind::Settle => self.settle_derived(p, j.c, !j.reject, b, j.own),
            JobKind::Thenable => self.promise_resolve_thenable_job(p, b, c, j.own),
            JobKind::Await => self.await_job(j.a, b, j.reject),
            JobKind::Element if j.reject => self.element_rejected(p.into(), b),
            JobKind::Element => self.element_job(j.a, b, c),
            JobKind::Finally => self.finally_value_job(p, b, j.c),
            JobKind::Callback => self.call(p, Local::undefined(), &[b]).map(|_| ()),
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

    /// The Fulfill job of an element of a fast `Promise.all` (PROMISE-ALL-FAST): the steps of its
    /// Promise.all Resolve Element Function (§27.2.4.1.3) on the record of the call
    /// ([`all_record`]), with no function and no call. `[[AlreadyCalled]]` (steps 3-4) needs no
    /// test: a reaction runs once. Steps 8-9 run no JS and make nothing of a realm. The mark and the
    /// realm of the function's host frame (`Cx::in_finally_frame`) stand around step 10, the call
    /// of the resolve function.
    fn element_job(&mut self, record: u64, value: Local<'s>, index: Local<'s>) -> JsResult<()> {
        let record = AllRecord::of(record);
        let index = index.as_int32().expect("the index of the element") as u32;
        // 8. Set F.[[Values]][F.[[Index]]] to value.
        let list = record.get(all_record::LIST);
        property::define_index(self.cx, list, u64::from(index), value.bits())?;
        // 9-10. The last element of all: ? Call(resultCapability.[[Resolve]], undefined, « values »).
        if record.count(-1.0) != 0.0 {
            return Ok(());
        }
        let resolve = record.get(all_record::RESOLVE);
        let home = realm::get_function_realm(self.rt(), resolve);
        self.in_finally_frame(home, |cx| {
            let (f, list) = (Self::local::<JsValue>(resolve), Self::local(list));
            if let Err(t) = cx.call(f, Local::undefined(), &[list]) {
                let e = cx.catch_exception(t)?;
                cx.reject_unseen(e);
            }
            Ok(())
        })
    }

    /// The Reject job of an element of a fast `Promise.all`: calls `on_rejected`, the reject function
    /// of the result, with the reason, in the realm of that function (as `promise_reaction_job`).
    fn element_rejected(&mut self, on_rejected: Local<'s>, reason: Local<'s>) -> JsResult<()> {
        let saved = self.cx.realm;
        let home = realm::get_function_realm(self.rt(), on_rejected.bits());
        if home != saved {
            realm::switch(self.cx, home);
        }
        let r = match self.call(on_rejected, Local::undefined(), &[reason]) {
            Ok(_) => Ok(()),
            Err(t) => self.catch_exception(t).map(|e| self.reject_unseen(e)),
        };
        if home != saved {
            realm::switch(self.cx, saved);
        }
        r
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
            self.wait_for(t, promise, own);
            self.rt().jobs.set_settling_derived(outer);
            return Ok(());
        }
        // a. Let resolvingFunctions be CreateResolvingFunctions(promiseToResolve).
        let (resolve, reject) = self.create_resolving_functions(promise);
        // b. Let thenCallResult be Completion(HostCallJobCallback(then, thenable, « resolve,
        // reject »)).
        match self.call(then, thenable, &[resolve.into(), reject.into()]) {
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
        if !call::human_fast_paths(rt) {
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
        self.new_promise_of_shape(s, promise::PENDING, Local::undefined())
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
            self.new_intrinsic_promise()
        } else {
            let proto = self.get_prototype_from_constructor(nt, IntrinsicId::PromisePrototype)?;
            self.new_promise(proto)
        };
        // 8. Let resolvingFunctions be CreateResolvingFunctions(promise).
        let state = self.resolving_record(p);
        let resolve = self.new_builtin_closure(resolve_function, "", 1, state);
        // 9. Let completion be Completion(Call(executor, undefined, « resolve, reject »)). An
        // executor that cannot see a second argument gets none.
        let this = Local::undefined();
        let f = self.callback(executor, this);
        let (reject, completion) =
            if call::human_fast_paths(self.rt()) && sees_one_argument(executor.bits()) {
                (None, self.call_back(&f, [resolve.into()]))
            } else {
                let reject = self.new_builtin_closure(reject_function, "", 1, state);
                let args = [resolve.into(), reject.into()];
                (Some(reject), self.call_back(&f, args))
            };
        // 10. If completion is an abrupt completion, then
        //     a. Perform ? Call(resolvingFunctions.[[Reject]], undefined, « completion.[[Value]]
        //   »).
        if let Err(t) = completion {
            let e = self.catch_exception(t)?;
            let reject =
                reject.unwrap_or_else(|| self.new_builtin_closure(reject_function, "", 1, state));
            self.call(reject, this, &[e])?;
        }
        // 11. Return promise.
        Ok(p)
    }

    /// Promise.withResolvers (§27.2.4.10) for the constructor `c`. GC point; runs JS if `c` is not
    /// %Promise%.
    pub fn promise_with_resolvers(
        &mut self,
        c: impl Into<Local<'s>>,
    ) -> JsResult<Local<'s, JsObject>> {
        // 1-2. Let promiseCapability be ? NewPromiseCapability(C).
        let cap = self.new_promise_capability(c)?;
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
    fn new_promise_of_shape(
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
        Ok(self.rec_get(p, promise::RESULT))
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
                match self.get(thenable, key) {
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
        let (p, x, then) = (promise.bits(), thenable.bits(), then.bits());
        self.push_job(Job {
            own,
            ..Job::new(JobKind::Thenable, p, x, then)
        });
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
        let (mut e, mut n) = (Entry::from_field(reactions), 0);
        while let Some(entry) = e {
            let older = entry.next();
            self.push_job(entry.into_job(rt, reject, value.bits()));
            n += 1;
            e = Entry::from_field(older);
        }
        if n > 1 {
            rt.jobs.reverse_last(n);
        }
    }

    /// HostPromiseRejectionTracker(promise, operation) (§27.2.1.9): "reject" appends the
    /// promise to the rejected list (`Isolate::take_unhandled_rejections` reads it) and
    /// "handle" unlinks it at once (O(1), through [`promise::REJECTED_ENTRY`]), as node drops
    /// a handled promise from its list; then the embedder's hook runs.
    fn track_rejection(&mut self, p: Local<'s, JsObject>, op: PromiseRejectionOperation) {
        let rt = self.rt();
        match op {
            PromiseRejectionOperation::Reject => {
                let e = self.record(rejected::COUNT);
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

    /// Calls `each` with every rejected promise that still has no handler and its reason, in
    /// rejection order; the rejected list is emptied. Used by `Isolate::take_unhandled_rejections`
    /// and [`Cx::take_rejected_promises`].
    pub(crate) fn take_unhandled(&mut self, mut each: impl FnMut(Local<'s, JsObject>, Local<'s>)) {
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
                each(p, self.rec_get(p, promise::RESULT));
            }
            e = self.rec_get(rec, rejected::NEXT);
        }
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
        // 1. If IsConstructor(C) is false, throw a TypeError exception.
        if !self.is_constructor(c) {
            let msg = format!("{} is not a constructor", self.shown(c));
            return Err(self.throw_type_error(&msg));
        }
        if self.has_intrinsic(IntrinsicId::Promise)
            && c.is_same_bits(&self.intrinsic(IntrinsicId::Promise))
        {
            let p = self.new_intrinsic_promise();
            let (resolve, reject) = self.create_resolving_functions(p);
            return Ok(PromiseCapability {
                promise: p,
                resolve: resolve.into(),
                reject: reject.into(),
            });
        }
        // 2-4. The executor closure and its record { [[Resolve]], [[Reject]] }.
        let state = self.record(executor::COUNT);
        let exec = self.new_builtin_closure(capability_executor, "", 2, state);
        // 5. Let promise be ? Construct(C, « executor »).
        let p = self.construct(c, &[exec.into()], c)?;
        // 6-7. resolve and reject must be callable.
        let resolve = self.rec_get(state, executor::RESOLVE);
        let reject = self.rec_get(state, executor::REJECT);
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
    fn add_reaction(&mut self, p: Local<'s, JsObject>, f: Local<'s>, r: Local<'s>, cap: [u64; 3]) {
        debug_assert!(self.is_promise(p));
        let (rt, fields) = (self.rt(), PromiseFields::of(p.bits()));
        match fields.state() {
            // 1-9. Pending: append the reactions.
            promise::PENDING => {
                let next = fields.newest();
                let handlers = [f.bits(), r.bits()];
                let rec = Reaction::make(rt, reaction::PENDING, cap, next, handlers);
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
                self.push_job(j);
            }
        }
        // 12. Set promise.[[PromiseIsHandled]] to true.
        fields.set_handled(rt);
    }

    /// [`Cx::add_reaction`] to `t` with no handlers, for the thenable job of `promise` that runs: the
    /// capability is `promise` with the current realm. With `own` (`jobs::Job::own`) `promise` itself
    /// is the reaction in the list of a pending `t`, else a cell. GC point.
    fn wait_for(&mut self, t: Local<'s, JsObject>, promise: Local<'s, JsObject>, own: bool) {
        let (rt, fields, home) = (self.rt(), PromiseFields::of(t.bits()), self.cx.realm);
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
    /// (`jobs::Derived`); in a realm that is not the home realm (`JobState::home_realm`) the
    /// reaction is a cell with the promise and the realm record. Panics if the realm has no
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
        if !rt
            .jobs
            .is_home_realm(home, || builtins::is_first_realm(rt, home))
        {
            // The realm record stands in for both functions: a reaction job tells it from a
            // function (`realm::is_realm`) and runs `settle_derived`. It never reaches JS.
            let d = self.new_intrinsic_promise();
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

    /// THEN-DIRECT: `p.then(f, r)` (§27.2.5.4) in one step, for the leaf forms of `then` and
    /// `catch` (`leaf.rs`). `None`, and nothing done, unless each of these holds:
    ///
    /// - `p` has the cells of a promise, and it is not a rejected one with no handler yet (its
    ///   reaction would call the tracker hook);
    /// - [`Cx::promise_species_is_intrinsic`] holds by the places of the last lookup, with the
    ///   human fast paths on (the caller tests the switch);
    /// - the current realm is the home realm and made a promise before.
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
        if !cache.species_path_holds(p) || rt.jobs.home_realm() != self.cx.realm {
            return None;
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
    /// False in a realm after the first, as for [`Cx::promise_species_is_intrinsic`]. GC point
    /// (the first use of the atom `then`); runs no JS.
    fn promise_then_is_plain(&mut self, p: Local<'s, JsObject>) -> bool {
        let Some((species, _)) = builtins::promise_ids(self.rt()) else {
            return false;
        };
        if !self.promise_species_is_intrinsic(p, species) {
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

    /// Steps 1-2 of PerformPromiseAll, PerformPromiseAllSettled and PerformPromiseAny
    /// (§27.2.4.1.2, §27.2.4.2.1, §27.2.4.3.1): the list and `remainingElementsCount`, with `resolve`
    /// = `resultCapability.[[Resolve]]`. Gives (the list, its length, the record of
    /// `jobs::all_record`: slot 0 is the count, 1 now).
    ///
    /// The list is an internal Array, which holds undefined already for each value that `rec` gives
    /// if no JS changes its Array (`Cx::iterator_rest`; else it is empty). So step 4.c for an
    /// index below that length is done, and the caller cuts the rest off at the end. No JS sees the
    /// list before the count is 0, and it never is before the caller's last step. GC point; runs no
    /// JS.
    pub fn new_promise_list(
        &mut self,
        rec: &IteratorRecord<'s>,
        resolve: impl Into<Local<'s>>,
    ) -> (Local<'s, JsObject>, u32, Local<'s, JsObject>) {
        let resolve = resolve.into();
        let n = self.iterator_rest(rec);
        let rt = self.rt();
        let list = object::new_array(rt, 0);
        if n > 0 {
            // GC points: `list` and `store` live in Rust locals (CSS).
            let store = object::new_list(rt, n as usize, UNDEFINED);
            elements::transition(rt, list, elements::kind::PACKED_ELEMENTS);
            object::wr(&rt.heap, object::cell(list), object::obj::ELEMENTS, store);
            object::set_array_len(rt, list, n);
        }
        let list = Self::local(list);
        let record = self.record(all_record::COUNT);
        self.rec_set(record, all_record::REMAINING, Local::int32(1));
        self.rec_set(record, all_record::LIST, list);
        self.rec_set(record, all_record::RESOLVE, resolve);
        (list, n, record)
    }

    /// PROMISE-ALL-FAST (R35 B3; V8 `promise-all.tq`): steps 4.d and 4.l-m of PerformPromiseAll
    /// (§27.2.4.1.2) for the element `next` when they run no JS: Call(`Promise.resolve`,
    /// %Promise%, `next`), which gives `next`, `remainingElementsCount` + 1, and Invoke(`next`,
    /// "then", « onFulfilled, `on_rejected` »). True if it did them; false if the caller must run
    /// the spec steps (then nothing observable happened). The caller has tested that the
    /// constructor is %Promise% of the current realm and that its `resolve` is the builtin.
    /// `record` is that of [`Cx::new_promise_list`]; false for any other value, so a caller that
    /// makes the element function itself and gives that runs the spec steps.
    ///
    /// It adds the reaction only if `next` is a promise of the current realm's %Promise% whose
    /// `constructor`, `then` and species path are the built-in ones, as
    /// [`Cx::promise_finally_fast`] asks of its promise, with the human fast paths on.
    ///
    /// The job of the Fulfill half runs the steps of the element function itself
    /// (`Cx::element_job`); the job of the Reject half calls `on_rejected` with the reason. The
    /// element function and the promise that the built-in `then` gives are not made: no JS can see
    /// them. If a called function throws, the job makes that promise rejected, so the tracker hook
    /// hears the same "reject". GC point; runs no JS (the embedder's tracker hook aside: "handle" of
    /// a rejected `next`, with the mark `settling_derived` on for the host frame of `then`).
    pub fn promise_then_element(
        &mut self,
        next: impl Into<Local<'s>>,
        record: impl Into<Local<'s>>,
        index: i32,
        on_rejected: impl Into<Local<'s>>,
    ) -> bool {
        let Some(p) = next.into().as_object().filter(|&p| self.is_promise(p)) else {
            return false;
        };
        let record = record.into();
        let Some(fields) = AllRecord::find(record.bits()) else {
            return false;
        };
        if !self.promise_then_is_plain(p) {
            return false;
        }
        call::fast_hit!(31);
        fields.count(1.0);
        // JS never sees the reaction, so it never sees the record and the int32s.
        let cap = [
            UNDEFINED,
            crate::frame::int32_bits(index),
            crate::frame::int32_bits(reaction::ELEMENT),
        ];
        let outer = self.rt().jobs.set_settling_derived(true);
        self.add_reaction(p, record, on_rejected.into(), cap);
        self.rt().jobs.set_settling_derived(outer);
        true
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
                    self.push_job(job);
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
        self.promise_then_is_intrinsic(key) && self.finally_species_is_intrinsic(d)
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
            self.push_job(job);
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
        let s = self.intrinsic_promise_shape();
        self.new_promise_of_shape(s, state, result)
    }

    /// The shape of a new promise of the current realm's %Promise%. Panics if the realm has no
    /// %Promise.prototype%. GC point.
    #[inline]
    fn intrinsic_promise_shape(&mut self) -> u64 {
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
        let e = error::new_error_value(self.cx, p, message.map(|m| m.bits()));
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
    //                  pending promise   a reaction with g in both handler slots, no
    //                                    capability; settle enqueues its REACTION job
    //                  settled promise   an AWAIT job (g, value, reject) at once, with no
    //                                    reaction record (no one else would read it)
    //   the job      await_job: the realm of g's function (the closures' realm), then
    //                resume_await: what the closure's call did (resume g, next or throw),
    //                with the mark `resuming_await` in place of the closure's host frame
    //
    // With the human fast paths off (`Cx::set_human_fast_paths`), Await makes the closures.

    /// Await (§6.2.3.1) steps 3-7 with no closures: PerformPromiseThen(`promise`, onFulfilled,
    /// onRejected) (§27.2.5.4.1) for the closures that would resume `g`, an async function or
    /// async generator object (`interp/slow/async_fn.rs`, `async_gen.rs`). Pending: a reaction
    /// with `g` in both handler slots (`jobs::reaction`). Fulfilled or rejected: steps 10-11
    /// enqueue the job of the reaction at once, so it is an AWAIT job (`jobs::JobKind::Await`)
    /// with no record; a rejected `promise` with no handler gets "handle" first (step 11.b).
    /// Step 12 in all three cases. The job runs [`Cx::await_job`]. GC point; runs no JS (the
    /// embedder's tracker hook aside, as for the closures).
    pub(crate) fn perform_await(&mut self, promise: Local<'s, JsObject>, g: u64) {
        debug_assert!(crate::generator::await_object(g).is_some());
        debug_assert!(self.is_promise(promise));
        let g = Self::local::<super::JsValue>(g);
        let (rt, fields) = (self.rt(), PromiseFields::of(promise.bits()));
        let state = fields.state();
        if state == promise::PENDING {
            // 1-9 and 12.
            self.add_reaction(promise, g, g, [UNDEFINED; 3]);
            return;
        }
        // 10-11. The job of the reaction of `state`, with its argument.
        let v = Self::local::<JsValue>(fields.get(promise::RESULT));
        let reject = state == promise::REJECTED;
        if reject && !fields.is_handled() {
            self.track_rejection(promise, PromiseRejectionOperation::Handle);
        }
        let job = Job::new(JobKind::Await, g.bits(), v.bits(), UNDEFINED);
        self.push_job(Job { reject, ..job });
        // 12. Set promise.[[PromiseIsHandled]] to true.
        fields.set_handled(rt);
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

/// A promise resolve function (§27.2.1.3.2).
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

/// A promise reject function (§27.2.1.3.1).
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
    if !cx.rec_get(state, executor::RESOLVE).is_undefined()
        || !cx.rec_get(state, executor::REJECT).is_undefined()
    {
        return Err(cx.throw_type_error(
            "Promise executor has already been invoked with non-undefined arguments",
        ));
    }
    // c-d. Set them.
    cx.rec_set(state, executor::RESOLVE, args.get(0));
    cx.rec_set(state, executor::REJECT, args.get(1));
    Ok(Local::undefined())
}

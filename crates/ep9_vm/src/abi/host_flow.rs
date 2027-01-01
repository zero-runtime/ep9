//! Waits of host functions (H20 part 2; H40 hooks HH-18 to HH-20): a flow of steps in Rust that waits
//! for values of the program, as an async function does, with no closure for a wait.
//!
//! ```text
//!  cx.await_host(v, step, state)?            HH-18   Await(v); then, as a job: step(cx, state, value, rejected)
//!  cx.resolve_pending(promise, v)?           HH-18   `return v` of an async function: settles its promise
//!  cx.get_async_iterator(obj)?               HH-19   GetIterator(obj, async)
//!  cx.iterator_result_value(r)?              HH-19   IteratorComplete, then IteratorValue, of an awaited result
//!  cx.async_iterator_close(&it, step, state) HH-19   AsyncIteratorClose; then step(cx, state, _, rejected)
//!  cx.instance_of(v, f)?                     HH-20   v instanceof f
//!
//!   for await (x of it)     r = cx.call(next, it, &[])?;  cx.await_host(r, step_k, state)?
//!                           step_k: cx.iterator_result_value(r)? is x, or None at the end
//! ```
//!
//! | Rule | Why |
//! |---|---|
//! | A step starts from the job loop, never from inside of another step | a flow of any number of waits needs the native stack of one step |
//! | `state` is an Array that the host made ([`Cx::new_record`]) and that no program sees. What lives across a wait is an item of it | Rust keeps no JS value between two jobs (H40 rule 4); the GC finds it from the promise or from the job queue |
//! | Items 0 to 2 of a state are the promise that the flow settles, the host function that began it and the `this` of that call. A stack trace reads them; any other value there gives no line | `at async <function> (<file>)`, then the async functions that wait for the promise |
//! | A cell and a job name a step by its place in a table of the isolate (`jobs::HostSteps`) | a heap cell holds no address of code: a snapshot can write each word (H13) |
//! | A step runs in the realm that was current at the wait | as the code behind an `await` |
//! | A step may not start a checkpoint (H40 rule 1): the VM throws then, as from a host function | the job order |
//!
//! ```text
//!   the promise       what the wait costs
//!   settled, or       one job in the queue: no cell
//!   v is no promise
//!   pending           one cell of 48 bytes in its list (`jobs::HostWait`)
//!   a thenable        PromiseResolve makes a promise, and its job calls `then`
//! ```

use ep9_value::{JsResult, Throw};

use super::{Cx, IteratorRecord, JsArray, JsObject, JsValue, Local};
use crate::builtins::{self, IntrinsicId};
use crate::frame::{HOLE, UNDEFINED};
use crate::interp::slow::async_gen;
use crate::jobs::{HostWait, Job, PromiseFields, host_wait, promise, reaction};
use crate::object;
use crate::runtime::Atom;
use crate::{call, kinds, property, realm};

/// One step of a host flow ([`Cx::await_host`]): `state` is the record of the flow; `value` is the result,
/// or with `rejected` the reason. `Err` is the throw of a job: an uncaught error (H40 rule 2).
pub type HostStep = for<'s> fn(&mut Cx<'s>, Local<'s, JsArray>, Local<'s>, bool) -> JsResult<()>;

/// The items of a flow that a stack trace shows: the promise that it settles, the function that began it
/// and the `this` of that call; undefined for an item that is not there. Not a GC point.
pub(crate) fn trace_items(state: u64) -> [u64; 3] {
    [0, 1, 2].map(|i| object::array_get(state, i).unwrap_or(UNDEFINED))
}

/// The promise that a throw in the step of the job `j` rejects ([`trace_items`]), for the debugger.
pub(super) fn promise_of_job(j: &Job) -> u64 {
    let state = if j.c == UNDEFINED {
        HostWait::of_job(j.a).get(host_wait::STATE)
    } else {
        j.a
    };
    trace_items(state)[0]
}

impl<'s> Cx<'s> {
    /// HH-18. Await(`v`) (sec-await) for the host: PromiseResolve(%Promise%, `v`), which can run JS as an
    /// `await` does (the `constructor` of a promise, the `then` of a thenable) and whose throw comes back
    /// to the caller with nothing done; then one reaction, with no function. Later, as a job:
    /// `step(cx, state, value, rejected)`, once. A rejected `v` counts as handled. In a realm with no
    /// `%Promise%` (an embedder without its table) a wait that needs it is a TypeError. GC point.
    ///
    /// ```
    /// # use ep9_vm::{Cx, Isolate, IsolateConfig, JsArray, JsResult, Local};
    /// fn step<'s>(
    ///     cx: &mut Cx<'s>,
    ///     state: Local<'s, JsArray>,
    ///     value: Local<'s>,
    ///     rejected: bool,
    /// ) -> JsResult<()> {
    ///     assert!(!rejected);
    ///     let left = cx.get_index(state, 3)?.as_int32().unwrap_or(0);
    ///     if left == 0 {
    ///         return Ok(());
    ///     }
    ///     cx.set_dense_item(state, 3, Local::int32(left - 1));
    ///     cx.await_host(value, step, state)
    /// }
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let none = Local::undefined();
    ///     let state = cx.new_record(&[none, none, none, Local::int32(1000)]);
    ///     cx.await_host(Local::int32(7), step, state)?;
    ///     cx.perform_microtask_checkpoint()?;
    ///     assert_eq!(cx.get_index(state, 3)?.as_int32(), Some(0));
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    pub fn await_host(
        &mut self,
        v: impl Into<Local<'s>>,
        step: HostStep,
        state: Local<'s, JsArray>,
    ) -> JsResult<()> {
        let (v, word) = (v.into(), self.rt().jobs.steps().place(step));
        if let Some(value) = self.awaited_now(v.bits()) {
            self.push_host_step(state, value, word, false);
            return Ok(());
        }
        // 2. Let promise be ? PromiseResolve(%Promise%, value).
        if !self.has_intrinsic(IntrinsicId::Promise) {
            return Err(self.throw_type_error("ep9: a wait of the host needs %Promise%"));
        }
        let ctor = self.intrinsic(IntrinsicId::Promise);
        let p = self.promise_resolve(ctor, v)?;
        let p = p.as_object().expect("PromiseResolve gives a promise");
        // 3-7. PerformPromiseThen.
        self.await_host_promise(p, word, state);
        Ok(())
    }

    /// The value that the step of `await v` gets, if the steps of Await run no JS and make a job at once:
    /// `v` itself if it is no promise and has no `then`, or the value of a plain fulfilled promise, which
    /// counts as handled from now on (as [`Cx::await_in_place`]). Not a GC point.
    #[inline(always)]
    pub(super) fn awaited_now(&mut self, v: u64) -> Option<u64> {
        let rt = self.rt();
        if !call::human_fast_paths(rt) {
            return None;
        }
        if !kinds::is_object(v) {
            return Some(v);
        }
        if let Some(p) = PromiseFields::find(v) {
            let cache = rt.jobs.promise_cache();
            if !cache.is_plain(v) || !cache.constructor_holds() {
                return None;
            }
            return p.fulfilled_and_handled();
        }
        let is_plain = !self.is_promise(Self::local::<JsValue>(v)) && self.has_no_then(v);
        is_plain.then_some(v)
    }

    /// PerformPromiseThen(`p`) (sec-performpromisethen) for a wait of a flow. GC point; runs no JS (the
    /// embedder's tracker hook aside).
    #[inline(never)]
    fn await_host_promise(&mut self, p: Local<'s, JsObject>, word: u64, state: Local<'s, JsArray>) {
        let (rt, fields) = (self.rt(), PromiseFields::of(p.bits()));
        let is = fields.state();
        if is == promise::PENDING {
            // GC point: the entries of the list hang on `p`.
            if rt.jobs.context() != UNDEFINED {
                return self.await_host_in_context(p, word, state);
            }
            let next = fields.newest();
            let w = HostWait::make(rt, word, state.bits(), self.cx.realm, next);
            fields.set(rt, promise::REACTIONS, w.bits());
        } else {
            let v = Self::local::<JsValue>(fields.get(promise::RESULT));
            let rejected = is == promise::REJECTED;
            if rejected && !fields.is_handled() {
                self.track_rejection(p, super::PromiseRejectionOperation::Handle);
            }
            self.push_host_step(state, v.bits(), word, rejected);
        }
        fields.set_handled(rt);
    }

    /// [`Cx::await_host_promise`] of the pending `p` in a context: a reaction cell, which has a place for it
    /// (`jobs::reaction::HOST_WAIT`). GC point.
    #[cold]
    #[inline(never)]
    fn await_host_in_context(
        &mut self,
        p: Local<'s, JsObject>,
        word: u64,
        state: Local<'s, JsArray>,
    ) {
        let (a, c) = self.host_step_words(state, word);
        let cap = [a, c, crate::frame::int32_bits(reaction::HOST_WAIT)];
        let none = Self::local(UNDEFINED);
        self.add_reaction(p, none, none, cap);
    }

    /// The operands `a` and `c` of the job of a step (`jobs::JobKind::Host`): a job in the home realm needs no cell.
    /// GC point.
    #[inline(always)]
    fn host_step_words(&mut self, state: Local<'s, JsArray>, word: u64) -> (u64, u64) {
        let (rt, now) = (self.rt(), self.cx.realm);
        let is_home = rt
            .jobs
            .is_home_realm(now, || builtins::is_first_realm(rt, now));
        if is_home {
            return (state.bits(), word);
        }
        let w = HostWait::make(rt, word, state.bits(), now, HostWait::LEFT);
        (w.bits(), UNDEFINED)
    }

    /// Queues a step. GC point.
    #[inline(always)]
    fn push_host_step(&mut self, state: Local<'s, JsArray>, v: u64, word: u64, rejected: bool) {
        let (a, c) = self.host_step_words(state, word);
        self.push_new_job(Job::host(a, v, c, rejected));
    }

    /// The job of a step (`jobs::JobKind::Host`). The mark `settling_derived` stands for a host frame while
    /// the step runs (`jobs::js_on_stack`): a checkpoint in it throws, as in a host function. By itself, so
    /// the jobs of JS keep the frame of `Cx::run_job` that they had. GC point; runs JS.
    #[inline(never)]
    pub(super) fn host_step_job(&mut self, j: &Job) -> JsResult<()> {
        let rt = self.rt();
        let saved = self.cx.realm;
        let (state, word, home) = if j.c == UNDEFINED {
            let w = HostWait::of_job(j.a);
            (
                w.get(host_wait::STATE),
                w.get(host_wait::STEP),
                w.get(host_wait::REALM),
            )
        } else {
            (j.a, j.c, rt.jobs.home_realm())
        };
        if home != saved {
            realm::switch(self.cx, home);
        }
        rt.jobs.set_running(state);
        let outer = rt.jobs.set_settling_derived(true);
        let step = rt.jobs.steps().at(word);
        let r = step(self, Self::local(state), Self::local(j.b), j.reject);
        // Also after an `Err`.
        rt.jobs.set_settling_derived(outer);
        rt.jobs.set_running(UNDEFINED);
        if home != saved {
            realm::switch(self.cx, saved);
        }
        // H20 R4, as for a host function.
        debug_assert!(
            r.is_err() == (rt.pending() != 0) || rt.terminating.get(),
            "a step gives Err exactly with a pending exception"
        );
        r
    }

    /// HH-18. The steps of the resolve function (sec-promise-resolve-functions, 7 to 16) of the pending
    /// `promise` with `v`, for a promise that only the caller settles: what `return v` does in an async
    /// function. A thenable `v` takes a job. Does nothing for a promise that is settled. Call it one
    /// time: a second call (or [`Cx::reject_promise`], the other half) before the job of a thenable is a
    /// fault of the host, which a build with debug assertions finds. `Err`: a termination only. GC point;
    /// may run JS (a `then` getter).
    pub fn resolve_pending(
        &mut self,
        promise: Local<'s, JsObject>,
        v: impl Into<Local<'s>>,
    ) -> JsResult<()> {
        let v = v.into();
        if PromiseFields::of(promise.bits()).state() != promise::PENDING
            || self.fulfill_in_place(promise.bits(), v.bits())
        {
            return Ok(());
        }
        self.resolve_promise_once(promise, v)
    }

    /// HH-19. GetIterator(`obj`, async) (sec-getiterator): `obj[Symbol.asyncIterator]()`, else
    /// CreateAsyncFromSyncIterator of `obj[Symbol.iterator]()`; then its `next`. A TypeError if `obj` is not
    /// iterable (V8 names the variable of a `for await` there: a host that knows a name tests before).
    /// A step of the iterator is a call of [`IteratorRecord::next_method`] on [`IteratorRecord::iterator`]
    /// and [`Cx::await_host`] of the result. A flow keeps the two as items of its state
    /// ([`IteratorRecord::of`]). GC point; runs JS.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig, Local};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let list = cx.new_record(&[Local::int32(1)]);
    ///     let it = cx.get_async_iterator(list)?;
    ///     assert!(it.next_method().is_callable() && !it.is_done());
    ///     assert!(cx.get_async_iterator(Local::int32(1)).is_err());
    ///     # let t = cx.throw_type_error("");
    ///     # let _ = cx.catch_exception(t);
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    pub fn get_async_iterator(
        &mut self,
        obj: impl Into<Local<'s>>,
    ) -> JsResult<IteratorRecord<'s>> {
        let obj = obj.into();
        if obj.is_undefined_or_null() {
            let msg = format!(
                "Cannot read properties of {} (reading 'Symbol(Symbol.asyncIterator)')",
                self.display(obj)
            );
            return Err(self.throw_type_error(&msg));
        }
        // (the hole as `next`: the steps of GetIterator)
        let it = async_gen::create_async_from_sync_iterator(self.cx, obj.bits(), HOLE)?;
        let it = Self::local::<JsObject>(it);
        let next = self.next_method(it)?;
        Ok(IteratorRecord::of(it, next))
    }

    /// HH-19. What a step of an async iterator gave, after the wait for it: IteratorComplete and
    /// IteratorValue of `result`. `None` at the end; then `value` is not read. A TypeError if `result` is no
    /// object. After an `Err` the iterator is done: nobody closes it. GC point; may run JS (getters).
    pub fn iterator_result_value(
        &mut self,
        result: impl Into<Local<'s>>,
    ) -> JsResult<Option<Local<'s>>> {
        let result = result.into();
        let Some(o) = result.as_object() else {
            return Err(self.no_iterator_result(result));
        };
        // An object as the engine makes it: two data properties.
        if let Some((value, done)) = object::iter_result_parts(self.rt(), o.bits()) {
            return Ok((!done).then(|| Self::local(value)));
        }
        if !self.is_a_step(o)? {
            return Ok(None);
        }
        let value = self.atom(Atom::ValueKey);
        self.get(o, value).map(Some)
    }

    /// The TypeError of an iterator result that is no object.
    #[cold]
    #[inline(never)]
    fn no_iterator_result(&mut self, result: Local<'s>) -> Throw {
        let shown = crate::site_text::shown(self.cx, result.bits());
        self.throw_type_error(&format!("Iterator result {shown} is not an object"))
    }

    /// HH-19. AsyncIteratorClose(`it`) (sec-asynciteratorclose): calls `return` of the iterator, waits for
    /// its result with [`Cx::await_host`], then `step`, once. `step` gets undefined, or with `rejected`
    /// the throw of the close: of the getter or the call of `return`, a rejection of its result, or the
    /// TypeError of a result that is no object. An iterator with no `return`, and a throw with no wait:
    /// `step` runs before this returns. A flow that closes because of an error goes on with its own error
    /// and does not look at `rejected` (step 5). GC point; runs JS.
    pub fn async_iterator_close(
        &mut self,
        it: &IteratorRecord<'s>,
        step: HostStep,
        state: Local<'s, JsArray>,
    ) -> JsResult<()> {
        let closed = match self.close_method_result(it.iterator()) {
            Ok(None) => return step(self, state, Local::undefined(), false),
            Ok(Some(result)) => {
                let [p, f, this] = trace_items(state.bits()).map(Self::local::<JsValue>);
                let word = Self::local::<JsValue>(self.rt().jobs.steps().place(step));
                let close = self.new_record(&[p, f, this, state.into(), word]);
                self.await_host(result, closed_step, close)
            }
            Err(t) => Err(t),
        };
        match closed {
            Ok(()) => Ok(()),
            Err(t) => {
                let e = self.catch_exception(t)?;
                step(self, state, e, true)
            }
        }
    }

    /// GetMethod(`it`, "return") and its call: `None` with no such method.
    fn close_method_result(&mut self, it: Local<'s, JsObject>) -> JsResult<Option<Local<'s>>> {
        let key = self.atom(Atom::Return);
        let method = self.get(it, key)?;
        if method.is_undefined_or_null() {
            return Ok(None);
        }
        if !method.is_callable() {
            return Err(self.throw_not_callable(method));
        }
        self.call(method, it, &[]).map(Some)
    }

    /// HH-20. InstanceofOperator(`v`, `f`) (sec-instanceofoperator): `v instanceof f`, with its
    /// TypeErrors. GC point; runs JS (`Symbol.hasInstance`, getters, proxies).
    ///
    /// ```
    /// # use ep9_vm::{IntrinsicId, Isolate, IsolateConfig, Local};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let array = cx.intrinsic(IntrinsicId::Array);
    ///     let list = cx.new_record(&[]);
    ///     assert!(cx.instance_of(list, array)? && !cx.instance_of(Local::null(), array)?);
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    pub fn instance_of(
        &mut self,
        v: impl Into<Local<'s>>,
        f: impl Into<Local<'s>>,
    ) -> JsResult<bool> {
        // (the site of a cache is the one of an `instanceof` of bytecode: `instance_ic::site`)
        property::instance_of(self.cx, v.into().bits(), f.into().bits())
    }
}

/// The step behind the wait of [`Cx::async_iterator_close`]: its state has the state and the step of the
/// flow in the items 3 and 4.
fn closed_step<'s>(
    cx: &mut Cx<'s>,
    close: Local<'s, JsArray>,
    value: Local<'s>,
    rejected: bool,
) -> JsResult<()> {
    let item = |i| object::array_get(close.bits(), i).expect("the record of a close has 5 items");
    let (state, word) = (Cx::local::<JsArray>(item(3)), item(4));
    let step = cx.rt().jobs.steps().at(word);
    if rejected {
        return step(cx, state, value, true);
    }
    // 7. If innerResult.[[Value]] is not an Object, throw a TypeError exception.
    if !value.is_object() {
        let t = cx.no_iterator_result(value);
        let e = cx.catch_exception(t)?;
        return step(cx, state, e, true);
    }
    step(cx, state, Local::undefined(), false)
}

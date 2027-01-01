//! `Promise.all`, `allSettled`, `any` and `race` (§27.2.4.1, .2, .3, .5) with no function
//! (COMBINATOR-DIRECT; V8 `promise-all.tq` and its siblings). Child of `abi/jobs.rs`; the spec steps
//! are in `ep9_builtins` (`promise.rs`).
//!
//! ```text
//! spec steps, per element                      here
//!   Promise.resolve(x)      a promise q        x itself if it is a plain promise; no promise at all
//!                                              for a value and for an object with no `then`
//!   1-2 element functions, their record        the record of the call and the index stand for them
//!   q.then(f, r)            a promise          a reaction with the 2 targets, or its job at once
//!   the job                 calls f or r       element_job does the steps
//! per call
//!   resolve, reject         2 functions        the promise of the call: `[[AlreadyResolved]]` is its
//!                                              flag (`jobs::promise::RESOLVED`)
//! ```
//!
//! No JS sees one of the things that are not made. It starts only in the home realm, for %Promise%
//! with the built-in `resolve`. Before each element it tests what the spec steps read there
//! (`constructor`, `then` and the species of the element's promise), because the iterator may have
//! run JS. At the first element that fails the test the caller goes on with the spec steps
//! ([`PromiseCombination::Partial`]): the functions of the call are made then, and they share the flag
//! with the elements before.

use super::*;
use crate::abi::ready;
use crate::elements::kind as ek;
use crate::frame::int32_bits;
use crate::object::{arr, elems, obj};

/// The function that [`Cx::promise_combinator`] runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromiseCombinator {
    All,
    AllSettled,
    Any,
    Race,
}

/// What [`Cx::promise_combinator`] did. Stack-only, as `Local`.
#[derive(Debug)]
pub enum PromiseCombination<'s> {
    /// The whole call: this is its result.
    Done(Local<'s, JsObject>),
    /// Nothing; nothing observable happened.
    NotStarted,
    /// The steps before step e of one element. The caller does the rest.
    Partial(PromiseListState<'s>),
}

/// The state of a call of a combinator in the middle of one element: `Promise.resolve` was called for
/// it, its `then` was not. Stack-only, as `Local`.
#[derive(Debug)]
pub struct PromiseListState<'s> {
    pub iterator: IteratorRecord<'s>,
    pub capability: PromiseCapability<'s>,
    /// The function `Promise.resolve`.
    pub promise_resolve: Local<'s>,
    /// `nextPromise` of the element.
    pub next_promise: Local<'s>,
    /// The index of the element.
    pub index: u32,
    /// What [`Cx::new_promise_list`] gave; `None` for `race`.
    pub list: Option<(Local<'s, JsObject>, u32, Local<'s, JsObject>)>,
}

/// The list of a call in progress, as the values of [`Cx::new_promise_list`].
#[derive(Clone, Copy)]
struct List {
    values: u64,
    filled: u32,
    record: u64,
}

/// The element that the spec steps must do: its `nextPromise` and its index.
type Left<'s> = Option<(Local<'s>, u32)>;

impl<'s> Cx<'s> {
    /// Promise.all / allSettled / any / race (§27.2.4.1, .2, .3, .5) of `iterable` with the this value
    /// `c`, as far as it needs no function (the comment of `abi/jobs/combinators.rs`). `Err` only for a
    /// termination: a throw rejects the result. GC point; may run JS (the iterator, a `constructor` or
    /// `then` getter of an element, `then` of the list).
    pub fn promise_combinator(
        &mut self,
        c: impl Into<Local<'s>>,
        iterable: impl Into<Local<'s>>,
        kind: PromiseCombinator,
    ) -> JsResult<PromiseCombination<'s>> {
        let (c, iterable) = (c.into(), iterable.into());
        if !self.combinator_is_direct(c) {
            return Ok(PromiseCombination::NotStarted);
        }
        // 1-2. NewPromiseCapability(C): a promise. 3-4. GetPromiseResolve(C) is the built-in one.
        let p = self.next_intrinsic_promise();
        // 5-6. GetIterator(iterable, sync), with IfAbruptRejectPromise.
        let mut rec = match self.get_iterator(iterable) {
            Ok(rec) => rec,
            Err(t) => return self.combinator_throws(p, t),
        };
        // 7. PerformPromiseX.
        let list = match kind {
            PromiseCombinator::Race => None,
            _ => {
                let stores = match kind {
                    PromiseCombinator::AllSettled => all_record::RESULTS,
                    PromiseCombinator::Any => all_record::ERRORS,
                    _ => all_record::VALUES,
                };
                Some(self.promise_list(&rec, p.bits(), stores))
            }
        };
        let left = match self.combinator_elements(&mut rec, p, kind, list) {
            Ok(left) => left,
            // 8. IteratorClose, then IfAbruptRejectPromise.
            Err(t) => {
                let t = if rec.is_done() {
                    t
                } else {
                    match self.iterator_close(&rec, Err::<Local<'s>, _>(t)) {
                        Err(t) => t,
                        Ok(_) => unreachable!("a throw completion stays one"),
                    }
                };
                return self.combinator_throws(p, t);
            }
        };
        let Some((next_promise, index)) = left else {
            return Ok(PromiseCombination::Done(p));
        };
        // The function that step 3 read; JS may have replaced the property since.
        let resolve = builtins::promise_resolve_id(self.rt())
            .and_then(|id| builtins::existing_function(self.rt(), id))
            .expect("the built-in Promise.resolve");
        Ok(PromiseCombination::Partial(PromiseListState {
            iterator: rec,
            capability: self.first_capability(p),
            promise_resolve: Self::local(resolve),
            next_promise,
            index,
            list: list.map(|l| (Self::local(l.values), l.filled, Self::local(l.record))),
        }))
    }

    /// True if the call may start: the human fast paths are on, `c` is %Promise% of the current realm,
    /// which is the home realm, and Get(`c`, "resolve") gives the function of the tables with no JS
    /// run. GC point (the first use of the keys); runs no JS.
    fn combinator_is_direct(&mut self, c: Local<'s>) -> bool {
        if !self.promise_capability_is_intrinsic(c) || !self.in_home_realm() {
            return false;
        }
        let key = self.resolve_key();
        self.rt().jobs.promise_cache().resolve_holds() || self.promise_resolve_by_lookup(c, key)
    }

    /// The lookup of [`Cx::combinator_is_direct`].
    #[inline(never)]
    fn promise_resolve_by_lookup(&self, c: Local<'s>, key: Local<'s, JsKey>) -> bool {
        let rt = self.rt();
        let Some(id) = builtins::promise_resolve_id(rt) else {
            return false;
        };
        let holds = matches!(
            props::own_get_with(rt, c.bits(), key.bits(), Probe::Bits),
            Some((v, a)) if a & attr::ACCESSOR == 0
                && builtins::existing_function(rt, id) == Some(v)
        );
        if holds {
            rt.jobs.promise_cache().fill(rt);
        }
        holds
    }

    /// IfAbruptRejectPromise (§27.2.1.1.1) for the throw completion `t`, with the promise `p` of the
    /// call.
    #[cold]
    fn combinator_throws(
        &mut self,
        p: Local<'s, JsObject>,
        t: Throw,
    ) -> JsResult<PromiseCombination<'s>> {
        let e = self.catch_exception(t)?;
        self.first_settle(p, e, true)?;
        Ok(PromiseCombination::Done(p))
    }

    /// Steps 1-4 of PerformPromiseAll, AllSettled, Any and Race, for each element that runs the
    /// built-in `then`. Gives the first other element, or `None` at the end.
    fn combinator_elements(
        &mut self,
        rec: &mut IteratorRecord<'s>,
        p: Local<'s, JsObject>,
        kind: PromiseCombinator,
        list: Option<List>,
    ) -> JsResult<Left<'s>> {
        let rt = self.rt();
        let record = list.map(|l| AllRecord::of(l.record));
        // What the Fulfill half and the Reject half of an element do.
        let (stores, settles) = (list.map_or(p.bits(), |l| l.record), p.bits());
        let targets = match kind {
            PromiseCombinator::All => [stores, settles],
            PromiseCombinator::AllSettled => [stores, stores],
            PromiseCombinator::Any => [settles, stores],
            PromiseCombinator::Race => [settles, settles],
        };
        let mut index = 0u32;
        loop {
            // a. Let next be ? IteratorStepValue(iteratorRecord).
            let Some(next) = self.iterator_step_value(rec)? else {
                if let (Some(list), Some(record)) = (list, record) {
                    self.combinator_ends(p, kind, list, record, index)?;
                }
                return Ok(None);
            };
            // c. Append undefined to values (errors).
            if let Some(list) = list
                && index >= list.filled
            {
                property::define_index(self.cx, list.values, u64::from(index), UNDEFINED)?;
            }
            // More elements than an int32 counts: not in a list that fits into the heap.
            let at = int32_bits(i32::try_from(index).expect("the index of an element"));
            let v = next.bits();
            let q = PromiseFields::find(v);
            let cache = rt.jobs.promise_cache();
            if q.is_some() && cache.species_path_holds(v) && cache.then_holds() {
                // Promise.resolve gives `next` itself, a plain promise, and the places of the last
                // lookup hold ([`Cx::promise_then_is_plain`]).
                call::fast_hit!(31);
                if let Some(record) = record {
                    record.count(1);
                }
                self.add_element(Self::local(v), targets, at);
                index += 1;
                continue;
            }
            let plain = !kinds::is_object(v)
                || q.is_none() && self.has_no_then(v) && !self.is_promise(next);
            // One test for the switch of the fast paths, the promise hook and the context (`JobState::is_direct`).
            let direct = rt.jobs.is_direct();
            let holds = direct && cache.species_path_holds(p.bits()) && cache.then_holds();
            if plain && (holds || self.finally_is_plain(p)) {
                // d-n. Promise.resolve gives a new promise that is fulfilled with `next`, and its
                // built-in `then` queues the job.
                call::fast_hit!(31);
                if let Some(record) = record {
                    record.count(1);
                }
                if !direct {
                    self.push_context();
                }
                self.push_job(Job::new(JobKind::Element, targets[0], v, at));
            } else {
                // d. Let nextPromise be ? Call(promiseResolve, constructor, « next »).
                let ctor = self.intrinsic(IntrinsicId::Promise);
                let q = self.promise_resolve(ctor, next)?;
                let plain = q.as_object().filter(|&q| self.is_promise(q));
                let Some(q) = plain.filter(|&q| self.promise_then_is_plain(q)) else {
                    return Ok(Some((q, index)));
                };
                // e-n.
                call::fast_hit!(31);
                if let Some(record) = record {
                    record.count(1);
                }
                self.add_element(q, targets, at);
            }
            index += 1;
            debug_assert!(core::ptr::eq(rt, self.rt()));
        }
    }

    /// PerformPromiseThen of the plain promise `q` for the element `index` (an int32): a reaction with
    /// the 2 `targets` of its halves (`jobs::reaction`). The mark stands for the host frame of `then`:
    /// a rejected `q` with no handler calls the tracker hook. GC point.
    fn add_element(&mut self, q: Local<'s, JsObject>, targets: [u64; 2], index: u64) {
        // JS never sees the reaction, so it never sees the targets and the int32s.
        let cap = [UNDEFINED, index, int32_bits(reaction::ELEMENT)];
        let [f, r] = targets.map(Self::local);
        let outer = self.rt().jobs.set_settling_derived(true);
        self.add_reaction(q, f, r, cap);
        self.rt().jobs.set_settling_derived(outer);
    }

    /// Step 4.b of PerformPromiseAll and its siblings: the iterator gave `n` elements.
    fn combinator_ends(
        &mut self,
        p: Local<'s, JsObject>,
        kind: PromiseCombinator,
        list: List,
        record: AllRecord,
        n: u32,
    ) -> JsResult<()> {
        // The iterator gave fewer values: user code cut its array meanwhile.
        if n < list.filled {
            object::array_set_length(self.rt(), list.values, n);
        }
        // i-ii. remaining - 1; if 0, settle with the list.
        if !record.count(-1) {
            return Ok(());
        }
        let list = Self::local::<JsObject>(list.values);
        if kind == PromiseCombinator::Any {
            let e = self.new_aggregate_error(list)?;
            return Err(self.throw(e));
        }
        self.first_settle(p, list.into(), false)
    }

    /// The call of the first resolve function of `p` with `v`, or of its first reject function with
    /// `reject`, which nobody made. The mark `settling_derived` stands for its host frame. GC point;
    /// may run JS (a `then` getter of `v`).
    fn first_settle(&mut self, p: Local<'s, JsObject>, v: Local<'s>, reject: bool) -> JsResult<()> {
        let outer = self.rt().jobs.set_settling_derived(true);
        let r = if reject {
            self.reject_first(p, v);
            Ok(())
        } else {
            self.resolve_first(p, v)
        };
        // Also after an `Err` (a termination in a `then` getter of `v`).
        self.rt().jobs.set_settling_derived(outer);
        r
    }

    // ---- the list of a call --------------------------------------------------------------------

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
        let l = self.promise_list(rec, resolve.into().bits(), all_record::VALUES);
        (Self::local(l.values), l.filled, Self::local(l.record))
    }

    /// [`Cx::new_promise_list`] for what the elements store (`all_record::KIND`).
    fn promise_list(&mut self, rec: &IteratorRecord<'s>, resolve: u64, stores: i32) -> List {
        let filled = self.iterator_rest(rec);
        let rt = self.rt();
        // GC points: the new cells live in Rust locals (CSS).
        let values = if filled > 0 {
            let store = object::new_list(rt, filled as usize, UNDEFINED);
            let s = ready::of(rt).array_shape(rt, ek::PACKED_ELEMENTS);
            let a = object::alloc_from_shape(rt, kinds::ARRAY, s);
            // E2: `a` is the newest cell. The length of a store is an int32.
            object::init(a, arr::LENGTH, int32_bits(filled as i32));
            object::init(a, obj::ELEMENTS, store);
            a.to_value().to_bits()
        } else {
            object::new_array(rt, 0)
        };
        // The order of the constants of `all_record`.
        let fields: [u64; all_record::COUNT] = [int32_bits(1), values, resolve, int32_bits(stores)];
        let s = jobs::record_shape(rt);
        let class = ObjectClass::PromiseReaction.id();
        let record = object::new_slot_object_from(rt, s, class, fields);
        List {
            values,
            filled,
            record,
        }
    }

    /// A new AggregateError of the current realm whose `errors` is the array `list` (PerformPromiseAny
    /// step 4.b.ii, Promise.any Reject Element Functions step 10). GC point; runs no JS.
    pub fn new_aggregate_error(
        &mut self,
        list: impl Into<Local<'s, JsObject>>,
    ) -> JsResult<Local<'s>> {
        let list = list.into();
        let proto = self.intrinsic(IntrinsicId::AggregateErrorPrototype);
        // The spec leaves the message out ("a newly created AggregateError"); node's text, so the
        // CLI prints what node prints.
        let message = self.new_string("All promises were rejected")?;
        let error = self.new_error_object(proto, Some(message));
        let desc = crate::PropertyDescriptor::data(list.value(), true, false, true);
        self.define_property_or_throw(error, "errors", desc)?;
        Ok(error.value())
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
        let record = record.into().bits();
        let Some(fields) = AllRecord::find(record) else {
            return false;
        };
        if !self.promise_then_is_plain(p) {
            return false;
        }
        call::fast_hit!(31);
        fields.count(1);
        let targets = [record, on_rejected.into().bits()];
        self.add_element(p, targets, int32_bits(index));
        true
    }

    // ---- the jobs ------------------------------------------------------------------------------

    /// The job of an element (`jobs::JobKind::Element`): the steps of the function that its target
    /// stands for, with no function and no call. `[[AlreadyCalled]]` (steps 3-4 of an element function)
    /// needs no test: a reaction runs once. The mark and the realm of the function's host frame
    /// (`Cx::in_finally_frame`) stand around each step that needs them. GC point; may run JS (a `then`
    /// getter of what settles the call).
    ///
    /// It takes the operands of the job, not `&Job`: with a reference the job loop writes each job of
    /// each kind to the stack and reads its kind back, a wait of the store (measured: 1/4 of the loop).
    pub(super) fn element_job(
        &mut self,
        target: u64,
        v: Local<'s>,
        index: u64,
        reject: bool,
    ) -> JsResult<()> {
        if let Some(record) = AllRecord::find(target) {
            return self.element_stores(record, index, v, reject);
        }
        self.element_settles(target, v, reject)
    }

    /// Promise.all Resolve Element Functions (§27.2.4.1.3), Promise.allSettled Resolve and Reject
    /// Element Functions (§27.2.4.2.2, §27.2.4.2.3) and Promise.any Reject Element Functions
    /// (§27.2.4.3.2), after their `[[AlreadyCalled]]`.
    fn element_stores(
        &mut self,
        record: AllRecord,
        index: u64,
        v: Local<'s>,
        reject: bool,
    ) -> JsResult<()> {
        let index = Self::local::<JsValue>(index);
        let index = index.as_int32().expect("the index of the element") as u32;
        let kind = record.get(all_record::KIND);
        let list = record.get(all_record::LIST);
        let v = if kind == int32_bits(all_record::RESULTS) {
            // An object of the function's realm.
            let home = self.realm_of_call(record);
            let mut result = UNDEFINED;
            self.in_realm(home, |cx| {
                result = cx.settled_result(!reject, v)?.bits();
                Ok(())
            })?;
            result
        } else {
            v.bits()
        };
        // Set F.[[Values]][F.[[Index]]] to value. Runs no JS and makes nothing of a realm.
        if elements::kind_of(list) == ek::PACKED_ELEMENTS && index < object::array_len_dense(list) {
            let store = object::rd(object::cell(list), obj::ELEMENTS);
            let (at, heap) = (elems::DATA + 8 * index as usize, &self.rt().heap);
            object::wr(heap, object::cell(store), at, v);
        } else {
            property::define_index(self.cx, list, u64::from(index), v)?;
        }
        if !record.count(-1) {
            return Ok(());
        }
        // The last element: ? Call(resultCapability.[[Resolve]], undefined, « values »), or for `any`
        // ? Call(resultCapability.[[Reject]], undefined, « error »).
        let target = record.get(all_record::RESOLVE);
        if kind != int32_bits(all_record::ERRORS) {
            return self.element_settles(target, Self::local(list), false);
        }
        let home = self.realm_of_call(record);
        let mut e = UNDEFINED;
        self.in_realm(home, |cx| {
            e = cx
                .new_aggregate_error(Self::local::<JsObject>(list))?
                .bits();
            Ok(())
        })?;
        self.element_settles(target, Self::local(e), true)
    }

    /// The realm of the functions that the elements of the call `record` stand for.
    fn realm_of_call(&self, record: AllRecord) -> u64 {
        let target = record.get(all_record::RESOLVE);
        if kinds::is_function(target) {
            realm::get_function_realm(self.rt(), target)
        } else {
            self.rt().jobs.home_realm()
        }
    }

    /// Runs `steps` in the realm `home`.
    fn in_realm(
        &mut self,
        home: u64,
        steps: impl FnOnce(&mut Self) -> JsResult<()>,
    ) -> JsResult<()> {
        let saved = self.cx.realm;
        if home == saved {
            return steps(self);
        }
        realm::switch(self.cx, home);
        let r = steps(self);
        realm::switch(self.cx, saved);
        r
    }

    /// Settles the call with `v`: `target` is its promise, whose first resolving functions nobody made
    /// or which share its flag, or a resolving function that `ep9_builtins` made.
    fn element_settles(&mut self, target: u64, v: Local<'s>, reject: bool) -> JsResult<()> {
        if let Some(fields) = PromiseFields::find(target) {
            if !fields.is_unresolved() {
                return Ok(());
            }
            let p = Self::local::<JsObject>(target);
            let home = self.rt().jobs.home_realm();
            return self.in_realm(home, |cx| cx.first_settle(p, v, reject));
        }
        let f = Self::local::<JsValue>(target);
        let home = realm::get_function_realm(self.rt(), target);
        // The Reject half is the job of the function itself: no host frame around the call.
        let call = |cx: &mut Self| match cx.call(f, Local::undefined(), &[v]) {
            Ok(_) => Ok(()),
            Err(t) => cx.catch_exception(t).map(|e| cx.reject_unseen(e)),
        };
        if reject {
            self.in_realm(home, call)
        } else {
            self.in_finally_frame(home, call)
        }
    }
}

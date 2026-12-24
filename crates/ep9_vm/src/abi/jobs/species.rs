//! The lookups that the promise functions share for a promise whose class is not known: Invoke of
//! `then`, GetPromiseResolve and SpeciesConstructor, with their keys kept (no text is hashed), and the
//! records of their closures. Child of `abi/jobs.rs`.

use super::*;
use crate::abi::callback::call_in_place;
use crate::object::{elems, slot_obj};

impl<'s> Cx<'s> {
    /// Invoke(`v`, "then", `args`) (§7.3.20). If that is the call of the built-in `then` with a
    /// promise, with the human fast paths on, its steps run with no call; the mark
    /// `settling_derived` stands for its host frame. GC point; may run JS.
    pub fn promise_invoke_then<const N: usize>(
        &mut self,
        v: impl Into<Local<'s>>,
        args: [Local<'s>; N],
    ) -> JsResult<Local<'s>> {
        let v = v.into();
        let key = self.then_key();
        let stored = v.as_object().and_then(|o| self.stored_then(o.bits()));
        let then = match stored {
            Some(then) => Self::local(then),
            None => self.get_v(v, key)?,
        };
        let rt = self.rt();
        if call::human_fast_paths(rt)
            && rt.jobs.promise_cache().is_builtin_then(then.bits())
            && let Some(p) = v.as_object().filter(|&p| self.is_promise(p))
        {
            let [f, r] = [0, 1].map(|i| args.get(i).copied().unwrap_or(Local::undefined()));
            let outer = rt.jobs.set_settling_derived(true);
            let plain = builtins::promise_ids(rt)
                .is_some_and(|(species, _)| self.promise_species_is_intrinsic(p, species));
            let q = if plain {
                Ok(self.perform_promise_then_derived(p, f, r).into())
            } else {
                self.promise_then_steps(p, f, r)
            };
            // Also after an `Err` (a throw of a getter, or a termination).
            self.rt().jobs.set_settling_derived(outer);
            return q;
        }
        let args = args.map(|a| a.bits());
        call_in_place(self.cx, then.bits(), v.bits(), args).map(Self::local)
    }

    /// Steps 3-5 of Promise.prototype.then (§27.2.5.4) for the promise `p`. With the human fast paths
    /// on, a promise of the current realm's %Promise% gets no capability
    /// ([`Cx::perform_promise_then_derived`]). GC point; may run JS (the getters of `constructor` and
    /// `@@species`, the constructor that they give).
    pub fn promise_then_steps(
        &mut self,
        p: Local<'s, JsObject>,
        on_fulfilled: impl Into<Local<'s>>,
        on_rejected: impl Into<Local<'s>>,
    ) -> JsResult<Local<'s>> {
        let (f, r) = (on_fulfilled.into(), on_rejected.into());
        // 3. Let C be ? SpeciesConstructor(promise, %Promise%).
        let c = self.promise_species_constructor(p)?;
        if self.promise_capability_is_intrinsic(c) {
            return Ok(self.perform_promise_then_derived(p, f, r).into());
        }
        // 4. Let resultCapability be ? NewPromiseCapability(C).
        let cap = self.new_promise_capability(c)?;
        // 5. Return PerformPromiseThen(promise, onFulfilled, onRejected, resultCapability).
        Ok(self.perform_promise_then(p, f, r, Some(cap)))
    }

    /// Get(`o`, "then") if the property storage has the answer and no JS runs, with the human fast
    /// paths on. `None` says nothing: the caller runs the Get. GC point (the first use of the key).
    #[inline]
    pub(super) fn stored_then(&mut self, o: u64) -> Option<u64> {
        let key = self.then_key();
        let rt = self.rt();
        match property::stored_get(rt, o, key.bits()) {
            Some((v, a)) if a & attr::ACCESSOR == 0 && call::human_fast_paths(rt) => Some(v),
            _ => None,
        }
    }

    /// SpeciesConstructor(`p`, %Promise%) (§7.3.22). GC point; may run JS (the getters of
    /// `constructor` and `@@species`).
    pub fn promise_species_constructor(
        &mut self,
        p: impl Into<Local<'s, JsObject>>,
    ) -> JsResult<Local<'s>> {
        // 1. Let C be ? Get(O, "constructor").
        let key = self.atom(Atom::Constructor);
        let c = self.get(p, key)?;
        // 2. If C is undefined, return defaultConstructor.
        if c.is_undefined() {
            return Ok(self.intrinsic(IntrinsicId::Promise).value());
        }
        // 3. If C is not an Object, throw a TypeError exception.
        let Some(c) = c.as_object() else {
            return Err(self.throw_type_error("The .constructor property is not an object"));
        };
        // 4. Let S be ? Get(C, %Symbol.species%). The built-in getter gives C.
        let rt = self.rt();
        let key = symbol::well_known(rt, symbol::WellKnownSymbol::Species);
        let built_in = call::human_fast_paths(rt)
            && matches!(
                property::stored_get(rt, c.bits(), key),
                Some((pair, a)) if a & attr::ACCESSOR != 0
                    && rt.jobs.promise_cache().is_species_pair(pair)
            );
        let s = if built_in {
            c.value()
        } else {
            Self::local(property::get(self.cx, c.bits(), key)?)
        };
        // 5. If S is either undefined or null, return defaultConstructor.
        if s.is_undefined_or_null() {
            return Ok(self.intrinsic(IntrinsicId::Promise).value());
        }
        // 6. If IsConstructor(S) is true, return S.
        if self.is_constructor(s) {
            return Ok(s);
        }
        // 7. Throw a TypeError exception.
        Err(self.throw_type_error("object.constructor[Symbol.species] is not a constructor"))
    }

    /// GetPromiseResolve(`c`) (§27.2.4.1.1). GC point; may run JS (a getter).
    pub fn promise_get_resolve(&mut self, c: impl Into<Local<'s>>) -> JsResult<Local<'s>> {
        // 1. Let promiseResolve be ? Get(promiseConstructor, "resolve").
        let key = self.resolve_key();
        let r = self.get_v(c, key)?;
        // 2. If IsCallable(promiseResolve) is false, throw a TypeError exception.
        if !r.is_callable() {
            return Err(self.throw_type_error("Promise resolve is not a function"));
        }
        Ok(r)
    }

    /// A new internal record with `values`: a slot object of class PromiseReaction with a null
    /// prototype, as [`Cx::new_object_with_slots`] makes it. GC point.
    pub fn new_promise_record<const N: usize>(
        &mut self,
        values: [Local<'s>; N],
    ) -> Local<'s, JsObject> {
        let rt = self.rt();
        let s = jobs::record_shape(rt);
        let class = ObjectClass::PromiseReaction.id();
        let values = values.map(|v| v.bits());
        Self::local(object::new_slot_object_from(rt, s, class, values))
    }

    /// The values of the record `o` of [`Cx::new_promise_record`]. Panics for any other object. Not a
    /// GC point.
    pub fn promise_record<const N: usize>(&self, o: Local<'s, JsObject>) -> [Local<'s>; N] {
        let slots = record_slots(o.bits(), N);
        core::array::from_fn(|i| Self::local(object::rd(slots, elems::DATA + 8 * i)))
    }

    /// Stores all values of the record `o`, as [`Cx::promise_record`] reads them. Not a GC point.
    pub(super) fn set_promise_record<const N: usize>(
        &mut self,
        o: Local<'s, JsObject>,
        values: [Local<'s>; N],
    ) {
        let slots = record_slots(o.bits(), N);
        for (i, v) in values.into_iter().enumerate() {
            object::wr(&self.rt().heap, slots, elems::DATA + 8 * i, v.bits());
        }
    }
}

/// The slots of the record `o`, which has `n` of them. Panics for any other object.
#[inline]
fn record_slots(o: u64, n: usize) -> ep9_heap::CellPtr {
    let class = Some(ObjectClass::PromiseReaction.id());
    assert!(object::slot_class(o) == class, "a promise record");
    let slots = object::rd(object::cell(o), slot_obj::SLOTS);
    assert!(
        object::list_len(slots) == n,
        "the length of a promise record"
    );
    object::cell(slots)
}

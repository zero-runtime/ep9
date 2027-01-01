//! The promise hook of an embedder (H20 part 2): a function that hears of each promise of the isolate when it
//! is made, when it is settled, and around the job of each of its reactions (V8 `Context::SetPromiseHooks`).
//! Node's `async_hooks.createHook` gives each promise an id with it.
//!
//! ```text
//!   no hook (the usual world)   nothing is tested but in places that are slow already, and in
//!                               `Cx::fulfill_in_place`
//!   a hook                      attention::HOOK is set, and:
//!     a new promise             the shape of a new promise is not cached (`PromiseCache::first_shape`), so each
//!                               one takes the way of the first promise of a realm: `first_intrinsic_promise`
//!     then, await, finally,     the forms that leave a promise out, because no JS sees it, are off
//!     all, race, a thenable     (`JobState::is_direct`, `JobState::is_hooked`): the hook sees it
//!     await v                   as in V8: a promise around a `v` that is none (its parent is that of the async
//!                               function), and one more whose parent is the awaited one. The job is its job
//!     the job loop              `Cx::run_jobs_watched`
//! ```

use super::{Cx, JsObject, JsResult, JsValue, Local, PromiseCapability};
use crate::builtins::IntrinsicId;
use crate::frame::UNDEFINED;
use crate::jobs::{Job, JobKind, PromiseFields, Reaction, promise, reaction};
use crate::runtime::Atom;

/// What a [`PromiseHook`] hears.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromiseEvent {
    /// The promise was made. The last argument of the hook is its parent, or undefined: the promise whose
    /// `then` made it, or the promise of the async function that waits for it.
    Init,
    /// The job of a reaction starts, whose result settles the promise.
    Before,
    /// That job ended. (Alone, if the hook was set in the job.)
    After,
    /// The promise is about to be fulfilled or rejected. (Resolved with a promise that is pending: only when that
    /// one is settled.)
    Resolve,
}

/// A hook of [`Cx::set_promise_hook`]: it gets the event, the promise and the parent of [`PromiseEvent::Init`]. It
/// may run JS and must not run a microtask checkpoint. It cannot throw: it handles the errors of its JS itself. A
/// termination in it stops the isolate at the next poll, before the next job at the latest.
pub type PromiseHook = for<'s> fn(&mut Cx<'s>, PromiseEvent, Local<'s, JsObject>, Local<'s>);

impl<'s> Cx<'s> {
    /// Sets the promise hook of the isolate, or takes it away. Promises, `await` and their jobs are slower while there
    /// is one. Not a GC point.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig, Local, PromiseEvent};
    /// # use std::cell::Cell;
    /// thread_local!(static MADE: Cell<u32> = const { Cell::new(0) });
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     cx.set_promise_hook(Some(|_, event, _, _| {
    ///         MADE.set(MADE.get() + u32::from(event == PromiseEvent::Init));
    ///     }));
    ///     cx.new_promise(Local::null());
    ///     cx.set_promise_hook(None);
    ///     cx.new_promise(Local::null());
    ///     assert_eq!(MADE.get(), 1);
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    pub fn set_promise_hook(&mut self, hook: Option<PromiseHook>) {
        let rt = self.rt();
        rt.jobs.set_promise_hook(rt, hook);
    }

    /// Calls the hook, if there is one. A termination in it goes on at the next poll, which is the next call or loop:
    /// a promise is made and settled where nothing can be thrown. GC point; may run JS.
    #[cold]
    #[inline(never)]
    pub(super) fn promise_event(
        &mut self,
        event: PromiseEvent,
        p: Local<'s, JsObject>,
        parent: Local<'s>,
    ) {
        let rt = self.rt();
        if rt.terminating.get() {
            return;
        }
        if let Some(hook) = rt.jobs.promise_hook() {
            if event == PromiseEvent::Resolve {
                rt.jobs.hears_of(p.bits());
            }
            hook(self, event, p, parent);
            debug_assert!(
                rt.pending() == 0 || rt.terminating.get(),
                "a hook that threw"
            );
            if rt.terminating.get() {
                rt.take_pending();
                self.cx.budget = 1;
            }
        }
    }

    /// The throw of a termination in a hook, where a caller can take it.
    pub(super) fn stopped_by_hook(&mut self) -> JsResult<()> {
        match self.rt().terminating.get() {
            true => self.poll_interrupt_now(),
            false => Ok(()),
        }
    }

    /// `Cx::new_intrinsic_promise_in` while the shape of a new promise is not known: the first promise of a realm,
    /// and each one while there is a hook. GC point; may run JS (the hook).
    #[cold]
    #[inline(never)]
    pub(super) fn first_intrinsic_promise(
        &mut self,
        state: i32,
        result: Local<'s>,
        parent: Local<'s>,
    ) -> Local<'s, JsObject> {
        let s = self.intrinsic_promise_shape();
        if !self.rt().jobs.is_hooked() {
            return self.new_promise_of_shape(s, state, result);
        }
        let p = self.new_promise_of_shape(s, promise::PENDING, Local::undefined());
        self.promise_event(PromiseEvent::Init, p, parent);
        if state != promise::PENDING {
            debug_assert!(state == promise::FULFILLED);
            self.fulfill_promise(p, result);
        }
        p
    }

    /// PromiseResolve(%Promise%, `v`) of an `await` while there is a hook: a new promise around `v` has the parent
    /// `outer`, the promise of the function that waits (V8 `builtins-async-gen.cc`, `Await`). GC point; may run JS.
    fn promise_to_await(
        &mut self,
        v: Local<'s>,
        outer: Local<'s>,
    ) -> JsResult<Local<'s, JsObject>> {
        if let Some(p) = v.as_object().filter(|&p| self.is_promise(p)) {
            let key = self.atom(Atom::Constructor);
            let c = self.get(p, key)?;
            if c.is_same_bits(&self.intrinsic(IntrinsicId::Promise).value()) {
                return Ok(p);
            }
        }
        let p = self.first_intrinsic_promise(promise::PENDING, Local::undefined(), outer);
        self.resolve_promise_once(p, v)?;
        Ok(p)
    }

    /// PromiseResolve(`c`, `v`) of the `return(v)` of an async generator, whose request has the promise `outer`: `c` is
    /// %Promise%. With a hook `outer` is the parent of a new promise ([`Cx::promise_to_await`]). GC point; may run JS.
    pub(crate) fn promise_to_return(&mut self, c: u64, v: u64, outer: u64) -> JsResult<Local<'s>> {
        if self.rt().jobs.is_hooked() {
            return self
                .promise_to_await(Self::local(v), Self::local(outer))
                .map(|p| p.value());
        }
        self.promise_resolve(Self::local::<JsObject>(c), Self::local::<JsValue>(v))
    }

    /// Await (§6.2.3.1) steps 2-7 for `g`, an async function or async generator object whose own promise is `outer`,
    /// with the promises that V8 makes while it has a hook. False, and nothing done, with no hook. GC point; may run
    /// JS.
    pub(crate) fn await_hooked(&mut self, g: u64, v: u64, outer: u64) -> JsResult<bool> {
        if !self.rt().jobs.is_hooked() {
            return Ok(false);
        }
        let g = Self::local::<JsValue>(g);
        let p = self.promise_to_await(Self::local(v), Self::local(outer))?;
        let after = self.first_intrinsic_promise(promise::PENDING, Local::undefined(), p.value());
        self.stopped_by_hook()?;
        self.add_reaction(p, g, g, [after.bits(), UNDEFINED, UNDEFINED]);
        Ok(true)
    }

    /// The capability of the reaction of an `await` of `p`: with a hook a promise more, as [`Cx::await_hooked`], else
    /// none. GC point; may run JS (the hook).
    pub(crate) fn await_capability(
        &mut self,
        p: Local<'s, JsObject>,
    ) -> Option<PromiseCapability<'s>> {
        if !self.rt().jobs.is_hooked() {
            return None;
        }
        let after = self.first_intrinsic_promise(promise::PENDING, Local::undefined(), p.value());
        Some(self.first_capability(after))
    }

    /// The promise whose reaction `job` is, for the hook.
    pub(super) fn promise_of_job(job: &Job) -> Option<Local<'s, JsObject>> {
        let p = match job.kind {
            JobKind::Reaction
            | JobKind::Settle
            | JobKind::Thenable
            | JobKind::SyncStep
            | JobKind::Finally => job.a,
            JobKind::Cell => Reaction::of_job(job.a).get(reaction::PROMISE),
            JobKind::Await => job.c,
            JobKind::Element | JobKind::Callback | JobKind::Host | JobKind::Context => return None,
        };
        let is_promise = PromiseFields::find(p).is_some();
        is_promise.then(|| Self::local(p))
    }

    /// The end of a job of `Cx::run_jobs` that set the hook: the event of its end, which has no start. The short way that
    /// fulfills the promise of a job (`Cx::fulfill_own`) knows no hook, so that event comes here too.
    #[cold]
    #[inline(never)]
    pub(super) fn end_of_hooking_job(&mut self) {
        let rt = self.rt();
        let (p, heard) = rt.jobs.take_hooking_promise();
        if let Some(fields) = PromiseFields::find(p) {
            if !heard && fields.known_state() != Some(promise::PENDING) {
                self.promise_event(PromiseEvent::Resolve, Self::local(p), Local::undefined());
            }
            self.promise_event(PromiseEvent::After, Self::local(p), Local::undefined());
        }
    }
}

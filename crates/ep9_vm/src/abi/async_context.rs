//! The async context of the isolate (H20 part 2; `jobs.rs`, ASYNC-CONTEXT): one value that goes with each
//! callback of a promise from the place that makes it to its job, as V8's
//! `Isolate::GetContinuationPreservedEmbedderData`. Node's `AsyncLocalStorage` keeps its stores there.
//!
//! ```text
//!   let before = cx.swap_async_context(mine);     a host function that runs a callback of its own source
//!   let r = cx.call(f, ..);                       (a timer, an event): with the context that it kept
//!   cx.swap_async_context(before);                also after a throw
//!   p.then(g), await p, queueMicrotask(g)         take the context of now with them; the job loop does the rest
//! ```

use super::{Cx, Local};

impl<'s> Cx<'s> {
    /// The context of the code that runs now: an object, or undefined for none. Not a GC point.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig, Local};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     assert!(cx.async_context().is_undefined());
    ///     let mine = cx.new_object();
    ///     let before = cx.swap_async_context(mine);
    ///     assert!(cx.async_context().is_same_bits(&mine));
    ///     assert!(cx.swap_async_context(before).is_same_bits(&mine));
    ///     assert!(cx.async_context().is_undefined());
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    #[inline(always)]
    pub fn async_context(&self) -> Local<'s> {
        Self::local(self.rt().jobs.context())
    }

    /// Makes `v` the context, an object or undefined, and gives the one before. The caller puts that one back
    /// when its callback ended, also after a throw. Panics for another value. Not a GC point.
    #[inline]
    pub fn swap_async_context(&mut self, v: impl Into<Local<'s>>) -> Local<'s> {
        let v = v.into();
        assert!(
            v.is_undefined() || v.is_object(),
            "an async context is an object or undefined"
        );
        let rt = self.rt();
        Self::local(rt.jobs.set_context(rt, v.bits()))
    }
}

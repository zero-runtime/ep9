//! The rejected promises with no handler, for a host whose programs listen to them (node's
//! `unhandledRejection`). `Isolate::take_unhandled_rejections` gives a host the texts only.

use super::{Cx, JsArray, Local};
use crate::abi::JsResult;

impl<'s> Cx<'s> {
    /// The rejected promises that still have no handler, in rejection order, with their reasons:
    /// `[promise, reason, promise, reason, ...]`. After this call the isolate has none of them.
    ///
    /// ```
    /// use ep9_vm::{Isolate, IsolateConfig, Local};
    ///
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx_checkpoint(|cx| {
    ///     let p = cx.new_promise(Local::null());
    ///     cx.reject_promise(p, Local::int32(5));
    ///     Ok(())
    /// })
    /// .unwrap();
    /// assert!(iso.has_unhandled_rejections());
    /// iso.with_cx(|cx| {
    ///     let list = cx.take_rejected_promises()?;
    ///     let (promise, reason) = (cx.get_index(list, 0)?, cx.get_index(list, 1)?);
    ///     assert!(!cx.promise_is_handled(promise)?);
    ///     assert_eq!(reason.as_number(), Some(5.0));
    ///     Ok(())
    /// })
    /// .unwrap();
    /// assert!(!iso.has_unhandled_rejections());
    /// ```
    pub fn take_rejected_promises(&mut self) -> JsResult<Local<'s, JsArray>> {
        let found = self.scratch_list();
        self.take_unhandled(|promise, reason, _| {
            found.push(promise);
            found.push(reason);
        });
        let out = self.new_array();
        for i in 0..found.len() {
            self.create_data_property_index_or_throw(out, i as u64, found.get(i))?;
        }
        Ok(out)
    }

    /// [`Cx::take_rejected_promises`] with the async context that each promise was rejected in
    /// ([`Cx::async_context`]): `[promise, reason, context, ...]`.
    pub fn take_rejected_with_contexts(&mut self) -> JsResult<Local<'s, JsArray>> {
        let found = self.scratch_list();
        self.take_unhandled(|promise, reason, context| {
            found.push(promise);
            found.push(reason);
            found.push(context);
        });
        let out = self.new_array();
        for i in 0..found.len() {
            self.create_data_property_index_or_throw(out, i as u64, found.get(i))?;
        }
        Ok(out)
    }

    /// The reason of the first promise that [`Cx::take_rejected_promises`] would give. The list stays.
    pub fn first_rejected_reason(&mut self) -> Option<Local<'s>> {
        self.first_unhandled()
    }
}

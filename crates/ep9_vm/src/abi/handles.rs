//! HANDLE-STACK (H20 part 2; H40 HH-21): the values of a host whose guests hold only addresses
//! (Node-API). `handle_stack.rs` has the form.
//!
//! ```text
//! Cx::handle_push    a value to a slot, by index          Cx::handle_base  the address of slot 0
//! Cx::handle_get     a slot to its value, tested          Cx::handle_top, handle_cut   a scope
//! ```

pub use crate::handle_stack::HANDLE_STACK_SLOTS;

use super::{Cx, Local};

impl<'s> Cx<'s> {
    /// The number of slots in use. The first use of the handle stack fills slots 0 to 3 with
    /// `undefined`, `null`, `true` and `false`; they stay. 0: the system gave no memory for it.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig, Local};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let top = cx.handle_top();
    ///     assert_eq!(top, 4);
    ///     let i = cx.handle_push(Local::int32(5)).unwrap();
    ///     assert_eq!(cx.handle_get(i).and_then(|v| v.as_int32()), Some(5));
    ///     cx.handle_cut(top);
    ///     assert!(cx.handle_get(i).is_none() && cx.handle_get(0).unwrap().is_undefined());
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    #[inline]
    pub fn handle_top(&mut self) -> u32 {
        let rt = self.rt();
        rt.handles.top(&rt.heap)
    }

    /// The address of slot 0; slot `i` is `8 * i` bytes above it. It stays the same while the isolate
    /// lives. 0: the system gave no memory.
    pub fn handle_base(&mut self) -> usize {
        let rt = self.rt();
        rt.handles.base(&rt.heap)
    }

    /// Puts `v` in the next slot: its index. `None`: no slot is left ([`HANDLE_STACK_SLOTS`]), or no
    /// memory. Not a GC point.
    #[inline(always)]
    pub fn handle_push(&mut self, v: impl Into<Local<'s>>) -> Option<u32> {
        let rt = self.rt();
        rt.handles.push(&rt.heap, v.into().bits())
    }

    /// The value in slot `i`; `None`: the slot is not in use.
    #[inline(always)]
    pub fn handle_get(&self, i: u32) -> Option<Local<'s>> {
        self.rt().handles.get(i).map(Self::local)
    }

    /// Gives slot `i` the value `v`: false, and nothing changed, if it is not in use or one of the 4
    /// that stay.
    pub fn handle_set(&mut self, i: u32, v: impl Into<Local<'s>>) -> bool {
        self.rt().handles.set(i, v.into().bits())
    }

    /// Ends the use of each slot from `top` on. Nothing happens if fewer are in use, or for a `top`
    /// below 4.
    #[inline(always)]
    pub fn handle_cut(&mut self, top: u32) {
        self.rt().handles.cut(top);
    }
}

//! HANDLE-STACK (H20 part 2; H40 HH-21): the values of a host whose guests hold only addresses
//! (Node-API). `handle_stack.rs` has the form.
//!
//! ```text
//! Cx::handle_push    a value to a slot, by index          Cx::handle_base  the address of slot 0
//! Cx::handle_get     a slot to its value, tested          Cx::handle_top, handle_cut   a scope
//! ```

pub use crate::handle_stack::HANDLE_STACK_SLOTS;

use super::{Args, Cx, Local};
use crate::handle_stack::Block;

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

    /// An opaque stable pointer to this isolate's handle-stack block, for the direct `handle_*_at`
    /// methods. Stays valid while the isolate lives; NULL if the system gave no memory.
    pub fn handle_block(&mut self) -> *const () {
        let rt = self.rt();
        rt.handles.block_ptr(&rt.heap)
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

    /// The number of slots in use in `block`, without traversing `Cx -> Runtime -> OnceCell`.
    ///
    /// # Safety
    /// `block` must be the non-null pointer returned by [`Cx::handle_block`] for the isolate of `self`.
    #[inline(always)]
    pub unsafe fn handle_top_at(&self, block: *const ()) -> u32 {
        #[cfg(debug_assertions)]
        debug_assert!(self.rt().handles.is_block(block));
        // SAFETY: caller guarantees `block` is this isolate's live `Block`.
        unsafe { &*block.cast::<Block>() }.top()
    }

    /// Reads the value at handle address `addr` directly from `block`, validating 8-byte alignment
    /// and the active `top`.
    ///
    /// # Safety
    /// `block` must be the non-null pointer returned by [`Cx::handle_block`] for the isolate of `self`.
    #[inline(always)]
    pub unsafe fn handle_get_at(&self, block: *const (), addr: usize) -> Option<Local<'s>> {
        #[cfg(debug_assertions)]
        debug_assert!(self.rt().handles.is_block(block));
        // SAFETY: caller guarantees `block` is this isolate's live `Block`.
        unsafe { &*block.cast::<Block>() }
            .get_at(addr)
            .map(Self::local)
    }

    /// Fast-path push of `v` onto `block` when committed capacity remains, returning its handle
    /// address (`base + 8 * index`). Returns `None` without modifying `top` if `block` needs to
    /// commit more pages (caller falls back to [`Cx::handle_push`]). Not a GC point.
    ///
    /// # Safety
    /// `block` must be the non-null pointer returned by [`Cx::handle_block`] for the isolate of `self`.
    #[inline(always)]
    pub unsafe fn handle_push_at(
        &mut self,
        block: *const (),
        v: impl Into<Local<'s>>,
    ) -> Option<usize> {
        #[cfg(debug_assertions)]
        debug_assert!(self.rt().handles.is_block(block));
        // SAFETY: caller guarantees `block` is this isolate's live `Block`.
        unsafe { &*block.cast::<Block>() }.push_at(v.into().bits())
    }

    /// Writes `v` into slot `i` of `block` if `i` is an active non-fixed slot.
    ///
    /// # Safety
    /// `block` must be the non-null pointer returned by [`Cx::handle_block`] for the isolate of `self`.
    #[inline(always)]
    pub unsafe fn handle_set_at(
        &mut self,
        block: *const (),
        i: u32,
        v: impl Into<Local<'s>>,
    ) -> bool {
        #[cfg(debug_assertions)]
        debug_assert!(self.rt().handles.is_block(block));
        // SAFETY: caller guarantees `block` is this isolate's live `Block`.
        unsafe { &*block.cast::<Block>() }.set(i, v.into().bits())
    }

    /// Cuts `block` back to `top` (ignoring `top < 4` or `top >= current top`).
    ///
    /// # Safety
    /// `block` must be the non-null pointer returned by [`Cx::handle_block`] for the isolate of `self`.
    #[inline(always)]
    pub unsafe fn handle_cut_at(&mut self, block: *const (), top: u32) {
        #[cfg(debug_assertions)]
        debug_assert!(self.rt().handles.is_block(block));
        // SAFETY: caller guarantees `block` is this isolate's live `Block`.
        unsafe { &*block.cast::<Block>() }.cut(top);
    }

    /// Pushes `this`, every argument in `args`, and (when `Some`) `new_target` onto `block` in one
    /// capacity check and one `top` store. Returns the slot index of argument 0 (`this` is at
    /// `first - 1`, `new_target` when present is at `first + args.len()`), or `None` without
    /// modifying `top` if the stack cannot grow to hold them. Not a GC point.
    ///
    /// # Safety
    /// `block` must be the non-null pointer returned by [`Cx::handle_block`] for the isolate of `self`.
    #[inline(always)]
    pub unsafe fn handle_push_call(
        &mut self,
        block: *const (),
        this: Local<'s>,
        args: Args<'s>,
        new_target: Option<Local<'s>>,
    ) -> Option<u32> {
        #[cfg(debug_assertions)]
        debug_assert!(self.rt().handles.is_block(block));
        // SAFETY: caller guarantees `block` is this isolate's live `Block`.
        let b = unsafe { &*block.cast::<Block>() };
        let argc = args.len();
        let count = 1usize
            .checked_add(argc)?
            .checked_add(usize::from(new_target.is_some()))?;
        let (start, dst) = b.reserve_slots(count)?;
        // SAFETY: `reserve_slots` committed `[dst, dst + count)` and `i < argc` is inside the live
        // host frame of `args`.
        unsafe {
            *dst = this.bits();
            if argc <= 4 {
                let mut i = 0;
                while i < argc {
                    *dst.add(1 + i) = args.word(crate::frame::slot::PARAM0 - i as isize);
                    i += 1;
                }
            } else {
                copy_many_args(dst.add(1), args, argc);
            }
            if let Some(nt) = new_target {
                *dst.add(1 + argc) = nt.bits();
            }
        }
        b.commit_top(start + count as u32);
        Some(start + 1)
    }
}

#[cold]
#[inline(never)]
unsafe fn copy_many_args(dst: *mut u64, args: Args<'_>, argc: usize) {
    for i in 0..argc {
        // SAFETY: caller committed `[dst, dst + argc)` and `i < argc` is in `args`.
        unsafe {
            *dst.add(i) = args.word(crate::frame::slot::PARAM0 - i as isize);
        }
    }
}

//! The handle stack (H40 hook HH-21): the values that a host gives to code that holds only addresses
//! (Node-API: a `napi_value`).
//!
//! ```text
//!  base ──► slot 0  undefined ┐
//!           slot 1  null      │ FIXED: never cut
//!           slot 2  true      │
//!           slot 3  false     ┘
//!           slot 4  ...        one Value each; every GC reads base[0 .. top] as roots
//!  top  ──►                    free; what stood here before is not read any more
//!           ...
//!           slot SLOTS         the end of the reserved block (64 MiB of address space)
//! ```
//!
//! The block never moves and its slots are plain memory outside the heap, so the address of a slot stays
//! the same while the isolate lives. The host turns an address back into an index and reads through
//! [`HandleStack::get`], which tests the index, so an address of a slot that was cut gives nothing or the
//! value that has the slot now, never a dead cell. Nothing is reserved before the first use. The pages are
//! committed in steps of [`STEP`] bytes and stay.

use core::cell::{Cell, OnceCell};
use std::rc::Rc;

use ep9_heap::{Heap, Tracer};
use ep9_platform::va::{Reservation, allocation_granularity, page_size};

use crate::frame::{FALSE, NULL, TRUE, UNDEFINED};

/// The number of slots of a handle stack. A push above it fails.
pub const HANDLE_STACK_SLOTS: u32 = 1 << 23;

/// The bytes that one commit adds, at least (the page of the system can be larger).
const STEP: usize = 64 << 10;

/// The slots that are always in use.
const FIXED: [u64; 4] = [UNDEFINED, NULL, TRUE, FALSE];

#[derive(Default)]
pub(crate) struct HandleStack(OnceCell<Rc<Block>>);

#[repr(C)]
pub(crate) struct Block {
    /// The address of slot 0: `mem.base()`. Kept first alongside `top` and `room` so every hot
    /// lookup/push touches one 16-byte line.
    base: *mut u64,
    /// The slots in use: `base[0..top]` holds valid Values.
    top: Cell<u32>,
    /// The slots whose memory is committed.
    room: Cell<u32>,
    mem: Reservation,
}

impl Block {
    fn new() -> Option<Block> {
        let size = (HANDLE_STACK_SLOTS as usize * 8).next_multiple_of(allocation_granularity());
        let mem = Reservation::reserve(size).ok()?;
        let block = Block {
            base: core::ptr::with_exposed_provenance_mut(mem.base()),
            top: Cell::new(0),
            room: Cell::new(0),
            mem,
        };
        for v in FIXED {
            block.push(v)?;
        }
        Some(block)
    }

    #[inline(always)]
    pub(crate) fn top(&self) -> u32 {
        self.top.get()
    }

    #[inline(always)]
    fn push(&self, bits: u64) -> Option<u32> {
        let i = self.top.get();
        if i >= self.room.get() && !self.grow() {
            return None;
        }
        // SAFETY: slot `i` is below `room`, so it is committed memory of the reservation.
        unsafe { *self.base.add(i as usize) = bits };
        self.top.set(i + 1);
        Some(i)
    }

    /// Fast-path push of `bits` into committed capacity, returning the slot address (`base + 8 * i`).
    /// Returns `None` without modifying `top` if `top == room` (caller falls back to [`HandleStack::push`]).
    #[inline(always)]
    pub(crate) fn push_at(&self, bits: u64) -> Option<usize> {
        let i = self.top.get();
        if i >= self.room.get() {
            return None;
        }
        // SAFETY: slot `i` is below `room`, so it is committed memory of the reservation.
        let slot = unsafe { self.base.add(i as usize) };
        // SAFETY: `slot` is writable committed memory of the reservation.
        unsafe { *slot = bits };
        self.top.set(i + 1);
        Some(slot.addr())
    }

    /// Reads the slot whose handle address is `addr`, checking 8-byte alignment and `top` in one
    /// rotate + compare.
    #[inline(always)]
    pub(crate) fn get_at(&self, addr: usize) -> Option<u64> {
        // Putting the low 3 bits into the top 3 bits makes any misaligned address >= 2^61 > HANDLE_STACK_SLOTS.
        let idx = addr.wrapping_sub(self.base.addr()).rotate_right(3);
        if idx >= self.top.get() as usize {
            return None;
        }
        // SAFETY: `idx < top <= room`, so `base.add(idx)` is committed and holds a valid Value.
        Some(unsafe { *self.base.add(idx) })
    }

    #[inline(always)]
    pub(crate) fn set(&self, i: u32, bits: u64) -> bool {
        let used = i >= FIXED.len() as u32 && i < self.top.get();
        if used {
            // SAFETY: `i < top <= room`, so `base.add(i)` is committed; a root slot needs no barrier (E3).
            unsafe { *self.base.add(i as usize) = bits };
        }
        used
    }

    #[inline(always)]
    pub(crate) fn cut(&self, top: u32) {
        if top >= FIXED.len() as u32 && top < self.top.get() {
            self.top.set(top);
        }
    }

    /// Ensures `count` slots fit at `top`, returning `(start, dst)` where `[dst, dst + count)` is
    /// committed writable memory. The caller must initialize every slot in `[dst, dst + count)`
    /// with valid Value bits before calling [`Block::commit_top`].
    #[inline(always)]
    pub(crate) fn reserve_slots(&self, count: usize) -> Option<(u32, *mut u64)> {
        let start = self.top.get();
        let end = u32::try_from(count)
            .ok()
            .and_then(|n| start.checked_add(n))?;
        if end > self.room.get() && !self.grow_to(end) {
            return None;
        }
        // SAFETY: `start <= end <= room`, so `base.add(start)` lies inside the committed reservation.
        Some((start, unsafe { self.base.add(start as usize) }))
    }

    /// Publishes `top` after all slots below it have been initialized with valid Value bits.
    #[inline(always)]
    pub(crate) fn commit_top(&self, top: u32) {
        debug_assert!(top <= self.room.get());
        self.top.set(top);
    }

    #[cold]
    #[inline(never)]
    fn grow(&self) -> bool {
        let have = self.room.get() as usize * 8;
        let step = STEP.next_multiple_of(page_size());
        if have + step > HANDLE_STACK_SLOTS as usize * 8 || self.mem.commit(have, step).is_err() {
            return false;
        }
        self.room.set(((have + step) / 8) as u32);
        true
    }

    #[cold]
    #[inline(never)]
    fn grow_to(&self, need: u32) -> bool {
        if need > HANDLE_STACK_SLOTS {
            return false;
        }
        while self.room.get() < need {
            if !self.grow() {
                return false;
            }
        }
        true
    }

    fn trace(&self, t: &mut Tracer<'_>) {
        for i in 0..self.top.get() as usize {
            // SAFETY: the slots below `top` were written with valid Values (`push`, `set`).
            t.visit_bits(unsafe { *self.base.add(i) });
        }
    }
}

impl HandleStack {
    /// True if no handle stack block has been reserved yet (`snapshot/write.rs`).
    pub(crate) fn is_new(&self) -> bool {
        self.0.get().is_none()
    }

    /// The block, made at the first call. `None`: the system has no address space or memory left.
    #[inline(always)]
    fn block(&self, heap: &Heap) -> Option<&Block> {
        match self.0.get() {
            Some(b) => Some(b),
            None => self.make(heap),
        }
    }

    /// The stable address of this isolate's [`Block`], or NULL if reserving it failed.
    pub(crate) fn block_ptr(&self, heap: &Heap) -> *const () {
        self.block(heap)
            .map_or(core::ptr::null(), |b| core::ptr::from_ref(b).cast())
    }

    /// Debug helper: true iff `p` is the live [`Block`] pointer of this isolate.
    #[cfg(debug_assertions)]
    pub(crate) fn is_block(&self, p: *const ()) -> bool {
        self.0
            .get()
            .is_some_and(|b| core::ptr::eq(Rc::as_ptr(b).cast(), p))
    }

    #[cold]
    #[inline(never)]
    fn make(&self, heap: &Heap) -> Option<&Block> {
        let block = Rc::new(Block::new()?);
        let b = Rc::clone(&block);
        heap.add_root_source(move |t| b.trace(t));
        Some(self.0.get_or_init(|| block))
    }

    #[inline(always)]
    pub(crate) fn top(&self, heap: &Heap) -> u32 {
        self.block(heap).map_or(0, Block::top)
    }

    /// The address of slot 0, or 0: no block.
    pub(crate) fn base(&self, heap: &Heap) -> usize {
        self.block(heap).map_or(0, |b| b.base.addr())
    }

    /// Not a GC point.
    #[inline(always)]
    pub(crate) fn push(&self, heap: &Heap, bits: u64) -> Option<u32> {
        self.block(heap)?.push(bits)
    }

    #[inline(always)]
    pub(crate) fn get(&self, i: u32) -> Option<u64> {
        let b = self.0.get()?;
        // SAFETY: a slot below `top` was written with a valid Value.
        (i < b.top.get()).then(|| unsafe { *b.base.add(i as usize) })
    }

    pub(crate) fn set(&self, i: u32, bits: u64) -> bool {
        let Some(b) = self.0.get() else { return false };
        b.set(i, bits)
    }

    #[inline(always)]
    pub(crate) fn cut(&self, top: u32) {
        if let Some(b) = self.0.get() {
            b.cut(top);
        }
    }
}

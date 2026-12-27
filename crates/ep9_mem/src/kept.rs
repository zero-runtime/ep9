//! [`Kept`]: data that lives as long as its unit or its isolate.
//!
//! This is the simple form: each block is one block of the global allocator of the process. The form with slabs
//! (one step of a cursor for an allocation, one atomic step for a free from any thread) comes with the lane that
//! moves the tables of the units, behind the same names.

use std::alloc::Layout;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::pool::FREED;
use crate::raw::{Raw, allocator, host};

/// Memory for data that dies with its unit or its isolate. Never for scratch data: one block that lives long
/// may hold 64 KiB, so blocks that die together belong together. Any thread may free a block of any other.
#[derive(Clone, Copy, Debug, Default)]
pub struct Kept;

/// `Vec` in [`Kept`]: 24 bytes, as a `Vec`.
pub type KVec<T> = Vec<T, Kept>;
/// `Box` in [`Kept`]. Make it with `Box::new_in(value, Kept)`, or from a [`KVec`] with `into_boxed_slice`.
pub type KBox<T> = Box<T, Kept>;

/// An empty vector. It takes no memory.
pub fn kvec<T>() -> KVec<T> {
    Vec::new_in(Kept)
}

/// A copy of `items`, with no room for more.
pub fn kvec_from<T: Clone>(items: &[T]) -> KVec<T> {
    let mut v = Vec::with_capacity_in(items.len(), Kept);
    v.extend_from_slice(items);
    v
}

/// `collect` for a [`KVec`]: `FromIterator` knows only the global allocator.
pub trait CollectKept: Iterator + Sized {
    fn collect_kept(self) -> KVec<Self::Item> {
        let mut v = Vec::with_capacity_in(self.size_hint().0, Kept);
        v.extend(self);
        v
    }
}

impl<I: Iterator> CollectKept for I {}

/// The bytes that are out.
static IN_USE: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn in_use() -> usize {
    IN_USE.load(Ordering::Relaxed)
}

pub(crate) fn slabs() -> usize {
    0
}

// SAFETY: each block is one of the global allocator.
unsafe impl Raw for Kept {
    #[inline]
    fn take(&self, layout: Layout) -> Option<NonNull<[u8]>> {
        let block = host::take(layout)?;
        IN_USE.fetch_add(layout.size(), Ordering::Relaxed);
        Some(block)
    }

    #[inline]
    unsafe fn free(&self, ptr: NonNull<u8>, layout: Layout) {
        IN_USE.fetch_sub(layout.size(), Ordering::Relaxed);
        // SAFETY: the caller's: nothing uses the block any more.
        unsafe {
            if cfg!(debug_assertions) {
                ptr.write_bytes(FREED, layout.size());
            }
            host::free(ptr, layout);
        }
    }

    #[inline]
    unsafe fn grow(&self, ptr: NonNull<u8>, old: Layout, new: Layout) -> Option<NonNull<[u8]>> {
        // SAFETY: the caller's.
        let block = unsafe { host::resize(ptr, old, new) }?;
        IN_USE.fetch_add(new.size() - old.size(), Ordering::Relaxed);
        Some(block)
    }

    #[inline]
    unsafe fn shrink(&self, ptr: NonNull<u8>, old: Layout, new: Layout) -> Option<NonNull<[u8]>> {
        // SAFETY: the caller's.
        let block = unsafe { host::resize(ptr, old, new) }?;
        IN_USE.fetch_sub(old.size() - new.size(), Ordering::Relaxed);
        Some(block)
    }
}

allocator!([] Kept);

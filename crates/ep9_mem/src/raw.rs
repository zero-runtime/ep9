//! The part that all allocators here share: blocks of 0 bytes, a change of the alignment, and the two traits
//! (`core::alloc::Allocator`, and the one of `allocator_api2` that hashbrown takes on stable Rust).

use std::alloc::Layout;
use std::ptr::{self, NonNull};

/// An allocator without the special cases. `None`: no memory.
///
/// # Safety
/// The rules of [`core::alloc::Allocator`]: a block is valid, aligned and no part of another one until it is
/// freed. No method unwinds. A block may be larger than asked, and is then freed or resized with any size
/// between.
pub(crate) unsafe trait Raw {
    /// The size is not 0.
    fn take(&self, layout: Layout) -> Option<NonNull<[u8]>>;

    /// # Safety
    /// A block of this allocator with this layout, whose size is not 0. Nothing uses it any more.
    unsafe fn free(&self, ptr: NonNull<u8>, layout: Layout);

    /// `new` has the alignment of `old`, and at least its size. `None`: the old block stays as it is.
    ///
    /// # Safety
    /// As [`Raw::free`]; the bytes of the old block stay in the new one.
    unsafe fn grow(&self, ptr: NonNull<u8>, old: Layout, new: Layout) -> Option<NonNull<[u8]>>;

    /// `new` has the alignment of `old`, at most its size, and is not 0. `None`: the old block stays as it is.
    ///
    /// # Safety
    /// As [`Raw::grow`], for the bytes of the new size.
    unsafe fn shrink(&self, ptr: NonNull<u8>, old: Layout, new: Layout) -> Option<NonNull<[u8]>>;
}

pub(crate) fn slice(ptr: NonNull<u8>, len: usize) -> NonNull<[u8]> {
    NonNull::slice_from_raw_parts(ptr, len)
}

/// A new block with the first bytes of the old one, which goes back.
///
/// # Safety
/// As [`Raw::free`] for the old block. The new size is not 0.
#[inline]
pub(crate) unsafe fn moved<A: Raw + ?Sized>(
    a: &A,
    ptr: NonNull<u8>,
    old: Layout,
    new: Layout,
) -> Option<NonNull<[u8]>> {
    let to = a.take(new)?;
    let len = old.size().min(new.size());
    // SAFETY: the old block has `len` bytes and is still in use, so the new one, which also has them, is
    // another block. Then nothing uses the old one any more (the caller).
    unsafe {
        ptr::copy_nonoverlapping(ptr.as_ptr(), to.cast::<u8>().as_ptr(), len);
        a.free(ptr, old);
    }
    Some(to)
}

#[inline]
pub(crate) fn allocate<A: Raw + ?Sized>(a: &A, layout: Layout) -> Option<NonNull<[u8]>> {
    if layout.size() == 0 {
        // An address that is aligned and not 0. Nobody reads or writes there.
        return NonNull::new(ptr::without_provenance_mut(layout.align())).map(|p| slice(p, 0));
    }
    a.take(layout)
}

/// # Safety
/// The rules of `Allocator::deallocate`.
#[inline]
pub(crate) unsafe fn deallocate<A: Raw + ?Sized>(a: &A, ptr: NonNull<u8>, layout: Layout) {
    if layout.size() != 0 {
        // SAFETY: the caller's; the size is not 0.
        unsafe { a.free(ptr, layout) }
    }
}

/// # Safety
/// The rules of `Allocator::grow`.
#[inline]
pub(crate) unsafe fn grow<A: Raw + ?Sized>(
    a: &A,
    ptr: NonNull<u8>,
    old: Layout,
    new: Layout,
) -> Option<NonNull<[u8]>> {
    if old.size() == 0 {
        return allocate(a, new);
    }
    // SAFETY: the caller's; no size is 0 here, and `Raw::grow` gets two layouts of one alignment.
    unsafe {
        if old.align() == new.align() {
            a.grow(ptr, old, new)
        } else {
            moved(a, ptr, old, new)
        }
    }
}

/// # Safety
/// The rules of `Allocator::shrink`.
#[inline]
pub(crate) unsafe fn shrink<A: Raw + ?Sized>(
    a: &A,
    ptr: NonNull<u8>,
    old: Layout,
    new: Layout,
) -> Option<NonNull<[u8]>> {
    if new.size() == 0 {
        // SAFETY: the caller's.
        unsafe { deallocate(a, ptr, old) };
        return allocate(a, new);
    }
    // SAFETY: the caller's; no size is 0 here, and `Raw::shrink` gets two layouts of one alignment.
    unsafe {
        if old.align() == new.align() {
            a.shrink(ptr, old, new)
        } else {
            moved(a, ptr, old, new)
        }
    }
}

/// The two `Allocator` traits for a type with [`Raw`]: `allocator!([lifetime] type)`.
macro_rules! allocator {
    ([$($life:lifetime)?] $type:ty) => {
        allocator!(@ [$($life)?] $type, core::alloc);
        allocator!(@ [$($life)?] $type, allocator_api2::alloc);
    };
    (@ [$($life:lifetime)?] $type:ty, $root:ident::$module:ident) => {
        const _: () = {
            use std::alloc::Layout;
            use std::ptr::NonNull;

            use $root::$module::{AllocError, Allocator};

            // SAFETY: `Raw` has the same rules, and the functions of `raw` add the cases that it leaves out:
            // a size of 0 and another alignment.
            unsafe impl<$($life)?> Allocator for $type {
                #[inline]
                fn allocate(&self, layout: Layout) -> Result<NonNull<[u8]>, AllocError> {
                    $crate::raw::allocate(self, layout).ok_or(AllocError)
                }

                #[inline]
                unsafe fn deallocate(&self, ptr: NonNull<u8>, layout: Layout) {
                    // SAFETY: the caller's.
                    unsafe { $crate::raw::deallocate(self, ptr, layout) }
                }

                #[inline]
                unsafe fn grow(
                    &self,
                    ptr: NonNull<u8>,
                    old: Layout,
                    new: Layout,
                ) -> Result<NonNull<[u8]>, AllocError> {
                    // SAFETY: the caller's.
                    unsafe { $crate::raw::grow(self, ptr, old, new) }.ok_or(AllocError)
                }

                #[inline]
                unsafe fn shrink(
                    &self,
                    ptr: NonNull<u8>,
                    old: Layout,
                    new: Layout,
                ) -> Result<NonNull<[u8]>, AllocError> {
                    // SAFETY: the caller's.
                    unsafe { $crate::raw::shrink(self, ptr, old, new) }.ok_or(AllocError)
                }
            }
        };
    };
}
pub(crate) use allocator;

/// Blocks of the global allocator of the process.
pub(crate) mod host {
    use std::alloc::{self, Layout};
    use std::ptr::NonNull;

    /// The size is not 0.
    #[inline]
    pub(crate) fn take(layout: Layout) -> Option<NonNull<[u8]>> {
        debug_assert!(layout.size() != 0);
        // SAFETY: the size is not 0 (every caller has checked it).
        let ptr = NonNull::new(unsafe { alloc::alloc(layout) })?;
        Some(super::slice(ptr, layout.size()))
    }

    /// # Safety
    /// A block of [`take`] or [`resize`] with this layout. Nothing uses it any more.
    #[inline]
    pub(crate) unsafe fn free(ptr: NonNull<u8>, layout: Layout) {
        // SAFETY: the caller's.
        unsafe { alloc::dealloc(ptr.as_ptr(), layout) }
    }

    /// `new` has the alignment of `old`, and its size is not 0.
    ///
    /// # Safety
    /// As [`free`]. `None`: the old block stays as it is.
    #[inline]
    pub(crate) unsafe fn resize(
        ptr: NonNull<u8>,
        old: Layout,
        new: Layout,
    ) -> Option<NonNull<[u8]>> {
        // SAFETY: the caller's; a `Layout` with this alignment has the new size, so it does not overflow.
        let ptr = NonNull::new(unsafe { alloc::realloc(ptr.as_ptr(), old, new.size()) })?;
        Some(super::slice(ptr, new.size()))
    }
}

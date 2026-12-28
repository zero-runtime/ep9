//! [`Blocks`] and [`HugeBlocks`]: whole blocks of the pool of the process.

use std::alloc::{GlobalAlloc, Layout};
use std::ptr::{self, NonNull};

use ep9_platform::Reservation;
use ep9_platform::va::HUGE_PAGE;

use crate::ALONE;
use crate::pool::{Full, Gone, MAX_BLOCK, Outside, Pool, Resize, System, UNIT};
use crate::raw::{Raw, allocator, host, moved, slice};

/// Whole blocks of the pool, for a large table. A request below 64 KiB goes to the global allocator, one above
/// 64 MiB gets a range of its own, which goes back at the free.
///
/// A block has a power of two of bytes. A `Vec` that grows stays in place as long as its block has room, and
/// a table above 64 MiB doubles its size up to two times in place.
#[derive(Clone, Copy, Debug, Default)]
pub struct Blocks;

/// The same, but a block of 2 MiB or more gets huge pages. Where the system has none, the first 2 MiB come with
/// one call. For memory that is written from its start: the last huge page is there as a whole.
#[derive(Clone, Copy, Debug, Default)]
pub struct HugeBlocks;

/// [`Blocks`] as the parent of an oxc arena: `oxc_allocator::Allocator::new_in_parent(&BLOCKS)`. A parser has no
/// error for "no memory", so here [`crate::Limits::max_bytes`] stops nothing: above it a block is one of the
/// global allocator, and does not count for it.
pub static BLOCKS: Blocks = Blocks;
/// [`HugeBlocks`] as the parent of an oxc arena.
pub static HUGE_BLOCKS: HugeBlocks = HugeBlocks;

/// The pool of the process.
pub(crate) static POOL: Pool<Os> = Pool::new(Os, cfg!(debug_assertions), cfg!(windows));

/// The operating system, through `ep9_platform`.
pub(crate) struct Os;

impl System for Os {
    type Range = Reservation;
    const REGION: usize = 1 << 30;

    fn reserve(&self, size: usize, counted: bool) -> Option<Reservation> {
        match counted {
            true => Reservation::reserve_counted(size),
            false => Reservation::reserve(size),
        }
        .ok()
    }

    fn base(&self, range: &Reservation) -> NonNull<u8> {
        // The system made the range, so it is outside of all memory that Rust knows. No mapping is at 0.
        NonNull::new(ptr::with_exposed_provenance_mut(range.base())).unwrap_or(NonNull::dangling())
    }

    fn len(&self, range: &Reservation) -> usize {
        range.size()
    }

    fn commit(&self, range: &Reservation, at: usize, len: usize) -> bool {
        range.commit(at, len).is_ok()
    }

    fn huge_pages(&self) -> bool {
        ep9_platform::has_huge_pages()
    }

    fn advise_small(&self, range: &Reservation, at: usize, len: usize) {
        range.advise_small(at, len);
    }

    fn advise_huge(&self, range: &Reservation, at: usize, len: usize) {
        range.advise_huge(at, len);
    }

    fn populate(&self, range: &Reservation, at: usize, len: usize) {
        range.populate(at, len);
    }

    unsafe fn give_back(&self, range: &Reservation, at: usize, len: usize) -> Option<Gone> {
        // Each system has one of the three. The first two need no new mapping, of which Linux allows a
        // process only 65,530.
        // SAFETY: nothing uses these bytes any more (the caller).
        unsafe {
            if range.discard(at, len).is_ok() {
                Some(Gone::Open)
            } else if range.discard_lazy(at, len).is_ok() {
                Some(Gone::Lazy)
            } else {
                range.decommit(at, len).is_ok().then_some(Gone::Shut)
            }
        }
    }

    fn reuse(&self, range: &Reservation, at: usize, len: usize) {
        range.reuse(at, len);
    }

    unsafe fn hide(&self, range: &Reservation, at: usize, len: usize) -> bool {
        // SAFETY: nothing uses these bytes any more (the caller).
        unsafe { range.decommit(at, len) }.is_ok()
    }
}

/// True if a block with this layout can come from the pool. Both numbers are the same at the allocation and at
/// the free, or the size grew inside the last unit of the block, so the answer is the same.
#[inline]
fn is_block(layout: Layout) -> bool {
    layout.size() >= UNIT && layout.align() <= HUGE_PAGE
}

/// What a block of the host counts for the limit.
fn counted(layout: Layout) -> usize {
    if is_block(layout) { layout.size() } else { 0 }
}

/// The two types: `HUGE` for [`HugeBlocks`].
struct Whole<const HUGE: bool>;

impl<const HUGE: bool> Whole<HUGE> {
    /// A block for the arena of a parse ([`BLOCKS`]).
    fn take_for_a_parse(layout: Layout) -> Option<NonNull<u8>> {
        if !is_block(layout) {
            return host::take(layout).map(NonNull::cast);
        }
        if !ALONE && let Ok(ptr) = POOL.take(layout.size(), layout.align(), HUGE) {
            return Some(ptr);
        }
        let block = host::take(layout)?;
        POOL.charge(layout.size(), Outside::NoLimit);
        Some(block.cast())
    }

    /// # Safety
    /// A block of [`Whole::take_for_a_parse`] with this layout. Nothing uses it any more.
    unsafe fn free_of_a_parse(ptr: NonNull<u8>, layout: Layout) {
        if is_block(layout) {
            // SAFETY: nothing uses the block any more (the caller).
            if !ALONE && unsafe { POOL.free(ptr) } {
                return;
            }
            POOL.uncharge(layout.size(), Outside::NoLimit);
        }
        // SAFETY: the pool does not have it, so it came from the host with this layout.
        unsafe { host::free(ptr, layout) }
    }
}

// SAFETY: a block comes from the pool, which gives each one out once until it is freed, or from the global
// allocator. The pool knows its own blocks by their address, so each goes back to where it came from. The
// pool does not unwind.
unsafe impl<const HUGE: bool> Raw for Whole<HUGE> {
    #[inline]
    fn take(&self, layout: Layout) -> Option<NonNull<[u8]>> {
        if !is_block(layout) {
            return host::take(layout);
        }
        if !ALONE {
            match POOL.take(layout.size(), layout.align(), HUGE) {
                Ok(ptr) => return Some(slice(ptr, layout.size().next_multiple_of(UNIT))),
                Err(Full::Limit) => return None,
                Err(Full::Host) => {}
            }
        }
        if !POOL.charge(layout.size(), Outside::Host) {
            return None;
        }
        let block = host::take(layout);
        if block.is_none() {
            POOL.uncharge(layout.size(), Outside::Host);
        }
        block
    }

    #[inline]
    unsafe fn free(&self, ptr: NonNull<u8>, layout: Layout) {
        if is_block(layout) {
            // SAFETY: nothing uses the block any more (the caller).
            if !ALONE && unsafe { POOL.free(ptr) } {
                return;
            }
            POOL.uncharge(layout.size(), Outside::Host);
        }
        // SAFETY: the pool does not have it, so it came from the host with this layout.
        unsafe { host::free(ptr, layout) }
    }

    unsafe fn grow(&self, ptr: NonNull<u8>, old: Layout, new: Layout) -> Option<NonNull<[u8]>> {
        // A block that the pool can have gets a place there at its first growth past 64 KiB.
        let to_pool = !ALONE && !is_block(old) && is_block(new);
        // SAFETY: the caller's.
        unsafe {
            if to_pool && POOL.limits().source == crate::Source::Own {
                return moved(self, ptr, old, new);
            }
            if !ALONE && is_block(old) {
                match POOL.resize(ptr, new.size(), false) {
                    Resize::Done => {
                        return Some(slice(ptr, new.size().next_multiple_of(UNIT)));
                    }
                    Resize::Move => return moved(self, ptr, old, new),
                    Resize::Full => return None,
                    Resize::Foreign => {}
                }
            }
            let more = counted(new) - counted(old);
            if !POOL.charge(more, Outside::Host) {
                return None;
            }
            let block = host::resize(ptr, old, new);
            if block.is_none() {
                POOL.uncharge(more, Outside::Host);
            }
            block
        }
    }

    unsafe fn shrink(&self, ptr: NonNull<u8>, old: Layout, new: Layout) -> Option<NonNull<[u8]>> {
        // SAFETY: the caller's.
        unsafe {
            if !ALONE && is_block(old) {
                let len = new.size().next_multiple_of(UNIT);
                let answer = match is_block(new) {
                    true => POOL.resize(ptr, new.size(), false),
                    // Below 64 KiB it has to leave the pool in any case.
                    false if POOL.owns(ptr) => Resize::Move,
                    false => Resize::Foreign,
                };
                match answer {
                    Resize::Done => return Some(slice(ptr, len)),
                    Resize::Move => {
                        let block = moved(self, ptr, old, new);
                        // No memory for the smaller block: this one does as well. (Below 64 KiB the
                        // allocator of the host has nothing left either.)
                        let stays = block.is_none()
                            && is_block(new)
                            && POOL.resize(ptr, new.size(), true) == Resize::Done;
                        return if stays { Some(slice(ptr, len)) } else { block };
                    }
                    Resize::Full => return None,
                    Resize::Foreign => {}
                }
            }
            let block = host::resize(ptr, old, new)?;
            POOL.uncharge(counted(old) - counted(new), Outside::Host);
            Some(block)
        }
    }
}

/// Like [`Blocks`], for a job whose size JS controls and that has no error for "no memory" (`ep9_rx1`).
/// While [`crate::Limits::max_bytes`] is set, or if the pool cannot serve a request, blocks come from the
/// global allocator and are charged to [`Outside::NoLimit`] (shown in [`crate::Stats::in_use`], not counted
/// against `max_bytes`).
pub(crate) struct ParseBlocks;

impl ParseBlocks {
    /// A block directly from the global allocator, shown in `Stats::in_use` if `is_block(layout)` but never
    /// counted against `Limits::max_bytes`.
    pub(crate) fn take_host(layout: Layout) -> Option<NonNull<[u8]>> {
        let block = host::take(layout)?;
        if is_block(layout) {
            POOL.charge(layout.size(), Outside::NoLimit);
        }
        Some(block)
    }
}

// SAFETY: a block comes from the pool, which gives each one out once until it is freed, or from the global
// allocator. The pool knows its own blocks by their address, so each goes back to where it came from. No
// method unwinds.
unsafe impl Raw for ParseBlocks {
    #[inline]
    fn take(&self, layout: Layout) -> Option<NonNull<[u8]>> {
        if !is_block(layout) {
            return host::take(layout);
        }
        if !ALONE
            && !POOL.has_max()
            && let Ok(ptr) = POOL.take(layout.size(), layout.align(), false)
        {
            return Some(slice(ptr, layout.size().next_multiple_of(UNIT)));
        }
        Self::take_host(layout)
    }

    #[inline]
    unsafe fn free(&self, ptr: NonNull<u8>, layout: Layout) {
        if is_block(layout) {
            // SAFETY: nothing uses the block any more (the caller).
            if !ALONE && unsafe { POOL.free(ptr) } {
                return;
            }
            POOL.uncharge(layout.size(), Outside::NoLimit);
        }
        // SAFETY: the pool does not have it, so it came from the host with this layout.
        unsafe { host::free(ptr, layout) }
    }

    unsafe fn grow(&self, ptr: NonNull<u8>, old: Layout, new: Layout) -> Option<NonNull<[u8]>> {
        let to_pool = !ALONE && !is_block(old) && is_block(new);
        // SAFETY: the caller's.
        unsafe {
            if to_pool && !POOL.has_max() && POOL.limits().source == crate::Source::Own {
                return moved(self, ptr, old, new);
            }
            if !ALONE && is_block(old) {
                if POOL.has_max() {
                    if POOL.owns(ptr) {
                        return moved(self, ptr, old, new);
                    }
                } else {
                    match POOL.resize(ptr, new.size(), false) {
                        Resize::Done => {
                            return Some(slice(ptr, new.size().next_multiple_of(UNIT)));
                        }
                        Resize::Move | Resize::Full => return moved(self, ptr, old, new),
                        Resize::Foreign => {}
                    }
                }
            }
            let block = host::resize(ptr, old, new)?;
            let more = counted(new) - counted(old);
            if more > 0 {
                POOL.charge(more, Outside::NoLimit);
            }
            Some(block)
        }
    }

    unsafe fn shrink(&self, ptr: NonNull<u8>, old: Layout, new: Layout) -> Option<NonNull<[u8]>> {
        // SAFETY: the caller's.
        unsafe {
            if !ALONE && is_block(old) {
                let len = new.size().next_multiple_of(UNIT);
                let answer = match is_block(new) {
                    true => POOL.resize(ptr, new.size(), false),
                    // Below 64 KiB it has to leave the pool in any case.
                    false if POOL.owns(ptr) => Resize::Move,
                    false => Resize::Foreign,
                };
                match answer {
                    Resize::Done => return Some(slice(ptr, len)),
                    Resize::Move | Resize::Full => {
                        let block = moved(self, ptr, old, new);
                        // No memory for the smaller block: this one does as well.
                        let stays = block.is_none()
                            && is_block(new)
                            && POOL.resize(ptr, new.size(), true) == Resize::Done;
                        return if stays { Some(slice(ptr, len)) } else { block };
                    }
                    Resize::Foreign => {}
                }
            }
            let block = host::resize(ptr, old, new)?;
            let less = counted(old) - counted(new);
            if less > 0 {
                POOL.uncharge(less, Outside::NoLimit);
            }
            Some(block)
        }
    }
}

macro_rules! whole {
    ($type:ty, $huge:literal) => {
        // SAFETY: the methods are those of `Whole`.
        unsafe impl Raw for $type {
            #[inline]
            fn take(&self, layout: Layout) -> Option<NonNull<[u8]>> {
                Whole::<$huge>.take(layout)
            }

            #[inline]
            unsafe fn free(&self, ptr: NonNull<u8>, layout: Layout) {
                // SAFETY: the caller's.
                unsafe { Whole::<$huge>.free(ptr, layout) }
            }

            #[inline]
            unsafe fn grow(
                &self,
                ptr: NonNull<u8>,
                old: Layout,
                new: Layout,
            ) -> Option<NonNull<[u8]>> {
                // SAFETY: the caller's.
                unsafe { Whole::<$huge>.grow(ptr, old, new) }
            }

            #[inline]
            unsafe fn shrink(
                &self,
                ptr: NonNull<u8>,
                old: Layout,
                new: Layout,
            ) -> Option<NonNull<[u8]>> {
                // SAFETY: the caller's.
                unsafe { Whole::<$huge>.shrink(ptr, old, new) }
            }
        }

        allocator!([] $type);

        // Only as the parent of an oxc arena. No crate makes it the global allocator: it would ask itself.
        // An arena never changes the size of a chunk, so `realloc` is the one of the trait: a new block.
        // SAFETY: a block comes from the pool or from the global allocator, and goes back to where it came from
        // (as for `Raw` above). `GlobalAlloc` never asks for 0 bytes. No method unwinds.
        unsafe impl GlobalAlloc for $type {
            unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
                Whole::<$huge>::take_for_a_parse(layout).map_or(ptr::null_mut(), NonNull::as_ptr)
            }

            unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
                if let Some(ptr) = NonNull::new(ptr) {
                    // SAFETY: the caller's.
                    unsafe { Whole::<$huge>::free_of_a_parse(ptr, layout) }
                }
            }
        }
    };
}

whole!(Blocks, false);
whole!(HugeBlocks, true);

// The slices above have whole units, so the largest block of the pool can be asked for with any size up to it.
const _: () = assert!(MAX_BLOCK.is_multiple_of(UNIT));

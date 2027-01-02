//! The heap reservation and its 256 KiB chunks.
//!
//! ```text
//! cage heap part (ep9_platform::Cage, below 2^47, H7)
//! [ chunk 0 | chunk 1 | chunk 2 ......................... | chunk high-1 ]  (never used) ...
//!   Small     Free      LargeHead LargeTail(2) LargeTail(2)   Free{committed}
//!
//! with a shape region of N chunks (HeapConfig::shape_space_bytes = N * 256 KiB, H08-Q1):
//! [ shape 0 | ... | shape N-1 | chunk N | chunk N+1 ............ | chunk high-1 ] ...
//!   Small (shape pages) or Free  ordinary chunks, as above
//!   ^ cage base: offset 0 is a page header, never a cell, so ShapeId 0 means "none"
//! ```
//!
//! - A chunk is one small page or one part of a large object (LOS).
//! - The shape region is chunks `[0, N)`. Its pages are small pages ([`Chunk::Small`]) that
//!   hold only shape-space cells. It has its own cursor (`shape_next`, the next chunk never
//!   used) and its own free set; the ordinary free set, the page cache and LOS never hold a
//!   region chunk. A freed shape page is decommitted. The region never moves.
//! - The chunk table maps any address in `[base, base + high * 256 KiB)` to its chunk in O(1).
//!   The conservative scan uses it for interior pointers into large objects.
//! - Small pages are committed whole. A large object commits only up to the OS page after its
//!   cell; the rest of its last chunk stays reserved.
//! - Up to `max_cached_pages` freed small pages stay committed for reuse: at least
//!   [`MIN_CACHED_FREE_PAGES`], else the pages of the next GC budget (PAGE-BUDGET,
//!   [`Memory::set_max_cached_pages`]). Others are decommitted, but not below the keep peak (next
//!   point). A new small page takes the lowest cached chunk, else the lowest free chunk. A large
//!   object takes the lowest free run without a cached chunk (with cached ones only if the
//!   reservation has no other place), and evicts cached chunks above the floor to offset its commit,
//!   plus any needed for `max_committed`.
//! - Warm pages (WARM-PAGES): a program that fills and frees the same pages again and again must
//!   not give them to the OS and fault them in again. So a freed page also stays, and no large
//!   object evicts one, while the committed bytes are at most the keep peak ([`Memory::keep_peak`]):
//!
//! ```text
//!   used = committed - cached - kept    cycle_peak = the highest `used` since the last automatic GC
//!   automatic GC:   keep_peak = cycle_peak, or 1/12 of the way down to it when it is lower;
//!                   at most MAX_KEEP_PEAK and the bytes that no page can use again (`outside`,
//!                   `lasting`). So room that no GC cycle uses goes to the OS in steps
//!   explicit GC, near the limit:   keep_peak = 0: only the page cap above holds
//!   a page stays while   cached < max_cached_pages   or   committed <= keep_peak
//! ```
//!
//!   The heap never commits more bytes for it than the program used at one time before: a new small
//!   page takes a cached chunk first, and a chunk that goes to the cache adds no committed byte.
//! - Freed large objects keep their pages for the next large objects (LARGE-KEEP, `memory/kept.rs`):
//!   a loop that makes big strings would else give the same pages to the OS and fault them in again in
//!   each turn. They count as the cached pages do: `used = committed - cached - kept`. They stay below
//!   the keep peak, and the cached pages that stay in any case (the cap's floor) come on top of it.
//! - HUGE-GROUP (`memory/group.rs`, Linux): past the first 8 MiB (EARLY-GROUPS: past the first 1 to 4 MiB
//!   in a process with 4 MiB of own memory), 8 small pages are committed at a time, so that the OS can give
//!   them one huge page. The ones that wait are cached pages. A part that goes back alone splits the huge
//!   page first.
//! - LARGE-HUGE (`memory/group.rs`, Linux): a large object of 2 MiB or more that is written at once starts
//!   at a multiple of 2 MiB and takes huge pages for each whole 2 MiB of it.
//! - Under Miri the reservation is one aligned block from the global allocator (far below 2^47).

use std::collections::BTreeSet;
use std::ptr::NonNull;

use crate::layout::{Large, PAGE_SIZE, Page};

mod group;
mod kept;
use group::{GROUP, GROUP_BYTES, has_huge_pages};
#[cfg(test)]
pub(crate) use group::{GROUPS_FROM, HUGE_PAGES};
#[cfg(test)]
pub(crate) use kept::{KEPT_CYCLES, MAX_KEPT_LARGE};

/// The least small-page cache: 4 MiB (the trim target).
pub(crate) const MIN_CACHED_FREE_PAGES: usize = 16;
/// The cached pages that an idle heap keeps: 64 MiB (`Heap::idle_trim_due`).
pub(crate) const IDLE_CACHED_PAGES: usize = 256;
/// Headroom above [`IDLE_CACHED_PAGES`] before an idle heap trims cached small pages: 8 MiB.
pub(crate) const IDLE_CACHED_HEADROOM_PAGES: usize = 32;
/// WARM-PAGES: the most that [`Memory::keep_peak`] can be (est.). A heap that uses more bytes
/// keeps freed pages by the page cap only.
pub(crate) const MAX_KEEP_PEAK: usize = 256 << 20;
/// WARM-PAGES: at each automatic GC the keep peak gives back this part (1/12) of the room that the
/// last GC cycle did not use. (est.: the GC cycles of one loop differ in size, so 1/2 gave back
/// pages that the next cycle took again: 900 against 650 faults per turn of doxbee-promise with
/// the budget GCs alone. With 1/8 a loop with 1,000 live texts of 9 KB took 20 to 37% longer; with
/// 1/16 the peak memory of mobx-startup was 2% higher, here 1%.)
pub(crate) const KEEP_DECAY: usize = 12;

/// State of one 256 KiB chunk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Chunk {
    Free {
        committed: bool,
    },
    Small,
    /// First chunk of a large object of `chunks` chunks.
    LargeHead {
        chunks: u32,
    },
    /// Another chunk of the large object that starts at chunk `head`.
    LargeTail {
        head: u32,
    },
}

/// Why the reservation could not be made.
#[derive(Debug)]
pub enum HeapError {
    /// `ep9_platform` could not reserve the cage.
    Cage(ep9_platform::CageError),
    /// The stack bounds of the current thread are unknown (needed by the conservative scan).
    Stack(std::io::Error),
    /// The configuration is not usable (the message says why).
    Config(&'static str),
}

impl std::fmt::Display for HeapError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HeapError::Cage(e) => write!(f, "heap reservation failed: {e}"),
            HeapError::Stack(e) => write!(f, "stack bounds unknown: {e}"),
            HeapError::Config(m) => write!(f, "invalid heap config: {m}"),
        }
    }
}

impl std::error::Error for HeapError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            HeapError::Cage(e) => Some(e),
            HeapError::Stack(e) => Some(e),
            HeapError::Config(_) => None,
        }
    }
}

pub(crate) struct Memory {
    /// Base of the reservation, with provenance over all of it.
    base: NonNull<u8>,
    size: usize,
    /// Chunks `[0, shape_chunks)` form the shape region (0: no shape space).
    shape_chunks: usize,
    /// The lowest region chunk that was never used.
    shape_next: usize,
    /// Region chunks below `shape_next` that are free (decommitted).
    shape_free: BTreeSet<u32>,
    #[cfg(not(miri))]
    cage: ep9_platform::Cage,
    #[cfg(miri)]
    layout: std::alloc::Layout,
    chunks: Vec<Chunk>,
    free: BTreeSet<u32>,
    /// The free chunks that stay committed (a subset of `free`).
    cached: BTreeSet<u32>,
    /// No free chunk below this one is without pages: a search for a large object starts here, and not at
    /// the cached chunks, which are the lowest ones and as many as a GC budget has ([`Memory::alloc_large`]).
    bare_from: u32,
    /// HUGE-GROUP, LARGE-HUGE: the first chunks of the groups that can still be one huge page. All chunks
    /// of such a group are committed: pages, cached, or a part of a large object or of a kept range.
    huge: BTreeSet<u32>,
    /// The huge pages that [`Memory::split_groups`] split.
    #[cfg(test)]
    splits: usize,
    /// The calls of [`Memory::commit`].
    #[cfg(test)]
    commits: usize,
    /// LARGE-KEEP (module doc): the freed large ranges that keep their pages.
    kept: kept::Kept,
    cache_cap: PageCacheCap,
    /// WARM-PAGES (module doc): the highest [`Memory::used_bytes`] since the last automatic GC.
    cycle_peak: usize,
    /// WARM-PAGES: free pages stay committed while `committed` is at most this. 0: the page cap
    /// alone decides.
    keep_peak: usize,
    committed: usize,
    /// The ordinary small pages in use (no shape page).
    small: usize,
    /// EARLY-GROUPS (`memory/group.rs`).
    early: group::Early,
    max_committed: usize,
    /// The bytes of `committed` that lie outside the reservation ([`Memory::commit_outside`]).
    outside: usize,
    /// The bytes of `committed` that stay in use as long as the heap ([`crate::Heap::never_dies`]).
    lasting: usize,
    /// The OS kept the pages of a range that the heap gave back ([`Memory::give_back`]): from now on a
    /// range that is committed again may hold old bytes.
    stale_pages: bool,
    os_page: usize,
}

impl Memory {
    /// Reserves the heap part of a cage (`cage_size` bytes) and allows `max_committed` bytes to
    /// be committed at a time. No shape region (the unit tests' entry).
    #[cfg(test)]
    pub(crate) fn new(
        cage: &ep9_platform::CageConfig,
        max_committed: usize,
    ) -> Result<Memory, HeapError> {
        Self::with_shape_space(cage, max_committed, 0)
    }

    /// As `Memory::new` (test builds only), with the first `shape_bytes` as the shape region
    /// (0: none). Checks [`check_shape_space`] and that the region fits the reservation.
    pub(crate) fn with_shape_space(
        cage: &ep9_platform::CageConfig,
        max_committed: usize,
        shape_bytes: usize,
    ) -> Result<Memory, HeapError> {
        if cage.cage_size < PAGE_SIZE || !cage.cage_size.is_multiple_of(PAGE_SIZE) {
            return Err(HeapError::Config(
                "cage_size must be a non-zero multiple of 256 KiB",
            ));
        }
        check_shape_space(cage, shape_bytes)?;
        let mut m = Self::reserve(cage, max_committed)?;
        if shape_bytes > m.size {
            return Err(HeapError::Config(
                "shape_space_bytes is larger than the heap reservation",
            ));
        }
        // The region's chunks exist from the start, so ordinary chunks begin at index N.
        m.shape_chunks = shape_bytes / PAGE_SIZE;
        m.chunks = vec![Chunk::Free { committed: false }; m.shape_chunks];
        Ok(m)
    }

    #[cfg(not(miri))]
    fn reserve(
        config: &ep9_platform::CageConfig,
        max_committed: usize,
    ) -> Result<Memory, HeapError> {
        let mut config = config.clone();
        // Chunks must be 256 KiB aligned.
        config.align = config.align.max(PAGE_SIZE);
        let cage = ep9_platform::Cage::reserve(&config).map_err(HeapError::Cage)?;
        let base_addr = cage.heap().base();
        // OS mapping from mmap/VirtualAlloc; its exposed address covers the whole reservation.
        let base = NonNull::new(std::ptr::with_exposed_provenance_mut::<u8>(base_addr))
            .ok_or(HeapError::Config("cage base is null"))?;
        Ok(Memory {
            base,
            shape_chunks: 0,
            shape_next: 0,
            shape_free: BTreeSet::new(),
            size: cage.heap().size(),
            cage,
            chunks: Vec::new(),
            free: BTreeSet::new(),
            cached: BTreeSet::new(),
            bare_from: 0,
            huge: BTreeSet::new(),
            #[cfg(test)]
            splits: 0,
            #[cfg(test)]
            commits: 0,
            kept: kept::Kept::default(),
            cache_cap: PageCacheCap::new(),
            cycle_peak: 0,
            keep_peak: 0,
            committed: 0,
            small: 0,
            early: group::Early::NO,
            max_committed,
            outside: 0,
            lasting: 0,
            stale_pages: false,
            os_page: ep9_platform::page_size(),
        })
    }

    #[cfg(miri)]
    fn reserve(
        config: &ep9_platform::CageConfig,
        max_committed: usize,
    ) -> Result<Memory, HeapError> {
        // Miri: a small aligned block stands in for the cage.
        let size = config.cage_size.min(32 * PAGE_SIZE);
        let layout = std::alloc::Layout::from_size_align(size, PAGE_SIZE)
            .map_err(|_| HeapError::Config("bad Miri layout"))?;
        // SAFETY: the layout has a non-zero size.
        let p = unsafe { std::alloc::alloc_zeroed(layout) };
        let base = NonNull::new(p).ok_or(HeapError::Config("Miri allocation failed"))?;
        Ok(Memory {
            base,
            shape_chunks: 0,
            shape_next: 0,
            shape_free: BTreeSet::new(),
            size,
            layout,
            chunks: Vec::new(),
            free: BTreeSet::new(),
            cached: BTreeSet::new(),
            bare_from: 0,
            huge: BTreeSet::new(),
            #[cfg(test)]
            splits: 0,
            #[cfg(test)]
            commits: 0,
            kept: kept::Kept::default(),
            cache_cap: PageCacheCap::new(),
            cycle_peak: 0,
            keep_peak: 0,
            committed: 0,
            small: 0,
            early: group::Early::NO,
            max_committed,
            outside: 0,
            lasting: 0,
            stale_pages: false,
            os_page: 4096,
        })
    }

    pub(crate) fn base(&self) -> NonNull<u8> {
        self.base
    }

    /// Bytes of the reservation.
    pub(crate) fn size(&self) -> usize {
        self.size
    }

    pub(crate) fn base_addr(&self) -> usize {
        self.base.addr().get()
    }

    /// Total chunks the reservation can hold.
    pub(crate) fn max_chunks(&self) -> usize {
        self.size / PAGE_SIZE
    }

    /// Bytes of the shape region (0: no shape space).
    #[inline]
    pub(crate) fn shape_bytes(&self) -> usize {
        self.shape_chunks * PAGE_SIZE
    }

    /// True if chunk `idx` belongs to the shape region.
    #[inline]
    pub(crate) fn is_shape_chunk(&self, idx: usize) -> bool {
        idx < self.shape_chunks
    }

    /// The shape region plus the chunks handed out at least once: `[0, high)`.
    pub(crate) fn high(&self) -> usize {
        self.chunks.len()
    }

    pub(crate) fn committed_bytes(&self) -> usize {
        self.committed
    }

    /// The commit limit (`HeapConfig::max_heap_bytes`).
    pub(crate) fn max_committed(&self) -> usize {
        self.max_committed
    }

    /// The bytes that can be committed before the limit or the end of the cage.
    pub(crate) fn uncommitted_bytes(&self) -> usize {
        (self.max_committed.min(self.size)).saturating_sub(self.committed)
    }

    /// Sets the commit limit (`HeapConfig::near_limit`, H23); the next commit checks the new
    /// value. A limit below the committed bytes stops new commits without decommitting.
    pub(crate) fn set_max_committed(&mut self, max_committed: usize) {
        self.max_committed = max_committed;
    }

    /// Counts `n` bytes that lie outside the reservation as committed ([`crate::Heap::commit_outside`]).
    /// Evicts cached pages if the limit needs it. False, and nothing counted, if the limit has no
    /// room.
    ///
    /// WARM-PAGES compares `committed` with the two peaks, so they move with the outside bytes: the
    /// heap keeps the pages that it would keep without them.
    pub(crate) fn commit_outside(&mut self, n: usize) -> bool {
        if !self.make_room(n) {
            return false;
        }
        self.committed += n;
        self.outside += n;
        self.cycle_peak += n;
        self.keep_peak += n;
        true
    }

    /// Gives idle pages (kept large ranges, then cached pages) back until `n` more bytes fit the
    /// commit limit. False, and nothing given back, if they never do.
    fn make_room(&mut self, n: usize) -> bool {
        if self.used_bytes().saturating_add(n) > self.max_committed {
            return false;
        }
        let over = |m: &Memory| m.committed.saturating_add(n) > m.max_committed;
        while over(self) && self.release_smallest_kept() {}
        self.evict_cached_while(over);
        debug_assert!(!over(self), "the check above leaves enough idle pages");
        true
    }

    /// Takes `n` bytes of [`Memory::commit_outside`] back.
    pub(crate) fn release_outside(&mut self, n: usize) {
        self.committed -= n;
        self.outside -= n;
        // A trim has made them 0.
        self.cycle_peak = self.cycle_peak.saturating_sub(n);
        self.keep_peak = self.keep_peak.saturating_sub(n);
    }

    /// `n` bytes in use stay in use as long as the heap ([`crate::Heap::never_dies`]).
    pub(crate) fn outlast(&mut self, n: usize) {
        self.lasting += n;
    }

    /// All bytes of [`Memory::outlast`].
    pub(crate) fn lasting_bytes(&self) -> usize {
        self.lasting
    }

    pub(crate) fn os_page(&self) -> usize {
        self.os_page
    }

    /// True if `addr` lies in a chunk that was ever used. One subtract and one compare.
    #[inline]
    pub(crate) fn in_use_range(&self, addr: usize) -> bool {
        addr.wrapping_sub(self.base_addr()) < self.chunks.len() * PAGE_SIZE
    }

    /// True if `addr` lies inside the reservation.
    #[inline]
    pub(crate) fn contains(&self, addr: usize) -> bool {
        addr.wrapping_sub(self.base_addr()) < self.size
    }

    /// Bytes currently held in the free small-page cache (a subset of `committed_bytes`).
    pub(crate) fn cached_bytes(&self) -> usize {
        self.cached.len() * PAGE_SIZE
    }

    /// Ordinary small pages currently in use (including pages still queued for sweeping).
    pub(crate) fn small_pages_count(&self) -> usize {
        self.small
    }

    /// The bytes of all small pages in use, the shape pages too: [`Memory::small_pages`] without its walk.
    pub(crate) fn small_bytes(&self) -> usize {
        let pages = self.small + self.shape_next - self.shape_free.len();
        debug_assert_eq!(pages, self.small_pages().count());
        pages * PAGE_SIZE
    }

    /// Upper bound on cached small-page bytes that freeing ordinary small pages can reach under the
    /// current `cache_cap.max_pages` and `keep_peak` (`Memory::free_small_page`).
    pub(crate) fn max_cacheable_bytes(&self) -> usize {
        (self.cache_cap.max_pages * PAGE_SIZE).max(self.keep_peak.saturating_sub(self.outside))
    }

    /// Bytes in use: every committed byte (small pages with dead cells that no sweep reached yet,
    /// shape pages and large objects too) but the cached pages and the kept large ranges.
    pub(crate) fn used_bytes(&self) -> usize {
        self.committed - self.cached_bytes() - self.kept.bytes
    }

    /// WARM-PAGES: called after each step that raises [`Memory::used_bytes`].
    #[inline]
    fn note_used(&mut self) {
        self.cycle_peak = self.cycle_peak.max(self.used_bytes());
    }

    /// WARM-PAGES, at an automatic GC, before its sweep: the keep peak for the next cycle (module
    /// doc). [`Memory::set_max_cached_pages`] comes after it and evicts by the new values.
    pub(crate) fn update_keep_peak(&mut self) {
        let (keep, cycle) = (self.keep_peak, self.cycle_peak);
        let keep = keep.max(cycle) - keep.saturating_sub(cycle) / KEEP_DECAY;
        self.keep_peak = keep.min(MAX_KEEP_PEAK);
        // The outside bytes and the lasting ones are in `keep`, and the bound is one of the pages that the
        // heap can use again.
        let bound = MAX_KEEP_PEAK + self.outside + self.lasting;
        self.keep_peak = self.keep_peak.max(keep.min(bound));
        self.cycle_peak = self.used_bytes();
    }

    /// An explicit GC, or no memory left: keeps [`MIN_CACHED_FREE_PAGES`] cached pages, now and
    /// for the pages that the next sweep frees, until the next automatic GC.
    pub(crate) fn trim_cache(&mut self) {
        self.keep_peak = 0;
        self.cycle_peak = 0;
        self.set_max_cached_pages(MIN_CACHED_FREE_PAGES);
    }

    /// Updates the small-page cache cap (at least `MIN_CACHED_FREE_PAGES`), resets per-cycle LOS
    /// byte accounting, and immediately decommits highest-index cached pages above the new cap
    /// (not below the keep peak).
    ///
    /// PAGE-BUDGET: the cap has no upper bound of its own. The caller gives the pages of the next GC
    /// budget, and the program fills them before the next GC in any case:
    ///
    /// ```text
    ///   512 MB alive, the budget is half of it:   GC ... 256 MB of new cells ... GC ... 256 MB ... GC
    ///   a cap of 64 MiB      each GC gives 192 MB to the OS, and the cells after it fault them in again
    ///   the budget as cap    the pages stay; the peak is the same, because it is the one before a GC
    /// ```
    pub(crate) fn set_max_cached_pages(&mut self, cap: usize) {
        self.cache_cap.reset(cap);
        self.evict_over_cap();
    }

    /// An idle heap ([`IDLE_CACHED_PAGES`]): the highest cached pages above `pages` go to the OS. The
    /// caps stay, so the next work gets its pages as before.
    pub(crate) fn release_cached_down_to(&mut self, pages: usize) {
        self.evict_cached_while(|m| m.cached.len() > pages);
    }

    /// Decommits highest-index cached pages while they are above both the page cap and the keep
    /// peak, and kept large ranges above the keep peak (but the biggest).
    fn evict_over_cap(&mut self) {
        self.evict_cached_while(|m| {
            m.cached.len() > m.cache_cap.max_pages && m.committed > m.keep_peak
        });
        self.release_kept_above_peak(0, 1);
        self.check_kept_bound(0);
    }

    /// How often the heap took memory from the OS (tests).
    #[cfg(test)]
    pub(crate) fn commits(&self) -> usize {
        self.commits
    }

    #[cfg(test)]
    pub(crate) fn cached_pages(&self) -> usize {
        self.cached.len()
    }

    #[cfg(test)]
    pub(crate) fn max_cached_pages(&self) -> usize {
        self.cache_cap.max_pages
    }

    #[inline]
    pub(crate) fn chunk_index(&self, addr: usize) -> Option<usize> {
        let off = addr.wrapping_sub(self.base_addr());
        (off < self.chunks.len() * PAGE_SIZE).then_some(off / PAGE_SIZE)
    }

    pub(crate) fn chunk(&self, idx: usize) -> Chunk {
        self.chunks[idx]
    }

    /// Pointer to `addr`, with the provenance of the reservation.
    #[inline]
    pub(crate) fn ptr(&self, addr: usize) -> NonNull<u8> {
        debug_assert!(self.contains(addr), "{addr:#x} outside the heap");
        // SAFETY: `addr` is inside the reservation (checked in debug; every caller derives it
        // from a chunk or cell of this heap), so the offset stays in bounds and is not null.
        unsafe { self.base.add(addr - self.base_addr()) }
    }

    pub(crate) fn chunk_base(&self, idx: usize) -> NonNull<u8> {
        self.ptr(self.base_addr() + idx * PAGE_SIZE)
    }

    pub(crate) fn page(&self, idx: usize) -> Page {
        debug_assert_eq!(self.chunks[idx], Chunk::Small);
        // SAFETY: chunk `idx` is a committed small page.
        unsafe { Page::from_base(self.chunk_base(idx)) }
    }

    /// Every chunk index in state `Small`.
    pub(crate) fn small_pages(&self) -> impl Iterator<Item = usize> + '_ {
        self.chunks
            .iter()
            .enumerate()
            .filter(|(_, c)| **c == Chunk::Small)
            .map(|(i, _)| i)
    }

    /// Every chunk index in state `LargeHead`.
    pub(crate) fn large_heads(&self) -> impl Iterator<Item = usize> + '_ {
        self.chunks
            .iter()
            .enumerate()
            .filter(|(_, c)| matches!(c, Chunk::LargeHead { .. }))
            .map(|(i, _)| i)
    }

    fn commit(&mut self, idx: usize, len: usize) -> bool {
        #[cfg(test)]
        if test_commit_fail::take() {
            return false;
        }
        #[cfg(test)]
        {
            self.commits += 1;
        }
        #[cfg(not(miri))]
        {
            if self
                .cage
                .heap()
                .commit(idx * PAGE_SIZE, len.next_multiple_of(self.os_page))
                .is_err()
            {
                return false;
            }
        }
        #[cfg(miri)]
        let _ = (idx, len);
        true
    }

    /// Takes the new pages of a large object or of an image from the OS in one call, before they are written
    /// ([`ep9_platform::Reservation::populate`]). Below 32 KiB the call costs as much as the page faults
    /// (measured); above 1 MiB the pages would leave the caches before they are written (est.).
    pub(crate) fn populate(&self, idx: usize, len: usize) {
        #[cfg(not(miri))]
        if (32 << 10..=1 << 20).contains(&len) {
            self.cage
                .heap()
                .populate(idx * PAGE_SIZE, len.next_multiple_of(self.os_page));
        }
        #[cfg(miri)]
        let _ = (idx, len);
    }

    /// # Safety
    /// No live reference or pointer that will be dereferenced points into the range.
    unsafe fn decommit(&mut self, idx: usize, len: usize) {
        // SAFETY: caller contract.
        unsafe { self.give_back(idx * PAGE_SIZE, len.next_multiple_of(self.os_page)) };
    }

    /// Gives the pages of a byte range of the reservation to the OS. The next commit of it gives pages
    /// that hold 0, but see [`Memory::new_pages_hold_zeros`].
    ///
    /// Linux refuses the decommit when the process has as many mappings as it may have, and a heap with
    /// tens of thousands of large objects comes there: a decommit in the middle of a mapping makes one
    /// more. Then the pages go without a new mapping.
    ///
    /// # Safety
    /// No live reference or pointer that will be dereferenced points into the range. Both values are
    /// multiples of the OS page.
    unsafe fn give_back(&mut self, offset: usize, len: usize) {
        if !self.huge.is_empty() {
            // SAFETY: caller contract.
            unsafe { self.split_groups(offset, len) };
        }
        #[cfg(not(miri))]
        {
            #[cfg(test)]
            let refused = test_decommit_fail::get;
            #[cfg(not(test))]
            let refused = || 0;
            let heap = self.cage.heap();
            let mut gone = false;
            if refused() < 1 {
                // SAFETY: caller contract.
                let r = unsafe { heap.decommit(offset, len) };
                let wrong = |e: &std::io::Error| e.kind() == std::io::ErrorKind::InvalidInput;
                debug_assert!(!r.as_ref().is_err_and(wrong), "a wrong range: {r:?}");
                gone = r.is_ok();
            }
            if !gone && refused() < 2 {
                // SAFETY: caller contract.
                gone = unsafe { heap.discard(offset, len) }.is_ok();
            }
            self.stale_pages |= !gone;
        }
        #[cfg(miri)]
        {
            // SAFETY: the range is inside the reservation and unused (caller contract).
            unsafe {
                self.ptr(self.base_addr() + offset)
                    .as_ptr()
                    .write_bytes(0, len)
            };
        }
    }

    /// True if each byte of a range that [`Memory::alloc_large`] gives is 0: the OS took back all pages
    /// that the heap gave it.
    pub(crate) fn new_pages_hold_zeros(&self) -> bool {
        !self.stale_pages
    }

    /// Takes one chunk for a small page and commits it. The caller writes the page header.
    pub(crate) fn alloc_small_page(&mut self) -> Option<usize> {
        if self.cached.is_empty() {
            self.kept_large_to_pages();
        }
        // A cached chunk is already committed: it needs no commit and cannot pass the limit.
        if let Some(i) = self.cached.pop_first() {
            debug_assert_eq!(self.chunks[i as usize], Chunk::Free { committed: true });
            self.free.remove(&i);
            self.chunks[i as usize] = Chunk::Small;
            self.small += 1;
            self.note_used();
            return Some(i as usize);
        }
        let (idx, pushed) = match self.free.first().copied() {
            Some(i) => (i as usize, false),
            None => {
                if self.chunks.len() >= self.max_chunks() {
                    return None;
                }
                self.chunks.push(Chunk::Free { committed: false });
                (self.chunks.len() - 1, true)
            }
        };
        debug_assert_eq!(self.chunks[idx], Chunk::Free { committed: false });
        let before = self.committed;
        if !self.make_room(PAGE_SIZE) || !self.commit(idx, PAGE_SIZE) {
            if pushed {
                self.chunks.pop();
            }
            return None;
        }
        self.committed += PAGE_SIZE;
        self.check_kept_bound(before);
        self.free.remove(&(idx as u32));
        self.chunks[idx] = Chunk::Small;
        self.small += 1;
        self.note_used();
        Some(idx)
    }

    /// Takes the lowest free chunk of the shape region for a shape page and commits it. The
    /// caller writes the page header. `None` when the region is full or the commit limit
    /// is reached; cached ordinary pages are evicted first, so the cache never causes it.
    pub(crate) fn alloc_shape_page(&mut self) -> Option<usize> {
        let idx = match self.shape_free.first() {
            Some(&i) => i as usize,
            None if self.shape_next < self.shape_chunks => self.shape_next,
            None => return None,
        };
        debug_assert_eq!(self.chunks[idx], Chunk::Free { committed: false });
        self.release_kept_above_peak(PAGE_SIZE, 0);
        if !self.make_room(PAGE_SIZE) || !self.commit(idx, PAGE_SIZE) {
            return None;
        }
        self.committed += PAGE_SIZE;
        if idx == self.shape_next {
            self.shape_next += 1;
        } else {
            self.shape_free.remove(&(idx as u32));
        }
        self.chunks[idx] = Chunk::Small;
        self.note_used();
        self.evict_over_cap();
        Some(idx)
    }

    /// Returns a swept, empty small page. It stays committed while the cache has room, or while
    /// the committed bytes are at most the keep peak (module doc). A shape page goes back to the
    /// shape region, decommitted.
    pub(crate) fn free_small_page(&mut self, idx: usize) {
        debug_assert_eq!(self.chunks[idx], Chunk::Small);
        self.page(idx).header().remembered.release();
        if self.is_shape_chunk(idx) {
            // SAFETY: the page holds no live cell (the sweep found none), and the heap keeps no
            // pointer into a free chunk.
            unsafe { self.decommit(idx, PAGE_SIZE) };
            self.committed -= PAGE_SIZE;
            self.chunks[idx] = Chunk::Free { committed: false };
            self.shape_free.insert(idx as u32);
            return;
        }
        self.small -= 1;
        if self.cached.len() < self.cache_cap.max_pages || self.committed <= self.keep_peak {
            self.cached.insert(idx as u32);
            self.chunks[idx] = Chunk::Free { committed: true };
        } else {
            // SAFETY: the page holds no live cell (the sweep found none), and the heap keeps no
            // pointer into a free chunk.
            unsafe { self.decommit(idx, PAGE_SIZE) };
            self.committed -= PAGE_SIZE;
            self.chunks[idx] = Chunk::Free { committed: false };
            self.note_bare(idx);
        }
        self.free.insert(idx as u32);
    }

    /// The free chunk `idx` has no pages any more ([`Memory::bare_from`]).
    #[inline]
    fn note_bare(&mut self, idx: usize) {
        self.bare_from = self.bare_from.min(idx as u32);
    }

    /// The free chunks with no pages, upwards. (A chunk of a kept large range is in no free set.)
    fn bare(&self) -> impl Iterator<Item = &u32> {
        debug_assert!(
            (self.free.range(..self.bare_from)).all(|i| self.cached.contains(i)),
            "a free chunk with no pages lies below {}",
            self.bare_from
        );
        let bare = |i: &&u32| self.chunks[**i as usize] == Chunk::Free { committed: false };
        self.free.range(self.bare_from..).filter(bare)
    }

    /// Moves [`Memory::bare_from`] past the lowest cached chunks so repeated searches skip them.
    fn advance_bare_from(&mut self) {
        let first = self.bare().next().copied();
        self.bare_from = first.unwrap_or(self.chunks.len() as u32);
    }

    /// Takes `n` consecutive chunks for a large object and commits the first `commit` bytes.
    pub(crate) fn alloc_large(&mut self, n: usize, commit: usize) -> Option<usize> {
        // Not in the cached chunks: they wait for small pages, some of them in a huge page. Only a full
        // reservation takes them too.
        self.advance_bare_from();
        let start = self
            .free_run(n, 1, self.bare())
            .or_else(|| self.free_run(n, 1, self.free.iter()))?;
        self.take_large(start, n, commit)
    }

    /// [`Memory::alloc_large`] for an object whose bytes are all written at once. One of 2 MiB or more
    /// starts at a multiple of 2 MiB and gets huge pages (LARGE-HUGE, `memory/group.rs`).
    pub(crate) fn alloc_large_written(&mut self, n: usize, commit: usize) -> Option<usize> {
        // Not where the OS gives none: the start alone keeps a string from the place of an older one (17 to 24 MB:
        // 16% more memory at the peak).
        let aligned = if commit >= GROUP_BYTES && has_huge_pages() {
            self.advance_bare_from();
            self.free_run(n, GROUP, self.bare())
        } else {
            None
        };
        let Some(start) = aligned else {
            return self.alloc_large(n, commit);
        };
        self.take_large(start, n, commit)?;
        self.advise_large(start, commit);
        Some(start)
    }

    /// Makes `n` free chunks from `start` on a large object and commits its first `commit` bytes. The run
    /// may go past the last known chunk, or start behind it.
    fn take_large(&mut self, start: usize, n: usize, commit: usize) -> Option<usize> {
        debug_assert!(n >= 1 && commit <= n * PAGE_SIZE);
        let commit = commit.next_multiple_of(self.os_page);
        // Cached chunks count as committed. Check the limit as if every cached chunk were
        // decommitted, then decommit the ones in the run, if any (they are recommitted as part of
        // the object), evict highest-index cached pages above the floor to offset cumulative LOS
        // commits in this GC cycle (none while the commit stays within the keep peak: the program
        // used that many bytes before), and evict any more that `max_committed` needs.
        if self.used_bytes() + commit > self.max_committed {
            return None;
        }
        let before = self.committed;
        self.release_kept_above_peak(commit, 0);
        let new_los_bytes = self.cache_cap.los_bytes.saturating_add(commit);
        let target_offset_pages = new_los_bytes.div_ceil(PAGE_SIZE);
        let new_max_pages = self
            .cache_cap
            .base_pages
            .saturating_sub(target_offset_pages)
            .max(MIN_CACHED_FREE_PAGES);
        let cached = self.cached.len();
        while let Some(&i) = self.cached.range(start as u32..(start + n) as u32).next() {
            self.evict_cached(i);
        }
        // How many pages the cache has when the offset is paid.
        let paid = cached
            .saturating_add(self.cache_cap.los_evicted_pages)
            .saturating_sub(target_offset_pages);
        self.evict_cached_while(|m| {
            m.cached.len() > paid.min(new_max_pages).max(MIN_CACHED_FREE_PAGES)
                && m.committed + commit > m.keep_peak
        });
        let room = self.make_room(commit);
        debug_assert!(room, "checked above");
        let evicted_pages = self
            .cache_cap
            .los_evicted_pages
            .saturating_add(cached - self.cached.len());
        let old_len = self.chunks.len();
        while self.chunks.len() < start + n {
            self.chunks.push(Chunk::Free { committed: false });
        }
        if !self.commit(start, commit) {
            self.chunks.truncate(old_len);
            self.cache_cap.los_evicted_pages = evicted_pages;
            return None;
        }
        // The chunks between the last known one and the start.
        if old_len < start {
            self.free.extend((old_len..start).map(|i| i as u32));
            self.note_bare(old_len);
        }
        self.committed += commit;
        self.check_kept_bound(before);
        // Record cumulative LOS commit bytes and lower `max_pages` (down to the floor) so a
        // deferred/concurrent sweep cannot refill the cache on top of LOS commits. Any shortfall
        // when `cached` was already at or below the floor is handed off to `max_pages`, so credit
        // `target_offset_pages` to avoid double-evicting on later sub-page LOS commits.
        self.cache_cap.los_bytes = new_los_bytes;
        self.cache_cap.los_evicted_pages = evicted_pages.max(target_offset_pages);
        self.cache_cap.max_pages = new_max_pages;
        debug_assert!(
            self.cached.len() <= self.cache_cap.max_pages || self.committed <= self.keep_peak
        );
        for i in start..start + n {
            self.free.remove(&(i as u32));
            self.chunks[i] = if i == start {
                Chunk::LargeHead { chunks: n as u32 }
            } else {
                Chunk::LargeTail { head: start as u32 }
            };
        }
        self.note_used();
        Some(start)
    }

    /// The lowest run of `n` chunks in `free`, which goes up, from a multiple of `align` on. A run that
    /// reaches the last known chunk may go past it. `None`: the reservation has no room for it.
    fn free_run<'a>(
        &self,
        n: usize,
        align: usize,
        free: impl Iterator<Item = &'a u32>,
    ) -> Option<usize> {
        // The run that is open: from `start` (in it, or past its end) to `next`.
        let (mut start, mut next) = (0, usize::MAX);
        for &f in free {
            let f = f as usize;
            if f != next {
                start = f.next_multiple_of(align);
            }
            next = f + 1;
            if start + n <= next {
                return Some(start);
            }
        }
        let len = self.chunks.len();
        if next != len {
            start = len.next_multiple_of(align);
        }
        (start + n <= self.max_chunks()).then_some(start)
    }

    /// Decommits the highest cached chunks while `more` holds. They stay free. Neighbours go in one
    /// call, so a huge page that goes as a whole is not split.
    fn evict_cached_while(&mut self, more: impl Fn(&Memory) -> bool) {
        let mut run = 0..0;
        while more(self) {
            let Some(i) = self.cached.pop_last() else {
                break;
            };
            debug_assert_eq!(self.chunks[i as usize], Chunk::Free { committed: true });
            self.chunks[i as usize] = Chunk::Free { committed: false };
            self.committed -= PAGE_SIZE;
            let i = i as usize;
            self.note_bare(i);
            if i + 1 != run.start {
                // SAFETY: the chunks are free: they hold no live cell and nothing points into them.
                unsafe { self.decommit_chunks(run) };
                run = i..i + 1;
            }
            run.start = i;
        }
        // SAFETY: as above.
        unsafe { self.decommit_chunks(run) };
    }

    /// [`Memory::decommit`] for whole chunks, or none.
    ///
    /// # Safety
    /// As [`Memory::decommit`].
    unsafe fn decommit_chunks(&mut self, run: std::ops::Range<usize>) {
        if !run.is_empty() {
            // SAFETY: caller contract.
            unsafe { self.decommit(run.start, run.len() * PAGE_SIZE) };
        }
    }

    /// Decommits a cached chunk. It stays free.
    fn evict_cached(&mut self, i: u32) {
        let was_cached = self.cached.remove(&i);
        debug_assert!(was_cached && self.chunks[i as usize] == Chunk::Free { committed: true });
        // SAFETY: a free chunk holds no live cell and nothing points into it.
        unsafe { self.decommit(i as usize, PAGE_SIZE) };
        self.committed -= PAGE_SIZE;
        self.chunks[i as usize] = Chunk::Free { committed: false };
        self.note_bare(i as usize);
    }

    /// Frees a large object: decommits its `committed` bytes and frees its chunks.
    ///
    /// # Safety
    /// No live reference or pointer that will be dereferenced points into the object.
    pub(crate) unsafe fn free_large(&mut self, idx: usize, committed: usize) {
        let Chunk::LargeHead { chunks } = self.chunks[idx] else {
            panic!("chunk {idx} is not a large object head");
        };
        let committed = committed.next_multiple_of(self.os_page);
        // SAFETY: chunk `idx` is the committed head of a large object.
        let large = unsafe { Large::from_base(self.chunk_base(idx)) };
        crate::remembered::release_cards(large.header());
        // SAFETY: caller contract.
        unsafe { self.decommit(idx, committed) };
        self.committed -= committed;
        self.note_bare(idx);
        for i in idx..idx + chunks as usize {
            self.chunks[i] = Chunk::Free { committed: false };
            self.free.insert(i as u32);
        }
    }
}

/// Adaptive small-page cache cap and per-cycle cumulative LOS offset accounting.
struct PageCacheCap {
    /// Target cap set by the last GC (at least `MIN_CACHED_FREE_PAGES`).
    base_pages: usize,
    /// Effective cap after subtracting cumulative LOS commits in this GC cycle.
    max_pages: usize,
    /// Cumulative OS-rounded LOS bytes committed in this GC cycle.
    los_bytes: usize,
    /// Cumulative offset pages already paid (via eviction or `max_pages` reduction) in this cycle.
    los_evicted_pages: usize,
}

impl PageCacheCap {
    const fn new() -> Self {
        Self {
            base_pages: MIN_CACHED_FREE_PAGES,
            max_pages: MIN_CACHED_FREE_PAGES,
            los_bytes: 0,
            los_evicted_pages: 0,
        }
    }

    fn reset(&mut self, cap: usize) {
        let cap = cap.max(MIN_CACHED_FREE_PAGES);
        self.base_pages = cap;
        self.max_pages = cap;
        self.los_bytes = 0;
        self.los_evicted_pages = 0;
    }
}

/// The shape-space rules of [`crate::HeapConfig::shape_space_bytes`] that do not need the
/// reservation: 0 (off), or a power of two from 1 MiB to 4 GiB and at most the cage size. Outside
/// Miri the cage must be aligned to at least 4 GiB, so a ShapeId (the offset from the cage base)
/// is also the low 32 bits of the shape's address (JSC StructureID). Miri's stand-in
/// reservation is aligned to 256 KiB only, so Miri skips that rule; ids still use the subtract.
pub(crate) fn check_shape_space(
    cage: &ep9_platform::CageConfig,
    shape_bytes: usize,
) -> Result<(), HeapError> {
    if shape_bytes == 0 {
        return Ok(());
    }
    if !shape_bytes.is_power_of_two() || !(MIN_SHAPE_SPACE..=MAX_SHAPE_SPACE).contains(&shape_bytes)
    {
        return Err(HeapError::Config(
            "shape_space_bytes must be 0 or a power of two from 1 MiB to 4 GiB",
        ));
    }
    if shape_bytes > cage.cage_size {
        return Err(HeapError::Config(
            "shape_space_bytes is larger than the cage",
        ));
    }
    #[cfg(not(miri))]
    if cage.align < SHAPE_CAGE_ALIGN {
        return Err(HeapError::Config(
            "a shape space needs cage.align >= 4 GiB (a ShapeId is the low 32 bits of an address)",
        ));
    }
    Ok(())
}

/// Smallest non-zero shape space.
pub(crate) const MIN_SHAPE_SPACE: usize = 1 << 20;
/// Largest shape space: every offset fits a u32 ShapeId.
pub(crate) const MAX_SHAPE_SPACE: usize = 1 << 32;
/// Cage alignment that a shape space needs outside Miri.
#[cfg_attr(miri, allow(dead_code))]
pub(crate) const SHAPE_CAGE_ALIGN: usize = 1 << 32;

const _: () = assert!(MIN_SHAPE_SPACE.is_multiple_of(PAGE_SIZE));

impl Drop for Memory {
    fn drop(&mut self) {
        // The S1 lists and card tables are Rust memory (remembered.rs).
        for idx in self.small_pages() {
            self.page(idx).header().remembered.release();
        }
        for idx in self.large_heads() {
            // SAFETY: chunk `idx` is the committed head of a large object.
            let large = unsafe { Large::from_base(self.chunk_base(idx)) };
            crate::remembered::release_cards(large.header());
        }
        // SAFETY: `base` came from `alloc_zeroed(self.layout)` in `reserve`.
        #[cfg(miri)]
        unsafe {
            std::alloc::dealloc(self.base.as_ptr(), self.layout)
        }
    }
}

#[cfg(test)]
pub(crate) mod test_commit_fail {
    use core::cell::Cell;

    std::thread_local! {
        static FAIL_ONCE: Cell<bool> = const { Cell::new(false) };
    }

    pub(crate) fn take() -> bool {
        FAIL_ONCE.replace(false)
    }

    /// Runs `f` with the next `Memory::commit` call failing once; always clears on exit/unwind.
    pub(crate) fn once<R>(f: impl FnOnce() -> R) -> R {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                FAIL_ONCE.set(false);
            }
        }
        FAIL_ONCE.set(true);
        let _guard = Reset;
        f()
    }
}

/// Decommits that the OS refuses, as at the limit of the mappings.
#[cfg(all(test, not(miri)))]
pub(crate) mod test_decommit_fail {
    use core::cell::Cell;

    std::thread_local! {
        static REFUSED: Cell<u8> = const { Cell::new(0) };
    }

    pub(crate) fn get() -> u8 {
        REFUSED.get()
    }

    /// Runs `f` with the decommits of this thread refused (1), or also the way around them (2).
    pub(crate) fn with<R>(refused: u8, f: impl FnOnce() -> R) -> R {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                REFUSED.set(0);
            }
        }
        REFUSED.set(refused);
        let _guard = Reset;
        f()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn small_config() -> ep9_platform::CageConfig {
        ep9_platform::CageConfig {
            cage_size: 16 * PAGE_SIZE,
            code_range_size: 0,
            ..ep9_platform::CageConfig::default()
        }
    }

    /// H07-Q6: a heap's cage has no code range (code goes to `CodeRange::process()`), with an
    /// explicit `code_range_size: 0` and with the default config.
    #[cfg(not(miri))]
    #[test]
    fn heap_new_reserves_no_code_range() {
        // A fixed slot far from where the OS puts its own mappings (low on macOS, near 2^47 on
        // Linux), so only this cage can be there.
        let small = crate::HeapConfig {
            cage: ep9_platform::CageConfig {
                seed: Some(3001),
                ..small_config()
            },
            ..crate::HeapConfig::default()
        };
        for (config, small) in [(small, true), (crate::HeapConfig::default(), false)] {
            let heap = crate::Heap::new(config).unwrap();
            let inner = heap.inner.borrow();
            let cage = &inner.mem.cage;
            assert!(cage.code_range().is_none(), "{:?}", cage.config());
            assert_eq!(cage.config().code_range_size, 0);
            if small {
                // The 4 MiB cage ends inside its 4 GiB slot, where no other cage can start: the
                // bytes right after it are free.
                let end = cage.heap().end();
                let g = ep9_platform::allocation_granularity();
                let after = ep9_platform::Reservation::reserve_at(end, g).unwrap();
                assert!(after.is_some(), "nothing is reserved at {end:#x}");
            }
        }
    }

    #[test]
    fn rejects_unaligned_cage_size() {
        let c = ep9_platform::CageConfig {
            cage_size: PAGE_SIZE + 4096,
            ..ep9_platform::CageConfig::default()
        };
        assert!(matches!(
            Memory::new(&c, usize::MAX),
            Err(HeapError::Config(_))
        ));
    }

    #[test]
    fn chunks_small_and_large() {
        let mut m = Memory::new(&small_config(), usize::MAX).unwrap();
        assert!(m.base_addr().is_multiple_of(PAGE_SIZE));
        assert!((m.base_addr() as u64) < (1 << 47));
        let a = m.alloc_small_page().unwrap();
        let b = m.alloc_small_page().unwrap();
        assert_eq!((a, b), (0, 1));
        assert_eq!(m.committed_bytes(), 2 * PAGE_SIZE);
        // A 3-chunk object commits only what it needs.
        let l = m.alloc_large(3, PAGE_SIZE + 100).unwrap();
        assert_eq!(l, 2);
        assert_eq!(m.chunk(2), Chunk::LargeHead { chunks: 3 });
        assert_eq!(m.chunk(4), Chunk::LargeTail { head: 2 });
        assert_eq!(
            m.committed_bytes(),
            2 * PAGE_SIZE + (PAGE_SIZE + 100).next_multiple_of(m.os_page())
        );
        // Address lookup.
        let inside = m.base_addr() + 4 * PAGE_SIZE + 17;
        assert_eq!(m.chunk_index(inside), Some(4));
        assert_eq!(m.chunk_index(m.base_addr() + 5 * PAGE_SIZE), None);
        assert!(m.in_use_range(inside) && !m.in_use_range(m.base_addr() - 1));
        // Free the first page (cached, committed) and the large object (decommitted).
        m.free_small_page(a);
        assert_eq!(m.chunk(a), Chunk::Free { committed: true });
        // SAFETY: nothing points into the large object.
        unsafe { m.free_large(l, PAGE_SIZE + 100) };
        assert_eq!(m.committed_bytes(), 2 * PAGE_SIZE);
        // Reuse: lowest free chunk first; a 4-chunk run grows past the end.
        assert_eq!(m.alloc_small_page(), Some(0));
        let l2 = m.alloc_large(4, PAGE_SIZE).unwrap();
        assert_eq!(l2, 2, "chunks 2-4 are free and the run grows to 5");
        assert_eq!(m.high(), 6);
    }

    #[test]
    fn limits() {
        let mut m = Memory::new(&small_config(), 2 * PAGE_SIZE).unwrap();
        assert!(m.alloc_small_page().is_some());
        assert!(m.alloc_small_page().is_some());
        assert_eq!(m.alloc_small_page(), None, "committed-bytes limit");
        assert_eq!(m.high(), 2, "a failed allocation leaves no chunk behind");
        let mut m = Memory::new(&small_config(), usize::MAX).unwrap();
        let max = m.max_chunks();
        assert_eq!(m.alloc_large(max + 1, PAGE_SIZE), None, "reservation limit");
        assert!(m.alloc_large(max, PAGE_SIZE).is_some());
        assert_eq!(m.alloc_small_page(), None);
    }

    #[test]
    fn shape_region_chunks() {
        let region = 4 * PAGE_SIZE;
        let mut m = Memory::with_shape_space(&small_config(), usize::MAX, region).unwrap();
        assert_eq!((m.shape_bytes(), m.high()), (region, 4));
        assert!(m.is_shape_chunk(3) && !m.is_shape_chunk(4));
        // Ordinary chunks start after the region; region chunks come from its own cursor.
        assert_eq!(m.alloc_small_page(), Some(4));
        assert_eq!(m.alloc_shape_page(), Some(0));
        assert_eq!(m.alloc_shape_page(), Some(1));
        assert_eq!(m.alloc_large(2, PAGE_SIZE), Some(5));
        assert_eq!(m.chunk_index(m.base_addr() + 17), Some(0));
        assert_eq!(m.committed_bytes(), 3 * PAGE_SIZE + PAGE_SIZE);
        // A freed shape page is decommitted and goes back to the region, lowest first.
        m.free_small_page(0);
        assert_eq!(m.chunk(0), Chunk::Free { committed: false });
        assert_eq!(m.committed_bytes(), 3 * PAGE_SIZE);
        m.free_small_page(4);
        assert_eq!(
            m.chunk(4),
            Chunk::Free { committed: true },
            "ordinary page cached"
        );
        assert_eq!(m.alloc_small_page(), Some(4), "never a region chunk");
        assert_eq!(m.alloc_shape_page(), Some(0));
        assert_eq!(m.alloc_shape_page(), Some(2));
        assert_eq!(m.alloc_shape_page(), Some(3));
        assert_eq!(m.alloc_shape_page(), None, "region full");
        assert_eq!(m.alloc_small_page(), Some(7));
    }

    #[test]
    fn shape_pages_evict_cached_pages_under_the_limit() {
        let mut m = Memory::with_shape_space(&small_config(), PAGE_SIZE, 4 * PAGE_SIZE).unwrap();
        let s = m.alloc_small_page().unwrap();
        m.free_small_page(s);
        assert_eq!(m.committed_bytes(), PAGE_SIZE, "one cached page");
        assert_eq!(m.alloc_shape_page(), Some(0), "the cached page is evicted");
        assert_eq!(m.chunk(s), Chunk::Free { committed: false });
        assert_eq!(m.committed_bytes(), PAGE_SIZE);
        assert_eq!(m.alloc_shape_page(), None, "a real limit");
    }

    #[test]
    fn cached_pages_never_cause_out_of_memory() {
        let kib = 1024;
        let mut m = Memory::new(&small_config(), PAGE_SIZE + 128 * kib).unwrap();
        let l = m.alloc_large(1, 64 * kib).unwrap();
        let s = m.alloc_small_page().unwrap();
        assert_eq!((l, s), (0, 1));
        m.free_small_page(s);
        // SAFETY: nothing points into the large object.
        unsafe { m.free_large(l, 64 * kib) };
        assert_eq!(m.chunk(0), Chunk::Free { committed: false });
        assert_eq!(m.chunk(1), Chunk::Free { committed: true });
        assert_eq!(m.committed_bytes(), PAGE_SIZE);
        // A small page takes the cached chunk 1; committing chunk 0 would pass the limit.
        assert_eq!(m.alloc_small_page(), Some(1));
        assert_eq!(m.committed_bytes(), PAGE_SIZE);
        // A large object in chunk 0 evicts the cached chunk 1, which is outside its run.
        m.free_small_page(1);
        assert_eq!(m.alloc_large(1, 200 * kib), Some(0));
        assert_eq!(m.chunk(1), Chunk::Free { committed: false });
        let committed = (200 * kib).next_multiple_of(m.os_page());
        assert_eq!(m.committed_bytes(), committed);
        // Nothing left to evict: a real out-of-memory.
        assert_eq!(m.alloc_large(1, 200 * kib), None);
        assert_eq!(m.committed_bytes(), committed);
    }

    fn thirty_two_page_config() -> ep9_platform::CageConfig {
        ep9_platform::CageConfig {
            cage_size: 32 * PAGE_SIZE,
            code_range_size: 0,
            ..ep9_platform::CageConfig::default()
        }
    }

    #[test]
    fn adaptive_cache_bounds_and_trim() {
        let mut m = Memory::new(&thirty_two_page_config(), usize::MAX).unwrap();
        assert_eq!(m.max_cached_pages(), MIN_CACHED_FREE_PAGES);
        assert_eq!(m.cached_bytes(), 0);
        // At least the floor, and no upper bound (PAGE-BUDGET).
        m.set_max_cached_pages(0);
        assert_eq!(m.max_cached_pages(), MIN_CACHED_FREE_PAGES);
        m.set_max_cached_pages(5_000);
        assert_eq!(m.max_cached_pages(), 5_000);
        // Set cap to 24 pages, allocate 26, free all 26: 24 cached, 2 decommitted.
        m.set_max_cached_pages(24);
        assert_eq!(m.max_cached_pages(), 24);
        let pages: Vec<usize> = (0..26).map(|_| m.alloc_small_page().unwrap()).collect();
        for &p in &pages {
            m.free_small_page(p);
        }
        assert_eq!(m.cached_pages(), 24);
        assert_eq!(m.cached_bytes(), 24 * PAGE_SIZE);
        assert_eq!(m.committed_bytes(), 24 * PAGE_SIZE);
        for &p in &pages[..24] {
            assert_eq!(m.chunk(p), Chunk::Free { committed: true });
        }
        for &p in &pages[24..] {
            assert_eq!(m.chunk(p), Chunk::Free { committed: false });
        }
        // Trim back to the floor: highest-index chunks 16..24 are evicted immediately.
        m.set_max_cached_pages(MIN_CACHED_FREE_PAGES);
        assert_eq!(m.max_cached_pages(), MIN_CACHED_FREE_PAGES);
        assert_eq!(m.cached_pages(), MIN_CACHED_FREE_PAGES);
        assert_eq!(m.cached_bytes(), MIN_CACHED_FREE_PAGES * PAGE_SIZE);
        assert_eq!(m.committed_bytes(), MIN_CACHED_FREE_PAGES * PAGE_SIZE);
        for &p in &pages[..MIN_CACHED_FREE_PAGES] {
            assert_eq!(m.chunk(p), Chunk::Free { committed: true });
        }
        for &p in &pages[MIN_CACHED_FREE_PAGES..24] {
            assert_eq!(m.chunk(p), Chunk::Free { committed: false });
        }
    }

    /// PAGE-BUDGET: 75 MiB of garbage in each GC cycle, and a budget of 100 MiB. The pages stay, so the
    /// second cycle takes nothing from the OS. (With a cap of 64 MiB: 44 commits.)
    #[test]
    fn the_pages_of_a_large_budget_stay_for_the_next_cycle() {
        let config = ep9_platform::CageConfig {
            cage_size: 512 * PAGE_SIZE,
            code_range_size: 0,
            ..ep9_platform::CageConfig::default()
        };
        if cfg!(miri) {
            return; // the stand-in reservation has 32 chunks
        }
        let mut m = Memory::new(&config, usize::MAX).unwrap();
        let cycle = |m: &mut Memory| {
            let pages: Vec<usize> = (0..300).map(|_| m.alloc_small_page().unwrap()).collect();
            m.set_max_cached_pages(400);
            pages.into_iter().for_each(|p| m.free_small_page(p));
            (m.commits(), m.cached_pages(), m.committed_bytes())
        };
        let first = cycle(&mut m);
        assert_eq!((first.1, first.2), (300, 300 * PAGE_SIZE));
        assert_eq!(cycle(&mut m), first);
    }

    /// PAGE-BUDGET: the search for a large object does not read the cached chunks: there can be thousands of
    /// them, and they are the lowest ones. It gets the same place as before: the lowest free chunk with no
    /// pages, also after such a chunk comes up between the cached ones.
    #[test]
    #[cfg_attr(miri, ignore = "the stand-in reservation has 32 chunks")]
    fn a_large_object_does_not_search_the_cached_chunks() {
        let config = ep9_platform::CageConfig {
            cage_size: 512 * PAGE_SIZE,
            code_range_size: 0,
            ..ep9_platform::CageConfig::default()
        };
        let mut m = Memory::new(&config, usize::MAX).unwrap();
        m.set_max_cached_pages(400);
        let pages: Vec<usize> = (0..300).map(|_| m.alloc_small_page().unwrap()).collect();
        pages.into_iter().for_each(|p| m.free_small_page(p));
        // It takes a page of the cache back for itself, the highest one: that chunk is next.
        assert_eq!(m.alloc_large(1, PAGE_SIZE), Some(300));
        assert_eq!((m.bare_from, m.cached_pages()), (299, 299));
        assert_eq!(m.alloc_large(1, PAGE_SIZE), Some(299));
        assert_eq!(m.alloc_large(2, 2 * PAGE_SIZE), Some(301));
        m.evict_cached(7);
        assert_eq!(m.alloc_large(1, PAGE_SIZE), Some(7));
        // A 2 MiB aligned large object also moves `bare_from` past the cached prefix.
        m.keep_peak = usize::MAX / 2;
        assert_eq!(m.alloc_large_written(GROUP, GROUP_BYTES), Some(304));
        assert_eq!(m.bare_from, 295);
    }

    #[test]
    fn alloc_large_evicts_cached_pages_above_floor_to_offset_commit() {
        let mut m = Memory::new(&thirty_two_page_config(), usize::MAX).unwrap();
        // Reserve chunks 0..8 as an uncached free run by allocating and freeing an 8-chunk LOS.
        let hole = m.alloc_large(8, PAGE_SIZE).unwrap();
        assert_eq!(hole, 0);
        // Allocate 22 ordinary pages in chunks 8..30, then free all 22 into the cache.
        let pages: Vec<usize> = (0..22).map(|_| m.alloc_small_page().unwrap()).collect();
        assert_eq!(pages[0], 8);
        // SAFETY: nothing points into `hole`.
        unsafe { m.free_large(hole, PAGE_SIZE) };
        m.set_max_cached_pages(24);
        for &p in &pages {
            m.free_small_page(p);
        }
        assert_eq!(m.cached_pages(), 22);
        let committed_before = m.committed_bytes();
        // A 2-chunk LOS in uncached chunks 0..2 commits PAGE_SIZE + 100 (> 1 page, <= 2 pages):
        // evicts 2 highest cached chunks (29 and 28) to offset the commit.
        let l1 = m.alloc_large(2, PAGE_SIZE + 100).unwrap();
        assert_eq!(l1, 0);
        assert_eq!(m.cached_pages(), 20);
        assert_eq!(m.chunk(29), Chunk::Free { committed: false });
        assert_eq!(m.chunk(28), Chunk::Free { committed: false });
        assert_eq!(m.chunk(27), Chunk::Free { committed: true });
        assert!(
            m.committed_bytes() <= committed_before,
            "LOS commit must not stack on top of expanded cache"
        );
        // A 6-chunk LOS in uncached chunks 2..8 commits 6 * PAGE_SIZE: evicts only the 4 pages
        // above the 16-page floor (27, 26, 25, 24) and stops at MIN_CACHED_FREE_PAGES.
        let l2 = m.alloc_large(6, 6 * PAGE_SIZE).unwrap();
        assert_eq!(l2, 2);
        assert_eq!(m.cached_pages(), MIN_CACHED_FREE_PAGES);
        assert_eq!(m.chunk(24), Chunk::Free { committed: false });
        assert_eq!(m.chunk(23), Chunk::Free { committed: true });
        // SAFETY: nothing points into `l1` or `l2`.
        unsafe {
            m.free_large(l1, PAGE_SIZE + 100);
            m.free_large(l2, 6 * PAGE_SIZE);
        }
    }

    /// Chunks 0..22 are all cached. With room after them a large object goes there and evicts the two
    /// highest ones. In a full reservation it takes the lowest run of cached chunks, and these two pay
    /// the offset.
    #[test]
    fn alloc_large_takes_cached_chunks_only_in_a_full_reservation() {
        for (chunks, at, evicted) in [(32, 22, [20, 21]), (23, 0, [0, 1])] {
            let config = ep9_platform::CageConfig {
                cage_size: chunks * PAGE_SIZE,
                ..thirty_two_page_config()
            };
            let mut m = Memory::new(&config, usize::MAX).unwrap();
            m.set_max_cached_pages(24);
            let pages: Vec<usize> = (0..22).map(|_| m.alloc_small_page().unwrap()).collect();
            for &p in &pages {
                m.free_small_page(p);
            }
            let committed_before = m.committed_bytes();
            let l = m.alloc_large(2, PAGE_SIZE + 100).unwrap();
            assert_eq!(l, at);
            for p in pages {
                let stays = m.chunk(p) == Chunk::Free { committed: true };
                assert_eq!(stays, !evicted.contains(&p), "{chunks} chunks, chunk {p}");
            }
            assert!(m.committed_bytes() <= committed_before);
            // SAFETY: nothing points into `l`.
            unsafe { m.free_large(l, PAGE_SIZE + 100) };
        }
    }

    /// 16 MiB: more pages than the least page cap keeps. Under Miri the stand-in reservation has
    /// 32 chunks, so these tests do not run there.
    #[cfg(not(miri))]
    fn sixty_four_page_config() -> ep9_platform::CageConfig {
        ep9_platform::CageConfig {
            cage_size: 64 * PAGE_SIZE,
            code_range_size: 0,
            ..ep9_platform::CageConfig::default()
        }
    }

    /// An automatic GC with the least page cap: only the keep peak can keep more.
    #[cfg(not(miri))]
    fn auto_gc(m: &mut Memory) {
        m.update_keep_peak();
        m.set_max_cached_pages(MIN_CACHED_FREE_PAGES);
    }

    /// WARM-PAGES: after a GC all 40 pages of a burst stay, and the next burst commits nothing.
    /// Without the GC (no keep peak) 16 of them stay, as before.
    #[cfg(not(miri))]
    #[test]
    fn a_burst_of_pages_stays_committed_for_the_next_one() {
        for gc in [false, true] {
            let mut m = Memory::new(&sixty_four_page_config(), usize::MAX).unwrap();
            let burst = |m: &mut Memory| -> Vec<usize> {
                (0..40).map(|_| m.alloc_small_page().unwrap()).collect()
            };
            let pages = burst(&mut m);
            if gc {
                auto_gc(&mut m);
            }
            pages.iter().for_each(|&p| m.free_small_page(p));
            let stay = if gc { 40 } else { MIN_CACHED_FREE_PAGES };
            assert_eq!(m.cached_pages(), stay);
            assert_eq!(m.committed_bytes(), stay * PAGE_SIZE);
            assert_eq!(m.used_bytes(), 0);
            assert_eq!(burst(&mut m), pages, "the same chunks");
            assert_eq!(m.committed_bytes(), 40 * PAGE_SIZE, "never above the burst");
        }
    }

    /// WARM-PAGES: each GC cycle that does not use the room gives 1/12 of it back; the least page
    /// cap stays. A cycle that uses the pages again keeps them all.
    #[cfg(not(miri))]
    #[test]
    fn unused_warm_pages_go_back_in_steps() {
        let mut m = Memory::new(&sixty_four_page_config(), usize::MAX).unwrap();
        let mut pages: Vec<usize> = (0..40).map(|_| m.alloc_small_page().unwrap()).collect();
        for _ in 0..3 {
            auto_gc(&mut m);
            pages.drain(..).for_each(|p| m.free_small_page(p));
            assert_eq!(m.cached_pages(), 40, "each cycle used 40 pages");
            pages = (0..40).map(|_| m.alloc_small_page().unwrap()).collect();
        }
        auto_gc(&mut m);
        pages.drain(..).for_each(|p| m.free_small_page(p));
        // The cycle of the last GC started with 40 pages in use, so the first GC below keeps all.
        auto_gc(&mut m);
        assert_eq!(m.cached_pages(), 40);
        let mut want = 40 * PAGE_SIZE;
        let mut last = 40;
        // 40 * (11/12)^k, by hand: a faster fall gives the ranges of a loop back between two major GCs.
        let first = [36, 33, 30, 28, 25, 23];
        for k in 0..50 {
            auto_gc(&mut m);
            assert!(first.get(k).is_none_or(|&n| n == m.cached_pages()), "{k}");
            want -= want / KEEP_DECAY;
            assert_eq!(
                m.cached_pages(),
                (want / PAGE_SIZE).max(MIN_CACHED_FREE_PAGES),
                "GC {k}"
            );
            assert!(m.cached_pages() <= last);
            last = m.cached_pages();
        }
        assert_eq!(last, MIN_CACHED_FREE_PAGES);
    }

    /// WARM-PAGES: a large object evicts no page while the committed bytes stay within the keep
    /// peak, and evicts above it as before. An explicit GC (`trim_cache`) drops the keep peak,
    /// also for the pages that its sweep frees later.
    #[cfg(not(miri))]
    #[test]
    fn warm_pages_a_large_object_and_a_trim() {
        let mut m = Memory::new(&sixty_four_page_config(), usize::MAX).unwrap();
        // Chunks 0 to 7 stay free of warm pages: the large objects go there.
        let hole = m.alloc_large(8, 4 * PAGE_SIZE).unwrap();
        let pages: Vec<usize> = (0..40).map(|_| m.alloc_small_page().unwrap()).collect();
        // SAFETY: nothing points into `hole`.
        unsafe { m.free_large(hole, 4 * PAGE_SIZE) };
        auto_gc(&mut m);
        pages.iter().for_each(|&p| m.free_small_page(p));
        assert_eq!((m.cached_pages(), m.used_bytes()), (40, 0));
        // The peak was 40 pages and the 4 of the hole.
        let a = m.alloc_large(4, 4 * PAGE_SIZE).unwrap();
        assert_eq!(a, hole);
        assert_eq!(m.cached_pages(), 40, "44 pages: the peak");
        // The next 4 pages pass the peak: the highest warm pages go until the bytes are at it.
        let b = m.alloc_large(4, 4 * PAGE_SIZE).unwrap();
        assert_eq!(b, 4);
        assert_eq!(m.cached_pages(), 36);
        assert_eq!(m.chunk(47), Chunk::Free { committed: false });
        assert_eq!(m.committed_bytes(), 44 * PAGE_SIZE);

        let pages: Vec<usize> = (0..36).map(|_| m.alloc_small_page().unwrap()).collect();
        let committed = m.committed_bytes();
        m.trim_cache();
        assert_eq!(m.committed_bytes(), committed, "every page is in use");
        pages.iter().for_each(|&p| m.free_small_page(p));
        assert_eq!(m.cached_pages(), MIN_CACHED_FREE_PAGES);
        // SAFETY: nothing points into `a` or `b`.
        unsafe {
            m.free_large(a, 4 * PAGE_SIZE);
            m.free_large(b, 4 * PAGE_SIZE);
        }
    }

    /// WARM-PAGES under a commit limit: warm pages never cause out-of-memory. A small page takes
    /// one, a large object and a shape page evict them.
    #[cfg(not(miri))]
    #[test]
    fn warm_pages_make_room_under_the_limit() {
        let limit = 40 * PAGE_SIZE;
        let mut m =
            Memory::with_shape_space(&sixty_four_page_config(), limit, 4 * PAGE_SIZE).unwrap();
        let pages: Vec<usize> = (0..40).map(|_| m.alloc_small_page().unwrap()).collect();
        assert_eq!(m.alloc_small_page(), None);
        auto_gc(&mut m);
        pages.iter().for_each(|&p| m.free_small_page(p));
        assert_eq!(m.cached_pages(), 40);
        assert_eq!(m.alloc_shape_page(), Some(0));
        assert_eq!((m.cached_pages(), m.committed_bytes()), (39, limit));
        let l = m.alloc_large(38, 38 * PAGE_SIZE).expect("fits: 1 + 38");
        assert!(m.committed_bytes() <= limit);
        assert!(m.alloc_small_page().is_some());
        assert_eq!(m.alloc_small_page(), None, "the limit is as before");
        // SAFETY: nothing points into `l`.
        unsafe { m.free_large(l, 38 * PAGE_SIZE) };
    }

    /// WARM-PAGES, the bound, on random programs: after every step the committed bytes are at
    /// most the highest bytes in use so far, or the bytes in use and the page cap (the rule
    /// before warm pages). And no page is given back while both rules allow it.
    #[cfg(not(miri))]
    #[test]
    fn committed_bytes_never_pass_the_peak_in_use() {
        let mut more_than_the_cap = 0;
        for seed in 1..=60u64 {
            let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
            let mut rnd = move |n: u64| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x >> 20) % n
            };
            let mut m =
                Memory::with_shape_space(&sixty_four_page_config(), usize::MAX, 8 * PAGE_SIZE)
                    .unwrap();
            let (mut small, mut large) = (Vec::new(), Vec::new());
            let mut peak = 0;
            let mut warm = false;
            for step in 0..1_500 {
                let cached = m.cached_pages();
                match rnd(100) {
                    0..45 => small.extend(m.alloc_small_page()),
                    45..48 => small.extend(m.alloc_shape_page()),
                    48..55 => {
                        let n = 1 + rnd(3) as usize;
                        let bytes = n * PAGE_SIZE - rnd(4) as usize * (PAGE_SIZE / 4);
                        large.extend(m.alloc_large(n, bytes).map(|i| (i, bytes)));
                    }
                    55..62 if !large.is_empty() => {
                        let (i, bytes) = large.swap_remove(rnd(large.len() as u64) as usize);
                        // SAFETY: nothing points into the large object.
                        unsafe { m.free_large(i, bytes) };
                    }
                    62..66 => {
                        m.update_keep_peak();
                        m.set_max_cached_pages(MIN_CACHED_FREE_PAGES + rnd(8) as usize);
                    }
                    66..67 => m.trim_cache(),
                    67..90 if !small.is_empty() => {
                        let i: usize = small.swap_remove(rnd(small.len() as u64) as usize);
                        let shape = m.is_shape_chunk(i);
                        let room =
                            cached < m.max_cached_pages() || m.committed_bytes() <= m.keep_peak;
                        m.free_small_page(i);
                        assert_eq!(m.cached_pages(), cached + usize::from(room && !shape));
                    }
                    // A sweep: most pages die.
                    90..93 => {
                        while small.len() > 2 {
                            m.free_small_page(small.pop().unwrap());
                        }
                    }
                    _ => {}
                }
                peak = peak.max(m.used_bytes());
                warm |= m.cached_pages() > m.max_cached_pages();
                assert!(m.keep_peak <= peak, "seed {seed} step {step}");
                let by_cap = m.used_bytes() + m.max_cached_pages() * PAGE_SIZE;
                assert!(
                    m.committed_bytes() <= peak.max(by_cap),
                    "seed {seed} step {step}: {} committed, peak {peak}, by the cap {by_cap}",
                    m.committed_bytes()
                );
            }
            more_than_the_cap += u32::from(warm);
        }
        assert!(
            more_than_the_cap >= 40,
            "warm pages in {more_than_the_cap} of 60 programs"
        );
    }

    #[test]
    fn shape_pages_are_never_cached_with_expanded_cap() {
        let mut m =
            Memory::with_shape_space(&thirty_two_page_config(), usize::MAX, 4 * PAGE_SIZE).unwrap();
        m.set_max_cached_pages(64);
        let s0 = m.alloc_shape_page().unwrap();
        let o0 = m.alloc_small_page().unwrap();
        assert_eq!((s0, o0), (0, 4));
        m.free_small_page(s0);
        assert_eq!(m.chunk(s0), Chunk::Free { committed: false });
        assert_eq!(m.cached_pages(), 0);
        assert_eq!(m.committed_bytes(), PAGE_SIZE);
        m.free_small_page(o0);
        assert_eq!(m.chunk(o0), Chunk::Free { committed: true });
        assert_eq!(m.cached_pages(), 1);
        assert_eq!(m.committed_bytes(), PAGE_SIZE);
    }

    #[test]
    fn alloc_large_reduces_max_cached_pages_for_deferred_sweep() {
        let mut m = Memory::new(&thirty_two_page_config(), usize::MAX).unwrap();
        m.set_max_cached_pages(24);
        // Simulate 24 dead small pages still queued for deferred sweep (not yet in `cached`).
        let pending: Vec<usize> = (0..24).map(|_| m.alloc_small_page().unwrap()).collect();
        assert_eq!(m.cached_pages(), 0);
        // A 4-page LOS commits before the sweep runs: reduces `max_cached_pages` from 24 to 20.
        let l = m.alloc_large(4, 4 * PAGE_SIZE).unwrap();
        assert_eq!(m.max_cached_pages(), 20);
        // Deferred sweep now frees all 24 small pages: only 20 stay cached, 4 are decommitted.
        for &p in &pending {
            m.free_small_page(p);
        }
        assert_eq!(m.cached_pages(), 20);
        assert_eq!(m.committed_bytes(), 24 * PAGE_SIZE);
        // SAFETY: nothing points into `l`.
        unsafe { m.free_large(l, 4 * PAGE_SIZE) };
    }

    #[test]
    #[cfg_attr(miri, ignore = "needs > 32 chunks")]
    fn sub_page_los_burst_rounds_cumulatively_for_immediate_and_deferred_sweep() {
        let cfg = ep9_platform::CageConfig {
            cage_size: 64 * PAGE_SIZE,
            code_range_size: 0,
            ..ep9_platform::CageConfig::default()
        };
        // Case 1: immediate eviction with 24 cached pages and an uncached run ahead of them.
        let mut m = Memory::new(&cfg, usize::MAX).unwrap();
        let step = m.os_page().max(16 * 1024);
        let count = PAGE_SIZE / step; // aggregate commit == exactly 1 heap page (256 KiB)
        assert!(count >= 4);
        let hole = m.alloc_large(count + 1, PAGE_SIZE).unwrap();
        let pages: Vec<usize> = (0..24).map(|_| m.alloc_small_page().unwrap()).collect();
        // SAFETY: nothing points into `hole`.
        unsafe { m.free_large(hole, PAGE_SIZE) };
        // Start a fresh GC cycle with cap = 24 and all 24 pages cached.
        m.set_max_cached_pages(24);
        for &p in &pages {
            m.free_small_page(p);
        }
        assert_eq!(m.cached_pages(), 24);
        let committed_before = m.committed_bytes();
        let mut los = Vec::with_capacity(count);
        for _ in 0..count {
            los.push(m.alloc_large(1, step).unwrap());
        }
        assert_eq!(
            m.cached_pages(),
            23,
            "256 KiB aggregate sub-page LOS commits must evict only 1 cached page"
        );
        assert_eq!(m.max_cached_pages(), 23);
        assert_eq!(m.committed_bytes(), committed_before);
        // One more sub-page commit crosses 256 KiB -> evicts 1 more page (23 -> 22).
        let extra = m.alloc_large(1, step).unwrap();
        assert_eq!(m.cached_pages(), 22);
        assert_eq!(m.max_cached_pages(), 22);
        assert!(m.committed_bytes() < committed_before);
        // SAFETY: nothing points into `los` or `extra`.
        unsafe {
            for idx in los {
                m.free_large(idx, step);
            }
            m.free_large(extra, step);
        }

        // Case 2: deferred sweep — burst commits before pages enter `cached`, then sweep frees
        // all 24 pages; 23 pages stay cached, and a later sub-page LOS in an uncached chunk
        // below 256 KiB does not double-evict.
        let mut m = Memory::new(&cfg, usize::MAX).unwrap();
        let hole = m.alloc_large(count, PAGE_SIZE).unwrap();
        let pending: Vec<usize> = (0..24).map(|_| m.alloc_small_page().unwrap()).collect();
        // SAFETY: nothing points into `hole`.
        unsafe { m.free_large(hole, PAGE_SIZE) };
        m.set_max_cached_pages(24);
        let mut los = Vec::with_capacity(count);
        for _ in 0..count - 1 {
            los.push(m.alloc_large(1, step).unwrap());
        }
        assert_eq!(m.max_cached_pages(), 23);
        for &p in &pending {
            m.free_small_page(p);
        }
        assert_eq!(
            m.cached_pages(),
            23,
            "deferred sweep retains 23 of 24 pages"
        );
        // Final sub-page LOS lands in uncached chunk `count - 1`, finishing the 256 KiB
        // aggregate without double-evicting.
        los.push(m.alloc_large(1, step).unwrap());
        assert_eq!(m.cached_pages(), 23);
        assert_eq!(m.max_cached_pages(), 23);
        assert_eq!(m.committed_bytes(), 24 * PAGE_SIZE);
        // SAFETY: nothing points into `los`.
        unsafe {
            for idx in los {
                m.free_large(idx, step);
            }
        }
    }
}

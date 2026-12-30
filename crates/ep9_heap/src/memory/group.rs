//! HUGE-GROUP: 8 small pages at a time, for a huge page of the OS (Linux). LARGE-HUGE: huge pages for a
//! large object.
//!
//! ```text
//! | first 8 MiB: chunk by chunk | group: 8 chunks, 2 MiB, aligned | group ...
//!                                 one commit, one MADV_HUGEPAGE
//!                                 the first write takes a huge page: 1 fault, 1 TLB entry
//!                                 chunk by chunk: 512 faults, 512 TLB entries
//! ```
//!
//! The heap commits memory in chunks of 256 KiB. A range of that size cannot get a huge page (2 MiB),
//! so each 4 KiB page of a new chunk was a page fault. The heap now commits a whole group, and the 7
//! chunks that nobody uses yet are cached pages, as if the program had used and freed them.
//!
//! | Question | Rule ([`Memory::commit_group`]) |
//! |---|---|
//! | when | a small page is needed, none is cached, and the heap uses [`GROUPS_FROM`] bytes already, or it starts early (below) |
//! | more memory? | the sweep of the last GC is done and its pages are full, and the GC budget has room for the whole group. So the program fills it before the next GC, and only a program that ends before that holds up to 2 MiB too much |
//! | limit | with the group, the heap uses at most half of its limit |
//! | where | the lowest group whose chunks are all free. If there is none, new address space, but only while at most 1 of 4 known chunks is free: the heap does not run away from its holes |
//! | the end | each chunk is a page like the others. Neighbours that go back together go in one call ([`Memory::evict_cached_while`]). When the first part of a group goes back alone, the huge page is split before it ([`Memory::split_groups`]): 0.1 to 0.2 ms, once per group |
//! | large objects | they take no cached chunk ([`Memory::alloc_large`]), so they do not break up a group |
//!
//! EARLY-GROUPS: the first calls of a program wait for its first 8 MiB of pages. A process that holds next to
//! nothing takes single pages. So a heap looks at the own memory of the process, without the pages of its
//! binary, when it has 1, 2, 3 and 4 MiB of small pages ([`Memory::starts_early`]), and takes groups from
//! then on if that is [`EARLY_FROM`] or more. Each further heap needs [`EARLY_MORE`] on top. What it costs:
//! the chunks of a group that wait, at most 1.75 MiB for each such heap. For the first heap that is less than
//! half of the own memory of the process; for each further one it is less than a twentieth of what it asks for.
//!
//! LARGE-HUGE ([`Memory::alloc_large_written`]): a large object of 2 MiB or more whose bytes are all
//! written at once (a long string) starts at a multiple of 2 MiB, and each whole 2 MiB of it is a huge
//! page. The rest takes single pages, so the object holds no byte more. An object that has to be zero gets
//! none: the program may never touch most of it. A kept range (`memory/kept.rs`) keeps its huge pages, and
//! a part of one that goes back alone splits it like a part of a group.
//! A system that gives no huge pages for an advice has no such start: it only makes holes.
//!
//! Why the split: Linux takes a part out of the page tables at once, but it keeps the 2 MiB together
//! until memory runs short. The process (its cgroup) is charged for all of it, and the next commit of
//! the part is charged on top. The resident set (max RSS) does not show that. Without the split
//! programs that free pages between live ones were charged for up to twice the bytes that they had.

use core::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use super::{Chunk, Memory};
use crate::layout::PAGE_SIZE;

/// The bytes of a group: a huge page of x86-64, and of aarch64 with 4 KiB pages.
pub(crate) const GROUP_BYTES: usize = ep9_platform::va::HUGE_PAGE;
/// A heap that uses less takes single pages. The chunks of a group that wait are resident (a huge page
/// comes as a whole), and at most 7 of them wait: less than a quarter of the heap.
pub(crate) const GROUPS_FROM: usize = 8 << 20;
/// The chunks of a group.
pub(crate) const GROUP: usize = GROUP_BYTES / PAGE_SIZE;
/// EARLY-GROUPS: the own memory of the process from which on its first heap starts early. A small program has
/// 3.6 MiB with 1 MiB of small pages, and 4.9 with 2.
const EARLY_FROM: usize = 2 * GROUP_BYTES;
/// EARLY-GROUPS: what each further heap that starts early needs on top.
const EARLY_MORE: usize = 20 * GROUP_BYTES;
/// EARLY-GROUPS: the small pages of 1 MiB. A heap looks at each of the first four.
const LOOK_STEP: usize = (1 << 20) / PAGE_SIZE;

/// The heaps of this process that started early.
static EARLY_HEAPS: AtomicUsize = AtomicUsize::new(0);

/// EARLY-GROUPS: the state of one heap.
pub(super) struct Early {
    /// The heap takes groups before it uses [`GROUPS_FROM`] bytes.
    on: bool,
    /// It looks next when it has this many small pages.
    look_at: usize,
}

impl Early {
    pub(super) const NO: Early = Early {
        on: false,
        look_at: LOOK_STEP,
    };
}

impl Drop for Early {
    fn drop(&mut self) {
        if self.on {
            EARLY_HEAPS.fetch_sub(1, Relaxed);
        }
    }
}

/// The own memory of the process, if the OS tells it. A unit test says it itself.
fn own_bytes() -> Option<usize> {
    #[cfg(test)]
    return tests::own();
    #[cfg(not(test))]
    ep9_platform::own_resident_bytes()
}

#[cfg(test)]
std::thread_local! {
    /// What [`has_huge_pages`] says in this thread.
    pub(crate) static HUGE_PAGES: core::cell::Cell<bool> = const { core::cell::Cell::new(true) };
}

/// [`ep9_platform::has_huge_pages`]. A unit test says it itself.
pub(super) fn has_huge_pages() -> bool {
    #[cfg(test)]
    return HUGE_PAGES.get();
    #[cfg(not(test))]
    ep9_platform::has_huge_pages()
}

impl Memory {
    /// Commits a group for the next small pages if the rules of the module doc allow it. `room`: the
    /// bytes that the program can still allocate before the next GC. True if it did.
    pub(crate) fn commit_group(&mut self, room: usize) -> bool {
        if room < GROUP_BYTES
            || !self.cached.is_empty()
            || (self.used_bytes() < GROUPS_FROM && !self.starts_early())
            || self.used_bytes() + GROUP_BYTES > self.max_committed / 2
            || (self.kept.bytes > 0 && self.committed + GROUP_BYTES > self.keep_peak)
        {
            return false;
        }
        let Some(start) = self.free_group() else {
            return false;
        };
        if !self.commit(start, GROUP_BYTES) {
            return false;
        }
        #[cfg(not(miri))]
        self.cage.heap().advise_huge(start * PAGE_SIZE, GROUP_BYTES);
        // (the chunks before the group, if it lies behind the last known one)
        if self.chunks.len() < start {
            self.note_bare(self.chunks.len());
        }
        while self.chunks.len() < start + GROUP {
            self.free.insert(self.chunks.len() as u32);
            self.chunks.push(Chunk::Free { committed: false });
        }
        for i in start..start + GROUP {
            self.chunks[i] = Chunk::Free { committed: true };
            self.cached.insert(i as u32);
        }
        self.huge.insert(start as u32);
        self.committed += GROUP_BYTES;
        self.check_kept_bound(self.committed - GROUP_BYTES);
        true
    }

    /// EARLY-GROUPS: true if this heap takes groups before it uses [`GROUPS_FROM`] bytes. It asks the OS at
    /// most four times (about 6 us each), and a heap of less than 1 MiB never does.
    fn starts_early(&mut self) -> bool {
        if !self.early.on && self.small >= self.early.look_at {
            self.early.look_at = match self.small / LOOK_STEP + 1 {
                next @ ..=4 => next * LOOK_STEP,
                _ => usize::MAX,
            };
            if let Some(own) = own_bytes() {
                // One step, because workers that start together also look at the same moment.
                let one_more =
                    |heaps: usize| (own >= EARLY_FROM + EARLY_MORE * heaps).then_some(heaps + 1);
                self.early.on = EARLY_HEAPS.try_update(Relaxed, Relaxed, one_more).is_ok();
            }
        }
        self.early.on
    }

    /// Asks for huge pages in the committed bytes `len` of a new large object at chunk `start`, a multiple
    /// of [`GROUP`]: for each whole group in them. The rest of the object takes single pages, so the
    /// object holds no byte more than without them.
    pub(super) fn advise_large(&mut self, start: usize, len: usize) {
        debug_assert!(start.is_multiple_of(GROUP));
        let groups = len / GROUP_BYTES;
        #[cfg(not(miri))]
        (self.cage.heap()).advise_huge(start * PAGE_SIZE, groups * GROUP_BYTES);
        self.huge
            .extend((0..groups).map(|g| (start + g * GROUP) as u32));
    }

    /// Before the pages of a byte range of the reservation go back: the groups that lose only a part are
    /// split, so that the OS takes that part back.
    ///
    /// # Safety
    /// As [`Memory::give_back`].
    pub(super) unsafe fn split_groups(&mut self, offset: usize, len: usize) {
        let end = offset + len;
        let first = (offset / GROUP_BYTES * GROUP) as u32;
        let last = end.div_ceil(PAGE_SIZE) as u32;
        while let Some(&group) = self.huge.range(first..last).next() {
            self.huge.remove(&group);
            let start = group as usize * PAGE_SIZE;
            if offset <= start && end >= start + GROUP_BYTES {
                continue;
            }
            #[cfg(test)]
            {
                self.splits += 1;
            }
            // SAFETY: caller contract: nothing reads the pages from `offset` on any more, and the group
            // starts before the end of the range.
            #[cfg(not(miri))]
            unsafe {
                self.cage.heap().split_huge(start.max(offset))
            };
        }
    }

    /// The groups that can still be one huge page (tests).
    #[cfg(test)]
    pub(crate) fn huge_groups(&self) -> usize {
        self.huge.len()
    }

    /// The first chunk of a group that has no committed chunk. No cached page exists.
    fn free_group(&self) -> Option<usize> {
        const FREE: Chunk = Chunk::Free { committed: false };
        let len = self.chunks.len();
        if self.free.len() >= GROUP {
            let first = self.shape_chunks.next_multiple_of(GROUP);
            let whole =
                |&start: &usize| self.chunks[start..start + GROUP].iter().all(|&c| c == FREE);
            let mut starts = (first..len.saturating_sub(GROUP - 1)).step_by(GROUP);
            if let Some(start) = starts.find(whole) {
                return Some(start);
            }
        }
        // A group at the end can start with free chunks of the table.
        let end = len - self.chunks.iter().rev().take_while(|&&c| c == FREE).count();
        let start = end.max(self.shape_chunks).next_multiple_of(GROUP);
        let few_holes = self.free.len() <= (len - self.shape_chunks) / 4;
        (few_holes && start + GROUP <= self.max_chunks()).then_some(start)
    }
}

#[cfg(test)]
mod tests {
    use core::cell::Cell;
    use std::sync::Mutex;

    use super::*;
    use crate::layout::Large;
    use crate::memory::test_commit_fail;

    std::thread_local! {
        /// What [`own_bytes`] says in this thread.
        static OWN: Cell<Option<usize>> = const { Cell::new(None) };
        /// The heaps of other threads that start early while this thread asks for it.
        static MEANWHILE: Cell<usize> = const { Cell::new(0) };
    }

    pub(super) fn own() -> Option<usize> {
        EARLY_HEAPS.fetch_add(MEANWHILE.take(), Relaxed);
        OWN.get()
    }

    /// The pages that come alone.
    const FIRST: usize = GROUPS_FROM / PAGE_SIZE;

    fn memory(chunks: usize, limit: usize, shapes: usize) -> Memory {
        let config = ep9_platform::CageConfig {
            cage_size: chunks * PAGE_SIZE,
            code_range_size: 0,
            ..ep9_platform::CageConfig::default()
        };
        Memory::with_shape_space(&config, limit, shapes * PAGE_SIZE).unwrap()
    }

    /// A small page as `Inner::fresh_page` makes one, with room for a whole group.
    fn page(m: &mut Memory) -> usize {
        m.commit_group(GROUP_BYTES);
        let i = m.alloc_small_page().unwrap();
        m.page(i).init(i as u32);
        i
    }

    fn pages(m: &mut Memory, n: usize) -> Vec<usize> {
        (0..n).map(|_| page(m)).collect()
    }

    /// Gives every cached page back.
    fn evict_all(m: &mut Memory) {
        m.evict_cached_while(|_| true);
        assert_eq!(m.cached_pages(), 0);
    }

    #[test]
    #[cfg_attr(miri, ignore = "needs more chunks than the stand-in reservation has")]
    fn the_first_pages_come_alone_and_the_next_ones_in_groups() {
        let mut m = memory(FIRST + 3 * GROUP, usize::MAX, 0);
        for i in 0..FIRST {
            assert_eq!(page(&mut m), i);
            assert_eq!(m.committed_bytes(), (i + 1) * PAGE_SIZE);
        }
        for i in FIRST..FIRST + GROUP {
            assert_eq!(page(&mut m), i);
            assert_eq!(m.committed_bytes(), GROUPS_FROM + GROUP_BYTES);
            assert_eq!(m.used_bytes(), (i + 1) * PAGE_SIZE);
            // SAFETY: the chunk is committed.
            unsafe { m.chunk_base(i).add(PAGE_SIZE - 1).write(1) };
        }
        let next = FIRST + GROUP;
        // The GC budget ends before the group does: one page.
        assert!(!m.commit_group(GROUP_BYTES - 1));
        assert_eq!(m.alloc_small_page(), Some(next));
        assert_eq!(m.committed_bytes(), (next + 1) * PAGE_SIZE);
        // The next group is aligned. The free chunks before it stay free, and come later.
        assert!(m.commit_group(GROUP_BYTES));
        assert_eq!(m.alloc_small_page(), Some(next + GROUP));
        assert!(m.free.contains(&(next as u32 + 1)));
        // The end of the reservation.
        while m.alloc_small_page().is_some() {}
        assert!(!m.commit_group(GROUP_BYTES));
        assert_eq!(m.high(), FIRST + 3 * GROUP);
        assert_eq!(m.committed_bytes(), m.high() * PAGE_SIZE);
    }

    #[test]
    #[cfg_attr(miri, ignore = "needs more chunks than the stand-in reservation has")]
    fn a_free_group_is_used_again_before_new_address_space() {
        let mut m = memory(256, usize::MAX, 0);
        let all = pages(&mut m, FIRST + 6 * GROUP);
        let high = m.high();
        let group = FIRST + 2 * GROUP;
        for &p in &all[group..group + GROUP] {
            m.free_small_page(p);
        }
        // A hole in another group does not make it a free one.
        m.free_small_page(all[FIRST + GROUP]);
        evict_all(&mut m);
        assert_eq!(page(&mut m), group);
        assert_eq!(m.high(), high);
        // More than 1 of 4 chunks are holes, and no group is free: a single page fills a hole.
        while !m.cached.is_empty() {
            page(&mut m);
        }
        for g in 0..high / GROUP {
            for &p in &all[g * GROUP..g * GROUP + 3] {
                if m.chunk(p) == Chunk::Small {
                    m.free_small_page(p);
                }
            }
        }
        evict_all(&mut m);
        assert!(m.free.len() > high / 4 && m.used_bytes() >= GROUPS_FROM);
        assert!(!m.commit_group(GROUP_BYTES));
        assert!(m.alloc_small_page().unwrap() < high);
    }

    #[test]
    #[cfg_attr(miri, ignore = "needs more chunks than the stand-in reservation has")]
    fn no_group_near_the_limit_or_with_a_cached_page_or_from_a_full_system() {
        let limit = 2 * GROUPS_FROM + 2 * GROUP_BYTES;
        let mut m = memory(128, limit, 0);
        let first = pages(&mut m, FIRST);
        m.free_small_page(first[0]);
        m.alloc_large(1, PAGE_SIZE).unwrap();
        assert!(!m.commit_group(GROUP_BYTES), "a cached page");
        assert_eq!(page(&mut m), 0);
        let before = (m.high(), m.committed_bytes());
        assert!(!test_commit_fail::once(|| m.commit_group(GROUP_BYTES)));
        assert_eq!((m.high(), m.committed_bytes()), before);
        assert_eq!(before.1, GROUPS_FROM + PAGE_SIZE);
        assert!(
            !m.commit_group(GROUP_BYTES),
            "a page more than half of the limit"
        );
        m.max_committed += 2 * PAGE_SIZE;
        assert!(m.commit_group(GROUP_BYTES));
        // All of the limit is there for single pages.
        while m.alloc_small_page().is_some() {}
        assert_eq!(m.committed_bytes(), limit + 2 * PAGE_SIZE);
    }

    /// The shape region is no place for a group, and its chunks do not count as holes.
    #[test]
    #[cfg_attr(miri, ignore = "needs more chunks than the stand-in reservation has")]
    fn a_group_comes_after_the_shape_region() {
        let mut m = memory(128, usize::MAX, 4);
        assert_eq!(pages(&mut m, FIRST), (4..4 + FIRST).collect::<Vec<_>>());
        assert_eq!(m.alloc_shape_page(), Some(0));
        assert_eq!(page(&mut m), FIRST + GROUP);
        assert_eq!(m.committed_bytes(), PAGE_SIZE + GROUPS_FROM + GROUP_BYTES);
    }

    /// Kept large ranges give their pages first when the heap may not grow.
    #[test]
    #[cfg_attr(miri, ignore = "needs more chunks than the stand-in reservation has")]
    fn a_kept_large_range_comes_before_a_group() {
        let mut m = memory(128, usize::MAX, 0);
        for _ in 0..FIRST {
            m.alloc_small_page().unwrap();
        }
        let i = m.alloc_large(2, 2 * PAGE_SIZE).unwrap();
        // SAFETY: the range was just committed, and nothing points into it.
        unsafe {
            Large::init(m.chunk_base(i), i as u32, 2, 64, 2 * PAGE_SIZE);
            m.keep_or_free_large(i, 2 * PAGE_SIZE);
        }
        m.update_keep_peak();
        assert!(!m.commit_group(GROUP_BYTES));
        assert_eq!([page(&mut m), page(&mut m)], [i, i + 1]);
        assert_eq!(m.committed_bytes(), GROUPS_FROM + 2 * PAGE_SIZE);
        assert!(m.commit_group(GROUP_BYTES));
    }

    /// The OS takes a part of a huge page back only after a split. A group that goes as a whole needs
    /// none, and a group is split once.
    #[test]
    #[cfg_attr(miri, ignore = "needs more chunks than the stand-in reservation has")]
    fn a_group_is_split_when_its_first_part_goes_alone() {
        let mut m = memory(256, usize::MAX, 0);
        let all = pages(&mut m, FIRST + 3 * GROUP);
        let start = |g: usize| FIRST + g * GROUP;
        assert_eq!((m.huge.len(), m.splits), (3, 0));
        m.set_max_cached_pages(64);
        // Two groups and the last page of the one before them, in one call.
        for &p in &all[start(1) - 1..] {
            m.free_small_page(p);
        }
        evict_all(&mut m);
        assert_eq!((m.huge.len(), m.splits), (0, 1));
        // Another page of the split group: no second split, by the cache and by the sweep.
        m.free_small_page(all[start(0)]);
        evict_all(&mut m);
        m.cache_cap.max_pages = 0;
        m.free_small_page(all[start(0) + 2]);
        assert_eq!((m.cached_pages(), m.splits), (0, 1));
        assert_eq!(m.committed_bytes(), (start(1) - 3) * PAGE_SIZE);
        // A new group in the same place is a huge page again. The sweep gives a page of it back.
        assert!(m.commit_group(GROUP_BYTES));
        let p = m.alloc_small_page().unwrap();
        assert_eq!((p, m.huge.len()), (start(1), 1));
        m.page(p).init(p as u32);
        m.free_small_page(p);
        assert_eq!((m.huge.len(), m.splits), (0, 2));
        // The pages that stay keep what they hold.
        for &p in &all[..FIRST] {
            assert_eq!(m.page(p).header().chunk, p as u32);
        }
    }

    /// A large object goes past the chunks that wait for small pages, and takes them only when the
    /// reservation has no other place.
    #[test]
    #[cfg_attr(miri, ignore = "needs more chunks than the stand-in reservation has")]
    fn a_large_object_does_not_break_up_a_group() {
        let mut m = memory(FIRST + 2 * GROUP, usize::MAX, 0);
        pages(&mut m, FIRST + 1);
        assert_eq!(m.cached_pages(), GROUP - 1);
        let after = FIRST + GROUP;
        assert_eq!(m.alloc_large(4, 4 * PAGE_SIZE), Some(after));
        assert_eq!(m.alloc_large(4, 4 * PAGE_SIZE), Some(after + 4));
        assert_eq!((m.cached_pages(), m.splits), (GROUP - 1, 0));
        // The reservation is full.
        assert_eq!(m.alloc_large(4, 3 * PAGE_SIZE), Some(FIRST + 1));
        assert_eq!((m.cached_pages(), m.splits), (GROUP - 5, 1));
        assert_eq!(m.committed_bytes(), (FIRST + 2 * GROUP - 1) * PAGE_SIZE);
        assert_eq!(m.alloc_large(4, 4 * PAGE_SIZE), None);
        assert_eq!(m.alloc_large(3, 3 * PAGE_SIZE), Some(FIRST + 5));
    }

    /// The heaps that start early are counted in the process: a test that has some runs alone.
    static ALONE: Mutex<()> = Mutex::new(());

    /// A heap takes groups before its first 8 MiB if the process has 4 MiB of own memory, and 40 MiB more for
    /// each heap that did so before it. It asks at 1, 2, 3 and 4 MiB of small pages.
    #[test]
    #[cfg_attr(miri, ignore = "needs more chunks than the stand-in reservation has")]
    fn a_heap_of_a_big_process_takes_groups_early() {
        let _alone = ALONE.lock();
        /// The small pages that come alone, if the process has `own(pages)` bytes.
        fn first_group(m: &mut Memory, own: impl Fn(usize) -> Option<usize>) -> usize {
            for n in 0.. {
                OWN.set(own(n));
                let group = m.commit_group(GROUP_BYTES);
                OWN.set(None);
                if group {
                    return n;
                }
                m.alloc_small_page().unwrap();
            }
            unreachable!()
        }
        let new = || memory(FIRST + 3 * GROUP, usize::MAX, 0);
        let mut first = new();
        // A large object is no small page.
        first.alloc_large(4, 4 * PAGE_SIZE).unwrap();
        assert_eq!(first_group(&mut new(), |_| Some(EARLY_FROM - 1)), FIRST);
        assert_eq!(first_group(&mut first, |_| Some(EARLY_FROM)), 4);
        // From now on it does not ask again.
        while first.cached_pages() > 0 {
            first.alloc_small_page().unwrap();
        }
        assert!(first.commit_group(GROUP_BYTES));
        // The second heap needs more, and gets it later, or never.
        const SECOND: usize = EARLY_FROM + EARLY_MORE;
        assert_eq!(first_group(&mut new(), |_| Some(SECOND - 1)), FIRST);
        assert_eq!(first_group(&mut new(), |_| None), FIRST);
        let grows = |n: usize| Some(EARLY_FROM + n * EARLY_MORE / 8);
        let mut second = new();
        assert_eq!(first_group(&mut second, grows), 8);
        assert_eq!(EARLY_HEAPS.load(Relaxed), 2);
        drop(first);
        // One heap is left, so the next one asks for the same as the second one.
        let mut third = new();
        assert_eq!(first_group(&mut third, |n| grows(n.min(12))), 8);
        // It looks at each MiB up to the fourth.
        for (from, group) in [(9, 12), (13, 16), (17, FIRST)] {
            let more = |n: usize| (n >= from).then_some(SECOND + EARLY_MORE);
            assert_eq!(first_group(&mut new(), more), group);
        }
        drop((second, third));
        assert_eq!(EARLY_HEAPS.load(Relaxed), 0);
        // Another heap starts early while this one looks: from then on this one is the second.
        MEANWHILE.set(1);
        let mut late = new();
        assert_eq!(first_group(&mut late, |_| Some(SECOND - 1)), FIRST);
        assert_eq!(EARLY_HEAPS.fetch_sub(1, Relaxed), 1);
    }

    /// A new large object as `Inner::alloc_large` makes one whose bytes are all written.
    fn written(m: &mut Memory, n: usize, commit: usize) -> Option<usize> {
        let i = m.alloc_large_written(n, commit)?;
        // SAFETY: the range was just committed, and nothing else uses it.
        unsafe { Large::init(m.chunk_base(i), i as u32, n as u32, 64, commit) };
        Some(i)
    }

    /// A large object of 2 MiB or more starts at a multiple of 2 MiB, and each whole 2 MiB of it can be a
    /// huge page. The chunks before it stay free for others.
    #[test]
    #[cfg_attr(miri, ignore = "needs more chunks than the stand-in reservation has")]
    fn a_long_object_starts_where_a_huge_page_does() {
        let mut m = memory(6 * GROUP, usize::MAX, 0);
        assert_eq!(m.alloc_small_page(), Some(0));
        // Less than a huge page: the lowest free chunks.
        let short = GROUP_BYTES - m.os_page();
        assert_eq!(written(&mut m, GROUP, short), Some(1));
        assert_eq!((m.huge.len(), m.high()), (0, 1 + GROUP));
        let bytes = 2 * GROUP_BYTES + PAGE_SIZE / 2;
        let long = written(&mut m, 2 * GROUP + 1, bytes).unwrap();
        assert_eq!((long, m.huge.len()), (2 * GROUP, 2));
        assert_eq!(m.high(), 4 * GROUP + 1);
        assert_eq!(m.committed_bytes(), PAGE_SIZE + short + bytes);
        // The free chunks: those before it, and the lowest one comes first.
        assert!(m.free.iter().map(|&i| i as usize).eq(1 + GROUP..2 * GROUP));
        assert_eq!(m.alloc_small_page(), Some(1 + GROUP));
        // The whole object goes, with no split. Its place is free for the next one.
        // SAFETY: nothing points into the object.
        unsafe { m.free_large(long, bytes) };
        assert_eq!((m.huge.len(), m.splits), (0, 0));
        assert_eq!(written(&mut m, GROUP, GROUP_BYTES), Some(long));
        // No aligned place is left for this one, so it starts at the lowest place that holds it.
        assert_eq!(written(&mut m, 2 * GROUP + 1, bytes), Some(long + GROUP));
        assert_eq!(m.alloc_small_page(), Some(2 + GROUP));
        assert_eq!(written(&mut m, GROUP + 2, GROUP_BYTES + PAGE_SIZE), None);
        assert_eq!(m.alloc_large(GROUP - 1, PAGE_SIZE), Some(5 * GROUP + 1));
    }

    /// No memory for a large object: the chunk table stays as it was.
    #[test]
    #[cfg_attr(miri, ignore = "needs more chunks than the stand-in reservation has")]
    fn a_long_object_that_gets_no_memory_leaves_nothing() {
        let mut m = memory(4 * GROUP, usize::MAX, 0);
        m.alloc_small_page().unwrap();
        let state = |m: &Memory| (m.high(), m.free.clone(), m.huge.len(), m.committed_bytes());
        let before = state(&m);
        let failed = test_commit_fail::once(|| written(&mut m, GROUP, GROUP_BYTES));
        assert_eq!((failed, state(&m)), (None, before));
        assert_eq!(written(&mut m, GROUP, GROUP_BYTES), Some(GROUP));
        assert_eq!(m.free.len(), GROUP - 1);
    }

    /// A kept range (LARGE-KEEP) keeps its huge pages. A part of one that goes back is split off.
    #[test]
    #[cfg_attr(miri, ignore = "needs more chunks than the stand-in reservation has")]
    fn a_kept_range_splits_the_huge_page_that_it_cuts() {
        let mut m = memory(8 * GROUP, usize::MAX, 0);
        let bytes = 3 * GROUP_BYTES;
        let long = written(&mut m, 3 * GROUP, bytes).unwrap();
        // SAFETY: nothing points into the object.
        unsafe { m.keep_or_free_large(long, bytes) };
        assert_eq!((m.huge.len(), m.splits), (3, 0));
        // The next object is shorter: the end of the range goes, from the middle of the last huge page on.
        let short = 2 * GROUP_BYTES + PAGE_SIZE + m.os_page();
        assert_eq!(m.take_kept_large(2 * GROUP + 2, short), Some((long, short)));
        assert_eq!((m.huge.len(), m.splits), (2, 1));
        assert_eq!(m.committed_bytes(), short);
        // SAFETY: the range is committed, and nothing else uses it.
        unsafe {
            let n = 2 * GROUP as u32 + 2;
            Large::init(m.chunk_base(long), long as u32, n, 64, short);
            m.keep_or_free_large(long, short);
        }
        // It becomes small pages. Each of them can go alone, and a huge page is split once.
        assert_eq!(page(&mut m), long);
        assert_eq!((m.huge.len(), m.kept_large_bytes()), (2, 0));
        let all: Vec<_> = (0..2 * GROUP).map(|_| page(&mut m)).collect();
        m.cache_cap.max_pages = 0;
        m.free_small_page(all[2]);
        m.free_small_page(all[4]);
        assert_eq!((m.huge.len(), m.splits), (1, 2));
    }

    /// Random programs with groups: every group that can still be one huge page is committed as a
    /// whole, no chunk has two owners, and each page keeps what it holds.
    #[test]
    #[cfg_attr(miri, ignore = "needs more chunks than the stand-in reservation has")]
    fn random_programs_with_groups() {
        let (mut groups, mut splits, mut long) = (0, 0, 0);
        for seed in 1..=60u64 {
            let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
            let mut rnd = move |n: usize| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x >> 20) as usize % n
            };
            let mut m = memory(160, usize::MAX, 0);
            let mut small: Vec<usize> = Vec::new();
            let mut large = Vec::new();
            for step in 0..1_200 {
                match rnd(100) {
                    0..52 => {
                        groups += usize::from(m.commit_group(GROUP_BYTES));
                        if let Some(i) = m.alloc_small_page() {
                            m.page(i).init(i as u32);
                            small.push(i);
                        }
                    }
                    52..58 => {
                        // Two of three programs have long objects too, of a part of their last chunk.
                        let n = 1 + rnd(if seed % 3 == 0 { 5 } else { 3 * GROUP });
                        let bytes = n * PAGE_SIZE - rnd(PAGE_SIZE / m.os_page()) * m.os_page();
                        let kept = m.take_kept_large(n, bytes);
                        let new = kept.or_else(|| Some((m.alloc_large_written(n, bytes)?, bytes)));
                        if let Some((i, bytes)) = new {
                            long += usize::from(kept.is_none() && m.huge.contains(&(i as u32)));
                            // SAFETY: the range is committed, and nothing else uses it.
                            unsafe { Large::init(m.chunk_base(i), i as u32, n as u32, 64, bytes) };
                            large.push((i, bytes));
                        }
                    }
                    58..64 if !large.is_empty() => {
                        let (i, bytes) = large.swap_remove(rnd(large.len()));
                        // SAFETY: nothing points into the object.
                        unsafe { m.keep_or_free_large(i, bytes) };
                    }
                    64..67 => {
                        m.age_kept_large();
                        m.update_keep_peak();
                        m.set_max_cached_pages(0);
                    }
                    67..68 => m.trim_cache(),
                    68..96 if !small.is_empty() => {
                        m.free_small_page(small.swap_remove(rnd(small.len())));
                    }
                    96..97 => {
                        while small.len() > 40 {
                            m.free_small_page(small.swap_remove(rnd(small.len())));
                        }
                    }
                    _ => {}
                }
                for &g in &m.huge {
                    let g = g as usize;
                    let whole = (g..g + GROUP).all(|i| match m.chunk(i) {
                        Chunk::Small => true,
                        Chunk::Free { committed } => committed,
                        // A large object may end in the last chunk of a group.
                        Chunk::LargeHead { .. } | Chunk::LargeTail { .. } => {
                            let end = |&(at, bytes): &(usize, usize)| at * PAGE_SIZE + bytes;
                            let mine = |l: &&(usize, usize)| l.0 <= i && i * PAGE_SIZE < end(l);
                            let to = ((i + 1) * PAGE_SIZE).min((g + GROUP) * PAGE_SIZE);
                            large.iter().find(mine).is_some_and(|l| end(l) >= to)
                        }
                    });
                    assert!(whole, "seed {seed} step {step}: group {g}");
                }
                let heads = large.iter().map(|l| l.0);
                assert!(
                    small.iter().all(|&i| m.page(i).header().chunk == i as u32)
                        && heads.clone().all(|i| {
                            // SAFETY: the committed head of a large object.
                            let l = unsafe { Large::from_base(m.chunk_base(i)) };
                            l.header().chunk == i as u32
                        }),
                    "seed {seed} step {step}"
                );
                let used = small.len() * PAGE_SIZE + large.iter().map(|l| l.1).sum::<usize>();
                assert_eq!(m.used_bytes(), used, "seed {seed} step {step}");
                assert_eq!(m.small, small.len());
            }
            splits += m.splits;
        }
        assert!(
            groups > 100 && splits > 100 && long > 100,
            "{groups} groups, {splits} splits, {long} long objects"
        );
    }
}

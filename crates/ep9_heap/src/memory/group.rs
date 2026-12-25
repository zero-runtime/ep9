//! HUGE-GROUP: 8 small pages at a time, for a huge page of the OS (Linux).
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
//! | when | a small page is needed, none is cached, and the heap uses [`GROUPS_FROM`] bytes already |
//! | more memory? | the sweep of the last GC is done and its pages are full, and the GC budget has room for the whole group. So the program fills it before the next GC, and only a program that ends before that holds up to 2 MiB too much |
//! | limit | with the group, the heap uses at most half of its limit |
//! | where | the lowest group whose chunks are all free. If there is none, new address space, but only while at most 1 of 4 known chunks is free: the heap does not run away from its holes |
//! | the end | each chunk is a page like the others. Neighbours that go back together go in one call ([`Memory::evict_cached_while`]). When the first part of a group goes back alone, the huge page is split before it ([`Memory::split_groups`]): 0.1 to 0.2 ms, once per group |
//! | large objects | they take no cached chunk ([`Memory::alloc_large`]), so they do not break up a group |
//!
//! Why the split: Linux takes a part out of the page tables at once, but it keeps the 2 MiB together
//! until memory runs short. The process (its cgroup) is charged for all of it, and the next commit of
//! the part is charged on top. The resident set (max RSS) does not show that. Without the split
//! programs that free pages between live ones were charged for up to twice the bytes that they had.

use super::{Chunk, Memory};
use crate::layout::PAGE_SIZE;

/// The bytes of a group: a huge page of x86-64, and of aarch64 with 4 KiB pages.
pub(crate) const GROUP_BYTES: usize = 2 << 20;
/// A heap that uses less takes single pages. The chunks of a group that wait are resident (a huge page
/// comes as a whole), and at most 7 of them wait: less than a quarter of the heap.
pub(crate) const GROUPS_FROM: usize = 8 << 20;
/// The chunks of a group.
pub(crate) const GROUP: usize = GROUP_BYTES / PAGE_SIZE;

impl Memory {
    /// Commits a group for the next small pages if the rules of the module doc allow it. `room`: the
    /// bytes that the program can still allocate before the next GC. True if it did.
    pub(crate) fn commit_group(&mut self, room: usize) -> bool {
        if room < GROUP_BYTES
            || !self.cached.is_empty()
            || self.used_bytes() < GROUPS_FROM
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

    /// Before a decommit of `n` chunks from `idx` on: the groups that lose only a part are split, so
    /// that the OS takes that part back.
    ///
    /// # Safety
    /// As [`Memory::decommit`].
    pub(super) unsafe fn split_groups(&mut self, idx: usize, n: usize) {
        let first = (idx - idx % GROUP) as u32;
        while let Some(&start) = self.huge.range(first..(idx + n) as u32).next() {
            self.huge.remove(&start);
            let start = start as usize;
            let part = start.max(idx);
            if part == start && idx + n >= start + GROUP {
                continue;
            }
            #[cfg(test)]
            {
                self.splits += 1;
            }
            // SAFETY: caller contract: nothing reads the chunk at `part` any more.
            #[cfg(not(miri))]
            unsafe {
                self.cage.heap().split_huge(part * PAGE_SIZE)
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
    use super::*;
    use crate::layout::Large;
    use crate::memory::test_commit_fail;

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

    /// Random programs with groups: every group that can still be one huge page is committed as a
    /// whole, no chunk has two owners, and each page keeps what it holds.
    #[test]
    #[cfg_attr(miri, ignore = "needs more chunks than the stand-in reservation has")]
    fn random_programs_with_groups() {
        let (mut groups, mut splits) = (0, 0);
        for seed in 1..=40u64 {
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
                        let n = 1 + rnd(5);
                        large.extend(m.alloc_large(n, n * PAGE_SIZE).map(|i| (i, n)));
                    }
                    58..64 if !large.is_empty() => {
                        let (i, n) = large.swap_remove(rnd(large.len()));
                        // SAFETY: nothing points into the object. Its header is 0: no cards.
                        unsafe { m.free_large(i, n * PAGE_SIZE) };
                    }
                    64..67 => {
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
                    let whole = (g as usize..g as usize + GROUP).all(|i| {
                        m.chunk(i) == Chunk::Small || m.chunk(i) == Chunk::Free { committed: true }
                    });
                    assert!(whole, "seed {seed} step {step}: group {g}");
                }
                assert!(
                    small.iter().all(|&i| m.page(i).header().chunk == i as u32),
                    "seed {seed} step {step}"
                );
                let used = small.len() + large.iter().map(|l| l.1).sum::<usize>();
                assert_eq!(m.used_bytes(), used * PAGE_SIZE, "seed {seed} step {step}");
            }
            splits += m.splits;
        }
        assert!(
            groups > 100 && splits > 100,
            "{groups} groups, {splits} splits"
        );
    }
}

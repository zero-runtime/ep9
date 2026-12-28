//! LARGE-KEEP: the freed large ranges that keep their pages for the next large objects.
//!
//! ```text
//! a loop that makes strings of 100 KB:
//!   turn    [ new pages, filled ][ new pages, filled ] ...  GC: 40 of them are dead
//!   before  each one goes to the OS in the GC pause (a call and 24 page frees), and the next turns
//!           take new pages (a call and 24 page faults each)
//!   now     they stay, and the next 40 strings take them: no call, no fault
//! ```
//!
//! | Part | Rule |
//! |---|---|
//! | what stays ([`Memory::keep_or_free_large`]) | a large object that an automatic GC frees, of at most [`MAX_KEPT_LARGE`] bytes, in a heap below half of its limit; together at most [`MAX_KEPT_BYTES`], the bigger ones first |
//! | the bound | the bytes in use and the kept ones are together at most the keep peak (WARM-PAGES, memory.rs), so the heap never holds more bytes for it than the program used at one time before. Above that, one range stays: the biggest. The cached small pages below the floor of their cap (4 MiB) stay in any case, so they do not count: a range that goes for them is taken from the OS again in the same cycle. Each step that commits bytes gives ranges back first, and `check_kept_bound` looks after it in a debug build |
//! | who gets one ([`Memory::take_kept_large`]) | a large object of about that size: the smallest range that holds it, or the biggest one that is too small, which then grows. A rest of at most 1/8 stays with the object |
//! | room for others | before the heap commits a page above the keep peak it gives ranges back, or makes small pages of them |
//! | the end | the keep peak sinks to what the program uses, and the ranges above it go in steps. A range that no object took in [`KEPT_CYCLES`] GC cycles goes, and all of them do at an explicit GC, in a wait of a second (`Heap::trim_idle`, with no GC if much is alive) and before an allocation gives up |
//!
//! Objects that die old wait for a major GC, and there are up to some 8 minor ones before it: so a cell
//! of a cache of 1000 texts of 64 KB needs the ranges of 60 to 110 MB from one major GC to the next.
//!
//! The chunks of a range are `Free { committed: true }`, but in no free set: only this file gives them
//! out. So the conservative scan finds no cell in them, and no page and no other object lands there.

use std::collections::BTreeMap;

use super::{Chunk, MIN_CACHED_FREE_PAGES, Memory};
use crate::layout::{Large, PAGE_SIZE};

/// The most bytes of one freed large object that stay (est.: a string of 16 Mi units is rare, and
/// 16 MiB is 2 first GC budgets).
pub(crate) const MAX_KEPT_LARGE: usize = 16 << 20;
/// The most bytes of all kept ranges: half of the highest keep peak ([`super::MAX_KEEP_PEAK`]). (est.:
/// with 32 MiB a cache of 1000 texts of 64 KB took 78 MB of new pages between two major GCs.)
pub(crate) const MAX_KEPT_BYTES: usize = super::MAX_KEEP_PEAK / 2;
/// The GC cycles that a range waits for an object of its size (est.: the minor GCs between two major
/// ones; what the keep peak does not hold any more goes before).
pub(crate) const KEPT_CYCLES: u8 = 8;

/// A freed large range: `chunks` chunks from its start, `cycles` GCs since it was freed.
#[derive(Clone, Copy, Debug)]
struct Range {
    chunks: usize,
    cycles: u8,
}

/// The kept ranges of a heap, by their committed bytes (from the start of the first chunk, a multiple
/// of the OS page) and their first chunk.
#[derive(Default)]
pub(super) struct Kept {
    ranges: BTreeMap<(usize, usize), Range>,
    /// The sum of their committed bytes.
    pub(super) bytes: usize,
}

impl Kept {
    fn insert(&mut self, key: (usize, usize), range: Range) {
        self.ranges.insert(key, range);
        self.bytes += key.0;
    }

    fn remove(&mut self, key: (usize, usize)) -> Range {
        let range = self.ranges.remove(&key).expect("a kept range");
        self.bytes -= key.0;
        range
    }

    /// The range for an object of `n` chunks and `commit` bytes: not more than twice as big (a small
    /// object must not break up a big range), and not less than half of it.
    fn fit(&self, n: usize, commit: usize) -> Option<(usize, usize)> {
        let holds = self.ranges.range((commit, 0)..).next();
        if let Some((&key, _)) = holds.filter(|(k, _)| k.0 / 2 <= commit) {
            return Some(key);
        }
        let grows = self.ranges.range(..(commit, 0)).next_back();
        let (&key, _) = grows.filter(|(k, r)| r.chunks >= n && k.0 >= commit / 2)?;
        Some(key)
    }
}

impl Memory {
    /// [`Memory::free_large`], but the pages stay for the next large objects if the rules of the module
    /// doc allow it.
    ///
    /// # Safety
    /// As [`Memory::free_large`].
    pub(crate) unsafe fn keep_or_free_large(&mut self, idx: usize, committed: usize) {
        let Chunk::LargeHead { chunks } = self.chunks[idx] else {
            panic!("chunk {idx} is not a large object head");
        };
        let (chunks, committed) = (chunks as usize, committed.next_multiple_of(self.os_page));
        let mut keep = committed <= MAX_KEPT_LARGE && self.committed <= self.max_committed / 2;
        while keep && self.kept.bytes + committed > MAX_KEPT_BYTES {
            let (&smallest, _) = self.kept.ranges.first_key_value().expect("bytes > 0");
            keep = smallest.0 < committed;
            if keep {
                self.release_kept(smallest);
            }
        }
        if !keep {
            // SAFETY: caller contract.
            unsafe { self.free_large(idx, committed) };
            return;
        }
        // SAFETY: chunk `idx` is the committed head of a large object.
        let large = unsafe { Large::from_base(self.chunk_base(idx)) };
        crate::remembered::release_cards(large.header());
        self.chunks[idx..idx + chunks].fill(Chunk::Free { committed: true });
        let range = Range { chunks, cycles: 0 };
        self.kept.insert((committed, idx), range);
    }

    /// A kept range for an object of `n` chunks with `commit` bytes ([`Kept::fit`]): its first chunk and
    /// its committed bytes, `commit` or a little more. The chunks that are too many go back to the free
    /// set. The pages hold old bytes.
    pub(crate) fn take_kept_large(&mut self, n: usize, commit: usize) -> Option<(usize, usize)> {
        let commit = commit.next_multiple_of(self.os_page);
        let key = self.kept.fit(n, commit)?;
        let (mut committed, idx) = key;
        // In use from here on.
        let range = self.kept.remove(key);
        if commit > committed {
            // The rest of the last chunk (`commit` keeps the bytes of committed pages).
            let (more, before) = (commit - committed, self.committed);
            self.release_kept_above_peak(more, 0);
            if self.committed + more > self.max_committed || !self.commit(idx, commit) {
                self.kept.insert(key, range);
                return None;
            }
            self.committed += more;
            self.check_kept_bound(before);
        }
        let chunks = range.chunks;
        // Not a longer one: such a range would never get shorter again. With 1/4 a server with 1000 live
        // texts of 48 KB kept more and more ranges of 60 KB for them: up to 20 MB in 40 minutes.
        if n < chunks || committed.saturating_sub(commit) > commit / 8 {
            if committed > commit {
                // SAFETY: the range holds no object, and this part of it stays free.
                unsafe { self.give_back(idx * PAGE_SIZE + commit, committed - commit) };
                self.committed -= committed - commit;
            }
            committed = commit;
        }
        if n < chunks {
            self.note_bare(idx + n);
        }
        for i in idx + n..idx + chunks {
            self.chunks[i] = Chunk::Free { committed: false };
            self.free.insert(i as u32);
        }
        self.chunks[idx] = Chunk::LargeHead { chunks: n as u32 };
        self.chunks[idx + 1..idx + n].fill(Chunk::LargeTail { head: idx as u32 });
        self.note_used();
        Some((idx, committed.max(commit)))
    }

    /// At each automatic GC, before it frees large objects: one more cycle without use for each range.
    pub(crate) fn age_kept_large(&mut self) {
        let mut old = Vec::new();
        for (&key, r) in &mut self.kept.ranges {
            r.cycles += 1;
            if r.cycles >= KEPT_CYCLES {
                old.push(key);
            }
        }
        for key in old {
            self.release_kept(key);
        }
    }

    /// Gives the pages of every kept range to the OS. True if there was one. Ranges in neighbour chunks go
    /// in one call: nothing else is in these chunks, and a call for each of 10,000 ranges takes long.
    pub(crate) fn release_kept_large(&mut self) -> bool {
        self.release_kept_down_to(0)
    }

    /// [`Memory::release_kept_large`], but the biggest ranges stay, up to `keep` bytes together.
    pub(crate) fn release_kept_down_to(&mut self, keep: usize) -> bool {
        let mut ranges = std::mem::take(&mut self.kept).ranges;
        while let Some((key, range)) = ranges.pop_last() {
            if self.kept.bytes + key.0 > keep {
                ranges.insert(key, range);
                break;
            }
            self.kept.insert(key, range);
        }
        let mut ranges: Vec<_> = (ranges.into_iter())
            .map(|((committed, idx), r)| (idx, committed, r.chunks))
            .collect();
        ranges.sort_unstable();
        for run in ranges.chunk_by(|a, b| a.0 + a.2 == b.0) {
            let ((first, ..), (last, committed, chunks)) = (run[0], run[run.len() - 1]);
            let bytes = (last - first) * PAGE_SIZE + committed;
            // SAFETY: the ranges hold no object and nothing points into them, and the bytes between two
            // of them are the unused end of a chunk.
            unsafe { self.give_back(first * PAGE_SIZE, bytes) };
            self.committed -= run.iter().map(|r| r.1).sum::<usize>();
            self.note_bare(first);
            for i in first..last + chunks {
                self.chunks[i] = Chunk::Free { committed: false };
                self.free.insert(i as u32);
            }
        }
        !ranges.is_empty()
    }

    /// Gives the smallest ranges back until `more` new bytes stay at or below the keep peak (with no
    /// count of the cached pages that stay in any case), but not the last `least` ranges.
    pub(super) fn release_kept_above_peak(&mut self, more: usize, least: usize) {
        let floor = self.cached.len().min(MIN_CACHED_FREE_PAGES) * PAGE_SIZE;
        while self.committed + more > self.keep_peak + floor
            && self.kept.ranges.len() > least
            && self.release_smallest_kept()
        {}
    }

    /// Checks the bound of the module doc after a step that committed bytes or made pages of a range, and
    /// at the end of a GC: with more than one range left, the bytes are at most the keep peak and the
    /// cached pages of the floor. `before`: the committed bytes before the step. A step from above the
    /// bound (a test without a GC) must not add bytes.
    pub(super) fn check_kept_bound(&self, before: usize) {
        let bound = self.keep_peak + MIN_CACHED_FREE_PAGES * PAGE_SIZE;
        debug_assert!(
            self.kept.ranges.len() <= 1 || self.committed <= bound.max(before),
            "{} bytes with {} in kept ranges, bound {bound}, before {before}",
            self.committed,
            self.kept.bytes
        );
    }

    /// False if there is no kept range.
    pub(super) fn release_smallest_kept(&mut self) -> bool {
        let first = self.kept.ranges.first_key_value().map(|(&key, _)| key);
        first.map(|key| self.release_kept(key)).is_some()
    }

    fn release_kept(&mut self, key: (usize, usize)) {
        let (committed, idx) = key;
        let chunks = self.kept.remove(key).chunks;
        // SAFETY: the range holds no object and nothing points into it.
        unsafe { self.give_back(idx * PAGE_SIZE, committed) };
        self.committed -= committed;
        self.note_bare(idx);
        for i in idx..idx + chunks {
            self.chunks[i] = Chunk::Free { committed: false };
            self.free.insert(i as u32);
        }
    }

    /// Makes free small pages of the biggest kept range, if the next new page would pass the keep peak:
    /// the program needs pages now, and no large object. The first chunk becomes a whole page, and so
    /// does every other chunk that is committed to its end.
    pub(super) fn kept_large_to_pages(&mut self) {
        if self.committed + PAGE_SIZE <= self.keep_peak {
            return;
        }
        let Some((&key, _)) = self.kept.ranges.last_key_value() else {
            return;
        };
        let (committed, idx) = key;
        let before = self.committed;
        let more = PAGE_SIZE.saturating_sub(committed);
        if more > 0 {
            self.release_kept_above_peak(more, 1);
            if self.committed + more > self.max_committed || !self.commit(idx, PAGE_SIZE) {
                self.release_kept(key);
                return;
            }
            self.committed += more;
        }
        let chunks = self.kept.remove(key).chunks;
        let whole = (committed / PAGE_SIZE).max(1);
        let rest = committed.saturating_sub(whole * PAGE_SIZE);
        if rest > 0 {
            // SAFETY: the range holds no object, and this part of it stays free.
            unsafe { self.give_back((idx + whole) * PAGE_SIZE, rest) };
            self.committed -= rest;
        }
        if whole < chunks {
            self.note_bare(idx + whole);
        }
        for i in idx..idx + chunks {
            let committed = i < idx + whole;
            self.chunks[i] = Chunk::Free { committed };
            self.free.insert(i as u32);
            if committed {
                self.cached.insert(i as u32);
            }
        }
        self.check_kept_bound(before);
    }

    /// The bytes of the kept large ranges.
    pub(crate) fn kept_large_bytes(&self) -> usize {
        self.kept.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::{MIN_CACHED_FREE_PAGES, test_commit_fail};

    fn memory(chunks: usize, limit: usize) -> Memory {
        let config = ep9_platform::CageConfig {
            cage_size: chunks * PAGE_SIZE,
            code_range_size: 0,
            ..ep9_platform::CageConfig::default()
        };
        Memory::new(&config, limit).unwrap()
    }

    /// A large object of `bytes` committed bytes, from a kept range or from new chunks, as
    /// `Inner::alloc_large` makes one. Its first chunk and its committed bytes.
    fn large(m: &mut Memory, bytes: usize) -> Option<(usize, usize)> {
        let n = bytes.div_ceil(PAGE_SIZE);
        let (idx, committed) = match m.take_kept_large(n, bytes) {
            Some(range) => range,
            None => (m.alloc_large(n, bytes)?, bytes),
        };
        // SAFETY: the range is committed, and nothing else uses it.
        unsafe { Large::init(m.chunk_base(idx), idx as u32, n as u32, 64, committed) };
        Some((idx, committed))
    }

    /// A small page with its header, as `Inner::fresh_page` makes one.
    fn small(m: &mut Memory) -> Option<usize> {
        let i = m.alloc_small_page()?;
        m.page(i).init(i as u32);
        Some(i)
    }

    fn free(m: &mut Memory, (idx, committed): (usize, usize)) {
        // SAFETY: nothing points into the object.
        unsafe { m.keep_or_free_large(idx, committed) };
    }

    /// The end of an automatic GC: the keep peak of the next cycle.
    fn next_cycle(m: &mut Memory) {
        m.update_keep_peak();
        m.set_max_cached_pages(MIN_CACHED_FREE_PAGES);
    }

    const HALF: usize = PAGE_SIZE / 2;

    #[test]
    fn each_object_gets_the_range_that_fits_best() {
        let mut m = memory(16, usize::MAX);
        let page = m.os_page();
        let sizes = [HALF, HALF + 2 * page, 2 * PAGE_SIZE, 2 * PAGE_SIZE + HALF];
        let ranges = sizes.map(|b| large(&mut m, b).unwrap());
        for r in ranges {
            free(&mut m, r);
        }
        let all: usize = sizes.iter().sum();
        assert_eq!((m.kept_large_bytes(), m.committed_bytes()), (all, all));
        assert_eq!(m.used_bytes(), 0);
        // Nobody else gets the chunks.
        for (idx, _) in ranges {
            assert_eq!(m.chunk(idx), Chunk::Free { committed: true });
            assert!(!m.free.contains(&(idx as u32)) && !m.cached.contains(&(idx as u32)));
        }
        // The same size; one page more than the first: the second, with a short rest.
        assert_eq!(large(&mut m, HALF), Some(ranges[0]));
        assert_eq!(large(&mut m, HALF + page), Some(ranges[1]));
        assert_eq!(m.used_bytes(), 2 * HALF + 2 * page);
        // Below half of the smallest range, and more chunks than any: new pages.
        assert_eq!(m.take_kept_large(1, PAGE_SIZE - page), None);
        assert_eq!(m.take_kept_large(4, 3 * PAGE_SIZE + page), None);
        // Much smaller than its range: the rest goes back, with a whole chunk of it.
        let (idx, _) = ranges[2];
        assert_eq!(large(&mut m, PAGE_SIZE), Some((idx, PAGE_SIZE)));
        assert_eq!(m.chunk(idx + 1), Chunk::Free { committed: false });
        assert!(m.free.contains(&(idx as u32 + 1)));
        // Bigger than its range, in the same chunks: the range grows.
        let (idx, _) = ranges[3];
        assert_eq!(large(&mut m, 3 * PAGE_SIZE), Some((idx, 3 * PAGE_SIZE)));
        assert_eq!(m.chunk(idx + 2), Chunk::LargeTail { head: idx as u32 });
        // SAFETY: the pages are committed up to the end of the third chunk.
        unsafe { m.chunk_base(idx + 2).add(PAGE_SIZE - 1).write(1) };
        assert_eq!(m.kept_large_bytes(), 0);
        assert_eq!(m.committed_bytes(), m.used_bytes());
    }

    #[test]
    fn a_range_that_nobody_takes_goes() {
        let mut m = memory(16, usize::MAX);
        let (a, b) = (large(&mut m, HALF).unwrap(), large(&mut m, HALF).unwrap());
        free(&mut m, a);
        for _ in 1..KEPT_CYCLES {
            m.age_kept_large();
        }
        free(&mut m, b);
        m.age_kept_large();
        assert_eq!((m.kept_large_bytes(), m.committed_bytes()), (HALF, HALF));
        assert_eq!(m.chunk(a.0), Chunk::Free { committed: false });
        assert_eq!(large(&mut m, HALF), Some(b));
        free(&mut m, b);
        assert!(m.release_kept_large() && !m.release_kept_large());
        assert_eq!((m.kept_large_bytes(), m.committed_bytes()), (0, 0));
    }

    /// All ranges at once, with objects and pages between them: those stay as they are.
    #[test]
    fn all_ranges_go_and_nothing_between_them() {
        let mut m = memory(24, usize::MAX);
        let sizes = [
            HALF,
            2 * PAGE_SIZE + HALF,
            HALF,
            PAGE_SIZE,
            HALF,
            HALF,
            HALF,
        ];
        let ranges = sizes.map(|b| large(&mut m, b).unwrap());
        let page = small(&mut m).unwrap();
        let (stay, go): (Vec<_>, Vec<_>) = (ranges.into_iter()).partition(|r| r.0 == ranges[3].0);
        // SAFETY: the last bytes of the object and of the page, and of a range.
        let ends = [stay[0], (page, PAGE_SIZE), go[1]].map(|(i, b)| unsafe {
            let end = m.chunk_base(i).add(b - 1);
            end.write(7);
            end
        });
        go.iter().for_each(|&r| free(&mut m, r));
        assert!(m.release_kept_large());
        assert_eq!((m.kept_large_bytes(), m.used_bytes()), (0, 2 * PAGE_SIZE));
        assert_eq!(m.committed_bytes(), m.used_bytes());
        for (i, b) in go {
            for chunk in i..i + b.div_ceil(PAGE_SIZE) {
                assert_eq!(m.chunk(chunk), Chunk::Free { committed: false });
                assert!(m.free.contains(&(chunk as u32)));
            }
        }
        // The next object over the first two ranges has new pages.
        assert_eq!(m.alloc_large(4, 3 * PAGE_SIZE + HALF), Some(0));
        // SAFETY: the bytes are committed.
        assert_eq!(ends.map(|p| unsafe { p.read() }), [7, 7, 0]);
    }

    /// The bounds: bytes of one range, bytes of all ranges (the bigger ones stay), half of the limit.
    #[test]
    #[cfg_attr(miri, ignore = "needs more chunks than the stand-in reservation has")]
    fn the_bounds_of_the_kept_ranges() {
        let mut m = memory(1024, usize::MAX);
        let big = large(&mut m, MAX_KEPT_LARGE + PAGE_SIZE).unwrap();
        free(&mut m, big);
        assert_eq!((m.kept_large_bytes(), m.committed_bytes()), (0, 0));
        assert_eq!(MAX_KEPT_BYTES, 128 << 20);
        let ranges = [1, 8, 16, 16, 16, 16, 16, 16, 16, 6, 2, 1].map(|m0| large(&mut m, m0 << 20));
        // The first ten are 127 MiB. The one of 2 takes the place of the first one of 1. The last one of
        // 1 is the smallest, so it goes.
        let kept = [1, 9, 25, 41, 57, 73, 89, 105, 121, 127, 128, 128];
        for (r, kept) in ranges.into_iter().zip(kept) {
            free(&mut m, r.unwrap());
            assert_eq!(m.kept_large_bytes(), kept << 20);
        }

        for (limit, kept) in [(PAGE_SIZE, HALF), (PAGE_SIZE - 1, 0)] {
            let mut m = memory(16, limit);
            let r = large(&mut m, HALF).unwrap();
            free(&mut m, r);
            assert_eq!((m.kept_large_bytes(), m.committed_bytes()), (kept, kept));
        }
    }

    /// Texts of 64 KiB take every range, then one object of 80 KiB comes, and the keep peak pushes one range
    /// out, the smallest. A long range must get as short as the text that takes it: if it stayed whole, each
    /// round would leave one more of them.
    #[test]
    fn a_long_range_gets_short_with_its_next_object() {
        const KIB: usize = 1 << 10;
        let mut m = memory(32, usize::MAX);
        for round in 0..20 {
            let mut all: Vec<_> = (0..20).map(|_| large(&mut m, 64 * KIB).unwrap()).collect();
            assert_eq!(m.kept_large_bytes(), 0);
            all.push(large(&mut m, 80 * KIB).unwrap());
            all.into_iter().for_each(|r| free(&mut m, r));
            assert!(m.release_smallest_kept());
            let long = m.kept.ranges.keys().filter(|k| k.0 > 64 * KIB).count();
            assert_eq!(long, 1, "round {round}");
        }
        assert_eq!(m.committed_bytes(), 19 * 64 * KIB + 80 * KIB);
    }

    /// The cached small pages that the floor of the cap holds do not push ranges out, also when the
    /// committed bytes are above the keep peak because of them. A cached page above the floor counts.
    #[test]
    fn cached_pages_of_the_floor_are_no_reason_to_give_ranges_back() {
        for (pages, stay) in [(MIN_CACHED_FREE_PAGES, 4), (MIN_CACHED_FREE_PAGES + 1, 2)] {
            let mut m = memory(32, usize::MAX);
            let ranges = [(); 4].map(|()| large(&mut m, HALF).unwrap());
            ranges.into_iter().for_each(|r| free(&mut m, r));
            // Pages that came as a group and wait (HUGE-GROUP): nobody has used them.
            m.keep_peak = usize::MAX / 2;
            let small: Vec<_> = (0..pages).map(|_| small(&mut m).unwrap()).collect();
            small.into_iter().for_each(|i| m.free_small_page(i));
            assert_eq!((m.cached_pages(), m.used_bytes()), (pages, 0));
            m.keep_peak = 4 * HALF;
            m.release_kept_above_peak(0, 0);
            assert_eq!(m.kept_large_bytes(), stay * HALF);
        }
    }

    /// Below the keep peak a new page is a new page. Above it the program needs the bytes of the
    /// ranges: whole chunks become pages, and the committed bytes stay below the peak.
    #[test]
    fn ranges_become_pages_above_the_keep_peak() {
        let mut m = memory(32, usize::MAX);
        let a = large(&mut m, 2 * PAGE_SIZE + HALF).unwrap();
        let b = large(&mut m, HALF).unwrap();
        let peak = 3 * PAGE_SIZE;
        free(&mut m, a);
        next_cycle(&mut m);
        assert_eq!((m.keep_peak, m.committed_bytes()), (peak, peak));
        // The two whole chunks of `a`; its rest goes back.
        let pages = [(); 2].map(|()| small(&mut m).unwrap());
        assert_eq!(pages, [a.0, a.0 + 1]);
        assert_eq!(m.chunk(a.0 + 2), Chunk::Free { committed: false });
        assert_eq!(m.committed_bytes(), 2 * PAGE_SIZE + HALF);
        free(&mut m, b);
        // A range of less than a chunk: the rest of its chunk is committed.
        let page = small(&mut m).unwrap();
        assert_eq!((page, m.committed_bytes()), (b.0, peak));
        // SAFETY: the whole chunk is committed.
        unsafe { m.chunk_base(page).add(PAGE_SIZE - 1).write(1) };
        assert_eq!((m.cached_pages(), m.kept_large_bytes()), (0, 0));
        // No range left: the heap grows.
        assert!(small(&mut m).is_some());
        assert_eq!(m.committed_bytes(), peak + PAGE_SIZE);
    }

    /// A page that comes from a short range needs the rest of the chunk, 20 times the range: other ranges
    /// go for it, no more than needed. (Else 1,000 ranges of 12 KiB let the heap grow to twice its peak.)
    #[test]
    #[cfg_attr(miri, ignore = "needs more chunks than the stand-in reservation has")]
    fn pages_from_short_ranges_stay_below_the_keep_peak() {
        let mut m = memory(1100, usize::MAX);
        let short = (12usize << 10).next_multiple_of(m.os_page());
        let ranges: Vec<_> = (0..1000).map(|_| large(&mut m, short).unwrap()).collect();
        ranges.into_iter().for_each(|r| free(&mut m, r));
        next_cycle(&mut m);
        let peak = 1000 * short;
        assert_eq!((m.keep_peak, m.kept_large_bytes()), (peak, peak));
        for n in 1..=peak / PAGE_SIZE {
            small(&mut m).unwrap();
            assert_eq!(m.used_bytes(), n * PAGE_SIZE);
            let all = m.committed_bytes();
            assert!(
                all <= peak && all > peak - short,
                "{all} of {peak}, page {n}"
            );
        }
    }

    /// A range that grows for a bigger object is one more step that commits bytes.
    #[test]
    fn a_range_that_grows_stays_below_the_keep_peak() {
        let mut m = memory(16, usize::MAX);
        let page = m.os_page();
        let ranges = [HALF - page, HALF, HALF, PAGE_SIZE].map(|b| large(&mut m, b).unwrap());
        ranges.into_iter().for_each(|r| free(&mut m, r));
        next_cycle(&mut m);
        let peak = m.keep_peak;
        assert_eq!((m.kept_large_bytes(), m.committed_bytes()), (peak, peak));
        // The biggest range that is too small grows, and the smallest one goes for it.
        let r = large(&mut m, PAGE_SIZE - page);
        assert_eq!(
            r,
            Some((ranges[3].0, PAGE_SIZE)),
            "the one that is big enough comes first"
        );
        let r = large(&mut m, PAGE_SIZE - page);
        assert_eq!(r, Some((ranges[2].0, PAGE_SIZE - page)));
        assert_eq!(m.kept_large_bytes(), HALF);
        assert_eq!(m.committed_bytes(), peak);
        // No memory for it: the range stays, for a smaller object.
        assert_eq!(
            test_commit_fail::once(|| m.take_kept_large(1, PAGE_SIZE - page)),
            None
        );
        assert_eq!(large(&mut m, HALF), Some(ranges[1]));
        assert_eq!(m.committed_bytes(), m.used_bytes());
    }

    /// Each step that commits bytes, and each GC, first gives the ranges back that lie above the keep
    /// peak: then the heap holds no more than the program had in use before.
    #[test]
    fn no_step_leaves_ranges_above_the_keep_peak() {
        let sizes = [HALF, HALF, PAGE_SIZE, 2 * PAGE_SIZE];
        let all: usize = sizes.iter().sum();
        // Memory with a shape region and these ranges, and nothing in use.
        let kept = |sizes: &[usize]| {
            let config = ep9_platform::CageConfig {
                cage_size: 32 * PAGE_SIZE,
                code_range_size: 0,
                ..ep9_platform::CageConfig::default()
            };
            let mut m = Memory::with_shape_space(&config, usize::MAX, 4 * PAGE_SIZE).unwrap();
            let ranges: Vec<_> = sizes.iter().map(|&b| large(&mut m, b).unwrap()).collect();
            ranges.into_iter().for_each(|r| free(&mut m, r));
            m
        };
        // A GC: the smallest ranges go until the bytes are at the peak, and the biggest one stays.
        for (peak, stay) in [
            (all, all),
            (all - 1, all - HALF),
            (all - 2 * HALF, all - 2 * HALF),
            (all - 2 * HALF - 1, 2 * PAGE_SIZE),
            (0, 2 * PAGE_SIZE),
        ] {
            let mut m = kept(&sizes);
            m.keep_peak = peak;
            m.set_max_cached_pages(MIN_CACHED_FREE_PAGES);
            assert_eq!((m.kept_large_bytes(), m.committed_bytes()), (stay, stay));
        }
        // A shape page, and a large object that no range is big enough for: the biggest one goes too.
        for shape in [true, false] {
            for (sizes, peak, stay) in [
                (&sizes[..], all + 4 * PAGE_SIZE, all),
                (&sizes[3..], 2 * PAGE_SIZE, 0),
            ] {
                let mut m = kept(sizes);
                m.keep_peak = peak;
                let new = if shape {
                    let i = m.alloc_shape_page().unwrap();
                    m.page(i).init(i as u32);
                    PAGE_SIZE
                } else {
                    let bytes = 4 * PAGE_SIZE;
                    assert_eq!(m.take_kept_large(5, bytes), None);
                    m.alloc_large(5, bytes).unwrap();
                    bytes
                };
                assert_eq!(
                    (m.kept_large_bytes(), m.committed_bytes()),
                    (stay, stay + new)
                );
            }
        }
    }

    /// A kept range never makes an allocation fail at the limit.
    #[test]
    fn ranges_go_before_an_allocation_fails() {
        let limit = 8 * PAGE_SIZE;
        for step in 0..4 {
            let shapes = 8 * PAGE_SIZE;
            let config = ep9_platform::CageConfig {
                cage_size: 32 * PAGE_SIZE,
                code_range_size: 0,
                ..ep9_platform::CageConfig::default()
            };
            let mut m = Memory::with_shape_space(&config, limit, shapes).unwrap();
            for r in [(); 4].map(|()| large(&mut m, PAGE_SIZE).unwrap()) {
                free(&mut m, r);
            }
            assert_eq!(m.kept_large_bytes(), 4 * PAGE_SIZE);
            // The keep peak is high, so nothing but the limit gives the ranges back.
            m.keep_peak = usize::MAX / 2;
            match step {
                0 => assert!((0..8).all(|_| small(&mut m).is_some())),
                1 => {
                    for _ in 0..8 {
                        let i = m.alloc_shape_page().unwrap();
                        m.page(i).init(i as u32);
                    }
                }
                2 => assert!(m.alloc_large(8, limit).is_some()),
                _ => assert!(m.commit_outside(limit)),
            }
            assert_eq!((m.committed_bytes(), m.used_bytes()), (limit, limit));
            assert!(!m.commit_outside(1));
        }
    }

    /// The OS has no memory for the rest of a chunk: the range goes, and the page is a new one.
    #[test]
    fn a_range_that_cannot_become_a_page_goes() {
        let mut m = memory(16, usize::MAX);
        let r = large(&mut m, HALF).unwrap();
        free(&mut m, r);
        let page = test_commit_fail::once(|| small(&mut m));
        assert!(page.is_some());
        assert_eq!((m.kept_large_bytes(), m.committed_bytes()), (0, PAGE_SIZE));
    }

    /// Random programs against a list of what is handed out: no chunk has two owners, each owner
    /// can write all of its bytes, and the counts are the sums.
    #[test]
    fn random_programs_keep_the_chunks_apart() {
        let seeds = if cfg!(miri) { 2 } else { 60 };
        let mut taken = 0;
        for seed in 1..=seeds {
            let mut x = 0x9E37_79B9_7F4A_7C15_u64.wrapping_mul(seed);
            let mut rnd = |n: u64| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x % n
            };
            let limit = if seed % 3 == 0 {
                24 * PAGE_SIZE
            } else {
                usize::MAX
            };
            let mut m = memory(if cfg!(miri) { 32 } else { 64 }, limit);
            let page = m.os_page();
            // (first chunk, committed bytes, a large object)
            let mut owned: Vec<(usize, usize, bool)> = Vec::new();
            let mut peak = 0;
            for step in 0..if cfg!(miri) { 60 } else { 800 } {
                let new = match rnd(100) {
                    0..25 => small(&mut m).map(|i| (i, PAGE_SIZE, false)),
                    25..60 => {
                        let bytes = (1 + rnd(3 * PAGE_SIZE as u64) as usize).next_multiple_of(page);
                        let kept = m.kept_large_bytes();
                        let r = large(&mut m, bytes);
                        taken += usize::from(m.kept_large_bytes() < kept);
                        if let Some((_, committed)) = r {
                            assert!(committed >= bytes && committed - bytes <= bytes / 8);
                        }
                        r.map(|(i, bytes)| (i, bytes, true))
                    }
                    60..95 if !owned.is_empty() => {
                        let (i, bytes, big) = owned.swap_remove(rnd(owned.len() as u64) as usize);
                        if big {
                            free(&mut m, (i, bytes));
                        } else {
                            m.free_small_page(i);
                        }
                        None
                    }
                    95..98 => {
                        m.age_kept_large();
                        next_cycle(&mut m);
                        None
                    }
                    98..99 => {
                        m.trim_cache();
                        m.release_kept_large();
                        None
                    }
                    _ => None,
                };
                if let Some((i, bytes, _)) = new {
                    let mine = i..i + bytes.div_ceil(PAGE_SIZE);
                    for &(j, b, _) in &owned {
                        let theirs = j..j + b.div_ceil(PAGE_SIZE);
                        let apart = mine.end <= theirs.start || theirs.end <= mine.start;
                        assert!(apart, "seed {seed} step {step}: {mine:?} {theirs:?}");
                    }
                    for at in [4096, bytes / 2, bytes - 1] {
                        // SAFETY: the committed bytes of the new owner, past its header.
                        unsafe { m.chunk_base(i).add(at.min(bytes - 1).max(64)).write(1) };
                    }
                    owned.extend(new);
                }
                let used: usize = owned.iter().map(|o| o.1).sum();
                assert_eq!(m.used_bytes(), used, "seed {seed} step {step}");
                assert_eq!(
                    m.committed_bytes(),
                    used + m.cached_bytes() + m.kept_large_bytes()
                );
                peak = peak.max(used);
                let by_cap = used + m.max_cached_pages() * PAGE_SIZE;
                // The cached pages of the floor come on top of the ranges.
                let floor = m.cached_pages().min(MIN_CACHED_FREE_PAGES) * PAGE_SIZE;
                let one = if m.kept.ranges.len() > 1 {
                    0
                } else {
                    m.kept.bytes
                };
                let kept_below = m.committed_bytes() <= (peak + floor).max(by_cap) + one;
                assert!(
                    kept_below || m.keep_peak == 0,
                    "seed {seed} step {step}: {} committed, peak {peak}, by the cap {by_cap}",
                    m.committed_bytes()
                );
                assert!(m.committed_bytes() <= limit);
            }
        }
        assert!(taken > if cfg!(miri) { 0 } else { 500 }, "{taken} taken");
    }
}

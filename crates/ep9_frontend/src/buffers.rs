//! The memory of a parse. [`arena`] makes the arena of each parse here, on the blocks of the pool of the
//! process (`ep9_mem`, H41).
//!
//! The small jobs are the skeleton of an eval text (`eval.rs`, `on_skeleton`) and one function at its first
//! call (`one.rs`). A thread keeps their arena and the buffers of their scope pass from one job to the next
//! ([`with`]), so most of them need no new memory.
//!
//! ```text
//! job     take: the thread has none now --> parse, scope pass, codegen --> clear --> give back
//!                       |                          |                                   |
//!                       |                          +-- a panic: they are freed         +-- larger than
//!                       +-- a job inside this one: new buffers                             the limit: freed
//! ```
//!
//! - They hold no result: an arena after its reset, and vectors of length 0. A job gives the same unit
//!   with new ones.
//! - A thread keeps at most [`ARENA_KEPT`] and [`ANALYSIS_KEPT`] bytes, until it ends. The limits are
//!   on what is allocated, not on what the last job used.
//! - [`make_room`] and [`long_room`] are about the heap itself: it grows in larger steps, and in huge
//!   pages for 64 to 256 KiB eval texts of one thread. Megabyte compile tables (>= 256 KiB) and the
//!   unit tables (`ep9_mem::Kept`) live in `ep9_mem`; smaller compile scratch and VM/text allocations
//!   stay on the host heap, so `make_room` skips texts >= 256 KiB (byte-budgeted for smaller jobs) and
//!   `long_room` stays for 64 to 256 KiB eval texts.
//! - The thread is that of the isolate, or its front-end worker when the isolate's stack has no room
//!   (`l1::LimitScope::small_here`). Isolates of one thread share them.
//! - The parse for the text of a TypeError (`site_text.rs`) is no small job. It uses the arena too,
//!   always the one of the worker.

use std::alloc::GlobalAlloc;
use std::cell::Cell;
use std::hint::black_box;
use std::ops::{Range, RangeInclusive};
use std::sync::atomic::{AtomicBool, Ordering};

use ep9_mem::{Arena, BLOCKS, HUGE_BLOCKS, HugeParseBlocks};
use ep9_platform::va::HUGE_PAGE;
use oxc_allocator::Allocator;

use crate::scope::ScopeAnalysis;

/// Pool threshold (`HugeParseBlocks::MIN_BLOCK`, 256 KiB): buffers at or above this live in the
/// pool and return there when cleared for TLS reuse so idle threads pin no pool blocks.
pub(crate) const POOL_UNIT: usize = HugeParseBlocks::MIN_BLOCK;

/// Compile-time table backed by [`HugeParseBlocks`]: host allocator below 256 KiB, small pool pages
/// from 256 KiB to 2 MiB, huge pool pages from 2 MiB on; exempt from `Limits::max_bytes`.
pub(crate) type PVec<T> = Vec<T, HugeParseBlocks>;

#[inline]
pub(crate) fn pvec<T>() -> PVec<T> {
    Vec::new_in(HugeParseBlocks)
}

pub(crate) fn pvec_filled<T: Clone>(value: T, len: usize) -> PVec<T> {
    let mut v = Vec::with_capacity_in(len, HugeParseBlocks);
    v.resize(len, value);
    v
}

/// Threshold above which host-backed scratch buffers are dropped before caching `Scratch` in TLS.
const HOST_KEPT: usize = 64 << 10;

#[inline]
pub(crate) fn pvec_reserve<T>(v: &mut PVec<T>, n: usize) {
    if n <= v.capacity() - v.len() {
        return;
    }
    pvec_reserve_slow(v, n);
}

#[cold]
#[inline(never)]
fn pvec_reserve_slow<T>(v: &mut PVec<T>, n: usize) {
    if v.is_empty() {
        let mut fresh = pvec();
        if fresh.try_reserve_exact(n).is_ok() {
            *v = fresh;
        }
    } else {
        let _ = v.try_reserve(n);
    }
}

#[cold]
#[inline(never)]
fn drop_pvec<T>(v: &mut PVec<T>) {
    *v = pvec();
}

#[cold]
#[inline(never)]
fn drop_vec<T>(v: &mut Vec<T>) {
    *v = Vec::new();
}

#[inline]
pub(crate) fn release_pool<T>(v: &mut PVec<T>) {
    v.clear();
    if v.capacity().saturating_mul(size_of::<T>()) >= POOL_UNIT {
        drop_pvec(v);
    }
}

/// Drops host-backed scratch buffers at or above 64 KiB while keeping small TLS buffers warm.
#[inline]
pub(crate) fn release_host<T>(v: &mut Vec<T>) {
    v.clear();
    if v.capacity().saturating_mul(size_of::<T>()) >= HOST_KEPT {
        drop_vec(v);
    }
}

thread_local! {
    /// The compile arena of this thread, empty while no scope pass or codegen job runs.
    static COMPILE_ARENA: Cell<Option<Arena>> = const { Cell::new(None) };
}

/// Runs `job` with an empty thread-local compile arena ([`Arena::no_host_limit`]). Nested jobs get
/// an arena of their own; on return (or panic) all pool chunks and large blocks go back to the pool.
pub(crate) fn with_compile_arena<R>(job: impl FnOnce(&Arena) -> R) -> R {
    let mut arena = COMPILE_ARENA
        .try_with(Cell::take)
        .ok()
        .flatten()
        .unwrap_or_else(Arena::no_host_limit);
    let result = job(&arena);
    arena.reset();
    let _ = COMPILE_ARENA.try_with(|place| place.set(Some(arena)));
    result
}

/// The largest arena that a thread keeps, in bytes.
const ARENA_KEPT: usize = 1 << 20;
/// The largest scope pass buffers that a thread keeps, in bytes.
const ANALYSIS_KEPT: usize = 1 << 20;

/// From this length on, a text has an arena of its own.
const LONG_TEXT: usize = 64 << 10;
/// From this length on, that arena is in huge pages. The last one of each chunk is there as a whole, up to
/// 6 MB for one text: a module of 700 KB takes 49 MB in place of 43 and 11% less time. From 256 KB on, one of
/// 300 KB took 26 MB in place of 21.
const HUGE_TEXT: usize = 512 << 10;

/// The arena for the parse of a text of `bytes` bytes.
///
/// Its chunks double their size from 16 KiB on. Those of 64 KiB and more are blocks of the pool, which keeps
/// the pages of a freed block for the next parse, up to a limit. The first request of the parser is a list
/// with 16 bytes for each byte of the text, so an arena of a long text has blocks of megabytes. With huge pages
/// ([`HUGE_TEXT`]) that is one page fault for 2 MiB.
pub(crate) fn arena(bytes: usize) -> Allocator {
    let blocks: &'static (dyn GlobalAlloc + Sync) = if bytes < HUGE_TEXT {
        &BLOCKS
    } else {
        &HUGE_BLOCKS
    };
    Allocator::new_in_parent(blocks)
}

thread_local! {
    static KEPT: Cell<Option<(Allocator, ScopeAnalysis)>> = const { Cell::new(None) };
}

/// Runs `job`, the parse of a text of `bytes` bytes, with an empty arena and an empty analysis. The analysis
/// that `job` leaves gives its buffers to the next job. The arena of a long text goes back to the pool.
pub(crate) fn with<R>(bytes: usize, job: impl FnOnce(&Allocator, &mut ScopeAnalysis) -> R) -> R {
    let new = || (self::arena(0), ScopeAnalysis::default());
    let (mut arena, mut analysis) = KEPT.take().unwrap_or_else(new);
    let long = (bytes >= LONG_TEXT).then(|| self::arena(bytes));
    let made = job(long.as_ref().unwrap_or(&arena), &mut analysis);
    drop(long);
    // This frees all but the newest chunk.
    arena.reset();
    if arena.capacity() > ARENA_KEPT {
        arena = self::arena(0);
    }
    analysis = analysis.cleared();
    if analysis.buffer_bytes() > ANALYSIS_KEPT {
        analysis = ScopeAnalysis::default();
    }
    KEPT.set(Some((arena, analysis)));
    made
}

/// Below the size from which glibc maps a block by itself, and gives free memory back: 128 KB at
/// first, and then more.
const STEP: usize = 120 << 10;
/// What the unit of a first call left in the heap when it was there. [`take_long`] still counts so.
const FIRST_CALL: usize = 8 << 10;
/// Minimum estimated heap bytes counted per small job for [`make_room`].
const SMALL_JOB: usize = 1 << 10;
/// The most room for an eval that is shorter. With 4 MB nothing was faster, and the first call of one
/// function of 600 KB took 4 MB more.
const MOST: usize = 1 << 20;

/// In the thread that asked for a compile of `bytes` bytes, after it and before the load of the unit.
/// `eval`: of an eval or of one function at its first call.
///
/// glibc only. A job leaves many small blocks that stay: its text, and what the VM keeps for its functions
/// (the tables of its unit and large compile tables are not in this heap). The heap grows by what one
/// block needs, and in every thread but the first one each growth is a system call: one for each 4 KB of
/// small blocks. One larger block, free again at once, makes them one call for its size. Nothing touches
/// it, so it takes no memory of its own.
///
/// Texts at or above [`POOL_UNIT`] (256 KiB) put their large compile tables in `ep9_mem` and skip
/// `make_room`, so glibc's mmap threshold does not climb into megabytes and trap peak/idle memory.
/// Small jobs accumulate estimated heap bytes up to [`STEP`] before growing the heap in one step.
pub(crate) fn make_room(bytes: usize, eval: bool) {
    thread_local! {
        static BUDGET: Cell<usize> = const { Cell::new(STEP) };
    }
    if GLIBC && bytes < POOL_UNIT && !take_long(bytes) {
        let mut budget = BUDGET.get();
        let make = room(bytes, eval, &mut budget);
        BUDGET.set(budget);
        if let Some(room) = make {
            drop(black_box(Vec::<u8>::with_capacity(room)));
        }
    }
}

/// The block of [`make_room`] for a job of `bytes` bytes, updating the accumulated small-job `budget`.
fn room(bytes: usize, eval: bool, budget: &mut usize) -> Option<usize> {
    if bytes >= POOL_UNIT {
        return None;
    }
    let unit = bytes.saturating_mul(8);
    let most = if eval { MOST } else { STEP };
    if unit > STEP {
        *budget = 0;
        Some(unit.min(most))
    } else {
        let next = budget.saturating_add(unit.max(SMALL_JOB));
        if next >= STEP {
            *budget = 0;
            Some(STEP)
        } else {
            *budget = next;
            None
        }
    }
}

const GLIBC: bool = cfg!(all(target_os = "linux", target_env = "gnu"));

/// The texts for [`long_room`], by their length. A shorter one takes less memory than it costs
/// to clear a huge page. The compile of a longer one has tables of megabytes, which must stay mappings of
/// their own (see [`make_room`]): with a room before it, one text of 2 MB took 151 MB in place of 132.
const LONG: RangeInclusive<usize> = (64 << 10)..=(256 << 10);
/// The size of a room: one whole huge page, wherever the heap ends now. Its last page has a header of
/// glibc, so the huge page there is lost, and a larger room loses fewer: 12 MiB made later texts 1 to 2%
/// faster. But then glibc has all blocks below 12 MiB in the heap: a module of 3 MB kept 135 MB in place
/// of 95, and 98 with this size.
const ROOM: usize = 2 * HUGE_PAGE;
/// With less than this behind the newest text, a new room is made. So the second long text gets one too.
const ENOUGH: usize = HUGE_PAGE / 2;

/// The room of a thread ([`long_room`]).
#[derive(Default)]
struct Room {
    /// Its addresses. Empty: the thread has none.
    at: Range<usize>,
    /// What is left of it at least.
    left: usize,
    /// The block between the end of the heap and the first huge page. Nothing reads or writes it.
    below: Vec<u8>,
}

thread_local! {
    static NEWEST: Cell<Room> = Cell::new(Room::default());
}

/// Before the compile of the eval text `text`, in the thread that asked for it. A long text ([`LONG`]) gets
/// the memory for the lists of the compile, and of the first calls of its functions, in huge pages: one
/// page fault for 2 MiB, not one for each 4 KiB.
///
/// ```text
/// the heap of glibc      used | below | huge page | huge page | ...  | end: a page that glibc writes
///                             |       |<- the compile, the next texts
///                             +-- the first time: a block that stays and that nothing touches
/// ```
///
/// Only on Linux with glibc and huge pages. It is all advice: a heap that grows in another way, or a system
/// that has no memory for a room, gives the same small pages as before.
/// - A huge page needs 2 MiB that nothing touched. So the first long text must not begin in the middle
///   of one, and [`make_room`] cuts no room out of this one while enough is left ([`take_long`]).
/// - The room is free memory of the heap, and glibc takes the next blocks from its start. Only the huge
///   pages that are really used take memory, the last one of them whole: up to 2 MB more, by where in a
///   huge page the largest moment of the program is.
/// - So only one thread of a process gets rooms, the first one with a long text: with a room in each
///   thread, 20 isolates that evaluate one text of 64 KB each took 20% more memory.
/// - `text` was copied just now, so its address says how much of the room is used. If it lies
///   elsewhere, a new room costs a few microseconds.
/// - As in [`make_room`], glibc then has blocks up to the size of the room in the heap. A text of 2 MB
///   that comes after a long one takes up to 12% more memory.
pub(crate) fn long_room(text: &str) {
    static TAKEN: AtomicBool = AtomicBool::new(false);
    if GLIBC && text.len() >= *LONG.start() {
        let mut room = NEWEST.take();
        room.before(text, &TAKEN);
        NEWEST.set(room);
    }
}

impl Room {
    /// `taken`: a thread has the rooms of the process. It stays true when that thread ends.
    fn before(&mut self, text: &str, taken: &AtomicBool) {
        self.left = 0;
        if !LONG.contains(&text.len()) {
            return;
        }
        if self.has_enough(text.as_ptr().addr()) {
            self.left = ENOUGH;
        } else if !self.at.is_empty()
            || !taken.swap(true, Ordering::Relaxed) && ep9_platform::has_huge_pages()
        {
            *self = std::mem::take(self).renewed().unwrap_or_default();
        }
    }

    fn has_enough(&self, at: usize) -> bool {
        self.at.contains(&at) && self.at.end - at >= ENOUGH
    }

    /// `None`: the system has no memory for a room. Then the thread gets no other one.
    fn renewed(mut self) -> Option<Room> {
        let is_first = self.at.is_empty();
        if is_first {
            // glibc maps the first block of a size by itself. After that is free it takes such blocks
            // from the heap.
            drop(black_box(untouched(ROOM)?));
        }
        let mut block = untouched(ROOM)?;
        ep9_platform::advise_huge_room(&mut block);
        let start = block.as_ptr().addr();
        self.at = start..start + ROOM;
        self.left = ROOM;
        drop(black_box(block));
        if is_first {
            let below = start.next_multiple_of(HUGE_PAGE) - start;
            self.below = black_box(untouched(below)?);
            self.left -= below;
        }
        Some(self)
    }
}

/// A block of the process heap that nothing wrote to.
fn untouched(bytes: usize) -> Option<Vec<u8>> {
    let mut block = Vec::new();
    block.try_reserve_exact(bytes).ok()?;
    Some(block)
}

/// A job for `bytes` bytes of text fits in what is left of the room of [`long_room`], with 8 bytes for each one.
fn take_long(bytes: usize) -> bool {
    let mut room = NEWEST.take();
    let unit = bytes.saturating_mul(8).max(FIRST_CALL);
    let fits = unit <= room.left;
    room.left = if fits { room.left - unit } else { 0 };
    NEWEST.set(room);
    fits
}

/// Test only: the bytes of the arena and of the analysis that this thread keeps now. `None`: it has
/// none, after a panic or before the first job.
#[cfg(test)]
pub(crate) fn kept_bytes() -> Option<(usize, usize)> {
    let kept = KEPT.take()?;
    let bytes = (kept.0.capacity(), kept.1.buffer_bytes());
    KEPT.set(Some(kept));
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use std::panic::{catch_unwind, resume_unwind};

    use super::*;

    #[test]
    fn a_job_inside_a_job_has_its_own_buffers() {
        with(0, |outer, _| {
            let text = outer.alloc_str("outer");
            with(0, |inner, analysis| {
                assert_eq!((inner.capacity(), analysis.buffer_bytes()), (0, 0));
                inner.alloc_str("inner");
            });
            assert_eq!(text, "outer");
        });
        assert!(kept_bytes().is_some_and(|(arena, _)| arena > 0));
        with(0, |arena, _| assert_eq!(arena.used_bytes(), 0));
    }

    /// The chunks of an arena are blocks of the pool, for a short text and for a long one.
    #[test]
    fn an_arena_is_in_the_pool() {
        for bytes in [0, HUGE_TEXT - 1, HUGE_TEXT] {
            let arena = arena(bytes);
            arena.alloc_slice_copy(&[7u8; 3 << 20]);
            // The other tests of this process have blocks too.
            assert!(ep9_mem::stats().in_use >= 3 << 20);
        }
    }

    /// The arena of a long text is not the one that the thread keeps.
    #[test]
    fn a_long_text_has_an_arena_of_its_own() {
        with(LONG_TEXT - 1, |arena, _| arena.alloc_str("kept").len());
        let kept = kept_bytes().expect("buffers").0;
        assert!(kept > 0);
        for bytes in [LONG_TEXT, 1 << 30] {
            with(bytes, |arena, _| {
                assert_eq!(arena.capacity(), 0);
                arena.alloc_str(&"x".repeat(LONG_TEXT)).len()
            });
            assert_eq!(kept_bytes().expect("buffers").0, kept);
        }
    }

    #[test]
    fn a_panic_leaves_no_buffers() {
        with(0, |arena, _| arena.alloc_str("kept").len());
        assert!(kept_bytes().is_some());
        let job = || with(0, |_, _| resume_unwind(Box::new("a test")));
        assert!(catch_unwind(job).is_err());
        assert_eq!(kept_bytes(), None);
        with(0, |arena, _| assert_eq!(arena.capacity(), 0));
        assert!(kept_bytes().is_some());
    }

    /// Medium texts have room of their own up to `MOST`; large texts (`>= POOL_UNIT`) use the pool
    /// instead of raising glibc's mmap threshold; short ones accumulate up to `STEP`.
    #[test]
    fn the_room_has_a_limit() {
        for eval in [false, true] {
            let mut budget = STEP;
            assert_eq!(room(0, eval, &mut budget), Some(STEP));
            assert_eq!(budget, 0);
            for _ in 1..STEP / SMALL_JOB {
                assert_eq!(room(0, eval, &mut budget), None);
            }
            assert_eq!(room(0, eval, &mut budget), Some(STEP));
            assert_eq!(budget, 0);

            assert_eq!(room(POOL_UNIT, eval, &mut budget), None);
            assert_eq!(room(usize::MAX, eval, &mut budget), None);
        }
        let mut budget = 0;
        assert_eq!(room(STEP / 2, false, &mut budget), Some(STEP));
        assert_eq!(room(STEP / 2, true, &mut budget), Some(4 * STEP));
        assert_eq!(room(POOL_UNIT - 1, false, &mut budget), Some(STEP));
        assert_eq!(room(POOL_UNIT - 1, true, &mut budget), Some(MOST));
        make_room(0, false);
        make_room(POOL_UNIT - 1, true);
        make_room(MOST, true);
    }

    #[test]
    fn a_room_is_renewed_when_a_text_lies_near_its_end_or_elsewhere() {
        let none = Room::default();
        assert!(!none.has_enough(0) && !none.has_enough(1 << 30));
        let mut room = none.renewed().unwrap();
        assert_eq!(room.at.len(), ROOM);
        // The first huge page begins behind `below`, if glibc took the room from its heap.
        assert!(room.below.capacity() < HUGE_PAGE);
        assert_eq!(room.left, ROOM - room.below.capacity());
        let Range { start, end } = room.at;
        assert!(room.has_enough(start) && room.has_enough(end - ENOUGH));
        for other in [start - 1, end - ENOUGH + 1, end, end + 1] {
            assert!(!room.has_enough(other));
        }
        let below = room.below.as_ptr();
        for _ in 0..3 {
            room = room.renewed().unwrap();
            assert_eq!((room.at.len(), room.left), (ROOM, ROOM));
        }
        assert_eq!(room.below.as_ptr(), below);
    }

    /// The first thread with a long text gets the rooms, and no other one.
    #[test]
    fn only_one_thread_gets_rooms() {
        let text = |bytes: usize| "x".repeat(bytes);
        let taken = AtomicBool::new(false);
        let mut room = Room::default();
        for not_long in [LONG.start() - 1, LONG.end() + 1] {
            room.before(&text(not_long), &taken);
            assert!(room.at.is_empty() && !taken.load(Ordering::Relaxed));
        }
        room.before(&text(*LONG.start()), &taken);
        assert!(taken.load(Ordering::Relaxed));
        // A system without huge pages gets no room.
        assert_eq!(!room.at.is_empty(), ep9_platform::has_huge_pages());
        let mut other = Room::default();
        other.before(&text(*LONG.end()), &taken);
        assert_eq!((other.at.len(), other.left), (0, 0));
        // The thread that has them gets the next one. A text that is too long gets none, and uses this one up.
        room = Room::default().renewed().unwrap();
        room.at = 0..1;
        room.before(&text(*LONG.end()), &taken);
        assert_eq!((room.at.len(), room.left), (ROOM, ROOM));
        room.before(&text(LONG.end() + 1), &taken);
        assert_eq!((room.at.len(), room.left), (ROOM, 0));
    }

    #[test]
    fn a_block_that_the_system_does_not_have_is_no_room() {
        assert!(untouched(usize::MAX / 4).is_none());
        assert_eq!(untouched(0).map(|block| block.capacity()), Some(0));
    }

    /// [`make_room`] cuts nothing out of a room while the units after a long text fit in it.
    #[test]
    fn what_is_left_of_a_room_is_for_the_units_after_a_long_text() {
        let left = || {
            let room = NEWEST.take();
            let left = room.left;
            NEWEST.set(room);
            left
        };
        assert!(!take_long(1));
        long_room(&"x".repeat(LONG.start() - 1));
        assert_eq!(left(), 0);
        // First calls, until the room is used up. Then `make_room` works as without a room.
        let room = Room::default().renewed().unwrap();
        let first = room.left;
        assert!(first > HUGE_PAGE && first <= ROOM);
        NEWEST.set(room);
        make_room(1, true);
        assert_eq!(left(), if GLIBC { first - FIRST_CALL } else { first });
        let calls = (0..10_000).take_while(|_| take_long(1)).count();
        assert_eq!(
            (calls, left()),
            ((first / FIRST_CALL) - usize::from(GLIBC), 0)
        );
        assert!(!take_long(0));
        // A text whose unit is larger than what is left takes nothing.
        NEWEST.set(NEWEST.take().renewed().unwrap());
        assert!(take_long(*LONG.start()));
        assert_eq!(left(), ROOM - 8 * LONG.start());
        assert!(!take_long(ROOM / 8) && !take_long(1));
        assert!(!take_long(usize::MAX));
    }

    /// Pool-backed analysis tables (`>= 64 KiB`) return to the pool when cleared, and total kept
    /// analysis buffers stay bounded by `ANALYSIS_KEPT`.
    #[test]
    fn a_large_analysis_is_freed() {
        for (room, kept) in [(POOL_UNIT - 4, POOL_UNIT - 4), (POOL_UNIT, 0)] {
            with(0, |_, analysis| {
                *analysis = ScopeAnalysis::with_table_room(room);
            });
            assert_eq!(kept_bytes().map(|(_, analysis)| analysis), Some(kept));
        }
    }

    #[test]
    fn compile_arena_resets_and_handles_nesting() {
        with_compile_arena(|outer| {
            assert_eq!(outer.used_bytes(), 0);
            let mut v = Vec::new_in(outer);
            v.extend_from_slice(&[1u32, 2, 3]);
            let inner_sum = with_compile_arena(|inner| {
                assert_eq!(inner.used_bytes(), 0);
                let mut w = Vec::new_in(inner);
                w.extend_from_slice(&[10u32; 100]);
                w.iter().sum::<u32>()
            });
            assert_eq!(inner_sum, 1000);
            assert_eq!(&v[..], &[1, 2, 3]);
        });
        with_compile_arena(|arena| assert_eq!(arena.used_bytes(), 0));
    }

    /// The limit is on what the arena has after its reset.
    #[test]
    fn a_large_arena_is_freed() {
        let after = |bytes: usize| {
            with(0, |arena, _| arena.alloc_str(&"x".repeat(bytes)).len());
            kept_bytes().expect("buffers").0
        };
        assert!((1..=ARENA_KEPT).contains(&after(ARENA_KEPT / 2)));
        assert_eq!(after(ARENA_KEPT + 1), 0);
        assert!((1..=ARENA_KEPT).contains(&after(1)));
    }
}

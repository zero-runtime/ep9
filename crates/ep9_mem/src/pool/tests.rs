//! The pool over a system that is a part of the test: the memory comes from the global allocator, and the test
//! sees each call. So the logic of the pool runs in Miri too, and with any page size.

use std::alloc::{Layout, alloc_zeroed, dealloc};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};

use super::*;
use crate::model::{Rng, STEPS};

const KIB: usize = 1 << 10;
const MIB: usize = 1 << 20;

/// The state of a unit of 64 KiB.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Unit {
    Shut,
    Open,
    Lazy,
}

struct Range {
    ptr: NonNull<u8>,
    size: usize,
    units: Mutex<Vec<Unit>>,
}

// SAFETY: the pointer is the memory of the range, which each block uses alone.
unsafe impl Send for Range {}
// SAFETY: as above.
unsafe impl Sync for Range {}

impl Range {
    fn layout(size: usize) -> Layout {
        Layout::from_size_align(size, HUGE_PAGE).unwrap()
    }

    /// The ends of each unit hold [`FREED`] as long as nobody has the unit.
    fn fill(&self, at: usize, len: usize) {
        for unit in (at..at + len).step_by(UNIT) {
            for end in [unit, unit + UNIT - 64] {
                // SAFETY: inside of the range; no block that is in use has it.
                unsafe { self.ptr.add(end).write_bytes(FREED, 64) };
            }
        }
    }

    fn is_filled(&self, at: usize, len: usize) -> bool {
        (at..at + len).step_by(UNIT).all(|unit| {
            [unit, unit + UNIT - 64].into_iter().all(|end| {
                // SAFETY: inside of the range. `fill` wrote these bytes, or a block did.
                let bytes = unsafe { self.ptr.add(end).cast::<[u8; 64]>().read() };
                bytes == [FREED; 64]
            })
        })
    }

    fn change(&self, page: usize, at: usize, len: usize, f: impl Fn(Unit) -> Unit) {
        assert!(len > 0 && at + len <= self.size, "{at:#x}, {len:#x}");
        for n in [at, len] {
            assert!(n.is_multiple_of(page) && n.is_multiple_of(UNIT), "{n:#x}");
        }
        let mut units = self.units.lock().unwrap();
        units[at / UNIT..(at + len) / UNIT]
            .iter_mut()
            .for_each(|unit| *unit = f(*unit));
    }
}

impl Drop for Range {
    fn drop(&mut self) {
        // SAFETY: from `reserve`, with this layout.
        unsafe { dealloc(self.ptr.as_ptr(), Range::layout(self.size)) };
    }
}

struct Test {
    page: usize,
    huge: bool,
    gone: Option<Gone>,
    /// The next calls of `hide` fail.
    keeps: AtomicBool,
    /// Every so many calls of `commit` fail; 0: none.
    refuse: AtomicUsize,
    commits: AtomicUsize,
    committed: AtomicUsize,
    given_back: AtomicUsize,
    advised: AtomicUsize,
    populated: AtomicUsize,
}

impl Test {
    const fn new(gone: Gone) -> Test {
        Test {
            page: 4 * KIB,
            huge: true,
            gone: Some(gone),
            keeps: AtomicBool::new(false),
            refuse: AtomicUsize::new(0),
            commits: AtomicUsize::new(0),
            committed: AtomicUsize::new(0),
            given_back: AtomicUsize::new(0),
            advised: AtomicUsize::new(0),
            populated: AtomicUsize::new(0),
        }
    }
}

impl System for Test {
    type Range = Range;
    const REGION: usize = 8 * MIB;

    fn reserve(&self, size: usize, _: bool) -> Option<Range> {
        assert!(size.is_multiple_of(self.page) && size.is_multiple_of(UNIT));
        // Miri has real memory for each byte.
        if size > if cfg!(miri) { 16 * MIB } else { 600 * MIB } {
            return None;
        }
        // SAFETY: the size is not 0.
        let ptr = NonNull::new(unsafe { alloc_zeroed(Range::layout(size)) })?;
        let units = Mutex::new(vec![Unit::Shut; size / UNIT]);
        let range = Range { ptr, size, units };
        if size == Self::REGION {
            range.fill(0, size);
        }
        Some(range)
    }

    fn base(&self, range: &Range) -> NonNull<u8> {
        range.ptr
    }

    fn len(&self, range: &Range) -> usize {
        range.size
    }

    fn commit(&self, range: &Range, at: usize, len: usize) -> bool {
        let n = self.commits.fetch_add(1, Relaxed) + 1;
        let refuse = self.refuse.load(Relaxed);
        if refuse > 0 && n.is_multiple_of(refuse) {
            return false;
        }
        range.change(self.page, at, len, |unit| match unit {
            Unit::Lazy => panic!("not a commit but a reuse"),
            _ => Unit::Open,
        });
        self.committed.fetch_add(len, Relaxed);
        true
    }

    fn huge_pages(&self) -> bool {
        self.huge
    }

    fn advise_small(&self, range: &Range, at: usize, len: usize) {
        assert_eq!((at, len), (0, range.size));
    }

    fn advise_huge(&self, range: &Range, at: usize, len: usize) {
        range.change(self.page, at, len, |unit| unit);
        assert!((range.ptr.addr().get() + at).is_multiple_of(HUGE_PAGE));
        assert!(len.is_multiple_of(HUGE_PAGE));
        self.advised.fetch_add(len, Relaxed);
    }

    fn populate(&self, range: &Range, at: usize, len: usize) {
        range.change(self.page, at, len, |unit| {
            assert_eq!(unit, Unit::Open);
            unit
        });
        self.populated.fetch_add(len, Relaxed);
    }

    unsafe fn give_back(&self, range: &Range, at: usize, len: usize) -> Option<Gone> {
        let to = match self.gone? {
            Gone::Open => Unit::Open,
            Gone::Lazy => Unit::Lazy,
            Gone::Shut => Unit::Shut,
        };
        range.change(self.page, at, len, |unit| {
            assert_eq!(unit, Unit::Open, "it went back before");
            to
        });
        range.fill(at, len);
        self.given_back.fetch_add(len, Relaxed);
        self.gone
    }

    fn reuse(&self, range: &Range, at: usize, len: usize) {
        range.change(self.page, at, len, |unit| match unit {
            Unit::Lazy => Unit::Open,
            other => other,
        });
    }

    unsafe fn hide(&self, range: &Range, at: usize, len: usize) -> bool {
        if self.keeps.load(Relaxed) {
            return false;
        }
        range.change(self.page, at, len, |_| Unit::Shut);
        range.fill(at, len);
        true
    }
}

/// The forms of a pool: a debug build, Linux, macOS, Windows, and a system that refuses to take pages back.
fn forms() -> [Pool<Test>; 5] {
    let refuses = Test {
        gone: None,
        ..Test::new(Gone::Open)
    };
    [
        Pool::new(Test::new(Gone::Open), true, false),
        Pool::new(Test::new(Gone::Open), false, false),
        Pool::new(Test::new(Gone::Lazy), false, false),
        Pool::new(Test::new(Gone::Shut), false, true),
        Pool::new(refuses, false, false),
    ]
}

/// As Linux: the pages go at once, and the block stays open.
fn linux() -> Pool<Test> {
    Pool::new(Test::new(Gone::Open), false, false)
}

fn with(pool: &Pool<Test>, f: impl FnOnce(&mut Limits)) {
    let mut limits = pool.limits();
    f(&mut limits);
    pool.set_limits(limits);
}

fn free(pool: &Pool<Test>, ptr: NonNull<u8>) {
    // SAFETY: the tests use no block after its free.
    assert!(unsafe { pool.free(ptr) });
}

fn resize(pool: &Pool<Test>, ptr: NonNull<u8>, size: usize, stay: bool) -> Resize {
    // SAFETY: the tests use no byte behind the new size.
    unsafe { pool.resize(ptr, size, stay) }
}

/// The range of a block and its place there.
fn place(pool: &Pool<Test>, ptr: NonNull<u8>) -> Option<(&Range, usize)> {
    let addr = ptr.addr().get();
    let range = pool.ranges[pool.region_of(addr)?].get()?;
    Some((range, addr - range.ptr.addr().get()))
}

/// Each unit of a block in use can be read and written.
fn is_open(pool: &Pool<Test>, ptr: NonNull<u8>, len: usize) -> bool {
    place(pool, ptr).is_none_or(|(range, at)| {
        let units = range.units.lock().unwrap();
        units[at / UNIT..(at + len) / UNIT]
            .iter()
            .all(|&unit| unit == Unit::Open)
    })
}

fn write(ptr: NonNull<u8>, len: usize, seed: u64) {
    for at in (0..len).step_by(UNIT) {
        // SAFETY: a block in use with `len` bytes.
        unsafe {
            ptr.add(at).cast::<u64>().write(seed ^ at as u64);
            ptr.add(at + UNIT - 8).cast::<u64>().write(!seed);
        }
    }
}

fn check(ptr: NonNull<u8>, len: usize, seed: u64) {
    for at in (0..len).step_by(UNIT) {
        // SAFETY: a block in use with `len` bytes, which `write` filled.
        let ends = unsafe {
            (
                ptr.add(at).cast::<u64>().read(),
                ptr.add(at + UNIT - 8).cast::<u64>().read(),
            )
        };
        assert_eq!(ends, (seed ^ at as u64, !seed), "unit {}", at / UNIT);
    }
}

/// Risk 1 (a): the blocks in use, as the test knows them.
struct Model<'a> {
    pool: &'a Pool<Test>,
    live: Vec<(NonNull<u8>, usize, u64)>,
    /// The start and the end of each.
    ranges: BTreeMap<usize, usize>,
}

impl Model<'_> {
    /// `fresh`: the pool gave it out just now.
    fn add(&mut self, ptr: NonNull<u8>, len: usize, seed: u64, fresh: bool) {
        let from = ptr.addr().get();
        let before = self.ranges.range(..from + len).next_back();
        assert!(before.is_none_or(|(_, &end)| end <= from), "an overlap");
        assert!(is_open(self.pool, ptr, len));
        if let Some((range, at)) = place(self.pool, ptr)
            && self.pool.checks
            && fresh
        {
            assert!(range.is_filled(at, len), "written while it was free");
            let size = len.next_power_of_two();
            // The small side. (A small block that wants the alignment of a huge page is on the other one.)
            let index = self.pool.region_of(from).unwrap();
            if self.pool.lock().regions[index].shift == UNIT.trailing_zeros() {
                let behind = range.units.lock().unwrap()[(at + size) / UNIT];
                assert_eq!(behind, Unit::Shut);
            }
        }
        write(ptr, len, seed);
        self.ranges.insert(from, from + len);
        self.live.push((ptr, len, seed));
    }

    fn take_out(&mut self, i: usize) -> (NonNull<u8>, usize, u64) {
        let (ptr, len, seed) = self.live.swap_remove(i);
        check(ptr, len, seed);
        self.ranges.remove(&ptr.addr().get());
        (ptr, len, seed)
    }

    fn step(&mut self, rng: &mut Rng) {
        let pool = self.pool;
        let (what, seed) = (rng.below(1000), rng.next());
        if what < 450 && self.live.len() < 24 {
            let size = match rng.one_in(8) {
                true => UNIT + rng.below(4 * MIB - UNIT),
                false => UNIT + rng.below(4 * UNIT),
            };
            let align = match rng.one_in(20) {
                true => UNIT << rng.below(6),
                false => 16,
            };
            match pool.take(size, align, rng.one_in(2)) {
                Ok(ptr) => {
                    assert!(ptr.addr().get().is_multiple_of(align.max(UNIT)));
                    self.add(ptr, size.next_multiple_of(UNIT), seed, true);
                }
                Err(full) => assert_eq!(full, Full::Host),
            }
        } else if what < 950 && !self.live.is_empty() {
            let (ptr, len, old) = self.take_out(rng.below(self.live.len()));
            if what < 850 {
                return free(pool, ptr);
            }
            let size = 1 + rng.below(2 * len);
            match resize(pool, ptr, size, rng.one_in(2)) {
                Resize::Done => {
                    let new = size.next_multiple_of(UNIT);
                    check(ptr, new.min(len), old);
                    self.add(ptr, new, seed, false);
                }
                Resize::Move | Resize::Full => self.add(ptr, len, old, false),
                Resize::Foreign => panic!("a block of the pool"),
            }
        } else if what < 970 {
            let keep = rng.below(8 * MIB);
            pool.trim(keep);
            assert!(pool.stats().free_warm <= keep);
        } else if what < 980 {
            pool.trim_unused();
        } else if what < 990 {
            with(pool, |limits| limits.keep_bytes = rng.below(24) * MIB);
        }
    }
}

fn model(pool: &Pool<Test>, seed: u64, steps: usize) {
    let mut rng = Rng(seed);
    let mut model = Model {
        pool,
        live: Vec::new(),
        ranges: BTreeMap::new(),
    };
    for _ in 0..steps {
        model.step(&mut rng);
        let stats = pool.stats();
        let in_use = model.live.iter().map(|block| block.1).sum::<usize>();
        assert_eq!(stats.in_use, in_use);
        assert!(stats.free_warm <= pool.limits().keep_bytes);
    }
    while !model.live.is_empty() {
        free(pool, model.take_out(0).0);
    }
    pool.trim(0);
    let stats = pool.stats();
    assert_eq!((stats.in_use, stats.free_warm, stats.huge), (0, 0, 0));
}

#[test]
fn random_steps() {
    for (i, pool) in forms().iter().enumerate() {
        model(pool, 1 + i as u64, STEPS / 5);
    }
}

/// The system refuses each fifth commit: the caller hears it, and the books stay right.
#[test]
fn random_steps_with_little_memory() {
    for (i, pool) in forms().iter().enumerate() {
        pool.system.refuse.store(5, Relaxed);
        model(pool, 100 + i as u64, STEPS / 50);
    }
}

/// A system with pages of 64 KiB, as some arm64 kernels: each size and place of a call is a multiple of it (the
/// test system checks that). It has no huge pages of 2 MiB.
#[test]
fn random_steps_with_pages_of_64_kib() {
    for (checks, exact) in [(true, false), (false, false), (false, true)] {
        let system = Test {
            page: 64 * KIB,
            huge: false,
            ..Test::new(if exact { Gone::Shut } else { Gone::Open })
        };
        model(&Pool::new(system, checks, exact), 7, STEPS / 50);
    }
}

/// 8 threads take blocks, give some of them to the others and free what they get.
#[test]
fn threads() {
    struct Sent(NonNull<u8>, usize, u64);
    // SAFETY: a block in use, which the first thread does not use any more.
    unsafe impl Send for Sent {}

    for pool in &forms() {
        let table = Mutex::new(Vec::<Sent>::new());
        std::thread::scope(|s| {
            for t in 0..8 {
                let table = &table;
                s.spawn(move || {
                    let mut rng = Rng(t);
                    for _ in 0..STEPS / 100 {
                        let len = UNIT << rng.below(4);
                        let seed = rng.next();
                        if let Ok(ptr) = pool.take(len, 1, false) {
                            write(ptr, len, seed);
                            table.lock().unwrap().push(Sent(ptr, len, seed));
                        }
                        let mut table = table.lock().unwrap();
                        let n = table.len();
                        let got = (n > 16).then(|| table.swap_remove(rng.below(n)));
                        drop(table);
                        if let Some(Sent(ptr, len, seed)) = got {
                            check(ptr, len, seed);
                            free(pool, ptr);
                        }
                        if rng.one_in(200) {
                            pool.trim(rng.below(MIB));
                        }
                    }
                });
            }
        });
        for Sent(ptr, len, seed) in table.into_inner().unwrap() {
            check(ptr, len, seed);
            free(pool, ptr);
        }
        assert_eq!(pool.stats().in_use, 0);
    }
}

fn take(pool: &Pool<Test>, size: usize) -> NonNull<u8> {
    pool.take(size, 1, false).unwrap()
}

/// (free_warm, all bytes that went back), in KiB.
fn warm_and_back(pool: &Pool<Test>) -> (usize, usize) {
    let back = pool.system.given_back.load(Relaxed);
    (pool.stats().free_warm / KIB, back / KIB)
}

/// Way 1: above the keep limit the oldest go back, at the free. A block above the limit goes alone.
#[test]
fn the_keep_limit() {
    let pool = linux();
    with(&pool, |limits| limits.keep_bytes = 256 * KIB);
    let blocks = [(); 5].map(|()| take(&pool, 64 * KIB));
    let large = take(&pool, MIB);
    blocks[..4].iter().for_each(|&block| free(&pool, block));
    assert_eq!(warm_and_back(&pool), (256, 0));
    free(&pool, blocks[4]);
    assert_eq!(warm_and_back(&pool), (256, 64), "the oldest went");
    free(&pool, large);
    assert_eq!(warm_and_back(&pool), (256, 1024 + 64), "the large one went");
    // The newest comes first, and the one that went back last of all.
    let again = [(); 5].map(|()| take(&pool, 64 * KIB));
    let [a, b, c, d, e] = blocks;
    assert_eq!(again, [e, d, c, b, a]);
    assert_eq!(warm_and_back(&pool), (0, 1024 + 64));
    again.into_iter().for_each(|block| free(&pool, block));
    // A lower limit holds at once.
    with(&pool, |limits| limits.keep_bytes = 100 * KIB);
    assert_eq!(warm_and_back(&pool).0, 64);
}

/// A request above the keep limit has no use for the warm blocks, so they do not add to the peak.
#[test]
fn a_large_request_leaves_nothing_warm() {
    let pool = linux();
    with(&pool, |limits| limits.keep_bytes = 512 * KIB);
    // The second one has a range of its own (Miri has no memory for that).
    let own = if cfg!(miri) { 3 * MIB } else { 100 * MIB };
    for large in [512 * KIB + 1, own] {
        let blocks = [64 * KIB, 256 * KIB].map(|size| take(&pool, size));
        blocks.into_iter().for_each(|block| free(&pool, block));
        let other = take(&pool, 512 * KIB);
        assert_eq!(warm_and_back(&pool).0, 320, "the limit itself is not large");
        let large = take(&pool, large);
        assert_eq!(warm_and_back(&pool).0, 0);
        free(&pool, large);
        free(&pool, other);
        assert_eq!(pool.trim(0), 512 * KIB);
    }
}

/// Way 2 and way 4: `trim`.
#[test]
fn trim_to_a_size() {
    let pool = linux();
    let blocks = [MIB, 64 * KIB, 128 * KIB].map(|size| take(&pool, size));
    blocks.into_iter().for_each(|block| free(&pool, block));
    assert_eq!(pool.trim(2 * MIB), 0);
    assert_eq!(pool.trim(200 * KIB), MIB);
    assert_eq!(warm_and_back(&pool), (192, 1024));
    assert_eq!(pool.trim(0), 192 * KIB);
    assert_eq!(pool.trim(0), 0);
}

/// Where the system has huge pages "always", a block that did not ask for them has them too: the last one goes
/// back as a whole. Windows never gave access to that part.
#[test]
fn the_last_huge_page_goes_as_a_whole() {
    for (pool, back) in [
        (linux(), 4 * MIB),
        (Pool::new(Test::new(Gone::Shut), false, true), 3 * MIB),
    ] {
        for _ in 0..2 {
            let block = take(&pool, 3 * MIB);
            free(&pool, block);
            assert_eq!(pool.trim(0), 3 * MIB);
            assert_eq!(pool.system.given_back.swap(0, Relaxed), back);
        }
    }
}

/// Way 3: what nobody took between two collections goes.
#[test]
fn trim_what_nobody_used() {
    let pool = linux();
    let (a, b) = (take(&pool, 64 * KIB), take(&pool, 128 * KIB));
    free(&pool, a);
    free(&pool, b);
    assert_eq!(pool.trim_unused(), 0, "both are new");
    assert_eq!(take(&pool, 64 * KIB), a);
    free(&pool, a);
    assert_eq!(pool.trim_unused(), 128 * KIB, "a was in use");
    assert_eq!(pool.trim_unused(), 64 * KIB);
    assert_eq!(pool.trim_unused(), 0);
}

/// A system that gives no page back, and one that refuses it: the pool goes on.
#[test]
fn each_way_that_a_block_goes() {
    for pool in &forms()[1..] {
        let a = take(pool, 128 * KIB);
        write(a, 128 * KIB, 1);
        free(pool, a);
        let back = pool.trim(0);
        assert_eq!(
            back,
            if pool.system.gone.is_some() {
                128 * KIB
            } else {
                0
            }
        );
        assert_eq!(pool.stats().free_warm, 0);
        assert_eq!(take(pool, 128 * KIB), a);
        assert!(is_open(pool, a, 128 * KIB));
        write(a, 128 * KIB, 2);
        free(pool, a);
    }
}

#[test]
fn the_maximum() {
    let pool = linux();
    with(&pool, |limits| limits.max_bytes = MIB);
    let a = take(&pool, 512 * KIB);
    let b = take(&pool, 256 * KIB);
    free(&pool, b);
    assert_eq!(pool.take(576 * KIB, 1, false), Err(Full::Limit));
    // Free blocks give way.
    let c = take(&pool, 512 * KIB);
    assert_eq!(warm_and_back(&pool), (0, 256));
    assert_eq!(pool.take(1, 1, false), Err(Full::Limit));
    assert_eq!(resize(&pool, c, 512 * KIB + 1, false), Resize::Move);
    assert!(!pool.charge(1, Outside::Rooms));
    free(&pool, a);
    assert!(pool.charge(512 * KIB, Outside::Rooms));
    assert_eq!(pool.stats().rooms, 512 * KIB);
    assert_eq!(warm_and_back(&pool).0, 0, "no room for a warm block");
    assert_eq!(pool.take(1, 1, false), Err(Full::Limit));
    pool.uncharge(512 * KIB, Outside::Rooms);
    // The memory of a parse is in the numbers, but not in the sum that has the limit.
    let before = pool.stats().in_use;
    assert!(pool.charge(3 * MIB, Outside::NoLimit));
    assert_eq!(pool.stats().in_use, before + 3 * MIB);
    assert!(pool.charge(512 * KIB, Outside::Host));
    assert!(!pool.charge(1, Outside::Host));
    pool.uncharge(512 * KIB, Outside::Host);
    pool.uncharge(3 * MIB, Outside::NoLimit);
    // In place: the block of 1 MiB has room, the limit has not.
    free(&pool, c);
    let d = take(&pool, 576 * KIB);
    let e = take(&pool, 256 * KIB);
    assert_eq!(resize(&pool, d, MIB, false), Resize::Full);
    assert_eq!(resize(&pool, d, 768 * KIB, false), Resize::Done);
    free(&pool, d);
    free(&pool, e);
    assert_eq!(pool.take(usize::MAX / 2, 1, false), Err(Full::Limit));
}

#[test]
fn a_host_with_its_own_allocator() {
    let pool = linux();
    let (a, b) = (take(&pool, MIB), take(&pool, 64 * KIB));
    free(&pool, b);
    assert_eq!(warm_and_back(&pool), (64, 0));
    // Nobody would take a warm block now, so none stays.
    with(&pool, |limits| limits.source = Source::Host);
    assert_eq!(warm_and_back(&pool), (0, 64));
    assert_eq!(pool.take(MIB, 1, false), Err(Full::Host));
    assert_eq!(pool.take(100 * MIB, 1, true), Err(Full::Host));
    // What is out comes back to where it came from. A block of the host is none of the pool.
    assert!(pool.owns(a));
    free(&pool, a);
    assert_eq!(warm_and_back(&pool), (0, 1024 + 64));
    let mut other = [0u8; 8];
    let other = NonNull::from(&mut other).cast::<u8>();
    assert!(!pool.owns(other));
    // SAFETY: not a block of the pool, so nothing happens.
    assert!(!unsafe { pool.free(other) });
    assert_eq!(resize(&pool, other, MIB, false), Resize::Foreign);
}

/// A debug build: 64 other blocks are freed before a block is used again.
#[test]
fn the_line_of_a_debug_build() {
    let [pool, ..] = &forms();
    let first = take(pool, 64 * KIB);
    free(pool, first);
    let (range, at) = place(pool, first).unwrap();
    assert!(!is_open(pool, first, UNIT) && range.is_filled(at, UNIT));
    for _ in 0..LINE {
        let next = take(pool, 64 * KIB);
        assert_ne!(next, first);
        free(pool, next);
    }
    assert_eq!(take(pool, 64 * KIB), first);
    // A system that does not take the access away: the bytes are overwritten.
    pool.system.keeps.store(true, Relaxed);
    let last = take(pool, 128 * KIB);
    write(last, 128 * KIB, 1);
    free(pool, last);
    let (range, at) = place(pool, last).unwrap();
    assert!(range.is_filled(at, 128 * KIB));
}

/// The MiB that a pool advised to have huge pages, and the MiB that it filled in one call, since the last
/// look.
fn advised_and_populated(pool: &Pool<Test>) -> (usize, usize) {
    let of = |bytes: &AtomicUsize| bytes.swap(0, Relaxed) / MIB;
    (of(&pool.system.advised), of(&pool.system.populated))
}

/// A range of its own: the whole huge pages of what was asked for, also after it grew.
#[test]
#[cfg_attr(miri, ignore = "Miri takes real memory for each byte of the ranges")]
fn huge_pages_of_an_own_range() {
    let calls = advised_and_populated;
    let pool = linux();
    let own = pool.take(100 * MIB + UNIT, 1, true).unwrap();
    assert_eq!(calls(&pool), (100, 0));
    assert_eq!(resize(&pool, own, 101 * MIB, false), Resize::Done);
    assert_eq!(calls(&pool), (0, 0));
    assert_eq!(resize(&pool, own, 110 * MIB, false), Resize::Done);
    assert_eq!(calls(&pool), (10, 0));
    assert_eq!(resize(&pool, own, 80 * MIB + UNIT, false), Resize::Done);
    // The last huge page is in use in part.
    assert_eq!(pool.stats().huge, 82 * MIB);
    free(&pool, own);
}

/// Huge pages come only to who asks, for 2 MiB and more, once for each block.
#[test]
fn huge_pages() {
    let calls = advised_and_populated;
    let pool = linux();
    let small = pool.take(MIB, 1, true).unwrap();
    let plain = take(&pool, 2 * MIB);
    assert_eq!((calls(&pool), pool.stats().huge), ((0, 0), 0));
    // 2 MiB and a bit: the second huge page is there as a whole.
    let huge = pool.take(2 * MIB + 1, 1, true).unwrap();
    assert_eq!((calls(&pool), pool.stats().huge), ((4, 0), 4 * MIB));
    free(&pool, huge);
    assert_eq!(pool.stats().free_warm, 4 * MIB);
    // Its pages are there, so another caller may have it. It stays a huge one.
    assert_eq!(take(&pool, 3 * MIB), huge);
    free(&pool, huge);
    pool.trim(0);
    assert_ne!(
        take(&pool, 3 * MIB),
        huge,
        "cold: no huge pages for this caller"
    );
    assert_eq!(pool.take(3 * MIB, 1, true), Ok(huge));
    assert_eq!(calls(&pool), (0, 0), "the advice stays");
    // A warm block with small pages, for a caller who asks for huge ones.
    free(&pool, plain);
    assert_eq!(pool.take(2 * MIB, 1, true), Ok(plain));
    assert_eq!(calls(&pool), (0, 0));
    free(&pool, small);

    // No huge pages: one call for the first 2 MiB. The same if the host wants none.
    let never = linux();
    with(&never, |limits| limits.huge = Huge::Never);
    let none = Pool::new(
        Test {
            huge: false,
            ..Test::new(Gone::Open)
        },
        false,
        false,
    );
    for pool in [&never, &none] {
        let huge = pool.take(3 * MIB, 1, true).unwrap();
        assert_eq!((calls(pool), pool.stats().huge), ((0, 2), 0));
        free(pool, huge);
        assert_eq!(pool.take(3 * MIB, 1, true), Ok(huge));
        assert_eq!(calls(pool), (0, 0), "it is warm");
    }
}

/// Windows counts what is committed: the pool commits what is asked for and no more.
#[test]
fn windows_commits_what_is_asked() {
    let pool = Pool::new(Test::new(Gone::Shut), false, true);
    let committed = || pool.system.committed.swap(0, Relaxed) / KIB;
    let a = take(&pool, 600 * KIB);
    assert_eq!(committed(), 640);
    assert_eq!(resize(&pool, a, 700 * KIB, false), Resize::Done);
    assert_eq!(committed(), 64);
    free(&pool, a);
    assert_eq!(pool.stats().free_warm, 704 * KIB);
    assert_eq!(take(&pool, MIB), a);
    assert_eq!(committed(), 1024 - 704, "the rest of a warm block");
    free(&pool, a);
    pool.trim(0);
    assert_eq!(take(&pool, 520 * KIB), a);
    assert_eq!(committed(), 576);
}

/// Above 64 MiB: a range of its own. It grows in place up to 4 times its size, and goes back at its free.
#[test]
#[cfg_attr(miri, ignore = "Miri takes real memory for each byte of the ranges")]
fn a_range_of_its_own() {
    let pool = linux();
    let before = pool.stats().reserved;
    let a = pool.take(100 * MIB, 1, true).unwrap();
    assert!(a.addr().get().is_multiple_of(HUGE_PAGE));
    let stats = pool.stats();
    assert_eq!((stats.in_use, stats.huge), (100 * MIB, 100 * MIB));
    assert_eq!(stats.reserved - before, 402 * MIB);
    // SAFETY: the block has these bytes.
    unsafe { a.add(100 * MIB - 1).write(7) };
    assert_eq!(resize(&pool, a, 200 * MIB, false), Resize::Done);
    assert_eq!(resize(&pool, a, 403 * MIB, false), Resize::Move);
    // SAFETY: as above.
    unsafe {
        assert_eq!(a.add(100 * MIB - 1).read(), 7);
        a.add(200 * MIB - 1).write(8);
    }
    // Smaller: the end goes back, and comes again. Below 64 MiB the block should move, but it can stay.
    assert_eq!(resize(&pool, a, 70 * MIB, false), Resize::Done);
    assert_eq!(pool.stats().in_use, 70 * MIB);
    assert_eq!(resize(&pool, a, 80 * MIB, false), Resize::Done);
    assert_eq!(resize(&pool, a, MIB, false), Resize::Move);
    assert_eq!(resize(&pool, a, MIB, true), Resize::Done);
    assert!(pool.owns(a));
    free(&pool, a);
    let stats = pool.stats();
    assert_eq!((stats.in_use, stats.reserved), (0, before));
    // No memory for 4 times the size: the size alone. Then none at all.
    let b = take(&pool, 200 * MIB);
    assert_eq!(pool.stats().reserved - before, 202 * MIB);
    assert_eq!(resize(&pool, b, 203 * MIB, false), Resize::Move);
    free(&pool, b);
    assert_eq!(pool.take(700 * MIB, 1, false), Err(Full::Host));
    assert_eq!(pool.take(isize::MAX as usize, 1, false), Err(Full::Host));
    assert_eq!(pool.stats().in_use, 0);
}

/// All regions are full: the caller hears it, and a free makes room again.
#[test]
#[cfg_attr(miri, ignore = "Miri takes real memory for each byte of the regions")]
fn no_region_is_left() {
    let pool = linux();
    let mut blocks = Vec::new();
    let full = loop {
        match pool.take(4 * MIB, 1, false) {
            Ok(block) => blocks.push(block),
            Err(full) => break full,
        }
    };
    assert_eq!(
        (full, pool.stats().reserved),
        (Full::Host, REGIONS * 8 * MIB)
    );
    assert_eq!(pool.take(64 * KIB, 1, false), Err(Full::Host));
    let last = blocks.pop().unwrap();
    free(&pool, last);
    assert_eq!(take(&pool, 4 * MIB), last);
}

#[test]
fn kinds() {
    let sizes = [1, 64, 65, 128, 1024, 1025, 2048, 65536].map(|kib| kib * KIB);
    let kinds = sizes.map(|size| kind_of(size, false).unwrap());
    assert_eq!(kinds, [0, 0, 1, 1, 4, 5, 5, 10]);
    let kinds = sizes.map(|size| kind_of(size, true).unwrap());
    assert_eq!(kinds, [0, 0, 1, 1, 4, 11, 11, 16]);
    assert_eq!(kind_of(MAX_BLOCK + 1, true), None);
    for kind in 0..KINDS {
        assert_eq!(kind_of(kind_size(kind), kind >= SMALL + BIG), Some(kind));
        assert!(
            twin(kind).is_none_or(|t| twin(t) == Some(kind) && kind_size(t) == kind_size(kind))
        );
    }
}

/// Exempt (`take_unbounded`) blocks do not count against `max_bytes` even when the limit is lowered while they
/// are live or when they grow in place.
#[test]
fn unbounded_blocks_do_not_count_for_max_bytes() {
    let pool = linux();
    // Allocate exempt blocks while unlimited: a 2 MiB slab and a 640 KiB block inside a 1 MiB slot.
    let slab = pool.take_unbounded(2 * MIB, 1, true).unwrap();
    let table = pool.take_unbounded(640 * KIB, 1, false).unwrap();
    assert_eq!(pool.stats().in_use, 2 * MIB + 640 * KIB);

    // Lower `max_bytes` while exempt blocks are live: budgeted callers still get their full cap.
    with(&pool, |limits| limits.max_bytes = 2 * MIB);
    let budgeted = take(&pool, 2 * MIB);
    assert_eq!(pool.take(UNIT, 1, false), Err(Full::Limit));

    // Growing the exempt block in place succeeds even when `max_bytes` is full, and consumes none of it.
    assert_eq!(resize(&pool, table, 960 * KIB, false), Resize::Done);
    assert_eq!(pool.stats().in_use, 4 * MIB + 960 * KIB);
    let slab2 = pool.take_unbounded(MIB, 1, false).unwrap();

    free(&pool, budgeted);
    let budgeted2 = take(&pool, 2 * MIB);
    assert_eq!(pool.take(UNIT, 1, false), Err(Full::Limit));
    free(&pool, budgeted2);
    free(&pool, slab2);
    free(&pool, table);
    free(&pool, slab);
    pool.trim(0);
    assert_eq!(pool.stats().in_use, 0);
    assert_eq!(pool.lock().no_limit, 0);

    // Own-range exempt blocks (> 64 MiB): skipped under Miri which allocates real memory per byte.
    if !cfg!(miri) {
        with(&pool, |limits| limits.max_bytes = usize::MAX);
        let own = pool.take_unbounded(100 * MIB, 1, false).unwrap();
        with(&pool, |limits| limits.max_bytes = 2 * MIB);
        let b = take(&pool, 2 * MIB);
        assert_eq!(pool.take(UNIT, 1, false), Err(Full::Limit));
        assert_eq!(resize(&pool, own, 110 * MIB, false), Resize::Done);
        free(&pool, b);
        let b2 = take(&pool, 2 * MIB);
        free(&pool, b2);
        free(&pool, own);
        pool.trim(0);
        assert_eq!(pool.stats().in_use, 0);
        assert_eq!(pool.lock().no_limit, 0);
    }

    // `take_if_unbounded` checks `max_bytes` atomically under the pool lock (for both regions and
    // own ranges), returning `Err(Full::Host)` when any finite cap is active, while keeping
    // already-admitted blocks exempt after a later cap drop.
    with(&pool, |limits| limits.max_bytes = usize::MAX);
    let parse_blk = pool.take_if_unbounded(UNIT, 1, false).unwrap();
    with(&pool, |limits| limits.max_bytes = 2 * MIB);
    assert_eq!(pool.take_if_unbounded(UNIT, 1, false), Err(Full::Host));
    if !cfg!(miri) {
        assert_eq!(pool.take_if_unbounded(100 * MIB, 1, false), Err(Full::Host));
    }
    // Budgeted caller still gets the full 2 MiB despite `parse_blk` being live in the pool.
    let budgeted = take(&pool, 2 * MIB);
    free(&pool, budgeted);
    free(&pool, parse_blk);
    pool.trim(0);
    assert_eq!(pool.stats().in_use, 0);
    assert_eq!(pool.lock().no_limit, 0);
}

#[test]
fn try_free_and_lock_free_queries() {
    let pool = linux();
    assert!(!pool.is_host());
    assert!(!pool.has_own());
    let a = pool.take_unbounded(64 * KIB, 1, false).unwrap();
    assert!(pool.in_region(a));
    // While the pool mutex is held, `try_free` returns `Busy` instead of blocking.
    {
        let _guard = pool.lock();
        // SAFETY: `a` is a live pool block.
        assert_eq!(unsafe { pool.try_free(a) }, TryFree::Busy);
    }
    // Once released, `try_free` succeeds immediately.
    // SAFETY: `a` was not freed above and nothing uses it any more.
    assert_eq!(unsafe { pool.try_free(a) }, TryFree::Freed);

    let mut foreign = [0u8; 8];
    let foreign = NonNull::from(&mut foreign).cast::<u8>();
    assert!(!pool.in_region(foreign));
    // SAFETY: not a block of the pool, so nothing happens.
    assert_eq!(unsafe { pool.try_free(foreign) }, TryFree::Foreign);

    with(&pool, |limits| limits.source = Source::Host);
    assert!(pool.is_host());
    with(&pool, |limits| limits.source = Source::Own);
    assert!(!pool.is_host());
}

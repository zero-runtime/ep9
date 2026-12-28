//! The slabs over a parent of the global allocator, so Miri runs them too.

use std::alloc::Allocator;
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

use super::*;
use crate::model::{Model, STEPS};

/// [`Hand::owner`] of a thread that gets only small slabs, and of one that gets only big ones.
const SMALL_ONE: Option<usize> = Some(100);
const BIG_ONE: Option<usize> = Some(101);
/// What [`Counts::held`] says of them at first.
const FEW: isize = -1 << 40;
const MANY: isize = 1 << 40;

fn own_layout(layout: Layout) -> Option<Layout> {
    let size = layout.size().max(size_of::<RetiredOwn>());
    Layout::from_size_align(size, layout.align().max(UNIT)).ok()
}

fn test_slab_layout(size: usize) -> Layout {
    Layout::from_size_align(size, UNIT).unwrap()
}

struct Test {
    counts: Counts,
    /// Slabs and own blocks that are out.
    out: AtomicUsize,
    /// It has no memory.
    empty: AtomicBool,
    /// Rejects `free` calls: used to assert thread teardown never calls `Parent::free`.
    forbid_free: AtomicBool,
    /// Simulates a busy pool lock (`try_free_*` returns `false`).
    busy: AtomicBool,
    /// Simulates `Source::Host` (no slabs, individual host blocks).
    host: AtomicBool,
    /// Live slab address ranges `(base, size)`.
    slabs: Mutex<Vec<(usize, usize)>>,
    /// Live standalone blocks: `addr -> (actual_alloc_layout, is_pool_backed)`.
    singles: Mutex<HashMap<usize, (Layout, bool)>>,
}

impl Test {
    fn new() -> Self {
        let counts = Counts::new();
        counts.held(100).store(FEW, Ordering::Relaxed);
        counts.held(101).store(MANY, Ordering::Relaxed);
        Self {
            counts,
            out: AtomicUsize::new(0),
            empty: AtomicBool::new(false),
            forbid_free: AtomicBool::new(false),
            busy: AtomicBool::new(false),
            host: AtomicBool::new(false),
            slabs: Mutex::new(Vec::new()),
            singles: Mutex::new(HashMap::new()),
        }
    }

    /// Slabs in units, slabs and own blocks, bytes that are in use.
    fn state(&self) -> (usize, usize, isize) {
        drain(self);
        assert_eq!(self.counts.retired_bytes.load(Ordering::Relaxed), 0);
        let slabs = self.counts.slabs.load(Ordering::Relaxed);
        let held = self.counts.held.iter().map(|h| h.load(Ordering::Relaxed));
        assert_eq!(held.sum::<isize>(), FEW + MANY + (slabs * UNIT) as isize);
        (
            slabs,
            self.out.load(Ordering::Relaxed),
            self.counts.in_use.load(Ordering::Relaxed),
        )
    }
}

impl Parent for Test {
    fn counts(&self) -> &Counts {
        &self.counts
    }

    fn is_host(&self) -> bool {
        self.host.load(Ordering::Relaxed)
    }

    fn is_slab_addr(&self, ptr: NonNull<u8>) -> bool {
        let addr = ptr.addr().get();
        self.slabs
            .lock()
            .unwrap()
            .iter()
            .any(|&(base, size)| addr.wrapping_sub(base) < size)
    }

    fn take_slab(&self, size: usize, _: bool) -> Option<NonNull<u8>> {
        if self.host.load(Ordering::Relaxed) || self.empty.load(Ordering::Relaxed) {
            return None;
        }
        let ptr = host::take(test_slab_layout(size))?.cast::<u8>();
        self.slabs.lock().unwrap().push((ptr.addr().get(), size));
        self.out.fetch_add(1, Ordering::Relaxed);
        Some(ptr)
    }

    fn take_single(&self, layout: Layout, over: bool) -> Option<NonNull<u8>> {
        if self.empty.load(Ordering::Relaxed) {
            return None;
        }
        let pool = !over && !self.host.load(Ordering::Relaxed);
        let alloc_layout = if pool { own_layout(layout)? } else { layout };
        let ptr = host::take(alloc_layout)?.cast::<u8>();
        self.singles
            .lock()
            .unwrap()
            .insert(ptr.addr().get(), (alloc_layout, pool));
        self.out.fetch_add(1, Ordering::Relaxed);
        Some(ptr)
    }

    unsafe fn free_slab(&self, ptr: NonNull<u8>, size: usize) {
        assert!(!self.forbid_free.load(Ordering::Relaxed));
        let addr = ptr.addr().get();
        let mut slabs = self.slabs.lock().unwrap();
        let pos = slabs
            .iter()
            .position(|&(base, s)| base == addr && s == size)
            .expect("freeing unknown slab");
        slabs.swap_remove(pos);
        drop(slabs);
        self.out.fetch_sub(1, Ordering::Relaxed);
        // SAFETY: the caller's.
        unsafe { host::free(ptr, test_slab_layout(size)) }
    }

    unsafe fn try_free_slab(&self, ptr: NonNull<u8>, size: usize) -> bool {
        if self.busy.load(Ordering::Relaxed) {
            return false;
        }
        // SAFETY: the caller's.
        unsafe { self.free_slab(ptr, size) };
        true
    }

    unsafe fn free_single(&self, ptr: NonNull<u8>, _layout: Layout) {
        assert!(!self.forbid_free.load(Ordering::Relaxed));
        let (alloc_layout, _) = self
            .singles
            .lock()
            .unwrap()
            .remove(&ptr.addr().get())
            .expect("freeing unknown single block");
        self.out.fetch_sub(1, Ordering::Relaxed);
        // SAFETY: allocated with `alloc_layout` in `take_single` / `resize_single`.
        unsafe { host::free(ptr, alloc_layout) }
    }

    unsafe fn try_free_single(&self, ptr: NonNull<u8>, layout: Layout) -> bool {
        let is_pool = self
            .singles
            .lock()
            .unwrap()
            .get(&ptr.addr().get())
            .is_some_and(|&(_, pool)| pool);
        if is_pool && self.busy.load(Ordering::Relaxed) {
            return false;
        }
        // SAFETY: the caller's.
        unsafe { self.free_single(ptr, layout) };
        true
    }

    fn can_retire_single(&self, ptr: NonNull<u8>, _layout: Layout) -> bool {
        self.singles
            .lock()
            .unwrap()
            .get(&ptr.addr().get())
            .is_some_and(|&(_, pool)| pool)
    }

    unsafe fn resize_single(
        &self,
        ptr: NonNull<u8>,
        old: Layout,
        new: Layout,
        stay: bool,
    ) -> Option<NonNull<u8>> {
        // As the pool: a much smaller size asks for a new block.
        let empty = self.empty.load(Ordering::Relaxed) && new.size() > old.size();
        if new.size() <= old.size() / 2 && !stay || empty {
            return None;
        }
        let (old_alloc, pool) = *self
            .singles
            .lock()
            .unwrap()
            .get(&ptr.addr().get())
            .expect("resizing unknown single block");
        let new_alloc = if pool { own_layout(new)? } else { new };
        // SAFETY: the caller's.
        let resized = unsafe { host::resize(ptr, old_alloc, new_alloc)?.cast::<u8>() };
        let mut singles = self.singles.lock().unwrap();
        singles.remove(&ptr.addr().get());
        singles.insert(resized.addr().get(), (new_alloc, pool));
        Some(resized)
    }
}

/// A thread with its own hand: what [`Kept`] is, but for the statics.
#[derive(Clone, Copy)]
struct Of<'a>(&'a Hand, &'a Test);

// SAFETY: as for `Kept`.
unsafe impl Raw for Of<'_> {
    fn take(&self, layout: Layout) -> Option<NonNull<[u8]>> {
        let ptr = if !self.1.is_host()
            && let Some(ptr) = self.0.bump(layout)
        {
            ptr
        } else {
            if self.0.state.get() == State::New {
                self.0.state.set(State::Active);
            }
            self.0.take_slow(self.1, layout)?
        };
        Some(slice(ptr, layout.size()))
    }

    unsafe fn free(&self, ptr: NonNull<u8>, layout: Layout) {
        // SAFETY: the caller's.
        unsafe { self.0.free(self.1, ptr, layout) }
    }

    unsafe fn grow(&self, ptr: NonNull<u8>, old: Layout, new: Layout) -> Option<NonNull<[u8]>> {
        // SAFETY: the caller's.
        unsafe {
            let block = self.0.resize(self.1, ptr, old, new, false);
            block.or_else(|| moved(self, ptr, old, new))
        }
    }

    unsafe fn shrink(&self, ptr: NonNull<u8>, old: Layout, new: Layout) -> Option<NonNull<[u8]>> {
        // SAFETY: the caller's.
        unsafe {
            let block = self.0.resize(self.1, ptr, old, new, false);
            block
                .or_else(|| moved(self, ptr, old, new))
                .or_else(|| self.0.resize(self.1, ptr, old, new, true))
        }
    }
}

allocator!(['a] Of<'a>);

fn layout(size: usize, align: usize) -> Layout {
    Layout::from_size_align(size, align).unwrap()
}

/// Risk 1 (a): random steps, first in small slabs, then in big ones. At the end nothing is left.
#[test]
fn random_steps() {
    for big in [false, true] {
        let (hand, test) = (Hand::new(), Test::new());
        let a = Of(&hand, &test);
        hand.owner.set(if big { BIG_ONE } else { SMALL_ONE });
        let mut model = Model::new(21, 20, if cfg!(miri) { 60 } else { 3_000 });
        for step in 0..STEPS / 2 {
            model.step(&a);
            if step % 10_007 == 5 {
                hand.leave(&test, false);
            }
        }
        model.free_all(&a);
        hand.end(&test);
        assert_eq!(test.state(), (0, 0, 0), "big: {big}");
    }
}

/// The bytes that a thread leaves unused in big slabs, for blocks of all sizes.
#[test]
fn slabs_are_full() {
    let (hand, test) = (Hand::new(), Test::new());
    let a = Of(&hand, &test);
    hand.owner.set(BIG_ONE);
    let mut rng = crate::model::Rng(5);
    let mut blocks = Vec::new();
    let mut bytes = 0;
    while bytes < if cfg!(miri) { 3 << 20 } else { 200 << 20 } {
        let size = rng.size(18);
        let layout = layout(size, 1 << rng.below(4));
        blocks.push((a.take(layout).unwrap().cast(), layout));
        bytes += size;
    }
    let held = test.counts.slabs.load(Ordering::Relaxed) * UNIT;
    assert!(bytes > held / 10 * 8 || cfg!(miri), "{bytes} of {held}");
    for (ptr, layout) in blocks {
        // SAFETY: a block of `a`, once.
        unsafe { a.free(ptr, layout) };
    }
    hand.end(&test);
    assert_eq!(test.state(), (0, 0, 0));
}

/// Every size around the limits, at every place of the cursor that matters: no block starts on a head, and none
/// overlaps another one (each is filled, and read at the end).
#[test]
fn sizes_at_the_limits() {
    let near = |n: usize| {
        [
            n - HEAD - 1,
            n - HEAD,
            n - HEAD + 1,
            n - 1,
            n,
            n + 1,
            n + HEAD,
        ]
    };
    let sizes = [SMALL_BLOCK, UNIT, 2 * UNIT, 3 * UNIT, LARGE_BLOCK];
    for first in [0, 1, 100, SMALL_BLOCK, UNIT - HEAD - 1, UNIT - HEAD] {
        for big in [false, true] {
            let (hand, test) = (Hand::new(), Test::new());
            let a = Of(&hand, &test);
            let mut blocks = Vec::new();
            for (i, size) in sizes.into_iter().flat_map(near).enumerate() {
                hand.owner.set(if big { BIG_ONE } else { SMALL_ONE });
                for size in [first, size].into_iter().filter(|&size| size > 0) {
                    let layout = layout(size, 1 << (i % 6));
                    let ptr = a.take(layout).unwrap().cast::<u8>();
                    assert!(ptr.addr().get().is_multiple_of(layout.align()));
                    // SAFETY: the block has these bytes.
                    unsafe { ptr.write_bytes(blocks.len() as u8, size) };
                    blocks.push((ptr, layout));
                }
            }
            for (i, &(ptr, layout)) in blocks.iter().enumerate() {
                let ends = [0, layout.size() / 2, layout.size() - 1];
                // SAFETY: the block has these bytes, and they were written.
                assert!(ends.map(|at| unsafe { ptr.add(at).read() }) == [i as u8; 3]);
            }
            for (ptr, layout) in blocks {
                // SAFETY: a block of `a`, once.
                unsafe { a.free(ptr, layout) };
            }
            hand.end(&test);
            assert_eq!(test.state(), (0, 0, 0), "first {first}, big: {big}");
        }
    }
}

/// The newest block grows, shrinks and goes in its place, and no other one does.
#[test]
fn the_newest_block() {
    let (hand, test) = (Hand::new(), Test::new());
    let a = Of(&hand, &test);
    let mut v = Vec::with_capacity_in(4, a);
    v.extend([1u32, 2, 3, 4]);
    let at = v.as_ptr();
    v.reserve_exact(1_000);
    assert_eq!((v.as_ptr(), &v[..]), (at, &[1, 2, 3, 4][..]));
    v.shrink_to_fit();
    assert_eq!((v.as_ptr(), hand.taken.get()), (at, 16));
    let w = Vec::<u32, _>::with_capacity_in(1, a);
    assert_eq!(w.as_ptr(), at.wrapping_add(4));
    // Not the newest one any more.
    v.reserve_exact(100);
    assert_ne!(v.as_ptr(), at);
    assert_eq!(v, [1, 2, 3, 4]);
    let at = w.as_ptr();
    // Each one is the newest when it goes. The hole of the first `v` stays.
    drop((v, w));
    let next = Vec::<u32, _>::with_capacity_in(1, a);
    assert_eq!((next.as_ptr(), test.state().0), (at, 1));
    drop(next);
    hand.end(&test);
    assert_eq!(test.state(), (0, 0, 0));
}

/// A thread that ended its slab gets blocks of their own, and its frees still count.
#[test]
fn after_the_end() {
    let (hand, test) = (Hand::new(), Test::new());
    let a = Of(&hand, &test);
    let mut before = Vec::new_in(a);
    before.push(1u64);
    hand.end(&test);
    assert_eq!(test.state(), (1, 1, 32));
    let mut after = Vec::with_capacity_in(1, a);
    after.push(2u64);
    assert!(!test.is_slab_addr(NonNull::from(&after[0]).cast()));
    after.extend([3; 20_000]);
    assert_eq!(after[20_000], 3);
    after.truncate(1);
    after.shrink_to_fit();
    assert_eq!((test.state(), after[0]), ((1, 2, 40), 2));
    drop(before);
    assert_eq!(test.state(), (0, 1, 8));
    drop(after);
    assert_eq!(test.state(), (0, 0, 0));
}

/// With no memory each call gives an error or leaves the block where it is, and nothing is lost.
#[test]
fn no_memory() {
    let (hand, test) = (Hand::new(), Test::new());
    let a = Of(&hand, &test);
    test.empty.store(true, Ordering::Relaxed);
    for size in [1, UNIT, LARGE_BLOCK + 1, 1 << 40, isize::MAX as usize] {
        assert!(a.allocate(layout(size, 1)).is_err());
    }
    test.empty.store(false, Ordering::Relaxed);
    let mut long = Vec::with_capacity_in(LARGE_BLOCK + 8, a);
    long.extend([7u8; 9]);
    test.empty.store(true, Ordering::Relaxed);
    long.shrink_to_fit();
    assert_eq!((&long[..], long.capacity()), (&[7; 9][..], 9));
    assert!(long.try_reserve_exact(1 << 40).is_err());
    let mut short = Vec::<u8, _>::new_in(a);
    assert!(short.try_reserve(1).is_err());
    drop((long, short));
    hand.end(&test);
    assert_eq!(test.state(), (0, 0, 0));
}

/// A slab in which all blocks were freed goes when its thread leaves it: for a new one, at a trim, at its end. So a
/// thread has at most one such slab.
#[test]
fn an_empty_slab() {
    let (hand, test) = (Hand::new(), Test::new());
    let vec = |n: usize| {
        let mut v = Vec::with_capacity_in(n, Of(&hand, &test));
        v.resize(n, 1u8);
        v
    };
    for _ in 0..100 {
        let (long, short) = (vec(5_000), vec(1));
        drop(long);
        drop(short);
        assert_eq!(test.state().0, 1);
    }
    let (first, second) = (vec(2), vec(1));
    drop(first);
    hand.leave_empty(&test);
    assert_eq!(test.state().0, 1);
    drop(second);
    hand.leave_empty(&test);
    assert_eq!(test.state(), (0, 0, 0));
    drop(vec(3));
    hand.end(&test);
    assert_eq!(test.state(), (0, 0, 0));
}

/// A thread gets big slabs while it has 1 MiB of slabs, and small ones again after those went.
#[test]
fn small_slabs_and_big_ones() {
    let (hand, test) = (Hand::new(), Test::new());
    let block = layout(10_000, 8);
    for _ in 0..3 {
        let (mut all, mut slabs) = (Vec::new(), Vec::new());
        while slabs.last() != Some(&((BIG_FROM + BIG) / UNIT)) {
            all.push(Of(&hand, &test).take(block).unwrap().cast::<u8>());
            slabs.push(test.state().0);
            slabs.dedup();
        }
        assert!(slabs[..16].iter().copied().eq(1..=16));
        assert_eq!(slabs.len(), 17);
        // Another thread may free them.
        let other = Hand::new();
        for ptr in all {
            // SAFETY: the block is in use, and this is its last user.
            unsafe { other.free(&test, ptr, block) };
        }
        other.end(&test);
        hand.leave_empty(&test);
        assert_eq!(test.state().0, 0);
    }
    hand.end(&test);
    assert_eq!(test.state(), (0, 0, 0));
}

/// Risk 1 (c): blocks of one thread are freed by others, also after the end of the first one.
#[test]
fn threads() {
    struct Sent(NonNull<u8>, Layout);
    // SAFETY: a block of `Kept` may be used and freed by any thread, one at a time.
    unsafe impl Send for Sent {}
    let test = Test::new();
    let table: [Mutex<Vec<Sent>>; 4] = Default::default();
    let steps = if cfg!(miri) { 300 } else { 200_000 };
    std::thread::scope(|s| {
        for t in 0..4 {
            let (table, test) = (&table, &test);
            s.spawn(move || {
                let hand = Hand::new();
                let a = Of(&hand, test);
                let mut rng = crate::model::Rng(t as u64);
                hand.owner.set([SMALL_ONE, BIG_ONE][t % 2]);
                for _ in 0..steps {
                    let bits = if rng.one_in(50) { 17 } else { 9 };
                    let size = rng.size(bits);
                    let layout = layout(size, 1 << rng.below(5));
                    let ptr = a.take(layout).unwrap().cast::<u8>();
                    // SAFETY: the block has these bytes.
                    unsafe { ptr.write_bytes(size as u8, size) };
                    table[rng.below(4)].lock().unwrap().push(Sent(ptr, layout));
                    let mut from = table[rng.below(4)].lock().unwrap();
                    if from.len() > 200 || rng.one_in(3) {
                        let at = rng.below(from.len().max(1));
                        if at < from.len() {
                            let Sent(ptr, layout) = from.swap_remove(at);
                            drop(from);
                            // SAFETY: the block of another thread, which this one alone has now.
                            unsafe {
                                let last = ptr.add(layout.size() - 1).read();
                                assert_eq!((ptr.read(), last), (layout.size() as u8, last));
                                a.free(ptr, layout);
                            }
                        }
                    }
                }
                hand.end(test);
            });
        }
    });
    let hand = Hand::new();
    for Sent(ptr, layout) in table.into_iter().flat_map(|t| t.into_inner().unwrap()) {
        // SAFETY: the last user of the block.
        unsafe { hand.free(&test, ptr, layout) };
    }
    hand.end(&test);
    assert_eq!(test.state(), (0, 0, 0));
}

/// The numbers of the process, and a slab that lives longer than its thread.
#[test]
fn a_block_outlives_its_thread() {
    let v = std::thread::spawn(|| {
        let v = kvec_from(&[1u32; 100]);
        assert!(in_use() >= 400);
        v
    })
    .join()
    .unwrap();
    assert!(in_use() >= 400 && (ALONE || slabs() >= 1));
    assert_eq!(v, [1; 100]);
}

/// Thread teardown (`Hand::end`) pushes an empty slab onto `Counts::retired` without calling `Parent::free`.
/// Ordinary allocation (`take_slow`) or `drain` returns it later.
#[test]
fn end_defers_slab_free_without_calling_parent() {
    let (hand, test) = (Hand::new(), Test::new());
    let a = Of(&hand, &test);
    let mut v = Vec::with_capacity_in(64, a);
    v.extend_from_slice(&[7u8; 64]);
    drop(v);
    assert_eq!(test.out.load(Ordering::Relaxed), 1);
    assert_eq!(test.counts.retired_bytes.load(Ordering::Relaxed), 0);

    test.forbid_free.store(true, Ordering::Relaxed);
    hand.end(&test);
    assert_eq!(test.out.load(Ordering::Relaxed), 1);
    assert_eq!(test.counts.retired_bytes.load(Ordering::Relaxed), UNIT);
    assert!(!test.counts.retired.load(Ordering::Relaxed).is_null());

    // Ordinary allocation drains retired slabs before taking a new one.
    test.forbid_free.store(false, Ordering::Relaxed);
    let hand2 = Hand::new();
    let v2 = Vec::<u8, _>::with_capacity_in(32, Of(&hand2, &test));
    assert_eq!(test.counts.retired_bytes.load(Ordering::Relaxed), 0);
    assert_eq!(test.out.load(Ordering::Relaxed), 1);
    drop(v2);
    hand2.end(&test);
    assert_eq!(test.counts.retired_bytes.load(Ordering::Relaxed), UNIT);
    assert_eq!(test.state(), (0, 0, 0));
}

/// Simulates Windows `ExitProcess` where another thread held `POOL`'s mutex when terminated:
/// exiting threads must never block on `POOL`'s lock in ANY TLS teardown order or operation:
/// 1. Empty slab retired in `Last::drop`.
/// 2. TLS standalone (> 512 KiB) `KVec` dropped AFTER `Last::drop` (`State::Over`).
/// 3. TLS standalone + slab `KVec` dropped BEFORE `Last::drop` (`State::Active`, busy lock).
/// 4. Drop-only thread (`State::New`) dropping TLS standalone + slab `KVec` while lock is held.
/// 5. Post-`Last` (`State::Over`) destructor allocating, growing, and resizing a pre-allocated standalone
///    pool `KVec` while `POOL`'s mutex is held.
/// 6. Freeing a small (< 24 B) 2 MiB-aligned host block while an unrelated `POOL` own range (> 64 MiB) is
///    live and `POOL`'s mutex is held (in both `State::Over` and `State::New`).
#[test]
#[cfg(not(any(miri, feature = "check")))]
fn thread_exit_does_not_block_on_pool_lock() {
    use std::cell::RefCell;
    use std::sync::{Arc, Barrier};

    // Prepare blocks for the drop-only worker and hold a > 64 MiB `POOL` own range so `POOL.has_own() == true`.
    let live_pool_own = Vec::<u8, _>::with_capacity_in(65 << 20, Kept);
    let (sent_own, sent_slab) = std::thread::spawn(|| {
        let mut own = Vec::<u8, _>::with_capacity_in(LARGE_BLOCK + 8192, Kept);
        own.resize(LARGE_BLOCK + 8192, 5u8);
        let slab = kvec_from(&[6u8; 128]);
        (own, slab)
    })
    .join()
    .unwrap();
    // A small (< `size_of::<RetiredOwn>()`) 2 MiB-aligned host block (`align > HUGE_PAGE` forces host storage
    // outside `POOL` regions) while `POOL.has_own()` is true must skip `POOL` and free lock-free.
    let host_aligned_layout = Layout::from_size_align(16, HUGE_PAGE * 2).unwrap();
    struct SendPtr(NonNull<u8>, Layout);
    // SAFETY: sole owner of the `Kept` allocation.
    unsafe impl Send for SendPtr {}
    let host_aligned_over = SendPtr(
        Kept.allocate(host_aligned_layout).unwrap().cast::<u8>(),
        host_aligned_layout,
    );
    let host_aligned_new = SendPtr(
        Kept.allocate(host_aligned_layout).unwrap().cast::<u8>(),
        host_aligned_layout,
    );

    let b1 = Arc::new(Barrier::new(7));
    let b2 = Arc::new(Barrier::new(7));

    // Case 1: empty slab in `Last::drop`.
    let (w1, w2) = (Arc::clone(&b1), Arc::clone(&b2));
    let h1 = std::thread::spawn(move || {
        let v = kvec_from(&[1u8; 64]);
        drop(v);
        w1.wait();
        w2.wait();
    });

    // Case 2: TLS initialized BEFORE `Last`, holding a standalone block (`Last` drops first -> `State::Over`).
    let (w1, w2) = (Arc::clone(&b1), Arc::clone(&b2));
    let h2 = std::thread::spawn(move || {
        thread_local! {
            static BEFORE_LAST: RefCell<Option<KVec<u8>>> = const { RefCell::new(None) };
        }
        BEFORE_LAST.with(|c| *c.borrow_mut() = None);
        let mut own = Vec::<u8, _>::with_capacity_in(LARGE_BLOCK + 8192, Kept);
        own.resize(LARGE_BLOCK + 8192, 2u8);
        BEFORE_LAST.with(|c| *c.borrow_mut() = Some(own));
        w1.wait();
        w2.wait();
    });

    // Case 3: `Last` initialized BEFORE user TLS, holding standalone + detached slab block (`State::Active`).
    let (w1, w2) = (Arc::clone(&b1), Arc::clone(&b2));
    let h3 = std::thread::spawn(move || {
        let mut own = Vec::<u8, _>::with_capacity_in(LARGE_BLOCK + 8192, Kept);
        own.resize(LARGE_BLOCK + 8192, 3u8);
        let detached_slab = std::thread::spawn(|| kvec_from(&[4u8; 128]))
            .join()
            .unwrap();
        thread_local! {
            static AFTER_LAST: RefCell<Option<(KVec<u8>, KVec<u8>)>> = const { RefCell::new(None) };
        }
        AFTER_LAST.with(|c| *c.borrow_mut() = Some((own, detached_slab)));
        w1.wait();
        w2.wait();
    });

    // Case 4: drop-only thread (`State::New`) holding standalone + slab block in TLS.
    let (w1, w2) = (Arc::clone(&b1), Arc::clone(&b2));
    let h4 = std::thread::spawn(move || {
        thread_local! {
            static DROP_ONLY: RefCell<Option<(KVec<u8>, KVec<u8>)>> = const { RefCell::new(None) };
        }
        DROP_ONLY.with(|c| *c.borrow_mut() = Some((sent_own, sent_slab)));
        w1.wait();
        w2.wait();
    });

    // Case 5: post-`Last` (`State::Over`) TLS destructor allocates, grows, and resizes a pool standalone block
    // AND frees a small 2 MiB-aligned host block while `POOL.has_own()` and `POOL` mutex is held.
    let (w1, w2) = (Arc::clone(&b1), Arc::clone(&b2));
    let h5 = std::thread::spawn(move || {
        struct PostLast(Option<KVec<u8>>, Option<SendPtr>);
        impl Drop for PostLast {
            fn drop(&mut self) {
                // Allocate & grow a fresh `KVec` in `State::Over`.
                let mut fresh = kvec_from(&[8u8; 64]);
                fresh.resize(4096, 9u8);
                assert_eq!((fresh[0], fresh[4095]), (8, 9));
                drop(fresh);
                // Grow a pre-allocated standalone pool block in `State::Over` (must move lock-free & retire old).
                if let Some(mut pool_vec) = self.0.take() {
                    pool_vec.resize(LARGE_BLOCK + 32_768, 7u8);
                    assert_eq!((pool_vec[0], pool_vec[LARGE_BLOCK + 32_767]), (5, 7));
                    drop(pool_vec);
                }
                // Free the small 2 MiB-aligned host block in `State::Over`.
                if let Some(SendPtr(ptr, l)) = self.1.take() {
                    // SAFETY: sole owner of host-backed `Kept` block.
                    unsafe { Kept.deallocate(ptr, l) };
                }
            }
        }
        thread_local! {
            static POST_LAST: RefCell<Option<PostLast>> = const { RefCell::new(None) };
        }
        POST_LAST.with(|c| *c.borrow_mut() = Some(PostLast(None, Some(host_aligned_over))));
        let mut pool_vec = Vec::<u8, _>::with_capacity_in(LARGE_BLOCK + 8192, Kept);
        pool_vec.resize(LARGE_BLOCK + 8192, 5u8);
        POST_LAST.with(|c| c.borrow_mut().as_mut().unwrap().0 = Some(pool_vec));
        w1.wait();
        w2.wait();
    });

    // Case 6: drop-only (`State::New`) thread freeing a small 2 MiB-aligned host block while `POOL.has_own()`
    // and `POOL` mutex is held.
    let (w1, w2) = (Arc::clone(&b1), Arc::clone(&b2));
    let h6 = std::thread::spawn(move || {
        let host_aligned_new = host_aligned_new;
        w1.wait();
        w2.wait();
        let SendPtr(ptr, l) = host_aligned_new;
        // SAFETY: sole owner of host-backed `Kept` block.
        unsafe { Kept.deallocate(ptr, l) };
    });

    b1.wait();
    POOL.with_lock_for_test(|| {
        b2.wait();
        // All 6 must exit and join cleanly without deadlocking while `POOL`'s lock is held.
        h1.join().unwrap();
        h2.join().unwrap();
        h3.join().unwrap();
        h4.join().unwrap();
        h5.join().unwrap();
        h6.join().unwrap();
    });
    drop(live_pool_own);
    drain_process();
}

/// Concurrent `retire` / `retire_own` producers racing with `drain` and address reuse: verifies the `retiring`
/// quiescence counter prevents provenance/ABA UB (runs under Miri strict provenance, Tree Borrows, and TSan).
#[test]
fn retire_and_drain_concurrent_no_aba() {
    let test = Test::new();
    let rounds = if cfg!(miri) { 12 } else { 2_000 };
    std::thread::scope(|s| {
        for t in 0..3 {
            let test = &test;
            s.spawn(move || {
                for _ in 0..rounds {
                    let hand = Hand::new();
                    let a = Of(&hand, test);
                    let small = a.take(layout(128, 8)).unwrap().cast::<u8>();
                    let big_l = layout(LARGE_BLOCK + 256, 8);
                    let big = a.take(big_l).unwrap().cast::<u8>();
                    // SAFETY: allocated from `a`, freed once.
                    unsafe {
                        a.free(small, layout(128, 8));
                    }
                    // `end` retires the empty slab lock-free; then `free(big)` under `State::Over` retires `big`.
                    hand.end(test);
                    // SAFETY: allocated from `a`, freed once under `State::Over`.
                    unsafe {
                        a.free(big, big_l);
                    }
                    if t == 0 {
                        drain(test);
                    }
                }
            });
        }
        let test = &test;
        s.spawn(move || {
            for _ in 0..rounds * 2 {
                drain(test);
                if cfg!(miri) {
                    std::thread::yield_now();
                }
            }
        });
    });
    assert_eq!(test.state(), (0, 0, 0));
}

/// Switching `Source::Own -> Source::Host -> Source::Own` while the allocating thread stays alive:
/// `Source::Host` detaches existing slabs, drops them once emptied without allocating new slabs, and frees
/// cross-mode blocks back to their true origin (runs under Miri too).
#[test]
fn host_source_retires_slabs_and_keeps_none() {
    let (hand, test) = (Hand::new(), Test::new());
    let a = Of(&hand, &test);

    // 1. Own mode: allocates in a slab and a standalone pool block.
    let mut s1 = Vec::with_capacity_in(256, a);
    s1.extend_from_slice(&[1u8; 256]);
    let mut s2 = Vec::with_capacity_in(256, a);
    s2.extend_from_slice(&[2u8; 256]);
    let mut own_before = Vec::with_capacity_in(LARGE_BLOCK + 512, a);
    own_before.resize(LARGE_BLOCK + 512, 3u8);
    assert_eq!(test.state().0, 1);

    // 2. Switch to Host while the thread stays alive: drop-only path releases empty slab immediately.
    test.host.store(true, Ordering::Relaxed);
    drop(s2);
    assert_eq!(test.state().0, 1, "s1 still holds the slab");
    drop(s1);
    assert_eq!(
        test.state().0,
        0,
        "slab must go as soon as last block drops under Host"
    );

    // 3. Allocations under Host create zero slabs.
    let mut h1 = Vec::with_capacity_in(128, a);
    h1.extend_from_slice(&[4u8; 128]);
    let mut h2 = Vec::with_capacity_in(LARGE_BLOCK + 512, a);
    h2.resize(LARGE_BLOCK + 512, 5u8);
    assert_eq!(test.state().0, 0);
    h1.resize(512, 6u8);
    h2.truncate(LARGE_BLOCK + 128);
    h2.shrink_to_fit();
    assert_eq!((h1[0], h1[511], h2[0]), (4, 6, 5));

    // 4. Switch back to Own while Host blocks and pre-switch pool block are still live.
    test.host.store(false, Ordering::Relaxed);
    let mut s3 = Vec::with_capacity_in(256, a);
    s3.extend_from_slice(&[7u8; 256]);
    assert_eq!(test.state().0, 1);
    // Switch to Host again and allocate (must detach `s3`'s slab and allocate on Host).
    test.host.store(true, Ordering::Relaxed);
    let mut h3 = Vec::with_capacity_in(64, a);
    h3.extend_from_slice(&[8u8; 64]);
    assert!(
        hand.slab.get().is_none(),
        "allocate under Host must detach held slab"
    );
    drop(s3);
    assert_eq!(test.state().0, 0);

    // 5. Switch back to Own and drop all cross-mode blocks cleanly.
    test.host.store(false, Ordering::Relaxed);
    drop((h3, h2, h1, own_before));
    hand.end(&test);
    assert_eq!(test.state(), (0, 0, 0));
}

/// After an empty 2 MiB slab fills up without a `trim`, the next slab drops back to 64 KiB.
#[test]
fn empty_big_slab_returns_to_small_without_trim() {
    let (hand, test) = (Hand::new(), Test::new());
    let a = Of(&hand, &test);
    let block = layout(10_000, 8);
    let mut big_hold = Vec::new();
    while test.state().0 < (BIG_FROM + BIG) / UNIT {
        big_hold.push(a.take(block).unwrap().cast::<u8>());
    }
    // Free in FIFO order without calling `leave_empty`: one empty 2 MiB slab stays in hand.
    for ptr in big_hold {
        // SAFETY: block of `a`, freed once.
        unsafe { a.free(ptr, block) };
    }
    assert_eq!(test.state().0, BIG / UNIT);
    assert_eq!(hand.empty_bytes(), BIG);

    // Small allocations eventually exhaust the empty 2 MiB slab and roll over to a 64 KiB slab.
    let small = layout(16, 8);
    for _ in 0..300 {
        let p = a.take(block).unwrap().cast::<u8>();
        let q = a.take(small).unwrap().cast::<u8>();
        // SAFETY: blocks of `a`, freed once; `p` is not newest so the cursor does not roll back.
        unsafe {
            a.free(p, block);
            a.free(q, small);
        }
    }
    assert_eq!(test.state().0, 1);
    assert_eq!(hand.empty_bytes(), UNIT);
    hand.end(&test);
    assert_eq!(test.state(), (0, 0, 0));
}

/// Even when `try_free_slab` returns `false` (pool lock busy) during `take_slow`, retiring the empty 2 MiB
/// slab decrements `Counts::held` immediately so the next slab drops back to 64 KiB (not another 2 MiB).
#[test]
fn empty_big_slab_rollover_under_busy_pool() {
    let (hand, test) = (Hand::new(), Test::new());
    let a = Of(&hand, &test);
    let block = layout(10_000, 8);
    let mut big_hold = Vec::new();
    while test.state().0 < (BIG_FROM + BIG) / UNIT {
        big_hold.push(a.take(block).unwrap().cast::<u8>());
    }
    for ptr in big_hold {
        // SAFETY: block of `a`, freed once.
        unsafe { a.free(ptr, block) };
    }
    assert_eq!(test.state().0, BIG / UNIT);
    assert_eq!(hand.empty_bytes(), BIG);

    // Exhaust the 2 MiB slab's remaining units while `busy` is true so `leave_empty` retires it onto
    // `Counts::retired` instead of calling `free_slab`.
    let small = layout(16, 8);
    test.busy.store(true, Ordering::Relaxed);
    let mut rolled = None;
    for _ in 0..300 {
        let p = a.take(block).unwrap().cast::<u8>();
        let q = a.take(small).unwrap().cast::<u8>();
        // Once the empty 2 MiB slab retires, `retired_bytes` jumps by `BIG` and the new slab is 64 KiB (`UNIT`).
        let retired = test.counts.retired_bytes.load(Ordering::Relaxed);
        // SAFETY: blocks of `a`, freed once.
        unsafe {
            a.free(p, block);
            a.free(q, small);
        }
        if retired == BIG {
            rolled = Some(hand.empty_bytes());
            break;
        }
    }
    assert_eq!(
        rolled,
        Some(UNIT),
        "new slab after busy retire must be 64 KiB"
    );
    test.busy.store(false, Ordering::Relaxed);
    hand.end(&test);
    assert_eq!(test.state(), (0, 0, 0));
}

/// `Box`, boxed slices, ZSTs, and same-size `grow`/`shrink` over slabs (runs under Miri too).
#[test]
fn boxes_zsts_and_same_size_resize() {
    let (hand, test) = (Hand::new(), Test::new());
    let a = Of(&hand, &test);
    let z = Box::new_in((), a);
    let b1 = Box::new_in([1u64; 8], a);
    let b2 = Box::new_in([2u64; 8], a);
    assert_eq!((b1[0], b2[0]), (1, 2));
    drop((z, b1, b2));

    let mut v1 = Vec::with_capacity_in(16, a);
    v1.extend(0u64..16);
    let s1 = v1.into_boxed_slice();
    let mut v2 = Vec::with_capacity_in(16, a);
    v2.extend(16u64..32);
    let s2 = v2.into_boxed_slice();
    assert_eq!((s1[15], s2[0]), (15, 16));
    drop((s1, s2));

    let p1 = a.allocate(layout(64, 8)).unwrap();
    let p2 = a.allocate(layout(64, 8)).unwrap();
    // SAFETY: blocks of `a`, same-size grow/shrink, then freed once.
    unsafe {
        let p1 = Allocator::grow(&a, p1.cast(), layout(64, 8), layout(64, 8)).unwrap();
        let p1 = Allocator::shrink(&a, p1.cast(), layout(64, 8), layout(64, 8)).unwrap();
        a.deallocate(p1.cast(), layout(64, 8));
        a.deallocate(p2.cast(), layout(64, 8));
    }
    hand.end(&test);
    assert_eq!(test.state(), (0, 0, 0));
}

/// A thread that never allocates via `Kept` (no registered `Last` destructor) publishes frees and cross-thread
/// resizes directly so nothing is lost when it exits without calling `end`.
#[test]
fn drop_only_hand_publishes_directly() {
    let (producer, test) = (Hand::new(), Test::new());
    let a = Of(&producer, &test);
    let mut small = Vec::new();
    for _ in 0..8 {
        let l = layout(512, 8);
        small.push((a.take(l).unwrap().cast::<u8>(), l));
    }
    let shrink_slab_l = layout(1024, 8);
    let shrink_slab_p = a.take(shrink_slab_l).unwrap().cast::<u8>();
    let own_l = layout(LARGE_BLOCK + 8192, 8);
    let own_p = a.take(own_l).unwrap().cast::<u8>();
    producer.end(&test);

    // Consumer never allocates via `Of` (`State::New`) and never calls `end`.
    let consumer = Hand::new();
    assert!(consumer.state.get() == State::New);
    for (p, l) in small {
        // SAFETY: allocated from `producer` on `test`, freed once.
        unsafe { consumer.free(&test, p, l) };
    }
    let smaller_slab = layout(256, 8);
    // SAFETY: `shrink_slab_p` is a live slab block of `shrink_slab_l`.
    unsafe {
        let resized = consumer
            .resize(&test, shrink_slab_p, shrink_slab_l, smaller_slab, false)
            .unwrap();
        consumer.free(&test, resized.cast(), smaller_slab);
    }
    let smaller_own = layout(LARGE_BLOCK + 4096, 8);
    // SAFETY: `own_p` is a live own block of `own_l`.
    unsafe {
        let resized = consumer
            .resize(&test, own_p, own_l, smaller_own, false)
            .unwrap();
        consumer.free(&test, resized.cast(), smaller_own);
    }
    assert_eq!(consumer.delta.get(), 0);
    assert_eq!(test.state(), (0, 0, 0));
}

//! [`Kept`]: data that lives as long as its unit or its isolate.
//!
//! ```text
//!  slab           64 KiB for the first MiB of a thread, then 2 MiB with huge pages
//!  |head| a | b | c |> free        <|  long l  |head| d | ...        each 64 KiB of a slab start with a head
//!                    ^               ^
//!                    cursor          end (a block of more than one unit ends at the end of a unit)
//!
//!  allocate       moves the cursor of the thread: no lock, no atomic step
//!  free           any thread: head = address rounded down to 64 KiB -> slab; slab.live -= bytes, one atomic step
//!  the slab goes  when nothing in it is in use and its thread has left it (it was full, or the thread ended)
//! ```
//!
//! - There are no size classes and no free lists: a freed block is used again only if it was the newest one of
//!   its thread, or with all of its slab. That fits data that dies together.
//! - A block that starts at a multiple of 64 KiB (or lies outside the pool's regions, e.g. under [`crate::Source::Host`])
//!   is no part of a slab, because a head stands at each 64 KiB of a slab. It is a standalone block: one that no
//!   slab has room for, one of a thread that has already ended its slab, or one allocated while [`crate::Source::Host`]
//!   is active.
//! - A program has no error for a unit that has no memory, so [`crate::Limits::max_bytes`] does not hold here:
//!   slabs and standalone tables come from the pool as exempt and never count against `max_bytes`, also when a
//!   host lowers the limit while units are live or a standalone table grows in place.

use std::alloc::Layout;
use std::cell::Cell;
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicIsize, AtomicPtr, AtomicUsize, Ordering};

use ep9_platform::va::HUGE_PAGE;

use crate::ALONE;
use crate::blocks::POOL;
use crate::pool::{FREED, Outside, Resize, TryFree, UNIT};
use crate::raw::{Raw, allocator, host, moved, slice};

/// Memory for data that dies with its unit or its isolate. Never for scratch data: one block that lives long
/// holds its slab of 64 KiB or 2 MiB, so blocks that die together belong together. Any thread may free a block of
/// any other.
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

/// The size of a slab with huge pages.
const BIG: usize = HUGE_PAGE;
/// A thread whose slabs have so many bytes gets big ones: those that are there now, so a thread with many short
/// isolates in turn has small ones.
const BIG_FROM: usize = 1 << 20;
/// The length of [`Counts::held`]. With more threads than that some share a number, and get big slabs earlier.
const OWNERS: usize = 256;
/// A larger block takes no new slab of 64 KiB: it would leave too much of the one before unused.
const SMALL_BLOCK: usize = 16 << 10;
/// A larger block is one of its own.
const LARGE_BLOCK: usize = 512 << 10;
/// The first block of a unit of a slab starts here.
const HEAD: usize = 32;
/// What [`Slab::live`] has while a thread takes blocks from the slab. More than any slab has bytes.
const HELD: usize = 1 << 31;
/// A thread keeps a change of [`Counts::in_use`] below this for itself.
const STEP: isize = 64 << 10;

/// At the start of each unit of a slab in which a block starts.
struct Head {
    slab: NonNull<Slab>,
}

/// At the start of a slab.
struct Slab {
    /// Of the first unit. It names this slab.
    head: Head,
    /// The bytes that are in use; while a thread takes blocks: [`HELD`] less the bytes that were freed.
    live: AtomicUsize,
    /// Link in [`Counts::retired`], written once after `live` reaches 0.
    next: AtomicPtr<Slab>,
    /// [`UNIT`] or [`BIG`].
    size: u32,
    /// [`Hand::owner`] of the thread that got it, modulo [`OWNERS`].
    owner: u32,
}

/// Intrusive node written into the first bytes of a freed standalone block while it waits in
/// [`Counts::retired_own`].
struct RetiredOwn {
    next: AtomicPtr<RetiredOwn>,
    layout: Layout,
}

const _: () = assert!(size_of::<Slab>() <= HEAD && std::mem::offset_of!(Slab, head) == 0);
const _: () = assert!(size_of::<RetiredOwn>() <= UNIT && align_of::<RetiredOwn>() <= UNIT);

/// For all threads.
pub(crate) struct Counts {
    in_use: AtomicIsize,
    /// In units of 64 KiB.
    slabs: AtomicUsize,
    /// The threads that got a slab so far.
    threads: AtomicUsize,
    /// The bytes of the slabs of each [`Hand::owner`], modulo [`OWNERS`].
    held: [AtomicIsize; OWNERS],
    /// Dead slabs deferred from teardown or lock contention (lock-free stack drained in ordinary execution).
    retired: AtomicPtr<Slab>,
    /// Standalone blocks deferred from teardown or lock contention (lock-free stack drained in ordinary execution).
    retired_own: AtomicPtr<RetiredOwn>,
    /// Bytes of slabs and standalone blocks waiting in `retired` and `retired_own`.
    retired_bytes: AtomicUsize,
    /// Producers currently inside a lock-free push to `retired` or `retired_own`. `drain` waits for 0 before
    /// freeing any detached node, preventing ABA address/provenance reuse while a producer holds a head pointer.
    retiring: AtomicUsize,
}

impl Counts {
    pub(crate) const fn new() -> Self {
        Self {
            in_use: AtomicIsize::new(0),
            slabs: AtomicUsize::new(0),
            threads: AtomicUsize::new(0),
            held: [const { AtomicIsize::new(0) }; OWNERS],
            retired: AtomicPtr::new(ptr::null_mut()),
            retired_own: AtomicPtr::new(ptr::null_mut()),
            retired_bytes: AtomicUsize::new(0),
            retiring: AtomicUsize::new(0),
        }
    }

    fn held(&self, owner: usize) -> &AtomicIsize {
        &self.held[owner % OWNERS]
    }
}

/// Where slabs and standalone blocks come from: the pool of the process, or that of a test.
pub(crate) trait Parent {
    fn counts(&self) -> &Counts;

    /// True when the host wants its own allocator (`Source::Host`): no slabs are used or kept.
    fn is_host(&self) -> bool;

    /// True if `ptr` (which does not start on a `UNIT` boundary) lies in a slab managed by `self`, rather than
    /// an individual block from the host allocator.
    fn is_slab_addr(&self, ptr: NonNull<u8>) -> bool;

    /// Takes a slab of `size` bytes (`UNIT` or `BIG`), aligned to `UNIT`. Returns `None` under `Source::Host`
    /// or when the pool cannot serve a slab.
    fn take_slab(&self, size: usize, huge: bool) -> Option<NonNull<u8>>;

    /// Takes a standalone block (not part of a slab). With `over`, the thread is tearing down and must never
    /// take the pool lock (always allocates from the host).
    fn take_single(&self, layout: Layout, over: bool) -> Option<NonNull<u8>>;

    /// Releases a slab returned by [`Parent::take_slab`] (blocking; used by `drain`).
    ///
    /// # Safety
    /// A slab of [`Parent::take_slab`] of `size` bytes, which nothing uses any more.
    unsafe fn free_slab(&self, ptr: NonNull<u8>, size: usize);

    /// Nonblocking attempt to release a slab. Returns `false` if the pool lock is busy (caller retires it).
    ///
    /// # Safety
    /// As [`Parent::free_slab`].
    unsafe fn try_free_slab(&self, ptr: NonNull<u8>, size: usize) -> bool;

    /// Releases a standalone block returned by [`Parent::take_single`] (blocking; used by `drain`).
    ///
    /// # Safety
    /// A block of [`Parent::take_single`] with this layout, which nothing uses any more.
    unsafe fn free_single(&self, ptr: NonNull<u8>, layout: Layout);

    /// Nonblocking attempt to release a standalone block. Returns `false` if the pool lock is busy.
    ///
    /// # Safety
    /// As [`Parent::free_single`].
    unsafe fn try_free_single(&self, ptr: NonNull<u8>, layout: Layout) -> bool;

    /// True if `ptr` (a standalone block of `layout`) is safe to link into [`Counts::retired_own`] (at least
    /// `size_of::<RetiredOwn>()` writable bytes aligned to `align_of::<RetiredOwn>()`) and belongs to the pool.
    fn can_retire_single(&self, ptr: NonNull<u8>, layout: Layout) -> bool;

    /// Resizes a standalone block in place (`None`: nothing changed and a move is needed, except with `stay`).
    ///
    /// # Safety
    /// A block of [`Parent::take_single`] with `old`. `new` has the same alignment. Nothing uses the bytes behind
    /// its size any more.
    unsafe fn resize_single(
        &self,
        ptr: NonNull<u8>,
        old: Layout,
        new: Layout,
        stay: bool,
    ) -> Option<NonNull<u8>>;
}

/// The pool of the process.
struct Process;

static COUNTS: Counts = Counts::new();

impl Process {
    /// True if `ptr` of `layout` could belong to `POOL` (a region block of any caller size, or a 2 MiB-aligned
    /// own range of at least `UNIT` bytes). Host blocks smaller than `UNIT` never live in `POOL.own`, so they
    /// never probe `POOL`'s lock even if 2 MiB-aligned while an unrelated own range is live.
    fn may_be_in_pool(ptr: NonNull<u8>, layout: Layout) -> bool {
        POOL.in_region(ptr)
            || (layout.size() >= UNIT
                && ptr.addr().get().is_multiple_of(HUGE_PAGE)
                && POOL.has_own())
    }
}

impl Parent for Process {
    fn counts(&self) -> &Counts {
        &COUNTS
    }

    fn is_host(&self) -> bool {
        POOL.is_host()
    }

    fn is_slab_addr(&self, ptr: NonNull<u8>) -> bool {
        POOL.in_region(ptr)
    }

    fn take_slab(&self, size: usize, huge: bool) -> Option<NonNull<u8>> {
        // Slabs always live in `POOL` regions (never host-allocated slabs under `Source::Host`).
        POOL.take_unbounded(size, UNIT, huge).ok()
    }

    fn take_single(&self, layout: Layout, over: bool) -> Option<NonNull<u8>> {
        // During thread teardown (`over`) never block on `POOL`'s lock: go straight to lock-free host storage.
        // Otherwise, a limit of the host does not know of units, so their pool blocks are exempt for their whole lifetime.
        if !over
            && !POOL.is_host()
            && layout.align() <= HUGE_PAGE
            && let Ok(ptr) = POOL.take_unbounded(layout.size(), layout.align(), false)
        {
            return Some(ptr);
        }
        let block = host::take(layout)?;
        POOL.charge(layout.size(), Outside::NoLimit);
        Some(block.cast())
    }

    unsafe fn free_slab(&self, ptr: NonNull<u8>, _size: usize) {
        // SAFETY: a slab returned by `POOL.take_unbounded`, which nothing uses any more.
        let freed = unsafe { POOL.free(ptr) };
        debug_assert!(freed);
    }

    unsafe fn try_free_slab(&self, ptr: NonNull<u8>, _size: usize) -> bool {
        // SAFETY: as `free_slab`.
        match unsafe { POOL.try_free(ptr) } {
            TryFree::Freed => true,
            TryFree::Busy => false,
            TryFree::Foreign => {
                debug_assert!(false, "slab must belong to POOL");
                true
            }
        }
    }

    unsafe fn free_single(&self, ptr: NonNull<u8>, layout: Layout) {
        // SAFETY: nothing uses the block any more (the caller). If the pool does not have it, it came from the host
        // with this exact layout.
        unsafe {
            if Self::may_be_in_pool(ptr, layout) && POOL.free(ptr) {
                return;
            }
            POOL.uncharge(layout.size(), Outside::NoLimit);
            host::free(ptr, layout);
        }
    }

    unsafe fn try_free_single(&self, ptr: NonNull<u8>, layout: Layout) -> bool {
        // SAFETY: as `free_single`.
        unsafe {
            if Self::may_be_in_pool(ptr, layout) {
                match POOL.try_free(ptr) {
                    TryFree::Freed => return true,
                    TryFree::Busy => return false,
                    TryFree::Foreign => {}
                }
            }
            POOL.uncharge(layout.size(), Outside::NoLimit);
            host::free(ptr, layout);
            true
        }
    }

    fn can_retire_single(&self, ptr: NonNull<u8>, layout: Layout) -> bool {
        is_own(ptr) && Self::may_be_in_pool(ptr, layout)
    }

    unsafe fn resize_single(
        &self,
        ptr: NonNull<u8>,
        old: Layout,
        new: Layout,
        stay: bool,
    ) -> Option<NonNull<u8>> {
        // SAFETY: the caller's.
        unsafe {
            if Self::may_be_in_pool(ptr, old) {
                // Keep `POOL.own` ranges at >= `UNIT` caller bytes so `may_be_in_pool` stays exact.
                if !POOL.in_region(ptr) && new.size() < UNIT {
                    return None;
                }
                match POOL.resize(ptr, new.size(), stay) {
                    Resize::Done => return Some(ptr),
                    Resize::Move | Resize::Full => return None,
                    Resize::Foreign => {}
                }
            }
            let block = host::resize(ptr, old, new)?;
            POOL.charge(new.size(), Outside::NoLimit);
            POOL.uncharge(old.size(), Outside::NoLimit);
            Some(block.cast())
        }
    }
}

/// Where a thread is in its life, for [`LAST`] and [`Hand::delta`].
#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    /// [`LAST`] is not registered on this thread yet, so `delta` is never buffered.
    New,
    /// [`LAST`] is registered and will run [`Hand::end`] when the thread exits.
    Active,
    /// The thread is ending (`LAST` ran or could not register): no slabs, no buffered `delta`, lock-free frees.
    Over,
}

/// The slab of a thread, and where its next block goes.
pub(crate) struct Hand {
    /// The next free byte of the newest unit. Null: there is no slab.
    cursor: Cell<*mut u8>,
    /// The end of the free bytes of that unit.
    end: Cell<*mut u8>,
    /// The first unit of the slab that nothing has touched.
    next: Cell<usize>,
    slab: Cell<Option<NonNull<Slab>>>,
    /// The bytes of the blocks from this slab. A freed one counts too, but for the newest one.
    taken: Cell<usize>,
    /// The number of the thread in [`Counts::held`]. `None`: it had no slab yet.
    owner: Cell<Option<usize>>,
    /// What [`Counts::in_use`] does not have yet, but for `taken`.
    delta: Cell<isize>,
    /// Whether [`LAST`] is registered or the thread has ended.
    state: Cell<State>,
}

/// The unit in which `ptr` lies, with the provenance of `ptr`.
fn unit_of(ptr: *mut u8) -> *mut u8 {
    ptr.map_addr(|a| a & !(UNIT - 1))
}

/// A block aligned to 64 KiB: never a block inside a slab, because a head stands at each 64 KiB of a slab.
fn is_own(ptr: NonNull<u8>) -> bool {
    ptr.addr().get().is_multiple_of(UNIT)
}

impl Hand {
    pub(crate) const fn new() -> Self {
        Self {
            cursor: Cell::new(ptr::null_mut()),
            end: Cell::new(ptr::null_mut()),
            next: Cell::new(0),
            slab: Cell::new(None),
            taken: Cell::new(0),
            owner: Cell::new(None),
            delta: Cell::new(0),
            state: Cell::new(State::New),
        }
    }

    /// Moves the cursor. `None`: the unit has no room, or there is none.
    #[inline(always)]
    fn bump(&self, layout: Layout) -> Option<NonNull<u8>> {
        // No sum here overflows: an address is below 2^48, and the size of a layout, rounded up to its
        // alignment, is below 2^63, so the alignment is at most 2^62.
        let mask = layout.align() - 1;
        let at = self.cursor.get().map_addr(|a| (a + mask) & !mask);
        if at.addr() + layout.size() > self.end.get().addr() {
            return None;
        }
        self.cursor.set(at.wrapping_add(layout.size()));
        self.taken.set(self.taken.get() + layout.size());
        // Never the start of a unit: the cursor stands behind its head.
        NonNull::new(at)
    }

    /// The bytes from the cursor on.
    fn room(&self) -> usize {
        self.end.get().addr() - self.cursor.get().addr()
    }

    /// Goes to the unit `at` of the slab that this thread holds. It has that many, and `at` is [`Hand::next`], or 0 in
    /// a new slab: nothing has touched the unit.
    fn enter(&self, slab: NonNull<Slab>, at: usize) {
        let unit = slab.as_ptr().cast::<u8>().wrapping_add(at * UNIT);
        if at > 0 {
            // SAFETY: the unit is a part of the slab, and no block lies in it, so nobody else reads or writes it.
            unsafe { unit.cast::<Head>().write(Head { slab }) };
        }
        self.cursor.set(unit.wrapping_add(HEAD));
        self.end.set(unit.wrapping_add(UNIT));
        self.next.set(at + 1);
    }

    #[cold]
    #[inline(never)]
    fn take_slow(&self, from: &impl Parent, layout: Layout) -> Option<NonNull<u8>> {
        let over = self.state.get() == State::Over;
        if over || from.is_host() {
            if !over {
                drain(from);
            }
            self.leave(from, over);
            return self.take_single(from, layout, over);
        }
        let size = layout.size();
        if size > LARGE_BLOCK || layout.align() > HEAD {
            return self.take_single(from, layout, false);
        }
        if let Some(block) = self.place(layout) {
            return Some(block);
        }
        let counts = from.counts();
        drain(from);
        let owner = self.owner.get().unwrap_or_else(|| {
            let number = counts.threads.fetch_add(1, Ordering::Relaxed);
            self.owner.set(Some(number));
            number
        });
        // An empty slab goes back before we decide the next size, so a thread returns to small slabs once its old
        // big slab has nothing in use.
        self.leave_empty(from);
        let big = counts.held(owner).load(Ordering::Relaxed) >= BIG_FROM as isize;
        if size > SMALL_BLOCK && !big {
            return self.take_single(from, layout, false);
        }
        self.leave(from, false);
        let whole = if big { BIG } else { UNIT };
        let Some(slab) = from.take_slab(whole, big) else {
            // Perhaps there is memory for this block alone, or `Source::Host` raced in.
            return self.take_single(from, layout, false);
        };
        let slab = slab.cast::<Slab>();
        let first = Slab {
            head: Head { slab },
            live: AtomicUsize::new(HELD),
            next: AtomicPtr::new(ptr::null_mut()),
            size: whole as u32,
            owner: (owner % OWNERS) as u32,
        };
        // SAFETY: a new block of `whole` bytes, aligned to `UNIT`.
        unsafe { slab.write(first) };
        counts.slabs.fetch_add(whole / UNIT, Ordering::Relaxed);
        counts
            .held(owner)
            .fetch_add(whole as isize, Ordering::Relaxed);
        self.slab.set(Some(slab));
        self.enter(slab, 0);
        match self.bump(layout) {
            None => self.place(layout),
            block => block,
        }
    }

    /// The block in units of the slab that are not used yet. `None`: there are too few.
    ///
    /// ```text
    ///                 |  unit                 |  unit                 |  unit                 |
    /// up to 16 KiB    |head| a |> free       <|head| the block |> free                       <|
    /// longer          |head| a |> free       <|head  not used | the block                     |     or
    ///                 |head| a |  not used    |head|> free   <| the block                     |
    /// than a unit     |head| a |> free <| the block                                           |
    /// ```
    ///
    /// A block starts in a unit with a head, so a long one ends at the end of a unit, and its start decides which
    /// bytes stay free: those behind the cursor or those before the block, whichever are more.
    fn place(&self, layout: Layout) -> Option<NonNull<u8>> {
        let slab = self.slab.get()?;
        // SAFETY: this thread holds the slab, so it is there.
        let units = unsafe { slab.as_ref() }.size as usize / UNIT;
        let next = self.next.get();
        if layout.size() <= SMALL_BLOCK {
            if next >= units {
                return None;
            }
            self.enter(slab, next);
            return self.bump(layout);
        }
        // The ends of the units have the alignment, which is at most `HEAD`.
        let mut span = layout.size().next_multiple_of(layout.align());
        if !(1..=UNIT - HEAD).contains(&(span % UNIT)) {
            // It would start on a head.
            span = span.next_multiple_of(UNIT) + HEAD;
        }
        let (whole, part, room) = (span / UNIT, span % UNIT, self.room());
        let unit = |at: usize| slab.as_ptr().cast::<u8>().wrapping_add(at * UNIT);
        let at =
            if whole > 0 && part <= room && next + whole <= units && self.end.get() == unit(next) {
                self.next.set(next + whole);
                let at = unit(next).wrapping_sub(part);
                self.end.set(at);
                at
            } else {
                let last = next + whole + 1;
                if last > units {
                    return None;
                }
                let at = unit(next + 1).wrapping_sub(part);
                let (cursor, end) = (self.cursor.get(), self.end.get());
                self.enter(slab, next);
                if UNIT - HEAD - part > room {
                    self.end.set(at);
                } else {
                    self.cursor.set(cursor);
                    self.end.set(end);
                }
                self.next.set(last);
                at
            };
        self.taken.set(self.taken.get() + layout.size());
        NonNull::new(at)
    }

    /// A standalone block (not part of a slab).
    fn take_single(&self, from: &impl Parent, layout: Layout, over: bool) -> Option<NonNull<u8>> {
        let ptr = from.take_single(layout, over)?;
        self.count(from, layout.size() as isize);
        Some(ptr)
    }

    /// Counts bytes that this thread took outside of its slab, or freed. Threads without a registered [`LAST`]
    /// destructor (for example a consumer that only drops or resizes units) publish directly so nothing is lost
    /// when they exit.
    #[inline]
    fn count(&self, from: &impl Parent, change: isize) {
        let delta = self.delta.get() + change;
        if delta.abs() < STEP && self.state.get() == State::Active {
            return self.delta.set(delta);
        }
        self.delta.set(0);
        if delta != 0 {
            from.counts().in_use.fetch_add(delta, Ordering::Relaxed);
        }
    }

    /// The thread takes no more blocks from its slab. With `defer`, a dead slab is pushed onto
    /// [`Counts::retired`] without taking any lock (safe in thread teardown).
    fn leave(&self, from: &impl Parent, defer: bool) {
        let Some(slab) = self.slab.take() else {
            return;
        };
        self.cursor.set(ptr::null_mut());
        self.end.set(ptr::null_mut());
        let taken = self.taken.replace(0);
        self.count(from, taken as isize);
        // SAFETY: the slab was held until now, and `HELD - taken` is what `live` has more than its bytes in use.
        unsafe { less(from, slab, HELD - taken, defer) };
    }

    /// The last call of a thread (runs in [`LAST`]'s destructor). Must never block on the pool lock: on
    /// Windows, `ExitProcess` can terminate other threads while one holds that lock before running TLS
    /// destructors.
    pub(crate) fn end(&self, from: &impl Parent) {
        self.state.set(State::Over);
        self.leave(from, true);
        self.count(from, 0);
    }

    /// The bytes of the slab of this thread if nothing in it is in use, else 0.
    pub(crate) fn empty_bytes(&self) -> usize {
        let Some(slab) = self.slab.get() else {
            return 0;
        };
        // SAFETY: this thread holds the slab, so it is there.
        let slab = unsafe { slab.as_ref() };
        if slab.live.load(Ordering::Relaxed) == HELD - self.taken.get() {
            slab.size as usize
        } else {
            0
        }
    }

    /// The thread leaves its slab if nothing in it is in use, so the slab goes back.
    pub(crate) fn leave_empty(&self, from: &impl Parent) {
        if self.empty_bytes() != 0 {
            self.leave(from, self.state.get() == State::Over);
        }
    }

    /// The block of a slab ends at the cursor of this thread. So it is a block of this slab: the bytes before the
    /// cursor are the head or a block.
    #[inline(always)]
    fn is_newest(&self, ptr: NonNull<u8>, layout: Layout) -> bool {
        ptr.addr().get() + layout.size() == self.cursor.get().addr()
    }

    /// # Safety
    /// As [`Raw::free`].
    pub(crate) unsafe fn free(&self, from: &impl Parent, ptr: NonNull<u8>, layout: Layout) {
        if is_own(ptr) || !from.is_slab_addr(ptr) {
            self.count(from, -(layout.size() as isize));
            if self.state.get() == State::Over && from.can_retire_single(ptr, layout) {
                // SAFETY: sole owner of a pool-sized standalone block during thread teardown.
                unsafe { retire_own(from.counts(), ptr, layout) };
                return;
            }
            // SAFETY: a standalone block of `layout`, which nothing uses any more.
            if !unsafe { from.try_free_single(ptr, layout) } {
                // SAFETY: `try_free_single` only returns `false` when `POOL`'s lock is busy on a block that
                // satisfies `can_retire_single` (>= `UNIT` writable bytes aligned to >= `UNIT`).
                unsafe { retire_own(from.counts(), ptr, layout) };
            }
            return;
        }
        // SAFETY: the caller's.
        unsafe { self.free_bytes(from, ptr, layout, layout.size()) };
    }

    /// The last `bytes` bytes of a block of a slab are free.
    ///
    /// # Safety
    /// The block has this layout, and nothing uses these bytes any more. If they are all of it, `ptr` is not used
    /// again.
    unsafe fn free_bytes(
        &self,
        from: &impl Parent,
        ptr: NonNull<u8>,
        layout: Layout,
        bytes: usize,
    ) {
        if cfg!(debug_assertions) {
            // SAFETY: nothing uses these bytes of the block any more (the caller).
            unsafe {
                ptr.add(layout.size() - bytes).write_bytes(FREED, bytes);
            }
        }
        if self.is_newest(ptr, layout) {
            self.cursor.set(self.cursor.get().wrapping_sub(bytes));
            self.taken.set(self.taken.get() - bytes);
            if from.is_host() {
                self.leave_empty(from);
            }
            return;
        }
        self.count(from, -(bytes as isize));
        // SAFETY: a block of a slab starts behind the head of its unit. The head was written before the block was
        // handed out, and it stays until the slab goes, which has bytes in use until the next line.
        unsafe {
            let head = unit_of(ptr.as_ptr()).cast::<Head>();
            less(from, (*head).slab, bytes, self.state.get() == State::Over);
        }
        if from.is_host() {
            self.leave_empty(from);
        }
    }

    /// The block in its place, with its new size. `None`: nothing changed, and it needs a new block. With `stay` a
    /// standalone block that gets smaller does not.
    ///
    /// # Safety
    /// As [`Raw::grow`], or as [`Raw::shrink`] for a smaller size.
    pub(crate) unsafe fn resize(
        &self,
        from: &impl Parent,
        ptr: NonNull<u8>,
        old: Layout,
        new: Layout,
        stay: bool,
    ) -> Option<NonNull<[u8]>> {
        let done = |ptr| Some(slice(ptr, new.size()));
        if is_own(ptr) || !from.is_slab_addr(ptr) {
            // During thread teardown (`State::Over`), never call into `POOL.resize`: return `None` so `Raw`
            // moves pool blocks onto lock-free host storage and retires the old pool block via `retire_own`.
            if self.state.get() == State::Over && from.can_retire_single(ptr, old) {
                return None;
            }
            // SAFETY: a standalone block of `old` (the caller).
            let ptr = unsafe { from.resize_single(ptr, old, new, stay) }?;
            self.count(from, new.size() as isize - old.size() as isize);
            return done(ptr);
        }
        if let Some(less) = old.size().checked_sub(new.size()) {
            if less > 0 {
                // SAFETY: the caller uses only the first `new.size()` bytes from now on, which is not 0.
                unsafe { self.free_bytes(from, ptr, old, less) };
            }
            return done(ptr);
        }
        let more = new.size() - old.size();
        if !from.is_host() && self.is_newest(ptr, old) && more <= self.room() {
            self.cursor.set(self.cursor.get().wrapping_add(more));
            self.taken.set(self.taken.get() + more);
            // The cursor has the whole slab, `ptr` only the old block.
            return done(NonNull::new(self.cursor.get().wrapping_sub(new.size()))?);
        }
        None
    }
}

/// The slab has `bytes` fewer bytes in use. With the last ones it goes back without blocking, or waits in
/// [`Counts::retired`] when `defer` is set or the pool lock is busy.
///
/// # Safety
/// The bytes were in use, or are what the thread gives up that held the slab.
unsafe fn less(from: &impl Parent, slab: NonNull<Slab>, bytes: usize, defer: bool) {
    // SAFETY: the slab is there: it has bytes in use, or a thread that holds it, until this step. A reference
    // would live too long: another thread may give the slab back right after it.
    let live = unsafe { &raw const (*slab.as_ptr()).live };
    // As the count of an `Arc`: all that a thread did in its blocks is over before another one gives the slab back.
    // SAFETY: as above.
    if unsafe { (*live).fetch_sub(bytes, Ordering::Release) } != bytes {
        return;
    }
    // Acquire on `live` itself (not a standalone `fence(Acquire)`), so ThreadSanitizer sees the
    // synchronizes-with edge from every prior `fetch_sub(Release)` before the slab is freed or retired.
    // SAFETY: `live` reached 0, so no other thread accesses `slab` until we release or retire it.
    let _ = unsafe { (*live).load(Ordering::Acquire) };
    if defer {
        // SAFETY: no byte is in use and no thread holds the slab, so this thread is the only one that knows of it.
        unsafe { retire(from.counts(), slab) };
    } else {
        // SAFETY: as above.
        unsafe { try_release(from, slab) };
    }
}

/// Pushes a dead slab onto [`Counts::retired`] without taking any lock. Excludes it from [`Counts::held`]
/// immediately so rollover sizing drops back to small slabs even under pool lock contention; physical
/// [`Counts::slabs`] is decremented when `drain` returns the slab to `from`.
///
/// # Safety
/// No byte of `slab` is in use and no thread holds it; this thread is its sole owner.
unsafe fn retire(counts: &Counts, slab: NonNull<Slab>) {
    // SAFETY: sole owner of `slab`.
    let (size, owner) = unsafe {
        (
            (*slab.as_ptr()).size as usize,
            (*slab.as_ptr()).owner as usize,
        )
    };
    counts
        .held(owner)
        .fetch_sub(size as isize, Ordering::Relaxed);
    counts.retired_bytes.fetch_add(size, Ordering::Relaxed);
    counts.retiring.fetch_add(1, Ordering::SeqCst);
    let ptr = slab.as_ptr();
    let mut head = counts.retired.load(Ordering::SeqCst);
    loop {
        // SAFETY: sole owner of `slab` until the SeqCst CAS publishes `ptr`.
        unsafe { (*ptr).next.store(head, Ordering::Relaxed) };
        match counts
            .retired
            .compare_exchange_weak(head, ptr, Ordering::SeqCst, Ordering::SeqCst)
        {
            Ok(_) => break,
            Err(now) => head = now,
        }
    }
    counts.retiring.fetch_sub(1, Ordering::SeqCst);
}

/// Pushes a dead standalone pool block onto [`Counts::retired_own`] without taking any lock.
///
/// # Safety
/// Sole owner of `ptr`, aligned to at least `align_of::<RetiredOwn>()` with at least `size_of::<RetiredOwn>()`
/// writable bytes; `layout` is the block's layout for [`Parent::free_single`].
unsafe fn retire_own(counts: &Counts, ptr: NonNull<u8>, layout: Layout) {
    counts
        .retired_bytes
        .fetch_add(layout.size(), Ordering::Relaxed);
    counts.retiring.fetch_add(1, Ordering::SeqCst);
    let node = ptr.cast::<RetiredOwn>().as_ptr();
    // SAFETY: sole owner with required size and alignment.
    unsafe {
        node.write(RetiredOwn {
            next: AtomicPtr::new(ptr::null_mut()),
            layout,
        });
    }
    let mut head = counts.retired_own.load(Ordering::SeqCst);
    loop {
        // SAFETY: sole owner of `node` until the SeqCst CAS publishes it.
        unsafe { (*node).next.store(head, Ordering::Relaxed) };
        match counts.retired_own.compare_exchange_weak(
            head,
            node,
            Ordering::SeqCst,
            Ordering::SeqCst,
        ) {
            Ok(_) => break,
            Err(now) => head = now,
        }
    }
    counts.retiring.fetch_sub(1, Ordering::SeqCst);
}

/// Attempts to return a dead slab without blocking; retires it onto [`Counts::retired`] if the pool lock is busy.
///
/// # Safety
/// No byte of `slab` is in use and no thread holds it; this thread is its sole owner.
unsafe fn try_release(from: &impl Parent, slab: NonNull<Slab>) {
    // SAFETY: sole owner of `slab`.
    let (size, owner) = unsafe {
        (
            (*slab.as_ptr()).size as usize,
            (*slab.as_ptr()).owner as usize,
        )
    };
    // SAFETY: sole owner; `slab` was taken with `size`.
    if unsafe { from.try_free_slab(slab.cast(), size) } {
        let counts = from.counts();
        counts.slabs.fetch_sub(size / UNIT, Ordering::Relaxed);
        counts
            .held(owner)
            .fetch_sub(size as isize, Ordering::Relaxed);
    } else {
        // SAFETY: `try_free_slab` did not free `slab`, so this thread is still its sole owner.
        unsafe { retire(from.counts(), slab) };
    }
}

/// Returns a dead slab from [`Counts::retired`] to `from` (blocking) and updates physical [`Counts::slabs`].
/// [`Counts::held`] was already decremented when `retire` queued the slab.
///
/// # Safety
/// No byte of `slab` is in use and no thread holds it; this thread is its sole owner.
unsafe fn release_retired(from: &impl Parent, slab: NonNull<Slab>) {
    // SAFETY: sole owner of `slab`.
    let size = unsafe { (*slab.as_ptr()).size as usize };
    from.counts()
        .slabs
        .fetch_sub(size / UNIT, Ordering::Relaxed);
    // SAFETY: sole owner; `slab` was taken with `size`.
    unsafe { from.free_slab(slab.cast(), size) };
}

/// Returns all slabs and standalone blocks waiting in [`Counts::retired`] and [`Counts::retired_own`] to `from`.
pub(crate) fn drain(from: &impl Parent) {
    let counts = from.counts();
    if counts.retired.load(Ordering::Relaxed).is_null()
        && counts.retired_own.load(Ordering::Relaxed).is_null()
    {
        return;
    }
    let slabs = counts.retired.swap(ptr::null_mut(), Ordering::SeqCst);
    let owns = counts.retired_own.swap(ptr::null_mut(), Ordering::SeqCst);
    if slabs.is_null() && owns.is_null() {
        return;
    }
    // Wait until every producer that could have observed a pointer from `slabs` or `owns` before our
    // `swap(SeqCst)` has finished its push, preventing ABA address/provenance reuse before free.
    while counts.retiring.load(Ordering::SeqCst) != 0 {
        if cfg!(miri) {
            std::thread::yield_now();
        } else {
            std::hint::spin_loop();
        }
    }
    let mut cur = slabs;
    while let Some(slab) = NonNull::new(cur) {
        // SAFETY: `swap(SeqCst)` detached this chain exclusively and synchronizes with each `retire`'s
        // SeqCst CAS; `retiring == 0` guarantees no producer still holds any node's pointer.
        let (next, size) = unsafe {
            let s = slab.as_ptr();
            ((*s).next.load(Ordering::Relaxed), (*s).size as usize)
        };
        counts.retired_bytes.fetch_sub(size, Ordering::Relaxed);
        // SAFETY: sole owner of `slab`.
        unsafe { release_retired(from, slab) };
        cur = next;
    }
    let mut cur = owns;
    while let Some(node) = NonNull::new(cur) {
        // SAFETY: as above; read `next` and `layout` before `free_single` frees `node`.
        let (next, layout) = unsafe {
            let n = node.as_ptr();
            ((*n).next.load(Ordering::Relaxed), (*n).layout)
        };
        counts
            .retired_bytes
            .fetch_sub(layout.size(), Ordering::Relaxed);
        // SAFETY: sole owner of the standalone block of `layout`.
        unsafe { from.free_single(node.cast(), layout) };
        cur = next;
    }
}

thread_local! {
    /// Nothing to drop, so it is there until the thread is gone.
    static HAND: Hand = const { Hand::new() };
    static LAST: Last = const { Last };
}

/// Its drop is the end of the thread.
struct Last;

impl Drop for Last {
    fn drop(&mut self) {
        HAND.with(|hand| hand.end(&Process));
    }
}

pub(crate) fn in_use() -> usize {
    let here = HAND
        .try_with(|hand| hand.delta.get() + hand.taken.get() as isize)
        .unwrap_or(0);
    (COUNTS.in_use.load(Ordering::Relaxed) + here).max(0) as usize
}

pub(crate) fn slabs() -> usize {
    COUNTS.slabs.load(Ordering::Relaxed)
}

/// The bytes of the empty slab of this thread, if it holds one.
pub(crate) fn empty_bytes() -> usize {
    HAND.try_with(Hand::empty_bytes).unwrap_or(0)
}

/// Bytes of dead slabs and standalone blocks deferred from teardown or contention waiting to return to the pool.
pub(crate) fn retired_bytes() -> usize {
    COUNTS.retired_bytes.load(Ordering::Relaxed)
}

/// Returns any deferred slabs and standalone blocks to the pool of the process.
pub(crate) fn drain_process() {
    drain(&Process);
}

/// The slab of this thread goes back to the pool if nothing in it is in use.
pub(crate) fn drop_empty() {
    let _ = HAND.try_with(|hand| hand.leave_empty(&Process));
}

#[cold]
#[inline(never)]
fn first(hand: &Hand, layout: Layout) -> Option<NonNull<u8>> {
    // The end of the thread is registered before it gets a slab or buffers `delta`. After it the thread gets none.
    if hand.state.get() == State::New {
        let state = match LAST.try_with(|_| ()) {
            Ok(()) => State::Active,
            Err(_) => State::Over,
        };
        hand.state.set(state);
    }
    hand.take_slow(&Process, layout)
}

/// The hand of this thread. A call that cannot use the cursor (or `Source::Host`) goes to [`first`].
#[inline]
fn take(hand: &Hand, layout: Layout) -> Option<NonNull<u8>> {
    if !POOL.is_host()
        && let Some(ptr) = hand.bump(layout)
    {
        return Some(ptr);
    }
    first(hand, layout)
}

// SAFETY: a block is a part of a slab that no other block has: the cursor of the one thread that holds the slab only
// moves over bytes that are in no block, and moves back only over the newest one. The slab stays as long as a byte of
// it is in use. Or it is a block of the pool or of the global allocator of its own. Nothing here unwinds.
unsafe impl Raw for Kept {
    #[inline]
    fn take(&self, layout: Layout) -> Option<NonNull<[u8]>> {
        if ALONE {
            let block = host::take(layout)?;
            count_alone(layout.size() as isize);
            return Some(block);
        }
        let ptr = HAND.with(|hand| take(hand, layout))?;
        Some(slice(ptr, layout.size()))
    }

    unsafe fn free(&self, ptr: NonNull<u8>, layout: Layout) {
        // SAFETY: the caller's.
        unsafe {
            if ALONE {
                count_alone(-(layout.size() as isize));
                return host::free(ptr, layout);
            }
            HAND.with(|hand| hand.free(&Process, ptr, layout));
        }
    }

    unsafe fn grow(&self, ptr: NonNull<u8>, old: Layout, new: Layout) -> Option<NonNull<[u8]>> {
        // SAFETY: the caller's.
        unsafe {
            if !ALONE
                && let Some(block) = HAND.with(|hand| hand.resize(&Process, ptr, old, new, false))
            {
                return Some(block);
            }
            moved(self, ptr, old, new)
        }
    }

    unsafe fn shrink(&self, ptr: NonNull<u8>, old: Layout, new: Layout) -> Option<NonNull<[u8]>> {
        // SAFETY: the caller's.
        unsafe {
            if ALONE {
                return moved(self, ptr, old, new);
            }
            HAND.with(|hand| hand.resize(&Process, ptr, old, new, false))
                .or_else(|| moved(self, ptr, old, new))
                // No memory for the smaller block: `Vec::shrink_to_fit` would end the process. This one does as well.
                .or_else(|| HAND.with(|hand| hand.resize(&Process, ptr, old, new, true)))
        }
    }
}

/// With [`ALONE`].
fn count_alone(change: isize) {
    COUNTS.in_use.fetch_add(change, Ordering::Relaxed);
}

allocator!([] Kept);

#[cfg(test)]
mod tests;

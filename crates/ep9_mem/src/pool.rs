//! The pool of blocks. One for the process ([`crate::blocks`]), and one for each test.
//!
//! ```text
//!  region (1 GiB of addresses)  | block | block | block |  not cut yet ...        blocks are cut from the start
//!  small side                   64 KiB to 1 MiB, small pages
//!  big side                     2 MiB to 64 MiB, at multiples of 2 MiB, huge pages if the caller asks
//!  larger                       a range of its own, which goes back at the free
//!
//!                take                       free                   above the keep limit, trim, trim_unused
//!    cold list ---------> in use ------------------> warm list ------------------------------> cold list
//!    (no memory)             ^                          |  (its pages are still there)
//!                            +--------------------------+  take
//!
//!  a debug build            free: no access any more --> a line of 64 blocks --> cold list
//! ```
//!
//! - A block keeps its size and its place for ever. So a free block can only become a block of the same size.
//! - The lock is never held while the system takes pages back, and hardly ever while it gives some.
//! - A request above the keep limit sends all warm blocks back: none of them can serve it.
//! - The pool finds a block by its address, never by the size that the caller names. An address that is no
//!   block in use ends the process: that is a block freed twice.
//! - Nothing here panics or unwinds.

use std::io::Write;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError, TryLockError};

use ep9_platform::va::HUGE_PAGE;

use crate::stats::{Huge, Limits, Source, Stats};

/// Every size of the pool is a multiple of this: the page of some arm64 kernels, the step of Windows, and
/// 4 pages of macOS. Every block starts at a multiple of it.
pub(crate) const UNIT: usize = 64 << 10;
/// The largest block. A larger request gets a range of its own.
pub(crate) const MAX_BLOCK: usize = 64 << 20;
/// The largest range of its own, 32 TiB: more than any machine has. Above it the allocator of the host answers,
/// and that is an error: macOS gives any address space that is free.
const MAX_OWN: usize = 1 << 45;
/// At most so many regions. When all are full, the caller goes to the allocator of the host.
const REGIONS: usize = 64;
/// How many freed blocks wait in a debug build before the first of them is used again.
const LINE: usize = 64;
/// What a freed byte holds in a debug build.
pub(crate) const FREED: u8 = 0xDD;

/// The kinds of blocks: 5 sizes of the small side, then 6 of the big side without huge pages and the same 6
/// with them.
const SMALL: usize = 5;
const BIG: usize = 6;
const KINDS: usize = SMALL + 2 * BIG;
const _: () = assert!(UNIT << SMALL == HUGE_PAGE && UNIT << (SMALL + BIG - 1) == MAX_BLOCK);

/// The kind of the smallest block with `bytes` bytes; `None` above [`MAX_BLOCK`].
fn kind_of(bytes: usize, huge: bool) -> Option<usize> {
    if bytes > MAX_BLOCK {
        return None;
    }
    let step = bytes.div_ceil(UNIT).next_power_of_two().trailing_zeros() as usize;
    Some(if huge && step >= SMALL {
        step + BIG
    } else {
        step
    })
}

fn kind_size(kind: usize) -> usize {
    UNIT << if kind < SMALL + BIG { kind } else { kind - BIG }
}

/// The other kind with blocks of this size.
fn twin(kind: usize) -> Option<usize> {
    match kind {
        0..SMALL => None,
        k if k < SMALL + BIG => Some(k + BIG),
        k => Some(k - BIG),
    }
}

/// How a block left the hands of the pool ([`System::give_back`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Gone {
    /// It can be used at once.
    Open,
    /// It can be used after a [`System::reuse`].
    Lazy,
    /// It has no access: it needs a [`System::commit`].
    Shut,
}

/// What the pool needs from the system. The tests have one of their own.
pub(crate) trait System {
    /// A range of addresses. Its drop gives the range back.
    type Range: Send + Sync;
    /// The size of a region.
    const REGION: usize;

    /// `counted`: see [`ep9_platform::Reservation::reserve_counted`].
    fn reserve(&self, size: usize, counted: bool) -> Option<Self::Range>;
    /// The first byte. The pointer is good for the whole range.
    fn base(&self, range: &Self::Range) -> NonNull<u8>;
    fn len(&self, range: &Self::Range) -> usize;
    /// Read and write access. Bytes that had it before stay.
    fn commit(&self, range: &Self::Range, at: usize, len: usize) -> bool;
    fn huge_pages(&self) -> bool;
    fn advise_small(&self, range: &Self::Range, at: usize, len: usize);
    fn advise_huge(&self, range: &Self::Range, at: usize, len: usize);
    fn populate(&self, range: &Self::Range, at: usize, len: usize);
    /// Gives the pages to the system. `None`: it did not take them, and all is as before.
    ///
    /// # Safety
    /// Nothing uses these bytes any more.
    unsafe fn give_back(&self, range: &Self::Range, at: usize, len: usize) -> Option<Gone>;
    fn reuse(&self, range: &Self::Range, at: usize, len: usize);
    /// Takes the access away, and the pages. False: the system refused.
    ///
    /// # Safety
    /// As [`System::give_back`].
    unsafe fn hide(&self, range: &Self::Range, at: usize, len: usize) -> bool;
}

/// Why there is no block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Full {
    /// [`Limits::max_bytes`]: the request has to fail.
    Limit,
    /// The host may have memory: [`Source::Host`], no region is left, or the system gave nothing.
    Host,
}

/// The answer of [`Pool::resize`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Resize {
    Done,
    /// The block has no room for the new size, or a smaller one would do.
    Move,
    /// No memory, or [`Limits::max_bytes`].
    Full,
    /// The block is not of this pool.
    Foreign,
}

/// The answer of [`Pool::try_free`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TryFree {
    /// The block belonged to this pool and was freed.
    Freed,
    /// The block does not belong to this pool (came from the host).
    Foreign,
    /// The pool lock was held by another thread; nothing changed.
    Busy,
}

/// Bytes that are not in a block of the pool. They count for [`Limits::max_bytes`], but for the last kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outside {
    /// Blocks that the host gave in place of the pool.
    Host = 0,
    Rooms = 1,
    /// The same as `Host`, for a user that has no error for a limit: the arena of a parse.
    NoLimit = 2,
}

/// How a [`Pool::take`] request interacts with [`Limits::max_bytes`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Admit {
    /// Counted against [`Limits::max_bytes`]; fails with [`Full::Limit`] when over budget.
    Limited,
    /// Exempt from [`Limits::max_bytes`] for its whole lifetime (`Kept`).
    Unbounded,
    /// Exempt if [`Limits::max_bytes`] is unset under the pool lock; otherwise returns [`Full::Host`] so
    /// the caller falls back to the host (`ParseBlocks`, `HugeParseBlocks`).
    IfUnbounded,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// The place belongs to the block before it, or is not cut yet.
    None,
    InUse,
    Warm,
    Cold,
    /// In the line of a debug build.
    Waits,
    /// In no list: the thread that took it out gives its pages back.
    Leaves,
}

/// What the pool knows of one block.
#[derive(Clone, Copy, Debug)]
struct Record {
    /// The time of its last free.
    stamp: u64,
    /// Its neighbours in the list of its state.
    newer: u32,
    older: u32,
    /// The bytes that its user asked for, in whole units.
    asked: u32,
    /// So many bytes from its start may hold pages. With `Pool::exact`: so many are committed.
    touched: u32,
    kind: u8,
    state: State,
    gone: Gone,
    /// It was advised to have huge pages.
    advised: bool,
    /// Exempt from [`Limits::max_bytes`] for its lifetime (`Kept`).
    no_limit: bool,
}

impl Record {
    const EMPTY: Record = Record {
        stamp: 0,
        newer: NONE,
        older: NONE,
        asked: 0,
        touched: 0,
        kind: 0,
        state: State::None,
        gone: Gone::Shut,
        advised: false,
        no_limit: false,
    };
}

/// A block: the number of its region and its place in the region.
type Id = u32;
const NONE: Id = Id::MAX;
const PLACE_BITS: u32 = 14;
const _: () = assert!((REGIONS as u32) < NONE >> PLACE_BITS);

/// Newest at the head.
#[derive(Clone, Copy)]
struct List {
    head: Id,
    tail: Id,
}

/// The lists: `kind` = the warm blocks, `KINDS + kind` = the cold ones, and the line.
const LISTS: usize = 2 * KINDS + 1;
const THE_LINE: usize = 2 * KINDS;

struct Region {
    /// Its first multiple of [`HUGE_PAGE`], from the start of the range. All below counts from there.
    origin: usize,
    len: usize,
    /// The first byte that is in no block.
    next: usize,
    /// The small side, not `exact`: committed up to here.
    open: usize,
    /// A place is `1 << shift` bytes.
    shift: u32,
    records: Vec<Record>,
}

/// A range for one request above [`MAX_BLOCK`].
struct Own<R> {
    range: R,
    /// The block starts here, at a multiple of [`HUGE_PAGE`].
    at: usize,
    asked: usize,
    open: usize,
    /// So many bytes from the start were advised to have huge pages: the whole ones among those that were
    /// asked for. A huge page at the end would hold more than its user needs.
    advised: usize,
    /// Exempt from [`Limits::max_bytes`] for its lifetime (`Kept`).
    no_limit: bool,
}

struct Book<R> {
    limits: Limits,
    /// Monotonic generation incremented on every `set_limits` call so concurrent updates to
    /// `pages` apply in `POOL` lock order and stale updates are ignored.
    limit_gen: u64,
    /// In the order of [`Pool::ranges`].
    regions: Vec<Region>,
    /// The region to cut from, for each side.
    newest: [Option<usize>; 2],
    lists: [List; LISTS],
    in_line: usize,
    own: Vec<Own<R>>,
    /// One step for each free.
    clock: u64,
    /// The clock at the last [`Pool::trim_unused`].
    mark: u64,
    in_use: usize,
    /// The subset of `in_use` that does not count for [`Limits::max_bytes`] (`Kept`).
    no_limit: usize,
    warm: usize,
}

impl<R> Book<R> {
    fn record(&mut self, id: Id) -> &mut Record {
        let place = (id & ((1 << PLACE_BITS) - 1)) as usize;
        &mut self.regions[(id >> PLACE_BITS) as usize].records[place]
    }

    /// Where the block is in its range.
    fn at(&self, id: Id) -> usize {
        let region = &self.regions[(id >> PLACE_BITS) as usize];
        region.origin + ((id as usize & ((1 << PLACE_BITS) - 1)) << region.shift)
    }

    fn push(&mut self, list: usize, id: Id) {
        let head = std::mem::replace(&mut self.lists[list].head, id);
        let record = self.record(id);
        (record.newer, record.older) = (NONE, head);
        match head {
            NONE => self.lists[list].tail = id,
            _ => self.record(head).newer = id,
        }
    }

    fn unlink(&mut self, list: usize, id: Id) {
        let Record { newer, older, .. } = *self.record(id);
        match newer {
            NONE => self.lists[list].head = older,
            _ => self.record(newer).older = older,
        }
        match older {
            NONE => self.lists[list].tail = newer,
            _ => self.record(older).newer = newer,
        }
    }

    /// Out of the list of its state.
    fn take_out(&mut self, id: Id) {
        let Record {
            kind,
            state,
            touched,
            ..
        } = *self.record(id);
        match state {
            State::Warm => {
                self.warm -= touched as usize;
                self.unlink(kind as usize, id);
            }
            State::Cold => self.unlink(KINDS + kind as usize, id),
            State::Waits => {
                self.in_line -= 1;
                self.unlink(THE_LINE, id);
            }
            State::None | State::InUse | State::Leaves => {}
        }
    }

    fn add_cold(&mut self, id: Id) {
        let record = self.record(id);
        record.state = State::Cold;
        let kind = record.kind as usize;
        self.push(KINDS + kind, id);
    }

    /// A free block for `kind`: first one with pages, also from the twin.
    fn pick(&mut self, kind: usize) -> Option<Id> {
        let heads = [Some(kind), twin(kind), Some(KINDS + kind)];
        let id = heads
            .into_iter()
            .flatten()
            .map(|list| self.lists[list].head)
            .find(|&head| head != NONE)?;
        self.take_out(id);
        Some(id)
    }

    /// The warm block that is free for the longest time.
    fn oldest(&mut self) -> Option<Id> {
        let mut oldest = None;
        for kind in 0..KINDS {
            let id = self.lists[kind].tail;
            if id != NONE {
                let stamp = self.record(id).stamp;
                if oldest.is_none_or(|(first, _)| stamp < first) {
                    oldest = Some((stamp, id));
                }
            }
        }
        oldest.map(|(_, id)| id)
    }

    /// Takes the oldest warm block out of its list if `go` says so, for a give back.
    fn leaves(&mut self, go: impl FnOnce(&Self, &Record) -> bool) -> Option<Id> {
        let id = self.oldest()?;
        let record = *self.record(id);
        if !go(self, &record) {
            return None;
        }
        self.take_out(id);
        self.record(id).state = State::Leaves;
        Some(id)
    }
}

pub(crate) struct Pool<S: System> {
    system: S,
    /// A debug build: see the module text.
    checks: bool,
    /// Commit what is asked and no more: `checks`, and Windows, which counts each committed byte. Other
    /// systems count a page at its first use, so there larger steps cost nothing and save calls.
    exact: bool,
    /// Outside of the lock: a range never changes and never goes.
    ranges: [OnceLock<S::Range>; REGIONS],
    /// For each [`Outside`]. Atomic so [`Pool::uncharge`] and `charge(Outside::NoLimit)` take no lock (a room
    /// or `Kept` block in TLS drops or allocates at Windows `ExitProcess` when another thread may have ended
    /// with the lock held).
    outside: [AtomicUsize; 3],
    /// Whether `limits.source == Source::Host` (lock-free read for `Kept`).
    host: AtomicBool,
    /// Number of live ranges in `book.own` (lock-free read for `Kept`).
    own_count: AtomicUsize,
    /// Whether this pool shares `keep_bytes` and `max_bytes` with the process-wide [`crate::pages`] cache
    /// (`true` for `blocks::POOL`, `false` for standalone test pools).
    count_pages: bool,
    book: Mutex<Book<S::Range>>,
    /// [`Limits::max_bytes`] is set. For who asks often, without the lock.
    has_max: AtomicBool,
}

type Guard<'a, S> = MutexGuard<'a, Book<<S as System>::Range>>;

impl<S: System> Pool<S> {
    pub(crate) const fn new(system: S, checks: bool, exact: bool) -> Self {
        let none = List {
            head: NONE,
            tail: NONE,
        };
        Pool {
            system,
            checks,
            exact: exact || checks,
            ranges: [const { OnceLock::new() }; REGIONS],
            outside: [const { AtomicUsize::new(0) }; 3],
            host: AtomicBool::new(false),
            own_count: AtomicUsize::new(0),
            count_pages: false,
            book: Mutex::new(Book {
                limits: Limits::new(),
                limit_gen: 0,
                regions: Vec::new(),
                newest: [None; 2],
                lists: [none; LISTS],
                in_line: 0,
                own: Vec::new(),
                clock: 0,
                mark: 0,
                in_use: 0,
                no_limit: 0,
                warm: 0,
            }),
            has_max: AtomicBool::new(false),
        }
    }

    pub(crate) const fn with_pages_cache(mut self) -> Self {
        self.count_pages = true;
        self
    }

    #[inline]
    fn pages_warm(&self) -> usize {
        if self.count_pages {
            crate::pages::warm_bytes()
        } else {
            0
        }
    }

    /// Trims the process-wide `pages` cache outside `POOL`'s lock so `pool.warm + pages.warm <= keep`.
    fn trim_pages_outside_lock(&self, keep: usize) {
        if !self.count_pages {
            return;
        }
        let pw = crate::pages::warm_bytes();
        if pw == 0 {
            return;
        }
        let left = keep.saturating_sub(self.warm_bytes());
        if pw > left {
            crate::pages::trim(left);
        }
    }

    /// Nothing panics with the lock, so it is never poisoned. If it were, the book is still whole.
    fn lock(&self) -> Guard<'_, S> {
        self.book.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn try_lock(&self) -> Option<Guard<'_, S>> {
        match self.book.try_lock() {
            Ok(guard) => Some(guard),
            Err(TryLockError::Poisoned(e)) => Some(e.into_inner()),
            Err(TryLockError::WouldBlock) => None,
        }
    }

    pub(crate) fn is_host(&self) -> bool {
        self.host.load(Ordering::Relaxed)
    }

    pub(crate) fn in_region(&self, ptr: NonNull<u8>) -> bool {
        self.region_of(ptr.addr().get()).is_some()
    }

    pub(crate) fn has_own(&self) -> bool {
        self.own_count.load(Ordering::Relaxed) != 0
    }

    #[cfg(test)]
    pub(crate) fn with_lock_for_test<T>(&self, f: impl FnOnce() -> T) -> T {
        let _guard = self.lock();
        f()
    }

    fn outside(&self, what: Outside) -> usize {
        self.outside[what as usize].load(Ordering::Relaxed)
    }

    /// All that counts for [`Limits::max_bytes`].
    fn out(&self, book: &Book<S::Range>) -> usize {
        (book.in_use - book.no_limit) + self.outside(Outside::Host) + self.outside(Outside::Rooms)
    }

    fn has_room(&self, book: &Book<S::Range>, more: usize) -> bool {
        more <= book.limits.max_bytes.saturating_sub(self.out(book))
    }

    /// The bytes that may be warm now: the keep limit, and no more than `max_bytes` leaves. With [`Source::Host`]
    /// none: nobody would take them again.
    fn keep(&self, book: &Book<S::Range>) -> usize {
        if book.limits.source == Source::Host {
            return 0;
        }
        let left = book.limits.max_bytes.saturating_sub(self.out(book));
        book.limits.keep_bytes.min(left)
    }

    /// As [`Pool::keep`], when a request of `asked` bytes gets its memory. One above the keep limit leaves
    /// nothing warm: its user needs more than all that is free here, and free blocks beside it would only raise
    /// the peak. To fill them again costs less than to fill the new block.
    fn keep_beside(&self, book: &Book<S::Range>, asked: usize) -> usize {
        match asked > book.limits.keep_bytes {
            true => 0,
            false => self.keep(book),
        }
    }

    fn above_keep(&self, book: &mut Book<S::Range>) -> Option<Id> {
        let keep = self.keep(book).saturating_sub(self.pages_warm());
        book.leaves(|book, _| book.warm > keep)
    }
    /// The range of a region. It is there for each `Id` that the pool made.
    fn range(&self, id: Id) -> Option<&S::Range> {
        self.ranges[(id >> PLACE_BITS) as usize].get()
    }

    fn pointer(&self, range: &S::Range, at: usize) -> Option<NonNull<u8>> {
        NonNull::new(self.system.base(range).as_ptr().wrapping_add(at))
    }

    /// A block of `size` bytes, rounded up to whole units: all of them can be used. `align`: a power of two,
    /// at most [`HUGE_PAGE`]. `size` is not 0 and at most `isize::MAX`.
    pub(crate) fn take(&self, size: usize, align: usize, huge: bool) -> Result<NonNull<u8>, Full> {
        self.take_inner(size, align, huge, Admit::Limited)
    }

    /// As [`Pool::take`], for a caller whose blocks are exempt from [`Limits::max_bytes`] for their whole
    /// lifetime, including across [`Pool::resize`] and later [`Pool::set_limits`] calls (`Kept`).
    pub(crate) fn take_unbounded(
        &self,
        size: usize,
        align: usize,
        huge: bool,
    ) -> Result<NonNull<u8>, Full> {
        self.take_inner(size, align, huge, Admit::Unbounded)
    }

    /// As [`Pool::take_unbounded`], but fails with [`Full::Host`] if [`Limits::max_bytes`] is set when the
    /// pool lock is taken (`ParseBlocks`, `HugeParseBlocks`).
    pub(crate) fn take_if_unbounded(
        &self,
        size: usize,
        align: usize,
        huge: bool,
    ) -> Result<NonNull<u8>, Full> {
        self.take_inner(size, align, huge, Admit::IfUnbounded)
    }

    fn take_inner(
        &self,
        size: usize,
        align: usize,
        huge: bool,
        admit: Admit,
    ) -> Result<NonNull<u8>, Full> {
        let asked = size.next_multiple_of(UNIT);
        // A block starts at a multiple of its size, up to `HUGE_PAGE`.
        let Some(kind) = kind_of(asked.max(align), huge) else {
            return self.take_own(asked, huge, admit);
        };
        let limited = matches!(admit, Admit::Limited);
        let mut book = self.lock();
        if book.limits.source == Source::Host {
            return Err(Full::Host);
        }
        if matches!(admit, Admit::IfUnbounded) && book.limits.max_bytes != usize::MAX {
            return Err(Full::Host);
        }
        if limited && !self.has_room(&book, asked) {
            return Err(Full::Limit);
        }
        let id = match book.pick(kind) {
            Some(id) => id,
            None => self.cut(&mut book, kind).ok_or(Full::Host)?,
        };
        let (at, old) = (book.at(id), *book.record(id));
        let huge = huge && kind >= SMALL;
        let pages = book.limits.huge == Huge::Auto && self.system.huge_pages();
        // Not for a warm block of the twin: it has small pages, and it stays a block for them.
        let advise = huge && pages && !old.advised && old.kind as usize >= SMALL + BIG;
        let record = book.record(id);
        record.advised |= advise;
        // The last huge page is there as a whole.
        let end = match record.advised {
            true => asked.next_multiple_of(HUGE_PAGE),
            false => asked,
        };
        record.state = State::InUse;
        record.gone = Gone::Open;
        record.asked = asked as u32;
        record.touched = old.touched.max(end as u32);
        record.no_limit = !limited;
        book.in_use += asked;
        if !limited {
            book.no_limit += asked;
        }
        let keep = self.keep_beside(&book, asked);
        let pages_warm = self.pages_warm();
        let pool_keep = keep.saturating_sub(pages_warm);
        let crowded = book.warm > pool_keep;
        let pages_over = pages_warm > keep.saturating_sub(book.warm.min(pool_keep));
        drop(book);

        // The block is ours now, so the system can work without the lock.
        let (size, had) = (kind_size(old.kind as usize), old.touched as usize);
        let range = self.range(id).ok_or(Full::Host)?;
        if old.gone == Gone::Lazy {
            self.system.reuse(range, at, size);
        }
        let shut = match self.exact {
            true => had..end.max(had),
            false if old.gone == Gone::Shut => 0..size,
            false => 0..0,
        };
        if !shut.is_empty() && !self.system.commit(range, at + shut.start, shut.len()) {
            self.undo(id, range, at);
            return Err(Full::Host);
        }
        if advise {
            self.system.advise_huge(range, at, size);
        } else if huge && !pages && had == 0 {
            // One huge page would bring as much at the first touch.
            self.system.populate(range, at, asked.min(HUGE_PAGE));
        }
        if crowded {
            self.trim(pool_keep);
        }
        if pages_over {
            self.trim_pages_outside_lock(keep);
        }
        self.pointer(range, at).ok_or(Full::Host)
    }

    /// The system gave no memory for a block that nobody has seen.
    fn undo(&self, id: Id, range: &S::Range, at: usize) {
        let mut book = self.lock();
        let record = *book.record(id);
        book.in_use -= record.asked as usize;
        if record.no_limit {
            book.no_limit -= record.asked as usize;
        }
        // SAFETY: nobody got the block.
        unsafe { self.system.hide(range, at, kind_size(record.kind as usize)) };
        let record = book.record(id);
        (record.touched, record.gone, record.advised, record.no_limit) =
            (0, Gone::Shut, false, false);
        book.add_cold(id);
    }

    /// A new block, in no list.
    fn cut(&self, book: &mut Book<S::Range>, kind: usize) -> Option<Id> {
        let size = kind_size(kind);
        let side = usize::from(kind >= SMALL);
        // The unit behind a small block never gets access in a debug build.
        let step = size + if self.checks && kind < SMALL { UNIT } else { 0 };
        if step + HUGE_PAGE > S::REGION {
            return None;
        }
        let fits = |region: &Region| {
            let at = region.next.next_multiple_of(size.min(HUGE_PAGE));
            (at + step <= region.len).then_some(at)
        };
        let old = book.newest[side].and_then(|i| Some((i, fits(&book.regions[i])?)));
        let (index, at) = match old {
            Some(found) => found,
            None => {
                let index = self.add_region(book, side)?;
                (index, fits(&book.regions[index])?)
            }
        };
        let region = &mut book.regions[index];
        let place = at >> region.shift;
        let more = (place + 1).saturating_sub(region.records.len());
        region.records.try_reserve(more).ok()?;
        let mut gone = Gone::Shut;
        if !self.exact && side == 0 {
            let end = at + size;
            if end > region.open {
                let to = end.next_multiple_of(HUGE_PAGE).min(region.len);
                let (from, len) = (region.origin + region.open, to - region.open);
                if !self.system.commit(self.ranges[index].get()?, from, len) {
                    return None;
                }
                region.open = to;
            }
            gone = Gone::Open;
        }
        region.next = at + step;
        region.records.resize(place + 1, Record::EMPTY);
        region.records[place] = Record {
            kind: kind as u8,
            gone,
            ..Record::EMPTY
        };
        Some((index as Id) << PLACE_BITS | place as Id)
    }

    fn add_region(&self, book: &mut Book<S::Range>, side: usize) -> Option<usize> {
        let index = book.regions.len();
        let cell = self.ranges.get(index)?;
        book.regions.try_reserve(1).ok()?;
        let range = self.system.reserve(S::REGION, false)?;
        let base = self.system.base(&range).addr().get();
        let origin = base.next_multiple_of(HUGE_PAGE) - base;
        if side == 0 {
            self.system.advise_small(&range, 0, S::REGION);
        }
        cell.set(range).ok()?;
        let shift = if side == 0 { UNIT } else { HUGE_PAGE }.trailing_zeros();
        const { assert!(S::REGION / UNIT <= 1 << PLACE_BITS) };
        book.regions.push(Region {
            origin,
            len: S::REGION - origin,
            next: 0,
            open: 0,
            shift,
            records: Vec::new(),
        });
        book.newest[side] = Some(index);
        Some(index)
    }

    /// The region with this address.
    fn region_of(&self, addr: usize) -> Option<usize> {
        self.ranges
            .iter()
            .map_while(OnceLock::get)
            .position(|range| {
                addr.wrapping_sub(self.system.base(range).addr().get()) < self.system.len(range)
            })
    }

    /// The block in use that starts at `addr`, in region `index`. There is one, or the process ends.
    fn block_at(&self, book: &Book<S::Range>, index: usize, addr: usize) -> Id {
        let base = self.ranges[index]
            .get()
            .map_or(0, |range| self.system.base(range).addr().get());
        let region = &book.regions[index];
        let at = addr.wrapping_sub(base + region.origin);
        let place = at >> region.shift;
        let whole = at.is_multiple_of(1 << region.shift);
        match region.records.get(place) {
            Some(record) if whole && record.state == State::InUse => {
                (index as Id) << PLACE_BITS | place as Id
            }
            _ => misuse(),
        }
    }

    /// True if the block in use at `ptr` is of this pool.
    pub(crate) fn owns(&self, ptr: NonNull<u8>) -> bool {
        let addr = ptr.addr().get();
        self.region_of(addr).is_some()
            || (self.has_own() && self.position(&self.lock(), addr).is_some())
    }

    /// Takes a block back. False: it is not of this pool.
    ///
    /// # Safety
    /// If the block is of this pool, nothing uses it any more.
    pub(crate) unsafe fn free(&self, ptr: NonNull<u8>) -> bool {
        let addr = ptr.addr().get();
        let Some(index) = self.region_of(addr) else {
            if !self.has_own() {
                return false;
            }
            return self.free_own(self.lock(), addr);
        };
        self.free_in_region(self.lock(), index, ptr);
        true
    }

    /// Nonblocking counterpart of [`Pool::free`]: returns [`TryFree::Busy`] instead of waiting on the pool lock.
    ///
    /// # Safety
    /// As [`Pool::free`].
    pub(crate) unsafe fn try_free(&self, ptr: NonNull<u8>) -> TryFree {
        let addr = ptr.addr().get();
        let Some(index) = self.region_of(addr) else {
            if !self.has_own() {
                return TryFree::Foreign;
            }
            let Some(book) = self.try_lock() else {
                return TryFree::Busy;
            };
            return match self.free_own(book, addr) {
                true => TryFree::Freed,
                false => TryFree::Foreign,
            };
        };
        let Some(book) = self.try_lock() else {
            return TryFree::Busy;
        };
        self.free_in_region(book, index, ptr);
        TryFree::Freed
    }

    fn free_in_region(&self, mut book: Guard<'_, S>, index: usize, ptr: NonNull<u8>) {
        let addr = ptr.addr().get();
        let id = self.block_at(&book, index, addr);
        book.clock += 1;
        let stamp = book.clock;
        let record = book.record(id);
        record.stamp = stamp;
        let Record {
            asked,
            touched,
            kind,
            no_limit,
            ..
        } = *record;
        record.no_limit = false;
        book.in_use -= asked as usize;
        if no_limit {
            book.no_limit -= asked as usize;
        }
        if self.checks {
            self.wait_in_line(&mut book, id, ptr);
            return;
        }
        let mut this = None;
        if touched as usize > self.keep(&book).saturating_sub(self.pages_warm()) {
            // It would push out all others and then go itself.
            book.record(id).state = State::Leaves;
            this = Some(id);
        } else {
            book.record(id).state = State::Warm;
            book.warm += touched as usize;
            book.push(kind as usize, id);
        }
        self.send_back(book, |book| this.take().or_else(|| self.above_keep(book)));
    }

    /// A debug build: nobody can use the freed block at `ptr` any more, and it is not used again soon.
    fn wait_in_line(&self, book: &mut Book<S::Range>, id: Id, ptr: NonNull<u8>) {
        let at = book.at(id);
        let record = book.record(id);
        let size = kind_size(record.kind as usize);
        // SAFETY: the block was freed just now and is in no list.
        let hide = |range| unsafe { self.system.hide(range, at, size) };
        if self.range(id).is_some_and(hide) {
            (record.touched, record.gone, record.advised) = (0, Gone::Shut, false);
        } else {
            // SAFETY: as above; the bytes that were asked for have access.
            unsafe { ptr.write_bytes(FREED, record.asked as usize) };
        }
        record.state = State::Waits;
        book.push(THE_LINE, id);
        book.in_line += 1;
        if book.in_line > LINE {
            let first = book.lists[THE_LINE].tail;
            book.take_out(first);
            book.add_cold(first);
        }
    }

    /// Gives the pages of the blocks that `next` takes out of their lists to the system, without the lock.
    /// Returns the bytes.
    fn send_back<'a>(
        &'a self,
        mut book: Guard<'a, S>,
        mut next: impl FnMut(&mut Book<S::Range>) -> Option<Id>,
    ) -> usize {
        let mut total = 0;
        while let Some(id) = next(&mut book) {
            let Record { kind, touched, .. } = *book.record(id);
            let (at, touched) = (book.at(id), touched as usize);
            drop(book);
            // Linux may give huge pages to who did not ask for them ("always"). Then the last one is there as a
            // whole, and it only goes as a whole: of a part, the system keeps the memory. A block has access to
            // all of its bytes here, but for `exact`.
            let len = match self.exact || (kind as usize) < SMALL {
                true => touched,
                false => touched.next_multiple_of(HUGE_PAGE),
            };
            let gone = self
                .range(id)
                // SAFETY: the block is free and in no list, so nobody uses it and nobody can take it. It has
                // `len` bytes: on the big side its size is a multiple of `HUGE_PAGE`.
                .and_then(|range| unsafe { self.system.give_back(range, at, len) });
            total += if gone.is_some() { touched } else { 0 };
            book = self.lock();
            let record = book.record(id);
            record.touched = 0;
            record.gone = gone.unwrap_or(Gone::Open);
            // A new mapping has no advice.
            record.advised &= record.gone != Gone::Shut;
            book.add_cold(id);
        }
        total
    }

    /// Changes the size of a block in place. `stay`: also if a smaller block would do.
    ///
    /// # Safety
    /// If the block is of this pool, it is in use, and nothing uses its bytes from `size` on any more.
    pub(crate) unsafe fn resize(&self, ptr: NonNull<u8>, size: usize, stay: bool) -> Resize {
        let addr = ptr.addr().get();
        let asked = size.next_multiple_of(UNIT);
        let Some(index) = self.region_of(addr) else {
            return self.resize_own(addr, asked, stay);
        };
        let mut book = self.lock();
        let id = self.block_at(&book, index, addr);
        let old = *book.record(id);
        let (before, whole) = (old.asked as usize, kind_size(old.kind as usize));
        if asked > whole || asked < before && asked <= whole / 2 && !stay {
            return Resize::Move;
        }
        if !old.no_limit && asked > before && !self.has_room(&book, asked - before) {
            return Resize::Full;
        }
        let end = match old.advised {
            true => asked.next_multiple_of(HUGE_PAGE),
            false => asked,
        };
        let had = old.touched as usize;
        if self.exact && end > had {
            let at = book.at(id) + had;
            let done = self
                .range(id)
                .is_some_and(|range| self.system.commit(range, at, end - had));
            if !done {
                return Resize::Full;
            }
        }
        let record = book.record(id);
        record.asked = asked as u32;
        record.touched = record.touched.max(end as u32);
        book.in_use = book.in_use - before + asked;
        if old.no_limit {
            book.no_limit = book.no_limit - before + asked;
        }
        let keep = self.keep(&book);
        let pages_warm = self.pages_warm();
        let pool_keep = keep.saturating_sub(pages_warm);
        let pages_over = pages_warm > keep.saturating_sub(book.warm.min(pool_keep));
        if book.warm > pool_keep {
            self.send_back(book, |book| self.above_keep(book));
        } else {
            drop(book);
        }
        if pages_over {
            self.trim_pages_outside_lock(keep);
        }
        Resize::Done
    }

    fn take_own(&self, asked: usize, huge: bool, admit: Admit) -> Result<NonNull<u8>, Full> {
        let limited = matches!(admit, Admit::Limited);
        let mut book = self.lock();
        if book.limits.source == Source::Host {
            return Err(Full::Host);
        }
        if matches!(admit, Admit::IfUnbounded) && book.limits.max_bytes != usize::MAX {
            return Err(Full::Host);
        }
        if limited && !self.has_room(&book, asked) {
            return Err(Full::Limit);
        }
        if asked > MAX_OWN {
            return Err(Full::Host);
        }
        let auto = book.limits.huge == Huge::Auto;
        // It counts before it is there, so two threads cannot pass the limit together.
        book.in_use += asked;
        if !limited {
            book.no_limit += asked;
        }
        drop(book);
        let own = self.new_own(asked, huge, auto, !limited);
        let mut book = self.lock();
        if let Some(own) = own
            && book.own.try_reserve(1).is_ok()
            && let Some(ptr) = self.pointer(&own.range, own.at)
        {
            book.own.push(own);
            self.own_count.fetch_add(1, Ordering::Relaxed);
            let keep = self.keep_beside(&book, asked);
            let pages_warm = self.pages_warm();
            let pool_keep = keep.saturating_sub(pages_warm);
            let pages_over = pages_warm > keep.saturating_sub(book.warm.min(pool_keep));
            if book.warm > pool_keep {
                self.send_back(book, |book| book.leaves(|book, _| book.warm > pool_keep));
            } else {
                drop(book);
            }
            if pages_over {
                self.trim_pages_outside_lock(keep);
            }
            return Ok(ptr);
        }
        book.in_use -= asked;
        if !limited {
            book.no_limit -= asked;
        }
        Err(Full::Host)
    }

    fn new_own(
        &self,
        asked: usize,
        huge: bool,
        auto: bool,
        no_limit: bool,
    ) -> Option<Own<S::Range>> {
        let reserve =
            |size: Option<usize>| self.system.reserve(size?.checked_add(HUGE_PAGE)?, true);
        // Addresses cost nothing, so a table that doubles its size has room to do it twice in place.
        let range = reserve(asked.checked_mul(4)).or_else(|| reserve(Some(asked)))?;
        let base = self.system.base(&range).addr().get();
        let at = base.next_multiple_of(HUGE_PAGE) - base;
        if !self.system.commit(&range, at, asked) {
            return None;
        }
        let mut advised = 0;
        if huge && auto && self.system.huge_pages() {
            advised = asked / HUGE_PAGE * HUGE_PAGE;
            self.system.advise_huge(&range, at, advised);
        } else if huge {
            self.system.populate(&range, at, HUGE_PAGE);
        }
        Some(Own {
            range,
            at,
            asked,
            open: asked,
            advised,
            no_limit,
        })
    }

    fn position(&self, book: &Book<S::Range>, addr: usize) -> Option<usize> {
        let start = |own: &Own<S::Range>| self.system.base(&own.range).addr().get() + own.at;
        book.own.iter().position(|own| start(own) == addr)
    }

    fn free_own(&self, mut book: Guard<'_, S>, addr: usize) -> bool {
        let Some(i) = self.position(&book, addr) else {
            return false;
        };
        let own = book.own.swap_remove(i);
        self.own_count.fetch_sub(1, Ordering::Relaxed);
        book.in_use -= own.asked;
        if own.no_limit {
            book.no_limit -= own.asked;
        }
        drop(book);
        // The range goes back here, without the lock.
        drop(own);
        true
    }

    fn resize_own(&self, addr: usize, asked: usize, stay: bool) -> Resize {
        let mut book = self.lock();
        let Some(i) = self.position(&book, addr) else {
            return Resize::Foreign;
        };
        let no_limit = book.own[i].no_limit;
        let more = asked.saturating_sub(book.own[i].asked);
        if !no_limit && !self.has_room(&book, more) {
            return Resize::Full;
        }
        let own = &mut book.own[i];
        let most = MAX_OWN.min(self.system.len(&own.range) - own.at);
        if asked > most || asked <= MAX_BLOCK && !stay {
            return Resize::Move;
        }
        if asked > own.open {
            if !self
                .system
                .commit(&own.range, own.at + own.open, asked - own.open)
            {
                return Resize::Full;
            }
            own.open = asked;
        }
        let whole = asked / HUGE_PAGE * HUGE_PAGE;
        if own.advised > 0 && whole > own.advised {
            let len = whole - own.advised;
            self.system
                .advise_huge(&own.range, own.at + own.advised, len);
            own.advised = whole;
        }
        // A huge page goes back as a whole or not at all.
        let end = match own.advised {
            0 => asked,
            _ => asked.next_multiple_of(HUGE_PAGE),
        };
        if end < own.open {
            let (at, len) = (own.at + end, own.open - end);
            // SAFETY: nothing uses the bytes from `asked` on (the caller of `resize`).
            if unsafe { self.system.hide(&own.range, at, len) } {
                own.open = end;
            }
        }
        let before = std::mem::replace(&mut own.asked, asked);
        book.in_use = book.in_use - before + asked;
        if no_limit {
            book.no_limit = book.no_limit - before + asked;
        }
        let keep = self.keep(&book);
        let pages_warm = self.pages_warm();
        let pool_keep = keep.saturating_sub(pages_warm);
        let pages_over = pages_warm > keep.saturating_sub(book.warm.min(pool_keep));
        if book.warm > pool_keep {
            self.send_back(book, |book| self.above_keep(book));
        } else {
            drop(book);
        }
        if pages_over {
            self.trim_pages_outside_lock(keep);
        }
        Resize::Done
    }

    /// Counts bytes that are not in a block of the pool. False: they pass the limit, and nothing changed.
    pub(crate) fn charge(&self, bytes: usize, what: Outside) -> bool {
        if what == Outside::NoLimit {
            self.outside[Outside::NoLimit as usize].fetch_add(bytes, Ordering::Relaxed);
            return true;
        }
        let book = self.lock();
        if !self.has_room(&book, bytes) {
            return false;
        }
        self.outside[what as usize].fetch_add(bytes, Ordering::Relaxed);
        let keep = self.keep(&book);
        let pages_warm = self.pages_warm();
        let pool_keep = keep.saturating_sub(pages_warm);
        let pages_over = pages_warm > keep.saturating_sub(book.warm.min(pool_keep));
        if book.warm > pool_keep {
            self.send_back(book, |book| self.above_keep(book));
        } else {
            drop(book);
        }
        if pages_over {
            self.trim_pages_outside_lock(keep);
        }
        true
    }

    /// Takes no lock: a room or `Kept` block kept in TLS drops during Windows `ExitProcess`, when another thread
    /// may have ended with the pool lock held.
    pub(crate) fn uncharge(&self, bytes: usize, what: Outside) {
        if bytes == 0 {
            return;
        }
        let _ = self.outside[what as usize].try_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
            Some(n.saturating_sub(bytes))
        });
    }

    pub(crate) fn limits(&self) -> Limits {
        self.lock().limits
    }

    pub(crate) fn has_max(&self) -> bool {
        self.has_max.load(Ordering::Relaxed)
    }

    pub(crate) fn set_limits(&self, limits: Limits) -> (u64, usize) {
        let mut book = self.lock();
        book.limits = limits;
        book.limit_gen += 1;
        let limit_gen = book.limit_gen;
        let keep = self.keep(&book);
        self.has_max
            .store(limits.max_bytes != usize::MAX, Ordering::Relaxed);
        self.host
            .store(limits.source == Source::Host, Ordering::Relaxed);
        self.send_back(book, |book| self.above_keep(book));
        (limit_gen, keep)
    }

    /// Gives warm blocks back, the oldest first, until at most `keep` bytes are left. Returns the bytes that
    /// went back.
    pub(crate) fn trim(&self, keep: usize) -> usize {
        self.send_back(self.lock(), |book| book.leaves(|book, _| book.warm > keep))
    }

    /// Gives back the warm blocks that nobody took since the call before.
    pub(crate) fn trim_unused(&self) -> usize {
        let mut book = self.lock();
        let now = book.clock;
        let mark = std::mem::replace(&mut book.mark, now);
        self.send_back(book, |book| book.leaves(|_, oldest| oldest.stamp <= mark))
    }

    /// Nonblocking snapshot of `(keep_limit, pool_warm)` for [`crate::pages`]; `None` if the lock
    /// is currently held (so teardown never blocks).
    pub(crate) fn try_keep_and_warm(&self) -> Option<(usize, usize)> {
        let book = self.try_lock()?;
        Some((self.keep(&book), book.warm))
    }

    /// Nonblocking entry to [`Pool::trim`]: returns 0 without waiting if the pool lock is currently
    /// held (e.g. killed thread during Windows `ExitProcess` TLS teardown; once the initial
    /// `try_lock` succeeds during `ExitProcess`, no other thread is alive to contend with
    /// `send_back`).
    pub(crate) fn try_trim(&self, keep: usize) -> usize {
        let Some(book) = self.try_lock() else {
            return 0;
        };
        self.send_back(book, |book| book.leaves(|book, _| book.warm > keep))
    }

    pub(crate) fn keep_limit(&self) -> usize {
        let book = self.lock();
        self.keep(&book)
    }

    pub(crate) fn warm_bytes(&self) -> usize {
        self.lock().warm
    }

    /// The numbers of the pool. The others are 0.
    pub(crate) fn stats(&self) -> Stats {
        let book = self.lock();
        let ranges = self.ranges.iter().map_while(OnceLock::get);
        let reserved = ranges.map(|range| self.system.len(range)).sum::<usize>();
        let own = book.own.iter().map(|own| self.system.len(&own.range));
        let records = book.regions.iter().flat_map(|region| &region.records);
        let huge = records.filter(|r| r.advised && matches!(r.state, State::InUse | State::Warm));
        let own_huge = book.own.iter().map(|own| own.advised.min(own.open));
        Stats {
            reserved: reserved + own.sum::<usize>(),
            in_use: book.in_use + self.outside(Outside::Host) + self.outside(Outside::NoLimit),
            free_warm: book.warm,
            huge: huge.map(|r| r.touched as usize).sum::<usize>() + own_huge.sum::<usize>(),
            kept_in_use: 0,
            kept_slabs: 0,
            rooms: self.outside(Outside::Rooms),
        }
    }
}

/// A free of something that is no block in use. To go on would hand out one block twice.
#[cold]
fn misuse() -> ! {
    let text = b"ep9_mem: a block was freed or resized that is not in use\n";
    let _ = std::io::stderr().write_all(text);
    std::process::abort()
}

#[cfg(test)]
mod tests;

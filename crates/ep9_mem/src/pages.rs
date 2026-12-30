//! [`Pages`]: zeroed OS pages kept warm in a small process-wide cache for per-isolate tables
//! that start all-zero and are often mostly untouched (the VM register stack, stub caches).
//!
//! ```text
//!  new(bytes, align, small_prefix)
//!    hit  ──► pop newest clean mapping with exact (len, small_prefix, align) from CACHE (0 syscalls, 0 faults)
//!    miss ──► Unix:    Reservation::reserve + commit + advise_small(0, small_prefix)
//!             Windows: alloc_zeroed (cached warm across isolates too)
//!             ALONE / Source::Host: alloc_zeroed (never cached)
//!
//!  recycle_* (on Drop of VmStack / StubCache)
//!    debug / ALONE / Source::Host / keep == 0 / lock busy ──► drop immediately (0 wasted zeroing, lock-free safe)
//!    else ──► zero only dirty pages, update resident high-water mark, push to CACHE within `keep_bytes`
//!
//!  trim(0) / trim_unused() / set_limits(Source::Host | lower keep_bytes)
//!    ──► evict cached mappings and drop them outside any lock
//! ```
//!
//! Lock order: `CACHE` never acquires `POOL`'s lock while held, and `POOL` never acquires `CACHE`'s
//! lock at all (`POOL` only reads the lock-free atomic `WARM_BYTES`). `recycle_*` uses only
//! nonblocking `try_lock` calls so dropping an isolate during Windows `ExitProcess` TLS teardown
//! can never deadlock.

use std::alloc::{Layout, alloc_zeroed, dealloc};
#[cfg(not(windows))]
use std::ptr;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError, TryLockError};

#[cfg(not(windows))]
use ep9_platform::Reservation;
#[cfg(any(target_os = "linux", test))]
use ep9_platform::va::HUGE_PAGE;

use crate::ALONE;
use crate::blocks::POOL;

/// Most clean mappings held warm at once across the process (e.g. a VM stack and first-isolate
/// tables for active sequential threads, without letting idle threads accumulate unbounded VMAs).
const MAX_CACHED: usize = 8;

/// Global virtual bytes reserved by all live and cached `Backing::Range` mappings.
static RESERVED_BYTES: AtomicUsize = AtomicUsize::new(0);

/// Backing memory of a [`Pages`] allocation.
enum Backing {
    #[cfg(not(windows))]
    Range {
        reservation: Reservation,
        base: NonNull<u8>,
    },
    Host {
        base: NonNull<u8>,
        layout: Layout,
    },
}

// SAFETY: `Backing` exclusively owns its OS reservation or heap allocation, with no thread
// affinity; moving it between threads through the synchronized cache transfers sole ownership.
unsafe impl Send for Backing {}

impl Backing {
    #[inline]
    fn base(&self) -> NonNull<u8> {
        match self {
            #[cfg(not(windows))]
            Backing::Range { base, .. } => *base,
            Backing::Host { base, .. } => *base,
        }
    }

    #[cfg(not(windows))]
    #[inline]
    fn is_range(&self) -> bool {
        matches!(self, Backing::Range { .. })
    }
}

impl Drop for Backing {
    fn drop(&mut self) {
        match self {
            #[cfg(not(windows))]
            Backing::Range { reservation, .. } => {
                RESERVED_BYTES.fetch_sub(reservation.size(), Ordering::Relaxed);
            }
            Backing::Host { base, layout } => {
                // SAFETY: `base` came from `alloc_zeroed` with `layout` and is freed once here.
                unsafe { dealloc(base.as_ptr(), *layout) };
            }
        }
    }
}

/// A zeroed mapping owned by one caller, optionally recycled into the process-wide warm cache.
///
/// Dropping `Pages` without calling one of the `recycle_*` methods always frees the backing
/// memory immediately (fail-closed: dirty memory is never returned to the cache).
pub struct Pages {
    backing: Option<Backing>,
    len: usize,
    small_prefix: usize,
    align: usize,
    /// High-water mark of bytes touched in this mapping (Unix physical RAM estimate; `<= len`).
    resident: usize,
}

// SAFETY: `Pages` exclusively owns its `Backing`.
unsafe impl Send for Pages {}

impl Drop for Pages {
    fn drop(&mut self) {
        drop(self.backing.take());
    }
}

struct Entry {
    backing: Backing,
    len: usize,
    small_prefix: usize,
    align: usize,
    resident: usize,
    /// Bytes charged against `Limits::keep_bytes` and reported in `Stats::free_warm`
    /// (Unix: `resident`; Windows: committed `len`).
    charge: usize,
    stamp: u64,
}

struct Inner {
    /// Fixed-capacity inline storage (newest at `len - 1`) so recycling inside a destructor
    /// never allocates metadata on the host heap (Windows `ExitProcess` TLS teardown safety).
    entries: [Option<Entry>; MAX_CACHED],
    len: usize,
    warm: usize,
    /// Upper bound set by `set_limits` (`0` under `Source::Host` or `keep_bytes == 0`), enforced
    /// inside `CACHE`'s lock so an in-flight `recycle_*` can never slip an entry past `set_limits`.
    max_keep: usize,
    /// Monotonic generation from `POOL.set_limits`: stale out-of-order limit updates are ignored.
    limit_gen: u64,
    clock: u64,
    mark: u64,
}

impl Inner {
    fn remove_at(&mut self, idx: usize) -> Entry {
        debug_assert!(idx < self.len);
        let entry = self.entries[idx].take().expect("occupied cache slot");
        for i in idx + 1..self.len {
            self.entries[i - 1] = self.entries[i].take();
        }
        self.len -= 1;
        entry
    }

    fn push(&mut self, entry: Entry) {
        debug_assert!(self.len < MAX_CACHED);
        self.entries[self.len] = Some(entry);
        self.len += 1;
    }
}

pub(crate) struct PagesCache {
    /// Debug builds keep nothing warm so late uses fault at once (matches `Pool::checks`).
    checks: bool,
    /// Windows commits eagerly, so the full `len` counts toward warm commit charge.
    exact_charge: bool,
    /// On Unix, only `Backing::Range` (page-aligned, `advise_small`-capable) is cached, never a
    /// `Backing::Host` allocated while `Source::Host` was active.
    #[cfg_attr(windows, allow(dead_code))]
    require_range: bool,
    warm_atomic: AtomicUsize,
    /// Number of occupied slots in `inner.entries`, so `trim_unused` skips locking when empty.
    cached_count: AtomicUsize,
    /// Evicted backings currently being unmapped/freed outside `CACHE`'s lock so an OOM retry
    /// waits for in-flight releases before retrying.
    in_flight_drops: AtomicUsize,
    inner: Mutex<Inner>,
}

/// Decrements `in_flight_drops` once evicted backings finish dropping outside the cache lock.
struct DropGuard<'a>(&'a AtomicUsize);

impl Drop for DropGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Release);
    }
}

/// Process-wide cache of clean zeroed mappings.
static CACHE: PagesCache =
    PagesCache::new(cfg!(debug_assertions), cfg!(windows), cfg!(not(windows)));

impl PagesCache {
    pub(crate) const fn new(checks: bool, exact_charge: bool, require_range: bool) -> Self {
        Self {
            checks,
            exact_charge,
            require_range,
            warm_atomic: AtomicUsize::new(0),
            cached_count: AtomicUsize::new(0),
            in_flight_drops: AtomicUsize::new(0),
            inner: Mutex::new(Inner {
                entries: [const { None }; MAX_CACHED],
                len: 0,
                warm: 0,
                max_keep: usize::MAX,
                limit_gen: 0,
                clock: 0,
                mark: 0,
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn try_lock(&self) -> Option<MutexGuard<'_, Inner>> {
        match self.inner.try_lock() {
            Ok(g) => Some(g),
            Err(TryLockError::Poisoned(e)) => Some(e.into_inner()),
            Err(TryLockError::WouldBlock) => None,
        }
    }

    #[inline]
    pub(crate) fn warm_bytes(&self) -> usize {
        self.warm_atomic.load(Ordering::SeqCst)
    }

    fn take(&self, len: usize, small_prefix: usize, align: usize) -> Option<Pages> {
        if self.checks || self.cached_count.load(Ordering::Acquire) == 0 {
            return None;
        }
        let mut inner = self.lock();
        // LIFO: pick the newest matching entry (warmest in CPU caches).
        let idx = (0..inner.len).rev().find(|&i| {
            let e = inner.entries[i].as_ref().expect("occupied");
            e.len == len && e.small_prefix == small_prefix && e.align >= align
        })?;
        let entry = inner.remove_at(idx);
        inner.warm -= entry.charge;
        self.cached_count.store(inner.len, Ordering::Release);
        self.warm_atomic.store(inner.warm, Ordering::SeqCst);
        Some(Pages {
            backing: Some(entry.backing),
            len: entry.len,
            small_prefix: entry.small_prefix,
            align: entry.align,
            resident: entry.resident,
        })
    }

    /// True if `put` could accept `pages` right now (avoids wasting time zeroing when caching is
    /// disabled or `keep_bytes` is 0).
    fn can_put(&self, pages: &Pages, keep: usize, is_host: bool) -> bool {
        if self.checks || is_host || keep == 0 {
            return false;
        }
        #[cfg(not(windows))]
        if self.require_range && !pages.backing.as_ref().is_some_and(Backing::is_range) {
            return false;
        }
        let charge = self.charge_of(pages);
        charge <= keep
    }

    #[inline]
    fn charge_of(&self, pages: &Pages) -> usize {
        if self.exact_charge {
            pages.len
        } else {
            pages.resident
        }
    }

    /// Nonblocking estimate of `CACHE`'s warm bytes after admitting a `charge`-byte entry under
    /// `keep`, mirroring `try_put`'s oldest-first eviction for both `MAX_CACHED` and the byte cap.
    fn try_projected_warm(&self, charge: usize, keep: usize) -> Option<usize> {
        let inner = self.try_lock()?;
        let cap = keep.min(inner.max_keep);
        let mut len = inner.len;
        let mut warm = inner.warm;
        let mut i = 0;
        while len > 0 && (len >= MAX_CACHED || warm.saturating_add(charge) > cap) {
            warm -= inner.entries[i].as_ref().expect("occupied").charge;
            len -= 1;
            i += 1;
        }
        Some(warm.saturating_add(charge))
    }

    /// Inserts a clean `Pages` into the cache under `room` bytes of warm budget, using a
    /// nonblocking lock and inline fixed-capacity storage so teardown never blocks or allocates
    /// metadata. Returns `Some(stamp)` if inserted; drops any evicted entries outside the lock.
    #[inline(never)]
    fn try_put(&self, mut pages: Pages, room: usize, is_host: bool) -> Option<u64> {
        if !self.can_put(&pages, room, is_host) {
            return None;
        }
        let charge = self.charge_of(&pages);
        let backing = pages.backing.take()?;
        let mut evicted: [Option<Entry>; MAX_CACHED] = [const { None }; MAX_CACHED];
        let mut evicted_len = 0;
        let dropped_self;
        let mut inserted_stamp = None;
        let _drop_guard;
        {
            let Some(mut inner) = self.try_lock() else {
                drop(backing);
                return None;
            };
            let cap = room.min(inner.max_keep);
            if is_host || cap == 0 || charge > cap {
                dropped_self = Some(backing);
            } else {
                while inner.len > 0 && (inner.len >= MAX_CACHED || inner.warm + charge > cap) {
                    let old = inner.remove_at(0);
                    inner.warm -= old.charge;
                    if evicted_len < evicted.len() {
                        evicted[evicted_len] = Some(old);
                        evicted_len += 1;
                    }
                }
                if inner.len < MAX_CACHED && inner.warm + charge <= cap {
                    inner.clock += 1;
                    let stamp = inner.clock;
                    inner.warm += charge;
                    inner.push(Entry {
                        backing,
                        len: pages.len,
                        small_prefix: pages.small_prefix,
                        align: pages.align,
                        resident: pages.resident,
                        charge,
                        stamp,
                    });
                    self.cached_count.store(inner.len, Ordering::Release);
                    self.warm_atomic.store(inner.warm, Ordering::SeqCst);
                    inserted_stamp = Some(stamp);
                    dropped_self = None;
                } else {
                    self.cached_count.store(inner.len, Ordering::Release);
                    self.warm_atomic.store(inner.warm, Ordering::SeqCst);
                    dropped_self = Some(backing);
                }
            }
            _drop_guard = (evicted_len > 0 || dropped_self.is_some()).then(|| {
                self.in_flight_drops.fetch_add(1, Ordering::Acquire);
                DropGuard(&self.in_flight_drops)
            });
        }
        // Drop outside the lock so OS unmap/free never runs under the cache mutex.
        drop(dropped_self);
        for slot in &mut evicted[..evicted_len] {
            drop(slot.take());
        }
        drop(_drop_guard);
        inserted_stamp
    }

    /// Removes the entry with `stamp` if it is still cached, dropping its backing outside the lock.
    fn remove_stamp(&self, stamp: u64) {
        let removed;
        let _drop_guard;
        {
            let mut inner = self.lock();
            if let Some(idx) = (0..inner.len)
                .find(|&i| inner.entries[i].as_ref().expect("occupied").stamp == stamp)
            {
                let old = inner.remove_at(idx);
                inner.warm -= old.charge;
                self.cached_count.store(inner.len, Ordering::Release);
                self.warm_atomic.store(inner.warm, Ordering::SeqCst);
                self.in_flight_drops.fetch_add(1, Ordering::Acquire);
                _drop_guard = Some(DropGuard(&self.in_flight_drops));
                removed = Some(old);
            } else {
                _drop_guard = None;
                removed = None;
            }
        }
        drop(removed);
        drop(_drop_guard);
    }

    /// Updates `max_keep` (the static cap from `Limits`: `0` for `Source::Host`, else
    /// `keep_bytes.min(max_bytes)`) and evicts oldest entries until `warm <= trim_to` (evicting
    /// ALL entries when `trim_to == 0`), atomically under the cache lock. Ignores stale updates
    /// whose `limit_gen` is older than a limit update already applied.
    pub(crate) fn set_limit(&self, limit_gen: u64, max_keep: usize, trim_to: usize) -> usize {
        self.trim_inner(trim_to, Some((limit_gen, max_keep)))
    }

    /// Evicts oldest entries until `warm <= keep` (and evicts ALL entries, including 0-charge
    /// untouched reservations, when `keep == 0`). Returns evicted warm bytes.
    pub(crate) fn trim(&self, keep: usize) -> usize {
        self.trim_inner(keep, None)
    }

    #[inline(never)]
    fn trim_inner(&self, keep: usize, new_limit: Option<(u64, usize)>) -> usize {
        let mut evicted: [Option<Entry>; MAX_CACHED] = [const { None }; MAX_CACHED];
        let mut evicted_len = 0;
        let mut freed = 0;
        let _drop_guard;
        {
            let mut inner = self.lock();
            if let Some((limit_gen, max_keep)) = new_limit {
                if limit_gen < inner.limit_gen {
                    return 0;
                }
                inner.limit_gen = limit_gen;
                inner.max_keep = max_keep;
            }
            if keep == 0 {
                while inner.len > 0 {
                    let old = inner.remove_at(0);
                    inner.warm -= old.charge;
                    freed += old.charge;
                    if evicted_len < evicted.len() {
                        evicted[evicted_len] = Some(old);
                        evicted_len += 1;
                    }
                }
            } else {
                while inner.len > 0 && inner.warm > keep {
                    let old = inner.remove_at(0);
                    inner.warm -= old.charge;
                    freed += old.charge;
                    if evicted_len < evicted.len() {
                        evicted[evicted_len] = Some(old);
                        evicted_len += 1;
                    }
                }
            }
            self.cached_count.store(inner.len, Ordering::Release);
            self.warm_atomic.store(inner.warm, Ordering::SeqCst);
            _drop_guard = (evicted_len > 0).then(|| {
                self.in_flight_drops.fetch_add(1, Ordering::Acquire);
                DropGuard(&self.in_flight_drops)
            });
        }
        for slot in &mut evicted[..evicted_len] {
            drop(slot.take());
        }
        drop(_drop_guard);
        freed
    }

    /// Evicts entries not reused since the previous call (same 2-GC rule as `Pool::trim_unused`).
    /// Kept out of line so the inline `evicted` array never inflates a caller's stack frame.
    #[inline(never)]
    pub(crate) fn trim_unused(&self) -> usize {
        if self.cached_count.load(Ordering::Acquire) == 0 {
            return 0;
        }
        self.trim_unused_locked()
    }

    #[inline(never)]
    fn trim_unused_locked(&self) -> usize {
        let mut evicted: [Option<Entry>; MAX_CACHED] = [const { None }; MAX_CACHED];
        let mut evicted_len = 0;
        let mut freed = 0;
        let _drop_guard;
        {
            let mut inner = self.lock();
            let now = inner.clock;
            let mark = std::mem::replace(&mut inner.mark, now);
            let mut i = 0;
            while i < inner.len {
                if inner.entries[i].as_ref().expect("occupied").stamp <= mark {
                    let old = inner.remove_at(i);
                    inner.warm -= old.charge;
                    freed += old.charge;
                    if evicted_len < evicted.len() {
                        evicted[evicted_len] = Some(old);
                        evicted_len += 1;
                    }
                } else {
                    i += 1;
                }
            }
            self.cached_count.store(inner.len, Ordering::Release);
            self.warm_atomic.store(inner.warm, Ordering::SeqCst);
            _drop_guard = (evicted_len > 0).then(|| {
                self.in_flight_drops.fetch_add(1, Ordering::Acquire);
                DropGuard(&self.in_flight_drops)
            });
        }
        for slot in &mut evicted[..evicted_len] {
            drop(slot.take());
        }
        drop(_drop_guard);
        freed
    }

    /// Waits for any in-flight eviction drops initiated before this call to finish releasing their
    /// OS mappings / heap allocations (used only on the OOM retry path in `Pages::new`).
    fn wait_in_flight_drops(&self) {
        while self.in_flight_drops.load(Ordering::Acquire) != 0 {
            std::thread::yield_now();
        }
    }
}

impl Pages {
    /// Allocates at least `bytes` of zeroed memory, aligned to at least `align` (a power of two).
    ///
    /// On Linux, the first `small_prefix` bytes (rounded up to OS page size, capped at `len`)
    /// receive `MADV_NOHUGEPAGE` so `transparent_hugepage=always` does not back a lightly-used
    /// mapping with a 2 MiB huge page.
    pub fn new(bytes: usize, align: usize, small_prefix: usize) -> Option<Pages> {
        if bytes == 0 || !align.is_power_of_two() {
            return None;
        }
        let align = align.max(align_of::<u64>());
        #[cfg(not(windows))]
        {
            let page = ep9_platform::page_size();
            if !ALONE && !POOL.is_host() && align <= page {
                let gran = ep9_platform::allocation_granularity();
                let len = bytes.checked_next_multiple_of(gran)?;
                let prefix = if small_prefix == 0 {
                    0
                } else {
                    small_prefix.min(len).next_multiple_of(page).min(len)
                };
                if let Some(pages) = CACHE.take(len, prefix, align) {
                    return Some(pages);
                }
                let reservation = reserve_and_commit(|| {
                    let r = Reservation::reserve(len).ok()?;
                    r.commit(0, len).ok()?;
                    Some(r)
                })?;
                if prefix > 0 {
                    reservation.advise_small(0, prefix);
                }
                let base = NonNull::new(ptr::with_exposed_provenance_mut(reservation.base()))?;
                RESERVED_BYTES.fetch_add(reservation.size(), Ordering::Relaxed);
                return Some(Pages {
                    backing: Some(Backing::Range { reservation, base }),
                    len,
                    small_prefix: prefix,
                    align: page,
                    resident: 0,
                });
            }
        }
        let _ = small_prefix;
        let len = bytes.checked_next_multiple_of(align)?;
        let layout = Layout::from_size_align(len, align).ok()?;
        #[cfg(windows)]
        if !ALONE
            && !POOL.is_host()
            && let Some(pages) = CACHE.take(len, 0, align)
        {
            return Some(pages);
        }
        let base = reserve_and_commit(|| {
            // SAFETY: `layout.size() != 0` (`bytes > 0` checked above).
            NonNull::new(unsafe { alloc_zeroed(layout) })
        })?;
        Some(Pages {
            backing: Some(Backing::Host { base, layout }),
            len,
            small_prefix: 0,
            align,
            resident: 0,
        })
    }

    /// Start of the zeroed mapping.
    #[inline]
    pub fn as_ptr(&self) -> NonNull<u8> {
        self.backing
            .as_ref()
            .expect("Pages backing is present while live")
            .base()
    }

    /// Usable byte length of the mapping (`>= bytes` requested in [`Pages::new`]).
    #[inline]
    pub fn len(&self) -> usize {
        self.len
    }

    /// Always false: [`Pages::new`] rejects 0.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Returns this mapping to the process-wide warm cache, assuming it is already all zero.
    /// `touched_bytes` is an upper bound on how many bytes from offset 0 may have been faulted
    /// during this use (0 if untouched).
    ///
    /// # Safety
    /// Every byte in `[0, self.len())` must be `0`, and no pointer derived from `self` may be
    /// used after this call.
    pub unsafe fn recycle_clean(mut self, touched_bytes: usize) {
        if ALONE || CACHE.checks || POOL.is_host() {
            return;
        }
        #[cfg(not(windows))]
        if !self.backing.as_ref().is_some_and(Backing::is_range) {
            return;
        }
        let Some((keep, pool_warm)) = POOL.try_keep_and_warm() else {
            return;
        };
        if keep == 0 {
            return;
        }
        let touched = self.resident_bytes(touched_bytes);
        self.resident = self.resident.max(touched);
        let charge = CACHE.charge_of(&self);
        if charge > keep {
            return;
        }
        let Some(projected_pages) = CACHE.try_projected_warm(charge, keep) else {
            return;
        };
        let want_pool = keep.saturating_sub(projected_pages);
        if pool_warm > want_pool {
            POOL.try_trim(want_pool);
        }
        let Some((keep, pool_warm)) = POOL.try_keep_and_warm() else {
            return;
        };
        let room = keep.saturating_sub(pool_warm);
        let Some(stamp) = CACHE.try_put(self, room, POOL.is_host()) else {
            return;
        };
        // Post-insert recheck after `warm_atomic` SeqCst publication: closes the TOCTOU window
        // where another thread grew `POOL` between the snapshot above and `try_put`. Because
        // `try_put` already acquired `CACHE` without blocking, `CACHE` is not abandoned during
        // Windows `ExitProcess`, so trimming or rolling back our entry below cannot deadlock.
        match POOL.try_keep_and_warm() {
            Some((keep_now, pool_warm_now)) => {
                let room_now = keep_now.saturating_sub(pool_warm_now);
                if room_now == 0 || CACHE.warm_bytes() > room_now {
                    CACHE.trim(room_now);
                }
            }
            None => {
                CACHE.remove_stamp(stamp);
            }
        }
    }

    /// Zeroes `[0, dirty_prefix.min(self.len()))` and recycles the mapping if caching is active.
    /// If caching is disabled (debug, Miri, `check`, `Source::Host`, or `keep_bytes == 0`),
    /// skips zeroing and frees the mapping immediately.
    ///
    /// # Safety
    /// Every byte in `[dirty_prefix.min(self.len()), self.len())` must already be `0`, and no
    /// pointer derived from `self` may be used after this call.
    pub unsafe fn clear_and_recycle(self, dirty_prefix: usize) {
        let Some(keep) = self.cacheable_keep() else {
            return;
        };
        let n = dirty_prefix.min(self.len);
        if !CACHE.exact_charge && self.resident.max(self.resident_bytes(n)) > keep {
            return;
        }
        if n > 0 {
            // SAFETY: sole owner (`self` by value), `n <= self.len`.
            unsafe { self.as_ptr().as_ptr().write_bytes(0, n) };
        }
        // SAFETY: `[0, n)` was just zeroed and `[n, len)` was already zero (caller contract).
        unsafe { self.recycle_clean(n) };
    }

    /// Scans OS-page chunks starting at offset 0, zeroing every page that has any non-zero
    /// `u64` word and stopping at the first completely-zero page, then recycles the mapping.
    /// Skips scanning and zeroing if caching is disabled.
    ///
    /// # Safety
    /// Every non-zero byte written to this mapping must lie before the first completely-zero OS
    /// page (`ep9_platform::page_size().max(4096)` bytes), and no pointer derived from `self`
    /// may be used after this call.
    pub unsafe fn zero_nonzero_prefix_and_recycle(self) {
        let Some(keep) = self.cacheable_keep() else {
            return;
        };
        if !CACHE.exact_charge && self.resident > keep {
            return;
        }
        let step = ep9_platform::page_size().max(4096);
        let limit = if CACHE.exact_charge {
            usize::MAX
        } else if self.resident_bytes(self.small_prefix.saturating_add(1)) > keep {
            keep.min(self.small_prefix)
        } else {
            keep
        };
        // SAFETY: sole owner (`self` by value); `base` is aligned to >= 8 bytes.
        let Some(touched) =
            (unsafe { zero_nonzero_prefix_bounded(self.as_ptr().as_ptr(), self.len, step, limit) })
        else {
            // Dirty bytes exceed `keep_bytes`, so this mapping cannot be cached; drop immediately.
            return;
        };
        // SAFETY: every non-zero page before the first all-zero page was zeroed, and nothing
        // beyond that page is non-zero (caller contract).
        unsafe { self.recycle_clean(touched) };
    }

    /// Estimates physical resident bytes for a touched prefix, rounding up to OS base page size
    /// and (on Linux with THP enabled) to the enclosing `HUGE_PAGE` virtual-address boundary once
    /// writes pass `small_prefix` in a mapping large enough to back a huge page.
    fn resident_bytes(&self, touched_bytes: usize) -> usize {
        #[cfg(target_os = "linux")]
        let huge_pages = ep9_platform::has_huge_pages();
        #[cfg(not(target_os = "linux"))]
        let huge_pages = false;
        resident_bytes_for(
            self.as_ptr().addr().get(),
            touched_bytes,
            self.len,
            self.small_prefix,
            ep9_platform::page_size(),
            huge_pages,
        )
    }

    /// Returns `Some(keep)` if caching could accept this mapping (avoiding wasted zeroing).
    fn cacheable_keep(&self) -> Option<usize> {
        if ALONE || CACHE.checks || POOL.is_host() {
            return None;
        }
        #[cfg(not(windows))]
        if !self.backing.as_ref().is_some_and(Backing::is_range) {
            return None;
        }
        let (keep, _) = POOL.try_keep_and_warm()?;
        if keep == 0 || (CACHE.exact_charge && self.len > keep) {
            return None;
        }
        Some(keep)
    }
}

/// Runs `alloc`, and on failure evicts all cached mappings (including zero-charge untouched
/// reservations) and retries once so retained mappings never turn a recoverable allocation into
/// an OOM abort.
fn reserve_and_commit<T>(alloc: impl FnMut() -> Option<T>) -> Option<T> {
    reserve_and_commit_in(&CACHE, alloc)
}

fn reserve_and_commit_in<T>(cache: &PagesCache, mut alloc: impl FnMut() -> Option<T>) -> Option<T> {
    if let Some(v) = alloc() {
        return Some(v);
    }
    cache.trim(0);
    cache.wait_in_flight_drops();
    alloc()
}

/// Computes the physical resident-byte charge for `touched_bytes` in a mapping at virtual address
/// `base` of `len` bytes whose first `small_prefix` bytes have `MADV_NOHUGEPAGE`.
pub(crate) fn resident_bytes_for(
    base: usize,
    touched_bytes: usize,
    len: usize,
    small_prefix: usize,
    page: usize,
    huge_pages: bool,
) -> usize {
    if touched_bytes == 0 {
        return 0;
    }
    let clamped = touched_bytes.min(len);
    let base_rounded = clamped.next_multiple_of(page).min(len);
    #[cfg(any(target_os = "linux", test))]
    if huge_pages && base_rounded > small_prefix && len >= HUGE_PAGE {
        let end_addr = base.wrapping_add(base_rounded);
        let rem = end_addr % HUGE_PAGE;
        let extra = if rem == 0 { 0 } else { HUGE_PAGE - rem };
        return base_rounded.saturating_add(extra).min(len);
    }
    let _ = (base, small_prefix, huge_pages);
    base_rounded
}

/// Scans `step`-byte chunks from `base`, zeroing each chunk that holds a non-zero `u64` (or
/// trailing byte) and stopping at the first all-zero chunk. Returns `Some(zeroed_bytes)`, or
/// `None` (stopping early without finishing) if non-zero data would push `zeroed_bytes` past
/// `max_bytes`.
///
/// # Safety
/// `[base, base + len)` is uniquely owned, readable and writable, and `base` is 8-byte aligned.
/// `step` is a non-zero multiple of 8.
pub(crate) unsafe fn zero_nonzero_prefix_bounded(
    base: *mut u8,
    len: usize,
    step: usize,
    max_bytes: usize,
) -> Option<usize> {
    debug_assert!(step != 0 && step.is_multiple_of(8));
    let mut offset = 0;
    while offset < len {
        let chunk_len = step.min(len - offset);
        let word_count = chunk_len / 8;
        let tail_len = chunk_len % 8;
        // SAFETY: `offset` is a multiple of `step` (multiple of 8), `base` is 8-byte aligned,
        // and `offset + word_count * 8 <= len`.
        let words =
            unsafe { core::slice::from_raw_parts_mut(base.add(offset).cast::<u64>(), word_count) };
        // SAFETY: `offset + word_count * 8 + tail_len == offset + chunk_len <= len`, disjoint
        // from `words`.
        let tail =
            unsafe { core::slice::from_raw_parts_mut(base.add(offset + word_count * 8), tail_len) };
        if words.iter().any(|&w| w != 0) || tail.iter().any(|&b| b != 0) {
            let next = offset + chunk_len;
            if next > max_bytes {
                return None;
            }
            words.fill(0);
            tail.fill(0);
            offset = next;
        } else {
            break;
        }
    }
    Some(offset)
}

pub(crate) fn warm_bytes() -> usize {
    CACHE.warm_bytes()
}

pub(crate) fn reserved_bytes() -> usize {
    RESERVED_BYTES.load(Ordering::Relaxed)
}

pub(crate) fn set_limit(limit_gen: u64, max_keep: usize, trim_to: usize) -> usize {
    CACHE.set_limit(limit_gen, max_keep, trim_to)
}

pub(crate) fn trim(keep: usize) -> usize {
    CACHE.trim(keep)
}

pub(crate) fn trim_unused() -> usize {
    CACHE.trim_unused()
}

#[cfg(test)]
mod tests;

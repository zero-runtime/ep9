//! Unit tests of [`PagesCache`] and [`zero_nonzero_prefix_bounded`], runnable in debug, release
//! and Miri without touching the process-wide pool or OS reservations.

use std::alloc::{Layout, alloc_zeroed};
use std::ptr::NonNull;
use std::sync::{Arc, Barrier};

use super::*;

fn host_pages(len: usize, align: usize, small_prefix: usize) -> Pages {
    let align = align.max(align_of::<u64>());
    let layout = Layout::from_size_align(len, align).unwrap();
    // SAFETY: `len > 0`.
    let base = NonNull::new(unsafe { alloc_zeroed(layout) }).unwrap();
    Pages {
        backing: Some(Backing::Host { base, layout }),
        len,
        small_prefix,
        align,
        resident: 0,
    }
}

#[test]
fn reuse_zeroes_dirty_prefix_and_preserves_resident() {
    let cache = PagesCache::new(false, false, false);
    let p = host_pages(16 << 10, 8, 4 << 10);
    let addr = p.as_ptr().addr().get();
    // Write 1.5 pages (6 KiB).
    // SAFETY: within 16 KiB owned allocation.
    unsafe {
        let words =
            core::slice::from_raw_parts_mut(p.as_ptr().as_ptr().cast::<u64>(), (6 << 10) / 8);
        words.fill(0xCAFE_BABE_DEAD_BEEF);
        let touched = zero_nonzero_prefix_bounded(p.as_ptr().as_ptr(), p.len(), 4 << 10, 64 << 10)
            .expect("within keep");
        assert_eq!(touched, 8 << 10);
        let mut p = p;
        p.resident = touched;
        cache.try_put(p, 64 << 10, false);
    }
    assert_eq!(cache.warm_bytes(), 8 << 10);

    // Mismatched `small_prefix` must miss.
    assert!(cache.take(16 << 10, 0, 8).is_none());
    // Exact match hits and returns the same zeroed block.
    let p2 = cache.take(16 << 10, 4 << 10, 8).expect("cache hit");
    assert_eq!(cache.warm_bytes(), 0);
    assert_eq!(p2.as_ptr().addr().get(), addr);
    assert_eq!(p2.resident, 8 << 10);
    // SAFETY: readable 16 KiB owned allocation.
    let bytes = unsafe { core::slice::from_raw_parts(p2.as_ptr().as_ptr(), p2.len()) };
    assert!(bytes.iter().all(|&b| b == 0), "stale bytes leaked");

    // Returning untouched keeps the high-water mark (`resident` stays 8 KiB).
    cache.try_put(p2, 64 << 10, false);
    assert_eq!(cache.warm_bytes(), 8 << 10);
    assert_eq!(cache.trim(0), 8 << 10);
    assert_eq!(cache.warm_bytes(), 0);
    assert!(cache.take(16 << 10, 4 << 10, 8).is_none());
}

#[test]
fn untouched_unix_is_zero_charge_and_exact_windows_charges_full_len() {
    let unix = PagesCache::new(false, false, false);
    let p = host_pages(32 << 10, 8, 0);
    let addr = p.as_ptr().addr().get();
    unix.try_put(p, 64 << 10, false);
    assert_eq!(unix.warm_bytes(), 0);
    // `trim(0)` still evicts untouched 0-charge entries.
    assert_eq!(unix.trim(0), 0);
    assert!(unix.take(32 << 10, 0, 8).is_none());

    // Re-insert untouched and confirm reuse.
    let p = host_pages(32 << 10, 8, 0);
    let addr2 = p.as_ptr().addr().get();
    let _ = addr;
    unix.try_put(p, 64 << 10, false);
    let hit = unix.take(32 << 10, 0, 8).expect("untouched hit");
    assert_eq!(hit.as_ptr().addr().get(), addr2);
    drop(hit);

    // Exact charge (Windows commit model): full `len` counts immediately even when `resident == 0`.
    let win = PagesCache::new(false, true, false);
    let pw = host_pages(32 << 10, 8, 0);
    win.try_put(pw, 16 << 10, false); // 32 KiB > 16 KiB keep -> rejected!
    assert_eq!(win.warm_bytes(), 0);
    assert!(win.take(32 << 10, 0, 8).is_none());

    let pw = host_pages(32 << 10, 8, 0);
    win.try_put(pw, 64 << 10, false);
    assert_eq!(win.warm_bytes(), 32 << 10);
    assert_eq!(win.trim(0), 32 << 10);
    assert_eq!(win.warm_bytes(), 0);
}

#[test]
fn lru_eviction_max_cached_keep_and_trim_unused() {
    let cache = PagesCache::new(false, true, false);
    // Insert MAX_CACHED + 2 entries -> oldest 2 evicted, newest MAX_CACHED kept.
    for i in 0..MAX_CACHED + 2 {
        let p = host_pages(4096 + i * 8, 8, 0);
        cache.try_put(p, 1 << 20, false);
    }
    assert!(cache.take(4096, 0, 8).is_none(), "oldest evicted");
    assert!(
        cache.take(4096 + 8, 0, 8).is_none(),
        "second oldest evicted"
    );
    assert!(
        cache.take(4096 + (MAX_CACHED + 1) * 8, 0, 8).is_some(),
        "newest present"
    );
    cache.trim(0);

    // `trim_unused` keeps entries across 1 call and evicts on the 2nd consecutive idle call.
    let mut a = host_pages(8192, 8, 0);
    a.resident = 8192;
    cache.try_put(a, 1 << 20, false);
    assert_eq!(cache.trim_unused(), 0);
    assert_eq!(cache.warm_bytes(), 8192);
    // Refresh via take + put: survives one more `trim_unused`.
    let a = cache.take(8192, 0, 8).expect("still warm");
    cache.try_put(a, 1 << 20, false);
    assert_eq!(cache.trim_unused(), 0);
    assert_eq!(cache.warm_bytes(), 8192);
    // Now idle for 2 calls -> evicted!
    assert_eq!(cache.trim_unused(), 8192);
    assert_eq!(cache.warm_bytes(), 0);
}

#[test]
fn bounded_zero_stops_early_when_above_keep() {
    let p = host_pages(16 << 10, 8, 0);
    // SAFETY: within 16 KiB owned allocation.
    unsafe {
        let words =
            core::slice::from_raw_parts_mut(p.as_ptr().as_ptr().cast::<u64>(), (12 << 10) / 8);
        words.fill(42);
        // Limit 8 KiB < 12 KiB dirty -> returns None (caller drops instead of caching).
        assert_eq!(
            zero_nonzero_prefix_bounded(p.as_ptr().as_ptr(), p.len(), 4 << 10, 8 << 10),
            None
        );
    }
}

#[test]
fn checks_host_keep_zero_and_busy_lock_never_cache_or_block() {
    // Debug (`checks = true`) never caches.
    let dbg = PagesCache::new(true, false, false);
    dbg.try_put(host_pages(4096, 8, 0), 1 << 20, false);
    assert!(dbg.take(4096, 0, 8).is_none());

    let cache = PagesCache::new(false, false, false);
    // `is_host = true` never caches.
    cache.try_put(host_pages(4096, 8, 0), 1 << 20, true);
    assert!(cache.take(4096, 0, 8).is_none());
    // `keep = 0` never caches.
    cache.try_put(host_pages(4096, 8, 0), 0, false);
    assert!(cache.take(4096, 0, 8).is_none());
    // Busy lock (`try_put` must not block; drops cleanly).
    let guard = cache.lock();
    cache.try_put(host_pages(4096, 8, 0), 1 << 20, false);
    drop(guard);
    assert!(cache.take(4096, 0, 8).is_none());

    // `set_limit` ignores stale generations (concurrent Host/Own reordering cannot disable cache).
    let mut p = host_pages(4096, 8, 0);
    p.resident = 4096;
    let stamp = cache.try_put(p, 1 << 20, false).expect("inserted");
    // `remove_stamp` rolls back a single entry cleanly.
    cache.remove_stamp(stamp);
    assert_eq!(cache.warm_bytes(), 0);
    assert!(cache.take(4096, 0, 8).is_none());

    let mut p = host_pages(4096, 8, 0);
    p.resident = 4096;
    cache.try_put(p, 1 << 20, false);
    assert_eq!(cache.set_limit(1, 0, 0), 4096);
    assert_eq!(cache.warm_bytes(), 0);
    cache.try_put(host_pages(4096, 8, 0), 1 << 20, false);
    assert!(cache.take(4096, 0, 8).is_none());

    // Newer generation `2` enables caching up to 8192; stale generation `1` (Host/0) is ignored.
    assert_eq!(cache.set_limit(2, 8192, 0), 0);
    assert_eq!(cache.set_limit(1, 0, 0), 0);
    let mut p = host_pages(8192, 8, 0);
    p.resident = 8192;
    assert!(cache.try_put(p, 1 << 20, false).is_some());
    assert_eq!(cache.warm_bytes(), 8192);
    // Larger than `max_keep` is rejected even if `room` is huge.
    let mut big = host_pages(16384, 8, 0);
    big.resident = 16384;
    assert!(cache.try_put(big, 1 << 20, false).is_none());
    assert!(cache.take(16384, 0, 8).is_none());
    assert_eq!(cache.trim(0), 8192);
}

#[test]
fn recycle_under_busy_pool_lock_never_blocks() {
    let p = Pages::new(4096, 8, 0).expect("pages");
    POOL.with_lock_for_test(|| {
        // SAFETY: `p` is untouched all-zero; must drop cleanly without blocking on `POOL`.
        unsafe { p.recycle_clean(0) };
    });
}

#[test]
fn alloc_failure_evicts_cached_pages_and_waits_for_in_flight_drops() {
    let cache = Arc::new(PagesCache::new(false, false, false));
    // Zero-charge untouched mapping still holds virtual address space.
    cache.try_put(host_pages(32 << 10, 8, 0), 1 << 20, false);
    assert_eq!(cache.warm_bytes(), 0);
    let mut attempts = 0usize;
    let res = reserve_and_commit_in(&cache, || {
        attempts += 1;
        if attempts == 1 { None } else { Some(attempts) }
    });
    assert_eq!(res, Some(2));
    assert!(
        cache.take(32 << 10, 0, 8).is_none(),
        "zero-charge cached reservation must be evicted before retry"
    );

    // Concurrent in-flight eviction: retry must wait until `in_flight_drops` reaches 0.
    let released = Arc::new(std::sync::atomic::AtomicBool::new(false));
    cache.in_flight_drops.fetch_add(1, Ordering::Acquire);
    let cache_c = Arc::clone(&cache);
    let released_c = Arc::clone(&released);
    let waiter = std::thread::spawn(move || {
        let mut tries = 0usize;
        reserve_and_commit_in(&cache_c, || {
            tries += 1;
            if tries == 1 {
                None
            } else {
                assert!(
                    released_c.load(Ordering::Acquire),
                    "retry ran before in-flight eviction finished releasing its backing"
                );
                Some(tries)
            }
        })
    });
    std::thread::yield_now();
    released.store(true, Ordering::Release);
    cache.in_flight_drops.fetch_sub(1, Ordering::Release);
    assert_eq!(waiter.join().unwrap(), Some(2));
}

#[test]
fn resident_bytes_accounts_for_huge_pages_past_small_prefix() {
    let page = 4096;
    let stack_len = (8 << 20) + page;
    let prefix = 256 << 10;
    let aligned_base = 0x1000_0000usize; // 2 MiB aligned
    // Untouched stays 0.
    assert_eq!(
        resident_bytes_for(aligned_base, 0, stack_len, prefix, page, true),
        0
    );
    // Within `small_prefix` (MADV_NOHUGEPAGE): base page granularity.
    assert_eq!(
        resident_bytes_for(aligned_base, 1, stack_len, prefix, page, true),
        page
    );
    assert_eq!(
        resident_bytes_for(aligned_base, prefix, stack_len, prefix, page, true),
        prefix
    );
    // Past `small_prefix` on Linux THP: rounds up to 2 MiB huge page (capped at `len`).
    assert_eq!(
        resident_bytes_for(aligned_base, prefix + 1, stack_len, prefix, page, true),
        HUGE_PAGE
    );
    assert_eq!(
        resident_bytes_for(aligned_base, (2 << 20) + 1, stack_len, prefix, page, true),
        4 << 20
    );
    assert_eq!(
        resident_bytes_for(aligned_base, (8 << 20) + 1, stack_len, prefix, page, true),
        stack_len
    );
    // Base 1 MiB past a 2 MiB boundary: writing 1 MiB + 1 B crosses into the next 2 MiB THP,
    // retaining up to 3 MiB from `base` (not 2 MiB).
    let off_base = aligned_base + (1 << 20);
    assert_eq!(
        resident_bytes_for(off_base, (1 << 20) + 1, stack_len, prefix, page, true),
        3 << 20
    );
    // Without huge pages or when `len < HUGE_PAGE` (e.g. 196 KiB stub cache): base pages only.
    assert_eq!(
        resident_bytes_for(aligned_base, prefix + 1, stack_len, prefix, page, false),
        prefix + page
    );
    assert_eq!(
        resident_bytes_for(aligned_base, 128, 196 << 10, 0, page, true),
        page
    );
}

#[test]
fn concurrent_reuse_has_no_stale_data_or_races() {
    let cache = Arc::new(PagesCache::new(false, false, false));
    let threads = if cfg!(miri) { 3 } else { 8 };
    let iters = if cfg!(miri) { 6 } else { 200 };
    let barrier = Arc::new(Barrier::new(threads));

    std::thread::scope(|s| {
        for tid in 0..threads {
            let cache = Arc::clone(&cache);
            let barrier = Arc::clone(&barrier);
            s.spawn(move || {
                barrier.wait();
                for i in 0..iters {
                    let mut p = cache
                        .take(8192, 0, 8)
                        .unwrap_or_else(|| host_pages(8192, 8, 0));
                    // SAFETY: sole owner of `p`.
                    unsafe {
                        let words = core::slice::from_raw_parts_mut(
                            p.as_ptr().as_ptr().cast::<u64>(),
                            p.len() / 8,
                        );
                        assert!(
                            words.iter().all(|&w| w == 0),
                            "tid={tid} iter={i}: stale word"
                        );
                        let n = if (tid + i) % 3 == 0 {
                            0
                        } else if (tid + i) % 3 == 1 {
                            200
                        } else {
                            words.len()
                        };
                        let tag = ((tid as u64 + 1) << 32) | (i as u64 + 1);
                        words[..n].fill(tag);
                        let touched = zero_nonzero_prefix_bounded(
                            p.as_ptr().as_ptr(),
                            p.len(),
                            4096,
                            1 << 20,
                        )
                        .expect("within keep");
                        p.resident = p.resident.max(touched);
                    }
                    cache.try_put(p, 1 << 20, false);
                    if i % 17 == 0 {
                        cache.trim_unused();
                    }
                }
            });
        }
    });
    cache.trim(0);
    assert_eq!(cache.warm_bytes(), 0);
}

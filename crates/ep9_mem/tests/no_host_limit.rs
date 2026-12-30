//! [`Arena::no_host_limit`] never fails on [`Limits::max_bytes`], even when the cap is lowered
//! mid-job, and its idle first chunk never consumes the host budget. (A test of its own process:
//! the maximum holds for all threads.)

use std::alloc::{Allocator, Layout};

use ep9_mem::{AVec, Arena, Blocks, HugeParseBlocks, Limits, ParseBlocks, set_limits, stats, trim};

const KIB: usize = 1 << 10;
const MIB: usize = 1 << 20;

#[test]
fn an_arena_without_host_limit_handles_caps_mid_job_and_when_idle() {
    const SIZE: usize = if cfg!(miri) { MIB / 4 } else { 8 * MIB };

    // 1. Warm the arena while unlimited: chunks 2+ and large blocks come from the pool; the kept
    //    first 64 KiB chunk comes from the global allocator (Outside::NoLimit).
    let mut arena = Arena::no_host_limit();
    {
        let mut small = Vec::<u8, _>::new_in(&arena);
        small.extend_from_slice(&[7; 1024]);
        let mut big = Vec::<u8, _>::new_in(&arena);
        big.resize(256 * KIB, 3);
    }
    arena.reset();
    trim(0);

    // 2. While the warmed arena sits idle, lower max_bytes to 64 KiB: a 64 KiB Blocks request
    //    must still succeed because the kept first chunk does not count against max_bytes.
    set_limits(Limits {
        keep_bytes: 0,
        max_bytes: 64 * KIB,
        ..Limits::new()
    });
    let mut budgeted = Vec::<u8, _>::new_in(Blocks);
    assert!(budgeted.try_reserve_exact(64 * KIB).is_ok());
    assert!(
        Vec::<u8, _>::new_in(Blocks)
            .try_reserve_exact(64 * KIB)
            .is_err()
    );
    drop(budgeted);

    // 3. Lowering max_bytes to 0 mid-job (while live pooled chunks and pooled large blocks exist)
    //    must not fail allocation, in-class grow (Resize::Full), cross-class grow (Resize::Move),
    //    sub-unit-to-pool grow, or shrink.
    set_limits(Limits::new());
    {
        // Fill multiple chunks so chunks 2+ are pooled.
        let mut chunk_filler = Vec::<u8, _>::new_in(&arena);
        for _ in 0..40 {
            let mut b = Vec::<u8, _>::with_capacity_in(3 * KIB, &arena);
            b.resize(3 * KIB, 9);
            std::mem::forget(b);
        }
        chunk_filler.resize(16 * KIB, 1);
        // 192 KiB sits in a 256 KiB pool block (growing to 250 KiB hits Resize::Full under cap 0).
        let mut in_class = Vec::<u8, _>::with_capacity_in(192 * KIB, &arena);
        in_class.resize(192 * KIB, 2);
        // 128 KiB sits in a 128 KiB pool block (growing to 300 KiB hits Resize::Move).
        let mut cross_class = Vec::<u8, _>::with_capacity_in(128 * KIB, &arena);
        cross_class.resize(128 * KIB, 3);
        // 256 KiB pool block shrunk below 64 KiB.
        let mut shrinking = Vec::<u8, _>::with_capacity_in(256 * KIB, &arena);
        shrinking.resize(256 * KIB, 4);

        // Now install a zero-byte host cap mid-job!
        set_limits(Limits {
            keep_bytes: 0,
            max_bytes: 0,
            ..Limits::new()
        });

        chunk_filler.resize(96 * KIB, 1);
        in_class.resize(250 * KIB, 2);
        cross_class.resize(300 * KIB, 3);
        shrinking.truncate(1024);
        shrinking.shrink_to_fit();

        // Allocate additional chunks and large blocks under the zero cap.
        let mut long = Vec::<u8, _>::new_in(&arena);
        let mut other = Vec::<u8, _>::new_in(&arena);
        while long.len() < SIZE {
            long.extend_from_slice(&[5; 1000]);
            other.extend_from_slice(&[6; 300]);
        }
        other.truncate(SIZE / 8);
        other.shrink_to_fit();

        assert!(chunk_filler.iter().all(|&b| b == 1));
        assert!(in_class.iter().all(|&b| b == 2));
        assert!(cross_class.iter().all(|&b| b == 3));
        assert!(shrinking.iter().all(|&b| b == 4));
        assert!(long.iter().all(|&b| b == 5));
        assert!(other.iter().all(|&b| b == 6));
    }
    arena.reset();

    // 4. Under max_bytes: 1, repeated jobs still work and leave no extra blocks behind.
    set_limits(Limits {
        keep_bytes: 0,
        max_bytes: 1,
        ..Limits::new()
    });
    let after_reset = stats();
    for _ in 0..2 {
        let mut v = Vec::<u8, _>::new_in(&arena);
        v.resize(SIZE, 8);
        assert!(v.iter().all(|&b| b == 8));
        drop(v);
        arena.reset();
        assert_eq!(stats(), after_reset);
    }

    drop(arena);

    // 5. `Arena::new()` under a tight cap: when the preferred chunk size (2 MiB / 4 = 512 KiB)
    //    exceeds the remaining 64 KiB budget, `take_slow` retries with the minimum 64 KiB chunk.
    set_limits(Limits {
        keep_bytes: 0,
        max_bytes: 2 * MIB + 64 * KIB,
        ..Limits::new()
    });
    let mut capped = Arena::new();
    let mut big: AVec<u8> = Vec::with_capacity_in(2 * MIB - 64, &capped);
    big.push(5);
    assert!((&capped).allocate(Layout::new::<u8>()).is_ok());
    assert_eq!(big[0], 5);
    drop(big);
    capped.reset();
    drop(capped);
    assert_eq!(stats().in_use, 0);

    // 6. `Arena::new()` shrinking a large pooled block below the large threshold when no chunk
    //    fits still shrinks/moves the large block off the pool so later small allocations fit.
    set_limits(Limits {
        keep_bytes: 0,
        max_bytes: 128 * KIB,
        ..Limits::new()
    });
    let mut capped = Arena::new();
    let mut v: AVec<u8> = Vec::with_capacity_in(100 * KIB, &capped);
    v.push(42);
    if !cfg!(any(miri, feature = "check")) {
        assert!((&capped).allocate(Layout::new::<u8>()).is_err());
    }
    v.shrink_to_fit();
    assert_eq!((&v[..], v.capacity()), (&[42][..], 1));
    drop(v);
    assert!((&capped).allocate(Layout::new::<u8>()).is_ok());
    capped.reset();
    drop(capped);

    // 7. `ParseBlocks` (64 KiB+) and `HugeParseBlocks` (256 KiB+) never fail on `Limits::max_bytes`,
    //    never consume the host cap for budgeted `Blocks` callers, and handle mid-job cap drops,
    //    grows, shrinks and over-aligned layouts.
    set_limits(Limits::new());
    {
        let mut p = Vec::<u8, _>::with_capacity_in(128 * KIB, ParseBlocks);
        let mut hp = Vec::<u8, _>::with_capacity_in(384 * KIB, HugeParseBlocks);
        p.resize(128 * KIB, 11);
        hp.resize(384 * KIB, 22);
        if !cfg!(any(miri, feature = "check")) {
            assert!(stats().in_use >= 512 * KIB);
        }

        // Lower max_bytes to 64 KiB mid-job: budgeted `Blocks` still gets its full 64 KiB.
        set_limits(Limits {
            keep_bytes: 0,
            max_bytes: 64 * KIB,
            ..Limits::new()
        });
        let mut budgeted = Vec::<u8, _>::new_in(Blocks);
        assert!(budgeted.try_reserve_exact(64 * KIB).is_ok());
        drop(budgeted);

        // Zero cap mid-job: grow in-class (stays in place inside the existing exempt pool block),
        // grow cross-class, shrink below pool threshold, and fresh allocations on both `ParseBlocks`
        // and `HugeParseBlocks` all succeed.
        set_limits(Limits {
            keep_bytes: 0,
            max_bytes: 0,
            ..Limits::new()
        });
        let hp_ptr = hp.as_ptr();
        hp.reserve_exact(500 * KIB - hp.len());
        hp.resize(500 * KIB, 22);
        if !cfg!(any(miri, feature = "check")) {
            assert_eq!(hp.as_ptr(), hp_ptr);
        }
        p.resize(300 * KIB, 11);
        let mut fresh = Vec::<u8, _>::new_in(HugeParseBlocks);
        fresh.resize(SIZE, 33);
        let z = HugeParseBlocks
            .allocate_zeroed(Layout::from_size_align(256 * KIB, 128).unwrap())
            .expect("zeroed over-aligned");
        // SAFETY: `z` was just allocated with 256 KiB of zeroed bytes.
        assert!(unsafe { z.as_ref() }.iter().all(|&b| b == 0));
        // SAFETY: `z` came from `HugeParseBlocks` with the same layout.
        unsafe {
            HugeParseBlocks.deallocate(z.cast(), Layout::from_size_align(256 * KIB, 128).unwrap())
        };

        p.truncate(512);
        p.shrink_to_fit();
        hp.truncate(128 * KIB);
        hp.shrink_to_fit();
        assert!(p.iter().all(|&b| b == 11));
        assert!(hp.iter().all(|&b| b == 22));
        assert!(fresh.iter().all(|&b| b == 33));
    }

    // 8. Alignment changes on grow/shrink (including crossing `HUGE_PAGE` alignment) and
    //    `Source::Host` transitions never underflow accounting or return under-aligned blocks.
    set_limits(Limits::new());
    {
        let old = Layout::from_size_align(256 * KIB, 8).unwrap();
        let bigger = Layout::from_size_align(512 * KIB, 512 * KIB).unwrap();
        let over = Layout::from_size_align(4 * 1024 * KIB, 4 * 1024 * KIB).unwrap();
        let shrunk = Layout::from_size_align(256 * KIB, 512 * KIB).unwrap();

        let a = HugeParseBlocks.allocate(old).expect("alloc 256 KiB");
        // SAFETY: `a` holds 256 KiB initialized below.
        unsafe { a.cast::<u8>().write_bytes(0x5A, old.size()) };
        // SAFETY: `a` came from `HugeParseBlocks` with layout `old`.
        let b = unsafe { HugeParseBlocks.grow(a.cast(), old, bigger) }.expect("grow align 512 KiB");
        assert_eq!(b.cast::<u8>().as_ptr().addr() % bigger.align(), 0);
        // SAFETY: first `old.size()` bytes preserved by grow.
        let bytes = unsafe { &b.as_ref()[..old.size()] };
        assert!(bytes.iter().all(|&x| x == 0x5A));
        // SAFETY: `b` came from `HugeParseBlocks` with layout `bigger`.
        let c = unsafe { HugeParseBlocks.grow(b.cast(), bigger, over) }.expect("grow align 4 MiB");
        assert_eq!(c.cast::<u8>().as_ptr().addr() % over.align(), 0);
        // SAFETY: `c` came from `HugeParseBlocks` with layout `over`.
        let d = unsafe { HugeParseBlocks.shrink(c.cast(), over, shrunk) }
            .expect("shrink back to 512 KiB");
        assert_eq!(d.cast::<u8>().as_ptr().addr() % shrunk.align(), 0);
        // SAFETY: `d` came from `HugeParseBlocks` with layout `shrunk`.
        unsafe { HugeParseBlocks.deallocate(d.cast(), shrunk) };
    }
    set_limits(Limits {
        source: ep9_mem::Source::Host,
        ..Limits::new()
    });
    {
        let mut h = Vec::<u8, _>::with_capacity_in(512 * KIB, HugeParseBlocks);
        h.resize(512 * KIB, 7);
        h.resize(1024 * KIB, 8);
        assert_eq!(h[0], 7);
        assert_eq!(h[512 * KIB], 8);
    }

    set_limits(Limits::new());
    trim(0);
    assert_eq!(stats().in_use, 0);
}

//! The pool of the process: its numbers, its limits, and what the system sees. One test, because all of that is
//! for the whole process.
#![cfg(not(any(miri, feature = "check")))]

use std::alloc::{Allocator, GlobalAlloc, Layout};

use ep9_mem::{
    AVec, Arena, BLOCKS, Blocks, HUGE_BLOCKS, HugeBlocks, Kept, Limits, Room, Source, Stats,
    limits, set_limits, stats, trim, trim_bytes, trim_unused,
};

const MIB: usize = 1 << 20;
/// A freed block is warm only in a build with no checks.
const WARM: bool = !cfg!(debug_assertions);

fn table(a: impl Allocator, mib: usize) -> Vec<u8, impl Allocator> {
    let mut v = Vec::with_capacity_in(mib * MIB, a);
    v.resize(mib * MIB, 1);
    v
}

/// Memory that the system counts for this process, where a test can read it.
fn held() -> Option<usize> {
    #[cfg(target_vendor = "apple")]
    {
        let mut info = std::mem::MaybeUninit::<libc::rusage_info_v4>::zeroed();
        // SAFETY: the call fills the struct of this version.
        let rc = unsafe {
            let info = info.as_mut_ptr().cast();
            libc::proc_pid_rusage(libc::getpid(), libc::RUSAGE_INFO_V4, info)
        };
        assert_eq!(rc, 0);
        // SAFETY: all fields are numbers, and the call filled them.
        Some(unsafe { info.assume_init() }.ri_phys_footprint as usize)
    }
    #[cfg(not(target_vendor = "apple"))]
    ep9_platform::own_resident_bytes()
}

#[test]
fn the_process() {
    numbers();
    ways_back();
    the_maximum();
    a_host_with_its_own_allocator();
    errors_as_with_malloc();
    #[cfg(target_os = "linux")]
    flags_of_linux();
    kept_and_max_bytes();
    kept_with_source_host();
}

fn numbers() {
    assert_eq!(stats(), Stats::default(), "nothing before the first use");
    assert_eq!(limits(), Limits::default());
    let small = Vec::<u8, _>::with_capacity_in(1000, Blocks);
    assert_eq!(stats(), Stats::default(), "malloc has the small ones");
    let a = table(Blocks, 1);
    let b = table(HugeBlocks, 3);
    let now = stats();
    assert_eq!(now.in_use, 4 * MIB);
    assert_eq!(now.reserved, 2 << 30);
    let huge = if ep9_platform::has_huge_pages() {
        4 * MIB
    } else {
        0
    };
    assert_eq!(now.huge, huge);
    let mut arena = Arena::new();
    (&arena).allocate(Layout::new::<u64>()).unwrap();
    arena.reset();
    assert_eq!(stats().in_use, 4 * MIB + (64 << 10));
    let room = Room::new(64 * MIB).unwrap();
    assert_eq!(stats().rooms, 0);
    let text = Vec::<u8, _>::with_capacity_in(MIB + 1, room);
    let expected = if ep9_platform::has_huge_pages() {
        (512 << 10) + 2 * MIB
    } else {
        2 * MIB
    };
    assert_eq!(stats().rooms, expected);
    drop((small, a, b, arena, text));
    let end = stats();
    assert_eq!((end.in_use, end.rooms), (0, 0));
    assert_eq!(end.free_warm > 0, WARM);
    trim(0);
    assert_eq!((stats().free_warm, stats().huge), (0, 0));
}

fn ways_back() {
    // Above the keep limit, at the free.
    let tables = [(); 40].map(|()| table(Blocks, 2));
    let before = held();
    drop(tables);
    let keep = Limits::default().keep_bytes;
    assert_eq!(stats().free_warm, if WARM { keep } else { 0 });
    let kept = held();
    // At the idle time. By now all 80 MiB are gone; the system counts other things too.
    let due = trim_bytes();
    let back = trim(0);
    assert_eq!((due, back), if WARM { (keep, keep) } else { (0, 0) });
    let mut text = Vec::<u8, _>::with_capacity_in(MIB, Room::new(4 * MIB).unwrap());
    text.push(1);
    assert_eq!(trim_bytes(), 0, "a room in use");
    text.into_parts_with_allocator().3.keep(MIB);
    let room_kept = if ep9_platform::has_huge_pages() {
        (512 << 10) + 2 * MIB
    } else {
        MIB
    };
    assert_eq!(
        (trim_bytes(), trim(0), trim_bytes()),
        (room_kept, room_kept, 0)
    );
    if let (Some(before), Some(kept), Some(after)) = (before, kept, held()) {
        println!(
            "held: {} KiB, {} KiB, {} KiB",
            before >> 10,
            kept >> 10,
            after >> 10
        );
        assert!(kept + 46 * MIB < before);
        assert!(after + 78 * MIB < before);
    }
    // By age, at the end of a GC.
    drop(table(Blocks, 1));
    assert_eq!(trim_unused(), 0);
    assert_eq!(trim_unused(), if WARM { MIB } else { 0 });
    // The pages come again, for the next user and in the numbers of the system.
    let before = held();
    let again = table(Blocks, 32);
    if let (Some(before), Some(after)) = (before, held()) {
        println!("held: {} KiB, {} KiB", before >> 10, after >> 10);
        assert!(after > before + 30 * MIB);
    }
    assert!(again.iter().all(|&byte| byte == 1));
    drop(again);
    trim(0);
}

fn the_maximum() {
    set_limits(Limits {
        max_bytes: 8 * MIB,
        ..Limits::default()
    });
    let a = table(Blocks, 4);
    let mut v = Vec::<u8, _>::new_in(HugeBlocks);
    assert!(v.try_reserve_exact(4 * MIB + 1).is_err());
    let mut text = Vec::<u8, _>::new_in(Room::new(64 * MIB).unwrap());
    text.try_reserve_exact(3 * MIB).unwrap();
    assert!(text.try_reserve_exact(5 * MIB).is_err());
    text.extend_from_slice(b"the old block stays as it is");
    let arena = Arena::new();
    assert!(
        (&arena)
            .allocate(Layout::array::<u8>(2 * MIB).unwrap())
            .is_err()
    );
    drop(a);
    assert!(
        (&arena)
            .allocate(Layout::array::<u8>(2 * MIB).unwrap())
            .is_ok()
    );
    assert_eq!(text, b"the old block stays as it is");
    drop((text, arena));
    // A block can become smaller, also if nothing is left for the chunk that it should move to.
    let mut arena = Arena::new();
    let mut large: AVec<u8> = Vec::with_capacity_in(2 * MIB, &arena);
    large.extend_from_slice(&[7; 1000]);
    let rest = table(Blocks, 5);
    let last = Vec::<u8, _>::with_capacity_in(MIB - (64 << 10), Blocks);
    assert!((&arena).allocate(Layout::new::<u8>()).is_err());
    large.shrink_to_fit();
    assert_eq!((&large[..], large.capacity()), (&[7; 1000][..], 1000));
    drop((rest, last));
    large.extend_from_slice(b"it");
    assert_eq!(&large[999..], b"\x07it");
    drop(large);
    arena.reset();
    assert_eq!((arena.used_bytes(), stats().in_use), (0, 64 << 10));
    drop(arena);
    // The chunks of a parse: above the maximum they are blocks of malloc, and they do not count for it.
    let parents: [&'static (dyn GlobalAlloc + Sync); 2] = [&BLOCKS, &HUGE_BLOCKS];
    for parent in parents {
        let chunks = [1, 6, 3, 70, 2].map(|mib| Layout::from_size_align(mib * MIB, 16).unwrap());
        // SAFETY: no size is 0; each block is written in its bytes and freed once, with its layout.
        unsafe {
            let blocks = chunks.map(|layout| (parent.alloc(layout), layout));
            assert_eq!(stats().in_use, 82 * MIB);
            // 7 MiB of the 8 are in use.
            assert!(Blocks.allocate(Layout::new::<[u8; 2 * MIB]>()).is_err());
            drop(table(Blocks, 1));
            for (i, &(ptr, layout)) in blocks.iter().enumerate() {
                ptr.write_bytes(i as u8, layout.size());
            }
            for (i, (ptr, layout)) in blocks.into_iter().enumerate() {
                assert_eq!((*ptr, *ptr.add(layout.size() - 1)), (i as u8, i as u8));
                parent.dealloc(ptr, layout);
            }
        }
        assert_eq!(stats().in_use, 0);
        drop(table(Blocks, 8));
    }
    set_limits(Limits::default());
    trim(0);
}

/// Live `Kept` slabs and standalone tables allocated while unlimited do not consume a `max_bytes` limit
/// installed later, including when a standalone table grows in place.
fn kept_and_max_bytes() {
    set_limits(Limits::default());
    trim(0);
    assert_eq!(stats().in_use, 0);

    let mut slabs = Vec::new();
    for i in 0..200u8 {
        let mut v = Vec::with_capacity_in(12 << 10, Kept);
        v.resize(12 << 10, i);
        slabs.push(v);
    }
    let mut standalone = Vec::with_capacity_in(600 << 10, Kept);
    standalone.resize(600 << 10, 5u8);
    assert!(stats().in_use >= 3 * MIB && stats().kept_slabs >= 32);

    // Lower `max_bytes` while those `Kept` tables are live.
    set_limits(Limits {
        max_bytes: 8 * MIB,
        ..Limits::default()
    });
    let b = table(Blocks, 4);
    let mut room = Vec::<u8, _>::new_in(Room::new(4 * MIB).unwrap());
    room.try_reserve_exact(4 * MIB).unwrap();
    assert!(Blocks.allocate(Layout::new::<[u8; 64 << 10]>()).is_err());

    // Growing the standalone table in place and across block sizes succeeds while `max_bytes` is full.
    standalone.resize(900 << 10, 6u8);
    assert_eq!(
        (
            standalone[0],
            standalone[(600 << 10) - 1],
            standalone[(900 << 10) - 1]
        ),
        (5, 5, 6)
    );
    standalone.resize(2 * MIB, 7u8);
    assert_eq!(
        (
            standalone[0],
            standalone[(900 << 10) - 1],
            standalone[2 * MIB - 1]
        ),
        (5, 6, 7)
    );
    let extra = ep9_mem::kvec_from(&[9u8; 128 << 10]);

    // The full 8 MiB budget is still available after freeing `b` and `room`.
    drop((b, room));
    let full = table(Blocks, 8);
    assert!(Blocks.allocate(Layout::new::<[u8; 64 << 10]>()).is_err());
    drop((full, extra, standalone, slabs));

    set_limits(Limits::default());
    trim(0);
    let end = stats();
    assert_eq!(
        (end.in_use, end.kept_in_use, end.kept_slabs, end.free_warm),
        (0, 0, 0, 0),
        "{end:?}"
    );
}

/// Switching `Source::Own -> Source::Host -> Source::Own` while allocating threads stay alive:
/// `Kept` retires existing slabs, creates no host slabs, and leaves `kept_slabs == 0` while threads stay alive.
fn kept_with_source_host() {
    set_limits(Limits::default());
    trim(0);

    // 1. Live thread allocates slab blocks + standalone block in Own mode.
    let mut own_slab = Vec::new();
    for i in 0..200u8 {
        let mut v = Vec::with_capacity_in(12 << 10, Kept);
        v.resize(12 << 10, i);
        own_slab.push(v);
    }
    let mut own_big = Vec::with_capacity_in(600 << 10, Kept);
    own_big.resize(600 << 10, 5u8);
    assert!(stats().kept_slabs >= 32);

    // 2. Switch to Host while this thread stays alive.
    set_limits(Limits {
        source: Source::Host,
        ..Limits::default()
    });
    // Allocate under Host: detaches the held slab and allocates individual host blocks (no new slabs).
    let mut host_small = ep9_mem::kvec_from(&[1u8; 256]);
    let mut host_big = Vec::with_capacity_in(600 << 10, Kept);
    host_big.resize(600 << 10, 2u8);
    drop((own_slab, own_big));
    // All slabs from Own mode are gone while this thread is STILL ALIVE, and Host created none.
    assert_eq!(stats().kept_slabs, 0);
    assert!(stats().kept_in_use >= 256 + (600 << 10));

    // Grow and shrink Host blocks, then drop them: both `kept_slabs` and `kept_in_use` hit 0 while alive.
    host_small.resize(1024, 3u8);
    host_big.truncate(500 << 10);
    host_big.shrink_to_fit();
    assert_eq!((host_small[0], host_small[1023], host_big[0]), (1, 3, 2));
    // Switch back to Own while `host_small` and `host_big` are still live, then drop them cross-mode.
    set_limits(Limits::default());
    let own_again = ep9_mem::kvec_from(&[9u8; 512]);
    assert!(stats().kept_slabs >= 1);
    drop((host_small, host_big));

    // Also test a live thread that switches to Host and ONLY drops its slab block (never allocates under Host).
    set_limits(Limits {
        source: Source::Host,
        ..Limits::default()
    });
    drop(own_again);
    assert_eq!((stats().kept_slabs, stats().kept_in_use), (0, 0));

    set_limits(Limits::default());
    trim(0);
    let end = stats();
    assert_eq!(
        (end.in_use, end.kept_in_use, end.kept_slabs, end.free_warm),
        (0, 0, 0, 0),
        "{end:?}"
    );
}

fn a_host_with_its_own_allocator() {
    let mut from_pool = table(Blocks, 3);
    set_limits(Limits {
        source: Source::Host,
        ..Limits::default()
    });
    let mut from_host = table(Blocks, 3);
    assert_eq!(stats().in_use, 6 * MIB);
    // Each block goes on where it came from, also when it grows and when the source changes.
    from_pool.resize(3 * MIB + 1000, 2);
    from_host.resize(5 * MIB, 2);
    set_limits(Limits::default());
    from_host.resize(6 * MIB, 3);
    from_host.truncate(100 << 10);
    from_host.shrink_to_fit();
    assert_eq!((from_host[0], from_pool[3 * MIB]), (1, 2));
    from_pool.truncate(10);
    from_pool.shrink_to_fit();
    assert_eq!(from_pool, [1; 10]);
    assert_eq!(stats().in_use, 100 << 10);
    drop((from_host, from_pool));
    assert_eq!(stats().in_use, 0);
    trim(0);
}

/// A size that malloc refuses is an error here too, and no crash at the first use.
fn errors_as_with_malloc() {
    for shift in 26..63 {
        let size = 1usize << shift;
        let malloc = Vec::<u8>::new().try_reserve_exact(size).is_ok();
        let blocks = Vec::<u8, _>::new_in(Blocks).try_reserve_exact(size).is_ok();
        let huge = Vec::<u8, _>::new_in(HugeBlocks)
            .try_reserve_exact(size)
            .is_ok();
        let arena = Arena::new();
        let arena = Vec::<u8, _>::new_in(&arena).try_reserve_exact(size).is_ok();
        // Windows makes its page file larger when a commit fails, so the next try can have more.
        let malloc = malloc || Vec::<u8>::new().try_reserve_exact(size).is_ok();
        println!("2^{shift}: malloc {malloc}, blocks {blocks}, huge {huge}, arena {arena}");
        assert!(malloc || !(blocks || huge || arena), "2^{shift} bytes");
        assert!(
            !malloc || size > 1 << 30 || blocks && huge && arena,
            "2^{shift} bytes"
        );
    }
    assert_eq!(stats().in_use, 0);
}

/// `/proc/self/smaps` shows the advice for the pages of a mapping: `hg` is huge, `nh` is small.
#[cfg(target_os = "linux")]
fn flags_of_linux() {
    let flags = |addr: usize| {
        let maps = std::fs::read_to_string("/proc/self/smaps").unwrap();
        let mut inside = false;
        for line in maps.lines() {
            let first = line.split(' ').next().unwrap();
            if let Some((from, to)) = first.split_once('-') {
                let hex = |text| usize::from_str_radix(text, 16).unwrap();
                inside = (hex(from)..hex(to)).contains(&addr);
            } else if inside && let Some(flags) = line.strip_prefix("VmFlags:") {
                return flags.split(' ').map(String::from).collect::<Vec<_>>();
            }
        }
        panic!("no mapping at {addr:#x}");
    };
    let small = table(Blocks, 1);
    let plain = table(Blocks, 2);
    let huge = table(HugeBlocks, 2);
    if ep9_platform::has_huge_pages() {
        let has = |v: &[u8], flag: &str| flags(v.as_ptr().addr()).iter().any(|f| f == flag);
        assert!(has(&small, "nh") && !has(&small, "hg"));
        assert!(!has(&plain, "nh") && !has(&plain, "hg"));
        assert!(!has(&huge, "nh") && has(&huge, "hg"));
    }
}

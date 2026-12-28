//! [`Text`] when the process has a limit or no addresses, and what it holds. One test, because all of that is for
//! the whole process.
#![cfg(not(any(miri, feature = "check")))]

use ep9_mem::{Huge, Limits, Room, Text, set_limits, stats, trim};

const MIB: usize = 1 << 20;

fn text(len: usize) -> Vec<u8, Text> {
    let mut v = Vec::new_in(Text);
    while v.len() < len {
        v.extend_from_slice(&[7; 1000]);
    }
    v
}

#[test]
fn the_process() {
    what_it_holds();
    the_last_doubling();
    many_open_texts();
    a_limit_of_the_host();
    huge_never_uses_step_sizes();
    #[cfg(target_os = "linux")]
    huge_pages();
    #[cfg(target_os = "linux")]
    no_addresses();
}

fn what_it_holds() {
    let short = text(60_000);
    assert_eq!(stats().rooms, 0);
    let long = text(100_000);
    assert_eq!(stats().rooms, MIB / 2);
    let longer = text(20 * MIB);
    let rooms = stats().rooms;
    assert!((21 * MIB..35 * MIB).contains(&rooms), "{rooms}");
    // The thread keeps one room, with 16 MiB at most (plus the 512 KiB small-page prefix where Linux rounds to
    // whole 2 MiB huge pages). A debug build takes the pages away.
    drop((short, long, longer));
    let kept = if cfg!(debug_assertions) {
        0
    } else if ep9_platform::has_huge_pages() {
        (512 << 10) + 16 * MIB
    } else {
        16 * MIB
    };
    assert_eq!(stats().rooms, kept);
    assert_eq!(trim(0), kept);
    assert_eq!(stats().rooms, 0);
}

/// A `Vec` that doubles its size does not leave its room before 2 GiB.
fn the_last_doubling() {
    let mut v = text(100_000);
    let at = v.as_ptr();
    for size in [1 << 30, 2 << 30] {
        v.reserve_exact(size - v.len());
        assert_eq!((v.as_ptr(), v.capacity()), (at, size));
    }
    drop(v);
    trim(0);
}

/// Texts inside of each other: only the first ones have rooms.
fn many_open_texts() {
    let all: Vec<_> = (0..Text::MOST_ROOMS + 100).map(|_| text(100_000)).collect();
    assert_eq!(stats().rooms, Text::MOST_ROOMS * MIB / 2);
    #[cfg(target_os = "linux")]
    {
        let maps = std::fs::read_to_string("/proc/self/maps").unwrap();
        assert!(maps.lines().count() < 4 * Text::MOST_ROOMS + 500);
    }
    assert!(all.iter().flatten().all(|&byte| byte == 7));
    drop(all);
    trim(0);
    assert_eq!(stats().rooms, 0);
    let one = text(100_000);
    assert_eq!(stats().rooms, MIB / 2, "there is place again");
    drop(one);
    trim(0);
}

/// With a limit of the host a text takes no room: the limit is for those that have an error at it. One that has a
/// room already leaves it at the limit, and goes on.
fn a_limit_of_the_host() {
    let mut v = text(3 * MIB);
    let stray = text(3 * MIB);
    let in_room = v.as_ptr();
    set_limits(Limits {
        max_bytes: 12 * MIB,
        ..Limits::default()
    });
    // Dropping a pre-existing room while a host limit is active drops it instead of stranding it in TLS `KEPT`.
    drop(stray);
    assert!(Room::kept(1).is_none());
    let rooms = stats().rooms;
    let other = text(3 * MIB);
    assert_eq!(stats().rooms, rooms);
    v.extend_from_slice(&[8; 12 * MIB]);
    assert_ne!(v.as_ptr(), in_room);
    assert_eq!(stats().rooms, 0, "the room that it left is not kept");
    assert!(Room::kept(1).is_none());
    assert!(v[..3 * MIB].iter().all(|&byte| byte == 7));
    assert!(v.ends_with(&[8; 12 * MIB]));
    let wide = Text::widen(v, 1);
    assert_eq!((wide[0], wide[wide.len() - 1]), (7, 8));
    drop((wide, other));
    assert!(Room::kept(1).is_none(), "a block of malloc is not kept");
    assert_eq!(stats().rooms, 0);
    set_limits(Limits::default());
    assert_eq!(text(3 * MIB).len() / MIB, 3);
    trim(0);
}

/// With `Huge::Never`, room commits and trims use exact 1 MiB steps (no 2 MiB huge-page rounding).
fn huge_never_uses_step_sizes() {
    set_limits(Limits {
        huge: Huge::Never,
        ..Limits::default()
    });
    let room = Room::new(64 * MIB).unwrap();
    let v = Vec::<u8, _>::with_capacity_in(MIB + 1, room);
    assert_eq!(stats().rooms, 2 * MIB);
    drop(v);
    let longer = text(20 * MIB);
    drop(longer);
    let kept = if cfg!(debug_assertions) { 0 } else { 16 * MIB };
    assert_eq!(stats().rooms, kept);
    assert_eq!(trim(0), kept);
    assert_eq!(stats().rooms, 0);
    set_limits(Limits::default());
}

/// The value of a line of `/proc/self/smaps`, in KiB, for the mapping with `addr`.
#[cfg(target_os = "linux")]
fn smaps(addr: usize, name: &str) -> usize {
    let maps = std::fs::read_to_string("/proc/self/smaps").unwrap();
    let mut inside = false;
    for line in maps.lines() {
        let first = line.split(' ').next().unwrap();
        if let Some((from, to)) = first.split_once('-') {
            let hex = |text| usize::from_str_radix(text, 16).unwrap();
            inside = (hex(from)..hex(to)).contains(&addr);
        } else if inside && first == name {
            return line.split_whitespace().nth(1).unwrap().parse().unwrap();
        }
    }
    panic!("no {name} at {addr:#x}");
}

/// A text of 512 KiB takes small pages only. What is behind them is huge, where the system has huge pages.
#[cfg(target_os = "linux")]
fn huge_pages() {
    let v = text(400_000);
    let at = v.as_ptr().addr();
    assert_eq!(smaps(at, "AnonHugePages:"), 0);
    assert!(smaps(at, "Rss:") <= 512);
    drop(v);
    let v = text(5 * MIB);
    let huge = smaps(v.as_ptr().addr() + 4 * MIB, "AnonHugePages:");
    println!("huge pages: {huge} KiB");
    if !ep9_platform::has_huge_pages() {
        assert_eq!(huge, 0);
    }
    drop(v);
    // Trimming a large room via `keep` decommits the tail (PROT_NONE, releasing Linux `Committed_AS`) instead
    // of leaving it `rw-p` with `MADV_DONTNEED`.
    let big = text(25 * MIB);
    let tail = big.as_ptr().addr() + 20 * MIB;
    let perms = |addr: usize| {
        let maps = std::fs::read_to_string("/proc/self/maps").unwrap();
        for line in maps.lines() {
            let mut parts = line.split_whitespace();
            let (from, to) = parts.next().unwrap().split_once('-').unwrap();
            let hex = |t| usize::from_str_radix(t, 16).unwrap();
            if (hex(from)..hex(to)).contains(&addr) {
                return parts.next().unwrap().to_string();
            }
        }
        panic!("no mapping at {addr:#x}");
    };
    assert_eq!(perms(tail), "rw-p");
    drop(big);
    assert_eq!(perms(tail), "---p", "trimmed tail must be decommitted");
    trim(0);
}

/// A process with a limit on its addresses (`ulimit -v`) has no place for a range of 2 GiB.
#[cfg(target_os = "linux")]
fn no_addresses() {
    let mut old = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: the calls read and write the struct behind the pointer.
    unsafe {
        assert_eq!(libc::getrlimit(libc::RLIMIT_AS, &mut old), 0);
        let now = libc::rlimit {
            rlim_cur: 600 << 20,
            rlim_max: old.rlim_max,
        };
        assert_eq!(libc::setrlimit(libc::RLIMIT_AS, &now), 0);
    }
    assert!(Room::new(1 << 30).is_err());
    let v = text(3 * MIB);
    assert_eq!(stats().rooms, 0);
    assert_eq!((v[0], v.len() / MIB), (7, 3));
    drop(v);
    // SAFETY: as above.
    unsafe { assert_eq!(libc::setrlimit(libc::RLIMIT_AS, &old), 0) };
}

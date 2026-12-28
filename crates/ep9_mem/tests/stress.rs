//! Threads on the pool of the process while a host changes its limits and sends free blocks back. Each block holds
//! marks of its owner in each of its units until its free, so a block that is given out twice, or that loses its
//! pages while it is in use, is found.
#![cfg(not(miri))]

use std::alloc::{Allocator, Layout};
use std::hash::{BuildHasherDefault, DefaultHasher};
use std::ptr::NonNull;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use ep9_mem::{
    AMap, AVec, Arena, Blocks, Huge, HugeBlocks, Kept, Limits, Room, Source, set_limits, stats,
    trim, trim_bytes, trim_unused,
};

const KIB: usize = 1 << 10;
const MIB: usize = 1 << 20;
const UNIT: usize = 64 * KIB;

/// One test at a time: the limits and the numbers are for the process.
static ALONE: Mutex<()> = Mutex::new(());

fn steps(n: usize) -> usize {
    let times = std::env::var("EP9_MEM_STRESS")
        .ok()
        .and_then(|s| s.parse().ok());
    n * times.unwrap_or(1)
}

/// splitmix64.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }
}

struct Block {
    ptr: NonNull<u8>,
    size: usize,
    align: usize,
    huge: bool,
    seed: u64,
}

// SAFETY: the block has one owner, and any thread may free it.
unsafe impl Send for Block {}

fn layout(size: usize, align: usize) -> Layout {
    Layout::from_size_align(size, align).unwrap()
}

/// The first and the last 8 bytes of each unit, and the last 8 bytes.
fn spots(size: usize) -> impl Iterator<Item = usize> {
    (0..size / 8 * 8)
        .step_by(UNIT)
        .flat_map(move |at| [at, (at + UNIT - 8).min(size / 8 * 8 - 8)])
}

impl Block {
    fn mark(&self, size: usize) {
        for at in spots(size) {
            // SAFETY: the block has `size` bytes, and `at` is a multiple of 8.
            unsafe { self.ptr.add(at).cast::<u64>().write(self.seed ^ at as u64) };
        }
    }

    fn check(&self, marked: usize, size: usize) {
        for at in spots(marked).filter(|at| at + 8 <= size) {
            // SAFETY: as in `mark`, which wrote it.
            let got = unsafe { self.ptr.add(at).cast::<u64>().read() };
            assert_eq!(
                got,
                self.seed ^ at as u64,
                "byte {at:#x} of {:#x}",
                self.size
            );
        }
    }

    fn new(size: usize, align: usize, huge: bool, seed: u64) -> Option<Block> {
        let l = layout(size, align);
        let ptr = match huge {
            true => HugeBlocks.allocate(l),
            false => Blocks.allocate(l),
        };
        let ptr = ptr.ok()?.cast::<u8>();
        assert!(ptr.addr().get().is_multiple_of(align));
        let block = Block {
            ptr,
            size,
            align,
            huge,
            seed,
        };
        block.mark(size);
        Some(block)
    }

    fn free(self) {
        self.check(self.size, self.size);
        let l = layout(self.size, self.align);
        // SAFETY: the one owner gives it back.
        unsafe {
            match self.huge {
                true => HugeBlocks.deallocate(self.ptr, l),
                false => Blocks.deallocate(self.ptr, l),
            }
        }
    }

    fn resize(mut self, size: usize) -> Block {
        self.check(self.size, self.size);
        let (old, new) = (layout(self.size, self.align), layout(size, self.align));
        // SAFETY: the one owner has it, and uses the new pointer from now on.
        let to = unsafe {
            match (self.huge, size >= self.size) {
                (true, true) => HugeBlocks.grow(self.ptr, old, new),
                (true, false) => HugeBlocks.shrink(self.ptr, old, new),
                (false, true) => Blocks.grow(self.ptr, old, new),
                (false, false) => Blocks.shrink(self.ptr, old, new),
            }
        };
        if let Ok(to) = to {
            self.ptr = to.cast();
            self.check(self.size, size);
            self.size = size;
            self.mark(size);
        }
        self
    }
}

fn size(rng: &mut Rng) -> usize {
    match rng.below(100) {
        0..10 => 8 + rng.below(UNIT),
        10..75 => UNIT + rng.below(8 * UNIT),
        75..97 => MIB + rng.below(6 * MIB),
        97..99 => 16 * MIB + rng.below(40 * MIB),
        _ => 65 * MIB + rng.below(60 * MIB),
    }
}

fn limits(rng: &mut Rng) -> Limits {
    Limits {
        keep_bytes: [0, 100 * KIB, 4 * MIB, 16 * MIB, 200 * MIB, usize::MAX][rng.below(6)],
        max_bytes: if rng.one_in(4) { 60 * MIB } else { usize::MAX },
        huge: if rng.one_in(2) {
            Huge::Auto
        } else {
            Huge::Never
        },
        source: if rng.one_in(4) {
            Source::Host
        } else {
            Source::Own
        },
    }
}

/// What a compile does: vectors and a map in an arena, then a reset.
fn job(arena: &mut Arena, rng: &mut Rng) {
    type Hasher = BuildHasherDefault<DefaultHasher>;
    {
        let arena = &*arena;
        let mut all: Vec<(AVec<u64>, u64)> = Vec::new();
        let mut map: AMap<u64, u64, Hasher> = AMap::with_hasher_in(Hasher::default(), arena);
        for i in 0..rng.below(60) as u64 {
            if all.is_empty() || rng.one_in(4) {
                all.push((Vec::new_in(arena), i));
            }
            let n = all.len();
            let (v, key) = &mut all[rng.below(n)];
            let more = if rng.one_in(30) {
                100_000
            } else {
                rng.below(3000)
            };
            if v.try_reserve(more).is_ok() {
                let from = v.len() as u64;
                v.extend((from..from + more as u64).map(|j| j ^ *key));
            }
            if rng.one_in(5) {
                let len = rng.below(v.len() + 1);
                v.truncate(len);
                v.shrink_to_fit();
            }
            if map.try_reserve(200).is_ok() {
                (0..200).for_each(|j| {
                    map.insert(i * 200 + j, i ^ j);
                });
            }
        }
        for (v, key) in &all {
            assert!(v.iter().zip(0..).all(|(&x, j)| x == j ^ key));
        }
        assert!(map.iter().all(|(&k, &v)| v == (k / 200) ^ (k % 200)));
        if rng.one_in(3) {
            // A vector that nobody drops: its memory ends with the reset, and nobody can read it any more.
            all.into_iter().for_each(std::mem::forget);
        }
    }
    arena.reset();
}

/// Uses all kinds of memory while its thread ends.
struct AtTheEnd(Option<Block>);

impl Drop for AtTheEnd {
    fn drop(&mut self) {
        let old = Room::kept(1);
        if let Ok(room) = Room::new(MIB) {
            let mut v = Vec::new_in(room);
            if v.try_reserve(1000).is_ok() {
                v.extend_from_slice(&[1u8; 1000]);
            }
            v.into_parts_with_allocator().3.keep(MIB);
        }
        drop(old);
        trim_bytes();
        let mut v = Vec::<u8, _>::new_in(Kept);
        v.resize(100, 1);
        let mut arena = Arena::new();
        job(&mut arena, &mut Rng(1));
        if let Some(block) = self.0.take() {
            block.free();
        }
    }
}

thread_local! {
    static AT_THE_END: std::cell::Cell<Option<AtTheEnd>> = const { std::cell::Cell::new(None) };
}

#[test]
fn threads_while_the_host_changes_everything() {
    let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    let sent = Mutex::new(Vec::<Block>::new());
    let working = AtomicUsize::new(6);
    std::thread::scope(|s| {
        let mut threads = Vec::new();
        for t in 0..6u64 {
            let (sent, working) = (&sent, &working);
            threads.push(s.spawn(move || {
                // Some of these end before the room of the thread, some after it.
                let mut rng = Rng(t);
                if t % 2 == 0 {
                    AT_THE_END.set(Some(AtTheEnd(Block::new(3 * UNIT, 8, false, 5))));
                }
                let mut arena = match t % 3 {
                    0 => Arena::huge(),
                    1 => Arena::new(),
                    _ => Arena::no_host_limit(),
                };
                let mut own = Vec::new();
                for i in 0..steps(3_000) {
                    match rng.below(100) {
                        0..40 if own.len() < 12 => {
                            let align = if rng.one_in(30) {
                                UNIT << rng.below(6)
                            } else {
                                8 << rng.below(6)
                            };
                            let (size, huge) = (size(&mut rng), rng.one_in(2));
                            own.extend(Block::new(size, align, huge, rng.next()));
                        }
                        0..70 if !own.is_empty() => {
                            let n = own.len();
                            let block = own.swap_remove(rng.below(n));
                            match rng.below(4) {
                                0 => sent.lock().unwrap().push(block),
                                _ => block.free(),
                            }
                        }
                        70..80 => {
                            let got = sent.lock().unwrap().pop();
                            got.into_iter().for_each(Block::free);
                        }
                        80..92 if !own.is_empty() => {
                            let n = own.len();
                            let block = own.swap_remove(rng.below(n));
                            let to = match rng.below(3) {
                                0 => size(&mut rng),
                                1 => (block.size / 2).max(8) + rng.below(block.size),
                                _ => block.size + rng.below(UNIT),
                            };
                            own.push(block.resize(to));
                        }
                        92..95 => job(&mut arena, &mut rng),
                        _ => {
                            let room = Room::kept(4 * MIB).or_else(|| Room::new(8 * MIB).ok());
                            let mut v = Vec::<u8, _>::new_in(room.unwrap());
                            let len = rng.below(4 * MIB);
                            if v.try_reserve_exact(len).is_ok() {
                                v.resize(len, i as u8);
                                assert!(v.iter().step_by(4096).all(|&b| b == i as u8));
                            }
                            v.into_parts_with_allocator().3.keep(rng.below(2 * MIB));
                        }
                    }
                }
                if t % 2 == 1 {
                    AT_THE_END.set(Some(AtTheEnd(Block::new(3 * UNIT, 8, true, 5))));
                }
                own.into_iter().for_each(Block::free);
                working.fetch_sub(1, Relaxed);
            }));
        }
        s.spawn(|| {
            let mut rng = Rng(99);
            while working.load(Relaxed) > 0 {
                match rng.below(8) {
                    0 => set_limits(limits(&mut rng)),
                    1 | 2 => _ = trim(rng.below(20) * MIB),
                    3 => _ = trim_unused(),
                    4 => _ = trim(0),
                    _ => _ = stats(),
                }
                std::thread::sleep(std::time::Duration::from_micros(50));
            }
        });
        // The scope does not wait for the destructors of the thread-local values, but a join does.
        threads.into_iter().for_each(|t| t.join().unwrap());
    });
    set_limits(Limits::default());
    sent.into_inner().unwrap().into_iter().for_each(Block::free);
    trim(0);
    let end = stats();
    assert_eq!(
        (end.in_use, end.free_warm, end.huge, end.rooms),
        (0, 0, 0, 0),
        "{end:?}"
    );
}

/// A range of its own (above 64 MiB) grows, shrinks and moves to a block and back.
#[test]
fn random_steps_on_own_ranges() {
    let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    set_limits(Limits::default());
    for huge in [false, true] {
        let mut rng = Rng(u64::from(huge));
        let mut block = Block::new(70 * MIB, 64, huge, 1).unwrap();
        for _ in 0..steps(60) {
            let to = match rng.below(5) {
                0 => 60 * MIB + rng.below(10 * MIB),
                1 => block.size + rng.below(3 * MIB),
                2 => block.size - rng.below(3 * MIB),
                3 => 30 * MIB + rng.below(30 * MIB),
                _ => 65 * MIB + rng.below(200 * MIB),
            };
            block = block.resize(to);
            assert_eq!(block.size, to);
        }
        block.free();
    }
    trim(0);
    assert_eq!((stats().in_use, stats().huge), (0, 0));
}

/// Each layout at the ends of what Rust allows: a block or an error, but no panic and no wrong address.
#[test]
fn sizes_and_alignments_at_the_limits() {
    fn all(a: &impl Allocator, name: &str) {
        const MOST: usize = isize::MAX as usize;
        let small = Layout::from_size_align(100, 8).unwrap();
        // A checking tool writes to memory of its own for each byte of a block and of its alignment.
        let tool = cfg!(feature = "check");
        for bits in 0..if tool { 22 } else { 63 } {
            // The large ones take long on Windows.
            if bits > 24 && bits % 10 != 0 {
                continue;
            }
            let align = 1usize << bits;
            let last = MOST - (align - 1);
            let sizes = [
                0,
                1,
                7,
                UNIT - 1,
                UNIT,
                UNIT + 1,
                MIB,
                MIB + 1,
                2 * MIB,
                64 * MIB,
                64 * MIB + 1,
                1 << 45,
                1 << 46,
                1 << 62,
                last - 1,
                last,
            ];
            for size in sizes {
                let Ok(l) = Layout::from_size_align(size, align) else {
                    continue;
                };
                // macOS has addresses for terabytes, and a debug build fills what is freed.
                if (tool || name == "Kept") && size > 65 * MIB && size < 1 << 47 {
                    continue;
                }
                // Up to half a second each on macOS and Windows.
                if (size == 1 << 45 || size == 1 << 46) && align != 8 {
                    continue;
                }
                let check = |ptr: NonNull<[u8]>| {
                    let (ptr, len) = (ptr.cast::<u8>(), ptr.len());
                    assert!(
                        len >= size && ptr.addr().get().is_multiple_of(align),
                        "{name} {l:?}"
                    );
                    if size > 0 && size <= 65 * MIB {
                        // SAFETY: the block has these bytes.
                        unsafe {
                            ptr.write(1);
                            ptr.add(len - 1).write(2);
                        }
                    }
                    // SAFETY: a block of `a`, once.
                    unsafe { a.deallocate(ptr, l) };
                };
                if let Ok(ptr) = a.allocate(l) {
                    check(ptr);
                }
                // A small block grows to it, and goes back from it.
                let Ok(old) = a.allocate(small) else { continue };
                let old = old.cast::<u8>();
                // SAFETY: a block of `a`; it is used again only if the call fails.
                unsafe {
                    old.write_bytes(7, 100);
                    let to = match size >= 100 {
                        true => a.grow(old, small, l),
                        false => a.shrink(old, small, l),
                    };
                    match to {
                        Ok(ptr) => {
                            assert!(size == 0 || ptr.cast::<u8>().read() == 7);
                            check(ptr);
                        }
                        Err(_) => {
                            assert_eq!(old.add(99).read(), 7);
                            a.deallocate(old, small);
                        }
                    }
                }
            }
        }
    }
    let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    for source in [Source::Own, Source::Host] {
        set_limits(Limits {
            source,
            ..Limits::default()
        });
        all(&Blocks, "Blocks");
        all(&HugeBlocks, "HugeBlocks");
        all(&Kept, "Kept");
        all(&&Arena::new(), "Arena");
        all(&&Arena::huge(), "Arena::huge");
        all(&&Arena::no_host_limit(), "Arena::no_host_limit");
        all(&Room::new(100 * MIB).unwrap(), "Room");
    }
    set_limits(Limits::default());
    trim(0);
    let end = stats();
    assert_eq!(
        (end.in_use, end.rooms, end.kept_in_use),
        (0, 0, 0),
        "{end:?}"
    );
}

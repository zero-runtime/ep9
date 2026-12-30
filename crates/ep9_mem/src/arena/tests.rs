//! The arena itself. With [`ALONE`] an arena has only large blocks, so the tests of the chunks make theirs with
//! [`chunks`], and the logic of the chunks runs in Miri too.

use std::alloc::Allocator;
use std::hash::{BuildHasherDefault, DefaultHasher};

use super::*;
use crate::model::{Model, Rng, STEPS};

fn chunks() -> Arena {
    Arena::with(Parent::Pool, LARGE)
}

fn bytes(size: usize) -> Layout {
    Layout::from_size_align(size, 1).unwrap()
}

fn sizes(arena: &Arena) -> Vec<usize> {
    let mut sizes = Vec::new();
    let mut chunk = arena.chunk.get();
    while let Some(c) = chunk {
        // SAFETY: the head of a chunk of the arena.
        let head = unsafe { c.as_ref() };
        sizes.push(head.size >> 10);
        chunk = head.older;
    }
    sizes
}

fn larges(arena: &Arena) -> usize {
    let mut n = 0;
    let mut large = arena.large.get();
    while let Some(l) = large {
        n += 1;
        // SAFETY: the head of a large block of the arena.
        large = unsafe { l.as_ref() }.older;
    }
    n
}

/// Risk 1 (a): random steps, with a reset now and then, against a map of the blocks in use.
#[test]
fn random_steps() {
    for (i, mut arena) in [
        chunks(),
        Arena::new(),
        Arena::with(Parent::Huge, LARGE_OF_HUGE),
        Arena::with(Parent::NoHostLimit, LARGE),
        Arena::no_host_limit(),
    ]
    .into_iter()
    .enumerate()
    {
        let mut model = Model::new(i as u64, 12, 400);
        let mut rng = Rng(i as u64);
        // Sometimes also blocks of megabytes.
        let mut large = Model::new(i as u64, 21, 12);
        for _ in 0..STEPS / 3 {
            model.step(&&arena);
            if rng.one_in(100) {
                large.step(&&arena);
            }
            if rng.one_in(3_000) {
                match rng.one_in(2) {
                    true => {
                        model.forget_all();
                        large.forget_all();
                    }
                    false => {
                        model.free_all(&&arena);
                        large.free_all(&&arena);
                        assert_eq!(larges(&arena), 0);
                    }
                }
                arena.reset();
                assert_eq!((arena.used_bytes(), larges(&arena)), (0, 0));
                assert!(sizes(&arena).len() <= 1);
            }
        }
        assert!(model.live() + large.live() > 0);
        model.forget_all();
        large.forget_all();
    }
}

/// The newest block grows, shrinks and goes in place; another one moves when it grows.
#[test]
fn the_newest_block_stays_in_place() {
    let arena = chunks();
    let a = &arena;
    let mut v: AVec<u8> = Vec::with_capacity_in(10, a);
    v.extend_from_slice(b"0123456789");
    let at = v.as_ptr();
    v.reserve_exact(1000);
    assert_eq!((v.as_ptr(), arena.used_bytes()), (at, 1010));
    v.shrink_to_fit();
    assert_eq!((v.as_ptr(), arena.used_bytes()), (at, 10));
    let w: AVec<u8> = Vec::with_capacity_in(6, a);
    assert_eq!(w.as_ptr().addr(), at.addr() + 10);
    v.reserve_exact(1);
    assert_ne!(v.as_ptr(), at);
    assert_eq!((&v[..], arena.used_bytes()), (&b"0123456789"[..], 27));
    drop(v);
    assert_eq!(arena.used_bytes(), 16);
    // `w` is the newest one again, then the old place of `v` is dead.
    drop(w);
    assert_eq!(arena.used_bytes(), 10);
}

/// A new chunk has a quarter of the bytes in use, from 64 KiB to 1 MiB, so a job holds little more than it uses.
#[test]
fn chunks_follow_the_use_and_the_first_one_stays() {
    let mut arena = chunks();
    assert_eq!(sizes(&arena), []);
    let layout = bytes(LARGE);
    let first = (&arena).allocate(layout).unwrap();
    for i in 2..=1500 {
        (&arena).allocate(layout).unwrap();
        let used = i * LARGE;
        assert_eq!(arena.used_bytes(), used);
        // (With the head of a chunk, its last 4 KiB are too short for a block here.)
        let held = sizes(&arena).iter().sum::<usize>() << 10;
        assert!(held <= used / 2 * 3 + UNIT, "{held} for {used}");
    }
    let all = sizes(&arena);
    assert_eq!((all[0], &all[all.len() - 4..]), (1024, &[64; 4][..]));
    assert!(all.is_sorted_by(|newer, older| newer >= older), "{all:?}");
    arena.reset();
    assert_eq!((sizes(&arena), arena.used_bytes()), (vec![64], 0));
    if cfg!(debug_assertions) {
        // SAFETY: the chunk stays, and the arena wrote these bytes at the reset.
        let old = unsafe { first.cast::<[u8; LARGE]>().read() };
        assert!(old.iter().all(|&byte| byte == FREED));
    }
    assert_eq!((&arena).allocate(layout), Ok(first));
    // A first chunk of another size does not stay.
    let mut arena = chunks();
    let layout = Layout::from_size_align(1, UNIT).unwrap();
    (&arena).allocate(layout).unwrap();
    assert_eq!(sizes(&arena), [128]);
    arena.reset();
    assert_eq!(sizes(&arena), []);
    let mut arena = Arena::with(Parent::Huge, LARGE_OF_HUGE);
    (&arena).allocate(bytes(1)).unwrap();
    arena.reset();
    assert_eq!(sizes(&arena), [2048]);
}

/// Of lists that grow in turn only the short copies stay behind: 8 KiB for each.
#[test]
fn a_long_list_leaves_no_old_copy_behind() {
    const ITEMS: usize = if cfg!(miri) { 9_000 } else { 200_000 };
    for arena in [chunks(), Arena::new(), Arena::no_host_limit()] {
        let mut lists = [const { None }; 3];
        for list in &mut lists {
            *list = Some(AVec::<u64>::new_in(&arena));
        }
        let mut lists = lists.map(Option::unwrap);
        for i in 0..ITEMS {
            lists.iter_mut().for_each(|list| list.push(i as u64));
        }
        let bytes: usize = lists.iter().map(|list| 8 * list.capacity()).sum();
        let more = arena.used_bytes() - bytes;
        assert!(more <= 3 * (8 << 10), "{more} beside {bytes}");
        assert!(lists.iter().all(|l| l.iter().copied().eq(0..ITEMS as u64)));
    }
}

/// A large block is a block of its own, which goes back at once.
#[test]
fn large_blocks() {
    // Miri needs minutes for all of the items.
    const ITEMS: u64 = if cfg!(miri) { 2_000 } else { 200_000 };
    for arena in [
        chunks(),
        Arena::new(),
        Arena::huge(),
        Arena::no_host_limit(),
    ] {
        let a = &arena;
        let mut v: AVec<u64> = Vec::with_capacity_in(200_000, a);
        v.extend(0..ITEMS);
        let mut w: AVec<u64> = Vec::with_capacity_in(200_000, a);
        w.extend_from_slice(&v);
        assert_eq!((larges(a), a.used_bytes()), (2, 3_200_000));
        v.reserve_exact(600_000 - v.len());
        assert_eq!((larges(a), a.used_bytes()), (2, 1_600_000 + 4_800_000));
        assert!(v.iter().zip(0..).all(|(&a, b)| a == b));
        drop(v);
        assert_eq!((larges(a), a.used_bytes()), (1, 1_600_000));
        w.truncate(150_000);
        w.shrink_to(150_000);
        w.truncate(500);
        w.shrink_to_fit();
        assert!(w.iter().zip(0..).all(|(&a, b)| a == b));
        assert_eq!(a.used_bytes(), 4000);
        assert_eq!(larges(a), usize::from(a.large_from == 0));
    }
}

#[test]
fn the_limit() {
    for mut arena in [chunks(), Arena::new()] {
        arena.set_limit(3_000_000);
        let a = &arena;
        let mut v: AVec<u8> = Vec::new_in(a);
        assert!(v.try_reserve_exact(3_000_001).is_err());
        v.try_reserve_exact(3_000_000).unwrap();
        assert!(Vec::<u8, _>::new_in(a).try_reserve_exact(1).is_err());
        // At the limit a block can still become smaller, also if it has to move.
        v.push(9);
        v.shrink_to(2_000_000);
        v.shrink_to(100);
        assert_eq!((v[0], a.used_bytes()), (9, 100));
        let mut w: AVec<u8> = Vec::new_in(a);
        w.try_reserve_exact(1000).unwrap();
        // In a chunk, in place and with a new block.
        w.try_reserve_exact(900_000).unwrap();
        assert!(w.try_reserve_exact(3_000_000 - 99).is_err());
        assert!(w.capacity() == 900_000);
        drop((v, w));
        arena.reset();
        arena.set_limit(10);
        assert!((&arena).allocate(bytes(11)).is_err());
        assert!((&arena).allocate(bytes(10)).is_ok());
        assert!((&arena).allocate(bytes(1)).is_err());
        arena.set_limit(5);
        assert!((&arena).allocate(bytes(1)).is_err());
        arena.set_limit(20);
        assert!((&arena).allocate(bytes(10)).is_ok());
        assert!((&arena).allocate(bytes(isize::MAX as usize)).is_err());
    }
}

#[test]
fn alignment() {
    let arena = chunks();
    let mut rng = Rng(3);
    for _ in 0..200 {
        let align = 1 << rng.below(22);
        let layout = Layout::from_size_align(1 + rng.below(100), align).unwrap();
        let at = (&arena).allocate(layout).unwrap();
        assert!(at.cast::<u8>().addr().get().is_multiple_of(align));
    }
}

/// The two traits: hashbrown takes the one of `allocator_api2`.
#[test]
fn a_map() {
    type Hasher = BuildHasherDefault<DefaultHasher>;
    let mut arena = Arena::new();
    for _ in 0..3 {
        let mut map: AMap<u32, AVec<u32>, Hasher> = AMap::with_hasher_in(Hasher::default(), &arena);
        for i in 0..500 {
            map.entry(i % 50)
                .or_insert_with(|| Vec::new_in(&arena))
                .push(i);
        }
        assert!(map.iter().all(|(k, v)| v.len() == 10 && v[3] == k + 150));
        drop(map);
        arena.reset();
    }
}

/// An arena without a block in use goes to another thread.
#[test]
fn an_arena_moves_to_a_thread() {
    let arena = Arena::new();
    (&arena).allocate(bytes(100)).unwrap();
    let used = std::thread::spawn(move || {
        (&arena).allocate(bytes(28)).unwrap();
        arena.used_bytes()
    });
    assert_eq!(used.join().unwrap(), 128);
}

#[test]
fn sizes_of_the_types() {
    assert_eq!(size_of::<AVec<u8>>(), 32);
    assert_eq!(size_of::<crate::KVec<u8>>(), 24);
    assert_eq!(size_of::<crate::KBox<u8>>(), 8);
    assert_eq!(size_of::<Vec<u8, Blocks>>(), 24);
    assert_eq!(size_of::<crate::Room>(), 48);
}

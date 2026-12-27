//! The arena itself. With [`ALONE`] an arena has only large blocks, so the tests of the chunks make theirs with
//! [`chunks`], and the logic of the chunks runs in Miri too.

use std::alloc::Allocator;
use std::hash::{BuildHasherDefault, DefaultHasher};

use super::*;
use crate::model::{Model, Rng, STEPS};

fn chunks() -> Arena {
    Arena::with(false, LARGE)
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
    for (i, mut arena) in [chunks(), Arena::new(), Arena::with(true, LARGE)]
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

#[test]
fn chunks_double_and_the_first_one_stays() {
    let mut arena = chunks();
    assert_eq!(sizes(&arena), []);
    let layout = bytes(60 << 10);
    let first = (&arena).allocate(layout).unwrap();
    for _ in 0..70 {
        (&arena).allocate(layout).unwrap();
    }
    assert_eq!(sizes(&arena), [2048, 2048, 1024, 512, 256, 128, 64]);
    assert_eq!(arena.used_bytes(), 71 * (60 << 10));
    arena.reset();
    assert_eq!((sizes(&arena), arena.used_bytes()), (vec![64], 0));
    if cfg!(debug_assertions) {
        // SAFETY: the chunk stays, and the arena wrote these bytes at the reset.
        let old = unsafe { first.cast::<[u8; 60 << 10]>().read() };
        assert!(old.iter().all(|&byte| byte == FREED));
    }
    assert_eq!((&arena).allocate(layout), Ok(first));
    // A first chunk of another size does not stay.
    let mut arena = chunks();
    (&arena).allocate(bytes(500 << 10)).unwrap();
    assert_eq!(sizes(&arena), [512]);
    arena.reset();
    assert_eq!(sizes(&arena), []);
    let mut arena = Arena::with(true, LARGE);
    (&arena).allocate(bytes(1)).unwrap();
    arena.reset();
    assert_eq!(sizes(&arena), [2048]);
}

/// Above 1 MiB a block has a block of the pool of its own, which goes back at once.
#[test]
fn large_blocks() {
    // Miri needs minutes for all of the items.
    const ITEMS: u64 = if cfg!(miri) { 2_000 } else { 200_000 };
    for arena in [chunks(), Arena::new(), Arena::huge()] {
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
        w.truncate(1000);
        w.shrink_to_fit();
        assert!(w.iter().zip(0..).all(|(&a, b)| a == b));
        assert_eq!(a.used_bytes(), 8000);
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
    assert_eq!(size_of::<crate::Room>(), 32);
}

//! Random steps on the types with no arena, over the real system, and the cases of [`Room`].

use std::alloc::{AllocError, Allocator, GlobalAlloc, Layout};
use std::ptr::NonNull;

use crate::model::{Model, Rng, STEPS};
use crate::{BLOCKS, Blocks, CollectKept, HUGE_BLOCKS, HugeBlocks, KBox, Kept, Room};

fn random_steps(a: impl Allocator, seed: u64, bits: usize, most: usize) {
    let mut model = Model::new(seed, bits, most);
    for _ in 0..STEPS {
        model.step(&a);
    }
    model.free_all(&a);
}

/// Risk 1 (a), for whole blocks: from 0 bytes to 8 MiB.
#[test]
fn random_steps_blocks() {
    random_steps(Blocks, 11, if cfg!(miri) { 18 } else { 23 }, 40);
}

#[test]
fn random_steps_huge_blocks() {
    random_steps(HugeBlocks, 12, if cfg!(miri) { 18 } else { 22 }, 40);
}

#[test]
fn random_steps_kept() {
    random_steps(Kept, 13, 15, 2_000);
}

/// A room against a `Vec` of the global allocator.
#[test]
fn random_steps_room() {
    const LIMIT: usize = if cfg!(miri) { 256 << 10 } else { 4 << 20 };
    let mut rng = Rng(14);
    let mut steps = 0;
    while steps < STEPS {
        let room = Room::kept(LIMIT).map_or_else(|| Room::new(LIMIT), Ok);
        let mut a = Vec::new_in(room.unwrap());
        let mut b = Vec::<u8>::new();
        let mut first = None;
        for _ in 0..1 + rng.below(2_000) {
            steps += 1;
            match rng.below(100) {
                0..80 => {
                    let add = [rng.next() as u8; 64];
                    let add = &add[..rng.below(65)];
                    let fits = a.len() + add.len() <= LIMIT / 2;
                    if a.try_reserve(add.len()).is_ok() {
                        a.extend_from_slice(add);
                        b.extend_from_slice(add);
                    } else {
                        assert!(!fits, "a vector of half the limit can double");
                    }
                }
                80..90 => {
                    let len = rng.below(a.len() + 1);
                    a.truncate(len);
                    b.truncate(len);
                }
                90..95 => a.shrink_to_fit(),
                95..98 => {
                    let more = rng.below(LIMIT);
                    let fits = a.len() + more <= LIMIT;
                    assert_eq!(a.try_reserve_exact(more).is_ok(), fits);
                }
                _ => assert_eq!(a[..], b[..]),
            }
            if !crate::ALONE && a.capacity() > 0 {
                assert_eq!(*first.get_or_insert(a.as_ptr()), a.as_ptr(), "it moved");
            }
        }
        assert_eq!(a[..], b[..]);
        if rng.one_in(2) {
            a.into_parts_with_allocator().3.keep(rng.below(2 * LIMIT));
        }
    }
}

#[test]
fn a_room_has_one_block() {
    let room = Room::new(100_000).unwrap();
    let layout = Layout::array::<u8>(70_000).unwrap();
    let block = room.allocate(layout).unwrap();
    assert_eq!(room.allocate(layout), Err(AllocError));
    assert!(allocator_api2::alloc::Allocator::allocate(&room, layout).is_err());
    // SAFETY: the block of the room, once.
    unsafe { room.deallocate(block.cast(), layout) };
    let page = Layout::from_size_align(10, 4096).unwrap();
    let block = room.allocate(page).unwrap();
    assert!(block.cast::<u8>().addr().get().is_multiple_of(4096));
    // SAFETY: as above.
    unsafe { room.deallocate(block.cast(), page) };
    // The limit is rounded up to 64 KiB, and no size above it works.
    for (size, works) in [
        (131_072, true),
        (131_073, false),
        (isize::MAX as usize, false),
    ] {
        let layout = Layout::array::<u8>(size).unwrap();
        let block = room.allocate(layout);
        assert_eq!(block.is_ok(), works);
        if let Ok(block) = block {
            // SAFETY: as above.
            unsafe { room.deallocate(block.cast(), layout) };
        }
    }
    assert!(Room::new(usize::MAX).is_err());
    assert!(Room::new(isize::MAX as usize).is_err());
}

/// A thread keeps one room, until `trim(0)` or its end.
#[test]
fn the_room_of_a_thread() {
    std::thread::spawn(|| {
        const MIB: usize = 1 << 20;
        // Miri needs minutes for all of the bytes.
        const LEN: usize = if cfg!(miri) { 3_000 } else { 3 * MIB };
        assert!(Room::kept(1).is_none());
        let mut text = Vec::with_capacity_in(3 * MIB, Room::new(8 * MIB).unwrap());
        text.resize(LEN, 5u8);
        let at = text.as_ptr().addr();
        text.into_parts_with_allocator().3.keep(MIB);
        assert!(Room::kept(9 * MIB).is_none(), "it is too small, so it goes");
        assert!(Room::kept(1).is_none());

        let mut text = Vec::with_capacity_in(3 * MIB, Room::new(8 * MIB).unwrap());
        text.resize(LEN, 5u8);
        text.into_parts_with_allocator().3.keep(MIB);
        let mut text = Vec::with_capacity_in(1, Room::kept(MIB).unwrap());
        text.resize(LEN, 6u8);
        assert!(text.iter().all(|&byte| byte == 6));
        text.into_parts_with_allocator().3.keep(MIB);
        let freed = crate::trim(0);
        assert!(
            crate::ALONE || freed >= MIB,
            "{freed} of the room at {at:#x}"
        );
        assert!(Room::kept(1).is_none());
        // This one goes with the thread.
        Room::new(MIB).unwrap().keep(0);
    })
    .join()
    .unwrap();
}

#[test]
fn the_helpers_of_kept() {
    let mut v = crate::kvec();
    v.push(String::from("a"));
    let w = crate::kvec_from(&v);
    assert_eq!((w.len(), w.capacity(), &w[0][..]), (1, 1, "a"));
    let squares = (0..100u32).map(|i| i * i).collect_kept();
    assert_eq!(squares[99], 9801);
    let table: KBox<[u32]> = squares.into_boxed_slice();
    let one: KBox<u64> = Box::new_in(7, Kept);
    assert_eq!((table.len(), *one), (100, 7));
}

/// The parent of an oxc arena: a `&'static dyn GlobalAlloc` that any thread may use.
#[test]
fn a_parent_for_an_arena() {
    let parents: [&'static (dyn GlobalAlloc + Sync); 2] = [&BLOCKS, &HUGE_BLOCKS];
    for parent in parents {
        for kib in [16, 64, 100, 3000] {
            let layout = Layout::from_size_align((kib << 10) - 16, 16).unwrap();
            // SAFETY: the size is not 0; one free for the last block.
            unsafe {
                let ptr = parent.alloc(layout);
                ptr.write_bytes(3, layout.size());
                let ptr = parent.realloc(ptr, layout, 5 * layout.size());
                assert_eq!(ptr.add(layout.size() - 1).read(), 3);
                let size = layout.size() / 3;
                let large = Layout::from_size_align(5 * layout.size(), 16).unwrap();
                let ptr = parent.realloc(ptr, large, size);
                assert_eq!(ptr.add(size - 1).read(), 3);
                parent.dealloc(ptr, Layout::from_size_align(size, 16).unwrap());
                parent.dealloc(std::ptr::null_mut(), layout);
            }
        }
    }
}

#[test]
fn blocks_have_whole_units() {
    let layout = Layout::array::<u8>(70_000).unwrap();
    let block: NonNull<[u8]> = Blocks.allocate(layout).unwrap();
    assert_eq!(block.len(), if crate::ALONE { 70_000 } else { 131_072 });
    // SAFETY: the block, once.
    unsafe { Blocks.deallocate(block.cast(), layout) };
}

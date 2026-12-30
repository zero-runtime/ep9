//! Tests of [`Text`]. Those of [`Room`] alone are in `src/tests.rs`.

use std::alloc::Allocator;

use super::*;
use crate::model::{Model, Rng, STEPS};

const MIB: usize = 1 << 20;

/// Runs in a thread of its own: a thread keeps a room.
fn in_a_thread(f: impl FnOnce() + Send + 'static) {
    std::thread::spawn(f).join().unwrap();
}

#[test]
fn random_steps_text() {
    let mut model = Model::new(15, if cfg!(miri) { 18 } else { 22 }, 40);
    for _ in 0..STEPS / 4 {
        model.step(&Text);
    }
    model.free_all(&Text);
}

/// Texts of random lengths against a `Vec` of the global allocator, also as units of 16 bits.
#[test]
fn random_texts() {
    let mut rng = Rng(16);
    for _ in 0..if cfg!(miri) { 12 } else { 600 } {
        let bits = if cfg!(miri) { 18 } else { 21 };
        let (len, wide_from) = (rng.size(bits), rng.size(bits));
        let (mut a, mut b) = (Vec::new_in(Text), Vec::new());
        while a.len() < len.min(wide_from) {
            let piece = vec![rng.next() as u8; rng.size(13)];
            a.extend_from_slice(&piece);
            b.extend_from_slice(&piece);
        }
        assert_eq!(a[..], b[..]);
        if len <= wide_from {
            a.shrink_to_fit();
            assert_eq!(a[..], b[..]);
            continue;
        }
        let more = rng.size(bits);
        let mut a = Text::widen(a, more);
        assert!(a.capacity() - a.len() >= more);
        let mut b: Vec<u16> = b.iter().map(|&byte| u16::from(byte)).collect();
        assert_eq!(a[..], b[..]);
        for _ in 0..rng.below(20) {
            let piece = vec![rng.next() as u16; rng.size(12)];
            a.extend_from_slice(&piece);
            b.extend_from_slice(&piece);
        }
        a.truncate(rng.below(a.len() + 1));
        b.truncate(a.len());
        a.shrink_to_fit();
        assert_eq!(a[..], b[..]);
    }
}

/// The two sides of the limit, and a size that is odd as bytes.
#[test]
fn the_limit_of_a_short_text() {
    in_a_thread(|| {
        for cap in [
            1,
            2,
            Text::SHORT - 1,
            Text::SHORT,
            Text::SHORT + 1,
            Text::SHORT + 2,
        ] {
            for len in [0, 1, cap / 2, cap] {
                let mut a = Vec::with_capacity_in(cap, Text);
                a.extend((0..len).map(|i| i as u8));
                assert_eq!(a.capacity(), cap);
                let a = Text::widen(a, 0);
                assert_eq!(a.len(), len);
                assert!(
                    a.iter()
                        .enumerate()
                        .all(|(i, &unit)| unit == u16::from(i as u8))
                );
            }
        }
    });
}

/// A text moves once, and the next one gets its room, also one of another kind.
#[test]
#[cfg_attr(miri, ignore = "each block is one of the global allocator")]
fn a_text_stays_in_its_room() {
    if ALONE {
        return;
    }
    in_a_thread(|| {
        let mut first = None;
        for round in 0..3 {
            let mut a = Vec::new_in(Text);
            while a.len() < 3 * MIB {
                a.extend_from_slice(&[round; 1000]);
                if a.capacity() > Text::SHORT {
                    assert_eq!(*first.get_or_insert(a.as_ptr()), a.as_ptr());
                }
            }
            let mut a = Text::widen(a, 5);
            assert_eq!(a.as_ptr().addr(), first.unwrap().addr());
            assert!(a.iter().all(|&unit| unit == u16::from(round)));
            a.resize(20 * MIB, 7);
            assert_eq!(a.as_ptr().addr(), first.unwrap().addr());
        }
        // Two at a time have two rooms.
        let a = Vec::<u8, _>::with_capacity_in(MIB, Text);
        let b = Vec::<u8, _>::with_capacity_in(MIB, Text);
        assert_ne!(a.as_ptr(), b.as_ptr());
    });
}

/// A block above the limit of the first room moves to a larger one. Nobody writes these pages.
#[test]
#[cfg_attr(miri, ignore = "2 GiB")]
#[cfg(target_pointer_width = "64")]
fn a_text_above_the_limit_moves() {
    if ALONE {
        return;
    }
    in_a_thread(|| {
        let mut a = Vec::new_in(Text);
        a.extend_from_slice(&[9u8; 100_000]);
        a.try_reserve_exact(Text::LIMIT - 200_000).unwrap();
        let at = a.as_ptr();
        if a.try_reserve_exact(Text::LIMIT).is_ok() {
            assert_ne!(at, a.as_ptr());
        }
        assert_eq!(a, [9; 100_000]);
    });
}

/// The room goes to the thread that frees the text.
#[test]
fn a_text_goes_to_another_thread() {
    let mut a = Vec::with_capacity_in(100_000, Text);
    a.extend_from_slice(b"from here");
    in_a_thread(move || {
        assert_eq!(a, b"from here");
        drop(a);
        let room = Room::kept(Text::LIMIT).expect("the room of the text");
        assert!(room.allocate(Layout::new::<u64>()).is_ok());
    });
}

#[test]
fn a_text_that_is_given_back_leaves_no_room() {
    in_a_thread(|| {
        for len in [0, 10, Text::SHORT, Text::SHORT + 1, 300_000] {
            let mut text = Vec::with_capacity_in(len, Text);
            text.resize(len, 1);
            Text::give_back(text);
            assert!(Room::kept(1).is_none(), "{len}");
        }
    });
}

/// The rule of [`Room::trim_kept`], in units of 64 KiB.
#[test]
fn a_room_goes_when_it_is_too_large() {
    in_a_thread(|| {
        let text = |units: usize| {
            drop(Vec::<u8, _>::with_capacity_in(
                units * UNIT - Text::HEAD,
                Text,
            ))
        };
        let is_kept = || match Room::kept(1) {
            Some(room) => {
                room.keep(Text::KEEP);
                true
            }
            None => false,
        };
        text(16);
        Room::trim_kept();
        assert!(is_kept(), "used since the last call");
        text(4);
        Room::trim_kept();
        assert!(is_kept(), "a quarter");
        text(3);
        Room::trim_kept();
        assert!(!is_kept(), "less than a quarter");
        text(3);
        Room::trim_kept();
        assert!(is_kept(), "what is gone does not count");
        Room::trim_kept();
        assert!(!is_kept(), "no text at all");
        // A text that is open at two calls has the room, and the size of the one before it still counts.
        text(16);
        Room::trim_kept();
        let open = Vec::<u8, _>::with_capacity_in(4 * UNIT - Text::HEAD, Text);
        Room::trim_kept();
        Room::trim_kept();
        drop(open);
        Room::trim_kept();
        assert!(is_kept());
        text(3);
        Room::trim_kept();
        assert!(!is_kept());
        // A text of more than the pages that stay counts as those.
        text(10 * Text::KEEP / UNIT);
        text(Text::KEEP / UNIT / 4);
        Room::trim_kept();
        text(Text::KEEP / UNIT / 4);
        Room::trim_kept();
        assert!(is_kept());
        crate::trim(0);
        assert!(!is_kept());
    });
}

/// Dropping a room (including from TLS `KEPT` at thread exit) must not take the pool lock: on Windows
/// `ExitProcess`, another thread may have been terminated while holding it.
#[test]
fn room_drop_does_not_lock_the_pool() {
    use std::sync::{Arc, Barrier};

    let ready = Arc::new(Barrier::new(2));
    let locked = Arc::new(Barrier::new(2));
    let (r, l) = (Arc::clone(&ready), Arc::clone(&locked));
    let worker = std::thread::spawn(move || {
        let live = Vec::<u8, _>::with_capacity_in(200_000, Room::new(MIB).unwrap());
        let kept = Vec::<u8, _>::with_capacity_in(200_000, Room::new(MIB).unwrap());
        kept.into_parts_with_allocator().3.keep(MIB);
        assert!(POOL.charge(UNIT, Outside::Rooms));
        r.wait();
        l.wait();
        // Both direct drop and TLS `KEPT` drop on thread exit run while the main thread holds `POOL`'s lock.
        POOL.uncharge(UNIT, Outside::Rooms);
        drop(live);
    });
    ready.wait();
    POOL.with_lock_for_test(|| {
        locked.wait();
        worker.join().unwrap();
    });
}

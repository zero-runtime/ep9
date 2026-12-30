//! When the free blocks of the pool of the process (`ep9_mem`, H41) go back to the system: in a wait of the
//! host, and at a garbage collection. One test in a process of its own, because the pool belongs to the
//! process.
//!
//! A build with debug assertions keeps no freed block, nor does one with the feature `check` of `ep9_mem`. So
//! there it is only a test that nothing is due.
#![forbid(unsafe_code)]

use ep9_mem::{Blocks, stats, trim_bytes};
use ep9_vm::{Isolate, IsolateConfig};

const MIB: usize = 1 << 20;

/// A job outside of the heap, as a compile: it frees a block of `bytes` bytes.
fn free_a_block(bytes: usize) {
    drop(Vec::<u8, _>::with_capacity_in(bytes, Blocks));
}

/// JS runs: it takes memory from the heap.
fn work(iso: &mut Isolate) {
    let text = "a text of the heap".repeat(10_000);
    let made = iso.with_cx(|cx| cx.new_string(&text).map(|_| ()));
    assert!(made.is_ok());
}

#[test]
fn free_blocks_go_back() {
    free_a_block(4 * MIB);
    let warm = ep9_mem::trim(0) > 0;
    assert!(!(warm && cfg!(debug_assertions)));
    let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    ep9_mem::trim(0);
    assert!(!iso.idle_trim_due(), "nothing is free");

    // In a wait: with no garbage collection, as the heap is small.
    free_a_block(4 * MIB);
    assert_eq!(iso.idle_trim_due(), warm);
    if warm {
        let before = iso.gc_stats().collections;
        iso.trim_idle();
        assert_eq!(iso.gc_stats().collections, before);
        assert_eq!((trim_bytes(), iso.idle_trim_due()), (0, false));
        assert_eq!(stats().free_warm, 0);
    }

    // Another isolate frees blocks while this one waits: no wait after the first one ends for them, or the
    // loop of this isolate would run without an end.
    iso.trim_idle();
    free_a_block(4 * MIB);
    assert!(!iso.idle_trim_due());
    work(&mut iso);
    assert_eq!(iso.idle_trim_due(), warm);
    iso.trim_idle();

    // Another thread takes the blocks between the question and the call: still no garbage collection.
    work(&mut iso);
    free_a_block(4 * MIB);
    if iso.idle_trim_due() {
        ep9_mem::trim(0);
        let before = iso.gc_stats().collections;
        iso.trim_idle();
        assert_eq!(iso.gc_stats().collections, before);
    }

    // A few small blocks are not worth it.
    work(&mut iso);
    free_a_block(MIB / 2);
    assert!(!iso.idle_trim_due());

    // With nothing due, the call is a request for a garbage collection.
    let before = iso.gc_stats().collections;
    iso.trim_idle();
    assert_eq!(iso.gc_stats().collections, before + 1);
    assert_eq!(trim_bytes(), 0);

    // At a garbage collection: the blocks that no job took since the one before.
    free_a_block(4 * MIB);
    iso.collect_garbage();
    assert_eq!(trim_bytes(), if warm { 4 * MIB } else { 0 });
    free_a_block(4 * MIB);
    iso.collect_garbage();
    assert_eq!(trim_bytes(), if warm { 4 * MIB } else { 0 });
    iso.collect_garbage();
    assert_eq!(trim_bytes(), 0);
}

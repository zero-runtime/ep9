//! The free blocks of the pool of the process (`ep9_mem`, H41) go back to the system at the second collection
//! in a row that finds them unused, of any kind. One test in a process of its own, because the pool belongs to
//! the process.
//!
//! A build with debug assertions keeps no freed block, nor does Miri, nor the feature `check` of `ep9_mem`. So
//! there it is only a test that the calls do no harm.
#![forbid(unsafe_code)]

use ep9_heap::{Heap, HeapConfig};
use ep9_mem::{Blocks, trim, trim_bytes};

const MIB: usize = 1 << 20;

/// A job outside of the heap, as a compile: it takes a block and frees it.
fn job() {
    drop(Vec::<u8, _>::with_capacity_in(4 * MIB, Blocks));
}

#[test]
fn free_blocks_go_at_the_second_collection() {
    job();
    let block = trim(0);
    assert!(block == 0 || block == 4 * MIB);
    let heap = Heap::new(HeapConfig::default()).unwrap();
    let kinds: [fn(&Heap); 2] = [Heap::collect_minor, Heap::collect];
    for first in kinds {
        for second in kinds {
            job();
            first(&heap);
            assert_eq!(trim_bytes(), block, "a job may come soon");
            // A job that takes the block between two collections keeps it.
            job();
            second(&heap);
            assert_eq!(trim_bytes(), block);
            first(&heap);
            assert_eq!(trim_bytes(), 0);
            second(&heap);
            assert_eq!(trim_bytes(), 0);
        }
    }
}

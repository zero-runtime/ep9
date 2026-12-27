//! `Heap::never_dies`: the GC policy does not count a large cell that lives as long as the heap.

use super::*;

/// The slots of a node of 320 KB, or of 9 KB under Miri (slow, and a small cage): a large object.
const LARGE: usize = if cfg!(miri) { 1_100 } else { 40_000 };

/// Only the GCs of the tests run in it: they read no stack, so a stale word keeps no cell.
fn gen_heap() -> Heap {
    test_heap(|c| {
        c.generational = true;
        c.huge_pages = false;
        c.initial_budget = 4 << 20;
    })
}

fn gc(heap: &Heap, minor: bool) {
    heap.collect_auto_with_words(minor, &[]);
    heap.finish_sweeping();
}

/// A new large cell in a strong root.
#[inline(never)]
fn rooted(heap: &Heap) -> CellPtr {
    let c = new_node(heap, 7, LARGE);
    heap.new_global(c.to_value());
    c
}

/// One heap keeps large cells for ever, the other one makes the same cells and drops them. The policy is the
/// same after each GC, whatever the kind of the GC.
#[test]
fn the_policy_does_not_see_them() {
    let (keeps, drops) = (gen_heap(), gen_heap());
    // 24 cells, 7.7 MB, at the end: counted, they would nearly double the budget.
    for minor in [true, true, false, true, false, false, true, true] {
        for _ in 0..3 {
            keeps.never_dies(rooted(&keeps));
            new_node(&drops, 7, LARGE);
        }
        for heap in [&keeps, &drops] {
            let small = new_node(heap, 1, 100);
            heap.new_global(small.to_value());
            gc(heap, minor);
        }
        assert_eq!(keeps.policy_state(), drops.policy_state(), "minor: {minor}");
        let marked = keeps.stats().last_marked_bytes;
        assert!(marked > 3 * 8 * LARGE, "it still marks them: {marked}");
    }
    keeps.verify().expect("verifier");
    assert!(keeps.stats().committed_bytes > 24 * 8 * LARGE);
    assert_eq!(keeps.policy_state().budget, 4 << 20);
}

/// A cell that is old already leaves the old bytes at once, and only once.
#[test]
fn an_old_cell_counts_no_more() {
    let heap = gen_heap();
    let c = rooted(&heap);
    gc(&heap, true);
    let before = heap.policy_state().old_bytes;
    assert!(before > 8 * LARGE);
    heap.never_dies(c);
    let after = heap.policy_state().old_bytes;
    assert!(after < 1 << 10, "{after} of {before}");
    heap.never_dies(c);
    new_node(&heap, 1, 100);
    for minor in [true, false] {
        gc(&heap, minor);
        assert_eq!(heap.policy_state().old_bytes, after, "minor: {minor}");
    }
    // It counts again for nobody else: a new large cell in the place of a dead one is a normal cell.
    let next = rooted(&heap);
    gc(&heap, false);
    assert!(heap.policy_state().old_bytes >= 8 * LARGE);
    assert_eq!((node_id(c), node_id(next)), (7, 7));
}

/// IDLE-TRIM: no GC gives their pages back, so an owner that waits gets no full GC because of them. The pages
/// of dead cells count as before.
#[test]
#[cfg_attr(miri, ignore = "30 MiB of allocations")]
fn an_idle_heap_gets_no_gc_for_them() {
    let heap = gen_heap();
    // 12.8 MB. The live bytes of the last major GC and the first budgets give a limit of 8 MiB.
    for _ in 0..40 {
        heap.never_dies(rooted(&heap));
    }
    gc(&heap, false);
    assert!(heap.stats().committed_bytes > heap.policy_state().major_limit);
    for round in 0..3 {
        // It works: a first budget of garbage.
        for i in 0..45_000 {
            new_node(&heap, i, 10);
        }
        assert!(!heap.idle_trim_due(), "{round}: {:?}", heap.policy_state());
        gc(&heap, true);
    }
    // 10 MB that a GC would give back.
    let dead: Vec<_> = (0..100_000)
        .map(|i| heap.new_global(new_node(&heap, i, 10).to_value()))
        .collect();
    gc(&heap, true);
    dead.into_iter().for_each(|g| heap.drop_global(g));
    assert!(heap.idle_trim_due(), "{:?}", heap.policy_state());
    heap.trim_idle();
    assert!(!heap.idle_trim_due());
}

/// A small cell counts as before.
#[test]
fn a_small_cell_stays_counted() {
    let heap = gen_heap();
    let c = new_node(&heap, 1, 100);
    heap.new_global(c.to_value());
    heap.never_dies(c);
    gc(&heap, false);
    assert_eq!(
        heap.policy_state().old_bytes,
        heap.stats().last_marked_bytes
    );
    assert!(heap.policy_state().old_bytes >= 800);
}

//! The policy of a job loop on a heap (quiet.rs has the tests of its rules): the GCs of
//! `Heap::quiet_point`, the growth of the budget, warm pages from turn to turn, and heaps where a
//! quiet point does nothing.
//!
//! ```text
//!   turn(n):  a rooted array of `n` nodes of 4 KB (live), then its root goes, then dead nodes
//!             ........................................ quiet_point (or none: the control)
//! ```

use std::hint::black_box;

use super::*;
use crate::layout::PAGE_SIZE;
use crate::quiet::YOUNG_GROWN;

const MIB: usize = 1 << 20;
/// 500 slots: 4,016 B, so 61 nodes fill a page.
const SLOTS: usize = 500;

fn gen_heap(tweak: impl FnOnce(&mut HeapConfig)) -> Heap {
    test_heap(|c| {
        c.generational = true;
        tweak(c);
    })
}

/// One turn: `live` nodes that live to the end of the creation loop, then `dead` nodes that die
/// at once. The array drops its nodes itself, so a stale word on the stack that names it (the scan
/// is conservative) keeps one cell, not 20 MB.
#[inline(never)]
fn turn(heap: &Heap, live: usize, dead: usize) {
    #[inline(never)]
    fn work(heap: &Heap, live: usize, dead: usize) {
        let root = heap.new_global(new_node(heap, 0, live).to_value());
        for i in 0..live {
            let n = new_node(heap, i as u32, SLOTS);
            let array = CellPtr::from_value(heap.global(root)).unwrap();
            store(heap, array, i, n.to_value());
        }
        let array = CellPtr::from_value(heap.global(root)).unwrap();
        for i in 0..live {
            store(heap, array, i, Value::UNDEFINED);
        }
        heap.drop_global(root);
        for i in 0..dead {
            black_box(new_node(heap, i as u32, SLOTS));
        }
    }
    work(heap, live, dead);
    clear_stack();
}

/// (collections, quiet collections, minor collections) so far.
fn gcs(heap: &Heap) -> (u64, u64, u64) {
    let s = heap.stats();
    (s.collections, s.quiet_collections, s.minor_collections)
}

/// A job loop: each turn allocates 40 MB, 20 MB of it alive together. The first turn has one
/// budget GC in its creation loop; from then on each turn has one GC, at its end, which marks
/// almost nothing. The turns use the same pages: no turn commits more than the first.
#[test]
#[cfg_attr(miri, ignore = "240 MB of allocations")]
fn a_job_loop_gets_one_gc_at_the_end_of_each_turn() {
    let heap = gen_heap(|_| {});
    heap.quiet_point(); // the job that starts the loop
    assert_eq!(gcs(&heap), (0, 0, 0));
    turn(&heap, 5_000, 5_000);
    assert_eq!(gcs(&heap), (1, 0, 1), "one budget GC");
    assert_eq!(heap.policy_state().budget, YOUNG_GROWN);
    heap.quiet_point();
    assert_eq!(
        gcs(&heap),
        (2, 1, 1),
        "a major GC frees what the first kept"
    );
    assert!(heap.stats().last_marked_bytes < MIB, "{:?}", heap.stats());
    heap.finish_sweeping();
    let committed = heap.stats().committed_bytes;
    for t in 2..7u64 {
        turn(&heap, 5_000, 5_000);
        assert_eq!(gcs(&heap).0, t, "no GC in turn {t}");
        heap.quiet_point();
        assert_eq!((gcs(&heap).0, gcs(&heap).1), (t + 1, t), "turn {t}");
        assert!(heap.stats().last_marked_bytes < MIB, "{:?}", heap.stats());
        assert_eq!(heap.policy_state().budget, YOUNG_GROWN);
        heap.finish_sweeping();
        let now = heap.stats().committed_bytes;
        assert!(
            now <= committed + 2 * PAGE_SIZE && now + 8 * PAGE_SIZE >= committed,
            "turn {t}: {now} bytes committed, {committed} after the first"
        );
    }
    heap.verify().expect("verifier");
}

/// A job loop that had one large turn and then has only small ones gives the warm pages back in
/// steps, although its budget stays grown: the page cap does not follow the floor of the growth.
#[test]
#[cfg_attr(miri, ignore = "440 MB of allocations")]
fn small_turns_after_a_large_one_give_the_pages_back() {
    let heap = gen_heap(|_| {});
    heap.quiet_point();
    turn(&heap, 5_000, 5_000);
    heap.quiet_point();
    heap.finish_sweeping();
    let burst = heap.stats().committed_bytes;
    assert!(burst > 32 * MIB, "{burst} bytes committed");
    let start = gcs(&heap);
    // Turns of 2 MB, all of it dead at the end: a quiet GC every 16 MiB.
    let mut turns = 0;
    while gcs(&heap).0 < start.0 + 24 {
        turn(&heap, 0, 500);
        heap.quiet_point();
        turns += 1;
        assert!(turns < 400, "{:?}", heap.stats());
    }
    heap.finish_sweeping();
    let (all, quiet, _) = gcs(&heap);
    assert_eq!(all - start.0, quiet - start.1, "every GC was quiet");
    assert_eq!(heap.policy_state().budget, YOUNG_GROWN);
    let now = heap.stats().committed_bytes;
    assert!(
        now < 24 * MIB,
        "{now} bytes committed, {burst} after the large turn"
    );
    heap.verify().expect("verifier");
}

/// The same program without a quiet point: the first budget is the floor all the time, so the
/// budget rules are the ones before this policy, and no GC is quiet.
#[test]
#[cfg_attr(miri, ignore = "120 MB of allocations")]
fn a_program_with_no_quiet_point_keeps_the_budget_rules() {
    let heap = gen_heap(|_| {});
    let new = heap.policy_state().quiet;
    for _ in 0..3 {
        turn(&heap, 5_000, 5_000);
        let p = heap.policy_state();
        assert_eq!(p.quiet.floor(), 8 * MIB);
        assert!(p.budget < YOUNG_GROWN, "{p:?}");
    }
    let (all, quiet, _) = gcs(&heap);
    assert!(all >= 4, "{all} GCs");
    assert_eq!(quiet, 0);
    assert_eq!(new.floor(), 8 * MIB);
    heap.verify().expect("verifier");
}

/// Quiet points with little allocation between them, and a loop whose cells die young: no GC
/// before the first budget is spent, and no growth.
#[test]
#[cfg_attr(miri, ignore = "40 MB of allocations")]
fn quiet_points_add_no_gc_below_the_first_budget() {
    let heap = gen_heap(|_| {});
    // 10,000 nodes of 4,016 B: 38.3 MiB, in jobs of 10.
    for _ in 0..1_000 {
        turn(&heap, 0, 10);
        heap.quiet_point();
        assert_eq!(heap.policy_state().budget, 8 * MIB);
    }
    // How many of them are quiet depends on the system: the first budget is the limit for both
    // kinds, so a GC is quiet only when the budget ends with the last cell of a job.
    let (all, _, _) = gcs(&heap);
    assert_eq!(all, 4, "38.3 MiB / 8 MiB");
}

/// A quiet point keeps what the roots reach, and frees the rest.
#[test]
fn a_quiet_gc_keeps_the_reachable_cells() {
    let heap = gen_heap(|c| {
        c.initial_budget = PAGE_SIZE;
        c.verify_after_gc = true;
    });
    let host = new_node(&heap, 1, 1);
    let g = heap.new_global(host.to_value());
    heap.collect_with_words(&[]);
    let mut dead = 0;
    for i in 0..3 {
        // One young cell that only the old host holds, and one dead cell.
        let young = new_node(&heap, 10 + i, 0);
        store(&heap, host, 0, young.to_value());
        dead = new_node(&heap, 99, 0).addr();
        let before = gcs(&heap);
        let mut n = 0;
        while heap.policy_state().allocated_since_gc < PAGE_SIZE {
            new_node(&heap, 100, SLOTS);
            n += 1;
            assert!(n < 1_000);
        }
        assert_eq!(gcs(&heap), before);
        heap.quiet_point();
        assert_eq!(gcs(&heap).1, before.1 + 1);
        let kept = CellPtr::from_value(slot(host, 0).get()).unwrap();
        assert_eq!(node_id(kept), 10 + i);
    }
    #[cfg(miri)] // no conservative scan there: the dead cell is dead for sure
    assert!(!heap.is_cell(dead));
    black_box(dead);
    heap.verify().expect("verifier");
    heap.drop_global(g);
}

/// Without S1 and under GC-stress a quiet point does nothing: the schedules stay as they are.
#[test]
fn no_quiet_gc_without_s1_or_under_gc_stress() {
    let s0 = test_heap(|c| c.initial_budget = PAGE_SIZE);
    let stress = gen_heap(|c| {
        c.initial_budget = PAGE_SIZE;
        c.gc_stress = 1_000_000;
    });
    for heap in [&s0, &stress] {
        let mut n = 0;
        while heap.policy_state().allocated_since_gc < PAGE_SIZE {
            black_box(new_node(heap, 1, SLOTS));
            n += 1;
            assert!(n < 1_000);
        }
        let state = heap.policy_state();
        heap.quiet_point();
        assert_eq!(gcs(heap), (0, 0, 0));
        assert_eq!(heap.policy_state(), state);
    }
}

/// Under `max_heap_bytes` the growth is at most a quarter of it, and a job loop that fits runs
/// without out-of-memory: turns of 10 MB, then turns of 40 MB (20 MB alive), which a budget of 12
/// MiB cannot hold. An explicit GC ends the growth and trims the warm pages.
#[test]
#[cfg_attr(miri, ignore = "250 MB of allocations")]
fn the_growth_under_a_heap_limit_and_its_end() {
    use crate::memory::MIN_CACHED_FREE_PAGES;
    let limit = 48 * MIB;
    let heap = gen_heap(|c| c.max_heap_bytes = limit);
    heap.quiet_point();
    for t in 0..10 {
        let (live, dead) = if t < 5 { (2_400, 300) } else { (5_000, 5_000) };
        turn(&heap, live, dead);
        let floor = heap.policy_state().quiet.floor();
        if t < 5 {
            assert_eq!(floor, limit / 4, "turn {t}");
        } else {
            assert!(floor <= limit / 4, "turn {t}: {floor}");
        }
        heap.quiet_point();
        assert!(heap.stats().committed_bytes <= limit);
    }
    heap.collect();
    heap.finish_sweeping();
    assert_eq!(heap.policy_state().quiet.floor(), 8 * MIB);
    assert!(heap.inner.borrow().mem.cached_pages() <= MIN_CACHED_FREE_PAGES);
    heap.verify().expect("verifier");
}

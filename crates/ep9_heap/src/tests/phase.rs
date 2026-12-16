//! GC phase stats (R35 F5; phase.rs): the switch is off by default, the record counts each GC
//! kind, the promoted bytes of a minor GC, the lazy sweep, and the switch changes no GC result.
//!
//! Every GC here is `collect_with_words(&[])` or `collect_minor_with_words(&[])`: precise roots
//! only, so two runs of one program give the same GCs. The allocations stay below the initial
//! budget, so no allocation starts a GC. Each test runs on its own thread (the record is per
//! thread) and turns the switch off at its end ([`Off`]).

use std::hint::black_box;

use super::*;
use crate::{GcKindStats, GcPhaseStats, GcStats, gc_phase_stats, set_gc_phase_stats};

/// Turns this thread's switch off when the test ends (also on a panic).
struct Off;

impl Drop for Off {
    fn drop(&mut self) {
        set_gc_phase_stats(false);
    }
}

/// A generational (S1) test heap: verify off, the concurrent sweeper off (unit tests).
fn gen_heap() -> Heap {
    test_heap(|c| c.generational = true)
}

/// Slots of a medium node: 16 + 8 x 100 = 816 bytes, above a line, so each one goes to the
/// overflow TLAB and 3 pages hold about 960 of them.
const MEDIUM_SLOTS: usize = 100;

/// Allocates `n` unrooted medium nodes in a frame of its own (no stack scan reads them here).
#[inline(never)]
fn medium_garbage(heap: &Heap, n: u32) {
    for i in 0..n {
        black_box(new_node(heap, 5000 + i, MEDIUM_SLOTS));
    }
}

/// Allocates `n` unrooted 2-slot nodes in a frame of its own.
#[inline(never)]
fn small_garbage(heap: &Heap, n: u32) {
    for i in 0..n {
        black_box(new_node(heap, 9000 + i, 2));
    }
}

/// A fixed program: 2 minor GCs and 1 major GC, each after some allocation (kept and dead
/// cells, a store into an old host), then dead medium nodes (an overflow page), a major GC and
/// one small allocation (a lazy sweep). Returns the stats at its end. Small, so that Miri runs
/// it 3 times in a few seconds.
fn program(heap: &Heap) -> GcStats {
    let root = new_node(heap, 1, 8);
    let g = heap.new_global(root.to_value());
    for round in 0..2u32 {
        for i in 0..4 {
            let n = new_node(heap, 100 + round * 10 + i, 2);
            store(heap, root, (round * 4 + i) as usize, n.to_value());
        }
        small_garbage(heap, 50);
        heap.collect_minor_with_words(&[]);
    }
    small_garbage(heap, 50);
    heap.collect_with_words(&[]);
    medium_garbage(heap, 40);
    heap.collect_with_words(&[]);
    assert!(heap.unswept_pages() >= 2, "{:?}", heap.stats());
    black_box(heap.alloc(LEAF, 24).expect("a leaf"));
    heap.finish_sweeping();
    heap.drop_global(g);
    heap.stats()
}

/// T1: on a new thread the switch is off, and GCs, allocations and a lazy sweep add nothing.
#[test]
fn phase_stats_are_off_by_default() {
    std::thread::spawn(|| {
        assert_eq!(gc_phase_stats(), GcPhaseStats::ZERO);
        let heap = gen_heap();
        let st = program(&heap);
        assert_eq!(st.collections, 4);
        assert_eq!(gc_phase_stats(), GcPhaseStats::ZERO);
        // `set_gc_phase_stats(false)` on a switch that is off changes nothing.
        set_gc_phase_stats(false);
        heap.collect_minor_with_words(&[]);
        assert_eq!(gc_phase_stats(), GcPhaseStats::ZERO);
    })
    .join()
    .expect("the test thread");
}

/// T2: 2 minor GCs and 1 major GC: the count of each kind, the marked bytes against the heap
/// counters, the phase sums against the pause, no promoted bytes in a major GC.
#[test]
fn phase_stats_count_each_kind() {
    let _off = Off;
    let heap = gen_heap();
    let root = new_node(&heap, 1, 8);
    let g = heap.new_global(root.to_value());
    set_gc_phase_stats(true);
    let c0 = heap.stats().collections;
    // [minor, major]
    let mut marked = [0u64; 2];
    for (i, minor) in [true, false, true].into_iter().enumerate() {
        let n = new_node(&heap, 10 + i as u32, 2);
        store(&heap, root, i, n.to_value());
        small_garbage(&heap, 30);
        if minor {
            heap.collect_minor_with_words(&[]);
        } else {
            heap.collect_with_words(&[]);
        }
        let s = heap.stats();
        assert_eq!(s.last_minor, minor);
        marked[usize::from(!minor)] += s.last_marked_bytes as u64;
    }
    let st = gc_phase_stats();
    assert!(st.on);
    assert_eq!((st.minor.gcs, st.major.gcs), (2, 1));
    assert_eq!(st.minor.gcs + st.major.gcs, heap.stats().collections - c0);
    assert_eq!([st.minor.marked_bytes, st.major.marked_bytes], marked);
    assert!(
        st.minor.marked_bytes > 0 && st.major.marked_bytes > 0,
        "{st:?}"
    );
    assert_eq!(st.major.promoted_bytes, 0);
    assert!(
        st.minor.young_bytes > 0 && st.major.young_bytes > 0,
        "{st:?}"
    );
    for k in [st.minor, st.major] {
        assert!(k.phase_ns.iter().sum::<u64>() <= k.pause_ns, "{k:?}");
        assert!(k.max_pause_ns <= k.pause_ns, "{k:?}");
    }
    // The clock runs (Miri's clock is virtual: no time check there).
    #[cfg(not(miri))]
    assert!(st.minor.pause_ns + st.major.pause_ns > 0, "{st:?}");
    heap.drop_global(g);
}

/// T3: the promoted bytes of a minor GC: at least the young cells the roots hold, at most the
/// marked bytes; a minor GC with no allocation since the last one promotes nothing.
#[test]
fn phase_stats_promoted_bytes() {
    const N: u32 = 40;
    const M: u32 = 60;
    let _off = Off;
    let heap = gen_heap();
    set_gc_phase_stats(true);
    let kept: Vec<_> = (0..N)
        .map(|i| heap.new_global(new_node(&heap, i, 2).to_value()))
        .collect();
    small_garbage(&heap, M);
    heap.collect_minor_with_words(&[]);
    let st = gc_phase_stats();
    let node = (NODE_HEADER + 2 * 8) as u64;
    assert_eq!(st.minor.gcs, 1);
    assert!(st.minor.promoted_bytes >= u64::from(N) * node, "{st:?}");
    assert!(st.minor.promoted_bytes <= st.minor.marked_bytes, "{st:?}");
    assert!(
        st.minor.young_bytes >= u64::from(N + M) * node,
        "the young bytes count every allocated cell: {st:?}"
    );

    heap.collect_minor_with_words(&[]);
    let st2 = gc_phase_stats();
    assert_eq!(st2.minor.gcs, 2);
    assert_eq!(st2.minor.promoted_bytes, st.minor.promoted_bytes);
    assert_eq!(st2.minor.young_bytes, st.minor.young_bytes);
    assert_eq!(st2.major, GcKindStats::default());
    for g in kept {
        heap.drop_global(g);
    }
}

/// Fills 2+ pages with dead medium nodes, runs a major GC (every small page then waits for
/// its lazy sweep), and allocates one small cell. Returns the lazy pages of the record and the
/// pages that waited.
fn lazy_steps(heap: &Heap) -> (u64, usize) {
    medium_garbage(heap, 700);
    assert!(heap.stats().small_pages >= 3, "{:?}", heap.stats());
    heap.collect_with_words(&[]);
    let queued = heap.unswept_pages();
    assert_eq!(queued, heap.stats().small_pages);
    black_box(heap.alloc(LEAF, 24).expect("a leaf"));
    (gc_phase_stats().lazy_sweep_pages, queued)
}

/// T4: the allocation after a GC sweeps queued pages lazily: the record counts them with the
/// switch on, and not with it off.
#[test]
#[cfg_attr(miri, ignore = "slow under Miri: 6 pages of cells")]
fn phase_stats_lazy_sweep() {
    let _off = Off;
    set_gc_phase_stats(true);
    let heap = test_heap(|_| {});
    let (pages, queued) = lazy_steps(&heap);
    assert!((1..=queued as u64).contains(&pages), "{pages} of {queued}");
    let st = gc_phase_stats();
    assert_eq!(st.major.gcs, 1);
    #[cfg(not(miri))]
    assert!(st.lazy_sweep_ns > 0, "{st:?}");
    drop(heap);

    // Off: the same steps on a new heap add nothing.
    set_gc_phase_stats(true);
    set_gc_phase_stats(false);
    let heap = test_heap(|_| {});
    let (pages, queued) = lazy_steps(&heap);
    assert!(queued >= 3);
    assert_eq!(pages, 0);
    assert_eq!(gc_phase_stats(), GcPhaseStats::ZERO);
}

/// T5: one program on fresh heaps of this thread, once with the switch off and once on: the
/// heap counters at the end are equal, so the switch changes no GC result.
#[test]
fn phase_stats_change_no_gc_result() {
    let _off = Off;
    set_gc_phase_stats(false);
    let off = program(&gen_heap());
    set_gc_phase_stats(true);
    let on = program(&gen_heap());
    let rec = gc_phase_stats();
    assert_eq!(off, on);
    assert_eq!(rec.minor.gcs + rec.major.gcs, on.collections);
    assert_eq!((rec.minor.gcs, rec.major.gcs), (2, 2));
    assert!(rec.lazy_sweep_pages >= 1, "{rec:?}");
}

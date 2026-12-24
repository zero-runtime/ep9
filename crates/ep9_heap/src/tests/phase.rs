//! GC phase stats (R35 F5; phase.rs): the switch is off by default, the record counts each GC
//! kind, the promoted bytes of a minor GC, the lazy sweep (from the queue and from a concurrent
//! sweep job), and the switch changes no GC result and no GC policy state.
//!
//! Every GC here is `collect_with_words` or `collect_minor_with_words` with no pointer in the
//! words: precise roots only, so two runs of one program give the same GCs. The allocations
//! stay below the initial budget, so no allocation starts a GC. Each test runs on its own
//! thread (the record is per thread) and turns the switch off at its end ([`Off`]).

use std::hint::black_box;
use std::time::{Duration, Instant};

use super::*;
use crate::heap::PolicyState;
use crate::layout::PAGE_CELL_BYTES;
use crate::parallel::test_controls;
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
fn medium_garbage(heap: &Heap, n: u32, slots: usize) {
    for i in 0..n {
        black_box(new_node(heap, 5000 + i, slots));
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
/// cells, a store into an old host), then dead medium nodes (an overflow page more), a major GC and
/// one small allocation (a lazy sweep). Returns the stats at its end and the GC policy state
/// after each GC and at the end. Small, so that Miri runs it 3 times in a few seconds.
fn program(heap: &Heap) -> (GcStats, Vec<PolicyState>) {
    let mut policy = Vec::new();
    let root = new_node(heap, 1, 8);
    let g = heap.new_global(root.to_value());
    for round in 0..2u32 {
        for i in 0..4 {
            let n = new_node(heap, 100 + round * 10 + i, 2);
            store(heap, root, (round * 4 + i) as usize, n.to_value());
        }
        small_garbage(heap, 50);
        heap.collect_minor_with_words(&[]);
        policy.push(heap.policy_state());
    }
    small_garbage(heap, 50);
    heap.collect_with_words(&[]);
    policy.push(heap.policy_state());
    // 312 KB: more than the free run of the page with the small cells.
    medium_garbage(heap, 39, 1000);
    heap.collect_with_words(&[]);
    policy.push(heap.policy_state());
    assert!(heap.unswept_pages() >= 2, "{:?}", heap.stats());
    black_box(heap.alloc(LEAF, 24).expect("a leaf"));
    heap.finish_sweeping();
    policy.push(heap.policy_state());
    heap.drop_global(g);
    (heap.stats(), policy)
}

/// T1: on a new thread the switch is off, and GCs, allocations and a lazy sweep add nothing.
#[test]
fn phase_stats_are_off_by_default() {
    std::thread::spawn(|| {
        assert_eq!(gc_phase_stats(), GcPhaseStats::ZERO);
        let heap = gen_heap();
        let (st, _) = program(&heap);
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
/// counters, the phase sums equal to the pause, the longest pause, the roots phase, the
/// promoted bytes below the marked bytes (the last minor GC traces the old root again), no
/// promoted bytes in a major GC.
#[test]
fn phase_stats_count_each_kind() {
    let _off = Off;
    let heap = gen_heap();
    let root = new_node(&heap, 1, 8);
    let g = heap.new_global(root.to_value());
    // Words with no pointer for the conservative scan: the roots phase takes some time.
    let words = vec![0usize; 2048];
    set_gc_phase_stats(true);
    let c0 = heap.stats().collections;
    // [minor, major]
    let mut marked = [0u64; 2];
    let mut max_pause = [0u64; 2];
    for (i, minor) in [true, false, true].into_iter().enumerate() {
        let n = new_node(&heap, 10 + i as u32, 2);
        store(&heap, root, i, n.to_value());
        small_garbage(&heap, 30);
        let before = gc_phase_stats();
        if minor {
            heap.collect_minor_with_words(&words);
        } else {
            heap.collect_with_words(&words);
        }
        let s = heap.stats();
        assert_eq!(s.last_minor, minor);
        let k = usize::from(!minor);
        marked[k] += s.last_marked_bytes as u64;
        let after = gc_phase_stats();
        let pause = if minor {
            after.minor.pause_ns - before.minor.pause_ns
        } else {
            after.major.pause_ns - before.major.pause_ns
        };
        max_pause[k] = max_pause[k].max(pause);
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
    // GC 3 traces the old root again (the store of round 2 logged it): marked, not promoted.
    assert!(
        st.minor.promoted_bytes < st.minor.marked_bytes,
        "the root traced again is not promoted: {st:?}"
    );
    assert!(st.minor.promoted_bytes > 0, "{st:?}");
    assert!(
        st.minor.young_bytes > 0 && st.major.young_bytes > 0,
        "{st:?}"
    );
    // One clock: the phase times add up to the pause exactly; the longest pause is the
    // largest pause of the kind.
    for (k, max) in [(st.minor, max_pause[0]), (st.major, max_pause[1])] {
        assert_eq!(k.phase_ns.iter().sum::<u64>(), k.pause_ns, "{k:?}");
        assert_eq!(k.max_pause_ns, max, "{k:?}");
    }
    // The clock runs, and each GC takes time (Miri's clock is virtual, and Miri does not scan
    // the words: no time check there).
    #[cfg(not(miri))]
    {
        assert!(
            st.minor.max_pause_ns < st.minor.pause_ns,
            "2 minor GCs: {st:?}"
        );
        for k in [st.minor, st.major] {
            assert!(
                k.phase_ns[crate::GcPhase::Roots as usize] > 0,
                "the roots phase: {k:?}"
            );
        }
    }
    heap.drop_global(g);
}

/// T3: the promoted bytes of a minor GC: exactly the young cells the roots hold (precise
/// roots, no old host); a minor GC with no allocation since the last one promotes nothing.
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
    // The globals are the only roots, and no old host is traced again: the GC marks and
    // promotes exactly the N kept nodes.
    assert_eq!(st.minor.promoted_bytes, u64::from(N) * node, "{st:?}");
    assert_eq!(st.minor.marked_bytes, u64::from(N) * node, "{st:?}");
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
    medium_garbage(heap, 700, MEDIUM_SLOTS);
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
/// heap counters at the end and the GC policy state after each GC are equal, so the switch
/// changes no GC result.
#[test]
fn phase_stats_change_no_gc_result() {
    let _off = Off;
    set_gc_phase_stats(false);
    let (off, off_policy) = program(&gen_heap());
    set_gc_phase_stats(true);
    let (on, on_policy) = program(&gen_heap());
    let rec = gc_phase_stats();
    assert_eq!(off, on);
    assert_eq!(off_policy, on_policy, "the GC policy state after each GC");
    assert_eq!(rec.minor.gcs + rec.major.gcs, on.collections);
    assert_eq!((rec.minor.gcs, rec.major.gcs), (2, 2));
    assert!(rec.lazy_sweep_pages >= 1, "{rec:?}");
}

/// T7: a concurrent sweep job. The allocations after the GC sweep pages of the job on this
/// thread (`Inner::sweep_from_job`) until the job ends: the record counts those pages, and
/// with the pages of the sweeper thread they are every page of the job. Which thread takes a
/// page is a race; the sum is not. 16 pages, so this thread takes some.
#[test]
#[cfg_attr(miri, ignore = "no concurrent sweep under Miri")]
fn phase_stats_lazy_sweep_from_a_job() {
    let _off = Off;
    set_gc_phase_stats(true);
    let heap = test_heap(|_| {});
    let per_page = (PAGE_CELL_BYTES / (NODE_HEADER + 8 * MEDIUM_SLOTS)) as u32;
    medium_garbage(&heap, 16 * per_page, MEDIUM_SLOTS);
    test_controls::with_helpers(2, || {
        test_controls::with_sweeper(1, false, || heap.collect_with_words(&[]))
    });
    assert!(heap.sweeping_concurrently(), "no concurrent sweep");
    assert_eq!(heap.unswept_pages(), 0, "every page is in the job");
    // The job holds every small page of the GC; only this thread changes the page count.
    let pages = heap.stats().small_pages as u64;
    assert!(pages >= 16, "{pages} pages");
    // The first allocation sweeps pages of the job here (every page that is left, as no page
    // is recyclable). Then wait (at most 10 s) until the sweeper thread is done with its
    // pages: the next hole that an allocation takes ends the job.
    black_box(heap.alloc(LEAF, 24).expect("a leaf"));
    if heap.sweeping_concurrently() {
        assert!(
            heap.wait_for_sweeper(),
            "the sweeper thread did not end in 10 s"
        );
    }
    // At most 200,000 small cells (below the budget: no GC) and 60 s.
    let t0 = Instant::now();
    let mut n = 0u32;
    while heap.sweeping_concurrently() {
        assert!(
            n < 200_000 && t0.elapsed() < Duration::from_secs(60),
            "the job did not end: {n} cells, {:?}",
            t0.elapsed()
        );
        black_box(heap.alloc(LEAF, 24).expect("a leaf"));
        n += 1;
    }
    let st = gc_phase_stats();
    assert_eq!(heap.stats().collections, 1, "no GC ended the job");
    assert_eq!(
        st.lazy_sweep_pages + heap.sweeper_pages(),
        pages,
        "this thread's pages and the sweeper's: {st:?}"
    );
}

/// T8: a minor GC that keeps one full overflow page of young nodes (above 3/4 of the young
/// bytes: the nursery policy's high survival), then a minor and a major GC. With the switch
/// off and on the GC policy state after each GC is the same (the switch reads the policy's
/// inputs before the GC and must not change them).
#[test]
#[cfg_attr(miri, ignore = "slow under Miri: a page of medium nodes")]
fn phase_stats_change_no_gc_policy() {
    fn steps(heap: &Heap) -> Vec<PolicyState> {
        let per_page = (PAGE_CELL_BYTES / (NODE_HEADER + 8 * MEDIUM_SLOTS)) as u32;
        let kept: Vec<_> = (0..per_page)
            .map(|i| heap.new_global(new_node(heap, i, MEDIUM_SLOTS).to_value()))
            .collect();
        let mut policy = Vec::new();
        heap.collect_minor_with_words(&[]);
        policy.push(heap.policy_state());
        small_garbage(heap, 50);
        heap.collect_minor_with_words(&[]);
        policy.push(heap.policy_state());
        heap.collect_with_words(&[]);
        policy.push(heap.policy_state());
        for g in kept {
            heap.drop_global(g);
        }
        policy
    }
    let _off = Off;
    set_gc_phase_stats(false);
    let off = steps(&gen_heap());
    set_gc_phase_stats(true);
    let on = steps(&gen_heap());
    assert!(
        off[0].high_survival,
        "the first minor GC keeps most young bytes: {off:?}"
    );
    assert_eq!(off, on, "the GC policy state after each GC");
    let rec = gc_phase_stats();
    assert_eq!((rec.minor.gcs, rec.major.gcs), (2, 1));
}

//! A heap whose pages hold a few old cells each: what keeps such pages few.
//!
//! ```text
//!   round n   about 200 KB of dead medium cells, one that lives (it goes old), a minor GC
//!   before    each round takes a fresh page for the overflow TLAB: n pages of 256 KiB
//!   now       SPARSE-PAGES: the overflow TLAB goes on in the pages that it has
//!             SPARSE-MAJOR: if the pages grow all the same, the next GC is major
//!             TURN-GC:      an event loop has the GC between two turns
//!             IDLE-TRIM:    a loop that waits gives its pages back
//! ```
//!
//! The GCs of the first two parts read no stack (`collect_auto_with_words`), so a stale word keeps
//! no cell and the page counts are exact.

use std::hint::black_box;

use super::*;
use crate::layout::{PAGE_CELL_BYTES, PAGE_SIZE};
use crate::parallel::test_controls::{with_helpers, with_sweeper};
use crate::{GcStats, GlobalHandle};

const MIB: usize = 1 << 20;
/// A medium node of 1,616 bytes.
const SLOTS: usize = 200;
const NODE_BYTES: usize = NODE_HEADER + 8 * SLOTS;

fn gen_heap(tweak: impl FnOnce(&mut HeapConfig)) -> Heap {
    test_heap(|c| {
        c.generational = true;
        c.huge_pages = false;
        tweak(c);
    })
}

#[inline(never)]
fn garbage(heap: &Heap, bytes: usize) {
    for i in 0..bytes / NODE_BYTES {
        black_box(new_node(heap, i as u32, SLOTS));
    }
}

fn root(heap: &Heap, slots: usize) -> GlobalHandle {
    heap.new_global(new_node(heap, 0, slots).to_value())
}

fn minor(heap: &Heap) {
    heap.collect_auto_with_words(true, &[]);
}

fn bits(v: Value) -> u64 {
    v.to_bits()
}

fn swept(heap: &Heap) -> GcStats {
    heap.finish_sweeping();
    heap.stats()
}

/// The heap of a server: each GC finds one medium cell that a request still holds.
#[test]
fn old_medium_cells_of_many_gcs_share_pages() {
    // The garbage of one round needs one page more than the live cells.
    old_medium_cells(3, minor);
}

/// The same with the sweeper thread: the search takes the pages of the thread's job. A page that the
/// thread still holds is not taken, so how many fresh pages come depends on its speed (4 to 9 pages on a
/// busy machine; 200 when the search does not look at the job).
#[test]
#[cfg_attr(miri, ignore = "the sweeper thread does not end")]
fn old_medium_cells_share_pages_that_the_sweeper_thread_swept() {
    old_medium_cells(40, |heap| {
        with_helpers(2, || with_sweeper(1, false, || minor(heap)));
        assert!(heap.sweeping_concurrently(), "a GC with a sweep job");
    });
}

/// At most `spare` pages more than the live cells fill.
fn old_medium_cells(spare: usize, minor: impl Fn(&Heap)) {
    let rounds = if cfg!(miri) { 6 } else { 200 };
    let heap = gen_heap(|_| {});
    let mut kept = Vec::new();
    for _ in 0..rounds {
        garbage(&heap, 100 << 10);
        kept.push(root(&heap, SLOTS));
        garbage(&heap, 100 << 10);
        minor(&heap);
    }
    let s = swept(&heap);
    assert_eq!(s.collections, s.minor_collections, "no major GC: {s:?}");
    // The live cells fill 1.3 pages.
    let least = (rounds * NODE_BYTES).div_ceil(PAGE_CELL_BYTES);
    assert!(
        s.small_pages <= least + spare,
        "{} pages for {rounds} old cells",
        s.small_pages
    );
    for g in &kept {
        let c = CellPtr::from_value(heap.global(*g)).unwrap();
        assert_eq!(node_slots(c), SLOTS);
    }
    heap.verify().expect("verifier");
}

/// The overflow TLAB takes only free lines: no cell of a page that it shares is written.
#[test]
fn a_shared_page_keeps_its_old_cells() {
    let heap = gen_heap(|_| {});
    let n = if cfg!(miri) { 40 } else { 600 };
    let mut kept = Vec::new();
    for i in 0..n {
        // Every 12th cell lives: 19 KB of free lines between two of them.
        let c = new_node(&heap, i, SLOTS);
        if i % 12 == 0 {
            store(&heap, c, 0, Value::int32(i as i32));
            kept.push((i, heap.new_global(c.to_value())));
        }
    }
    minor(&heap);
    let pages = swept(&heap).small_pages;
    for i in 0..n / 2 {
        let c = new_node(&heap, 7_000_000 + i, SLOTS);
        for k in 0..SLOTS {
            store(&heap, c, k, Value::int32(-1));
        }
    }
    assert_eq!(heap.stats().small_pages, pages, "no fresh page");
    for (i, g) in kept {
        let c = CellPtr::from_value(heap.global(g)).unwrap();
        assert_eq!(
            (node_id(c), slot(c, 0).bits()),
            (i, bits(Value::int32(i as i32)))
        );
        assert!((1..SLOTS).all(|k| slot(c, k).bits() == bits(Value::UNDEFINED)));
    }
    heap.verify().expect("verifier");
}

/// A page whose free runs are all short stays for the small cells: the overflow TLAB takes a fresh
/// page, and looks at the page only once per GC cycle.
#[test]
fn a_page_with_short_runs_is_not_for_medium_cells() {
    let heap = gen_heap(|_| {});
    let n = (PAGE_CELL_BYTES / NODE_BYTES) as u32;
    let kept: Vec<_> = (0..n)
        .filter_map(|i| {
            let c = new_node(&heap, i, SLOTS);
            (i % 6 == 0).then(|| heap.new_global(c.to_value()))
        })
        .collect();
    minor(&heap);
    assert_eq!(swept(&heap).small_pages, 1);
    let page_of = |c: CellPtr| c.addr() / PAGE_SIZE;
    let first = page_of(CellPtr::from_value(heap.global(kept[0])).unwrap());
    assert_ne!(page_of(new_node(&heap, 0, SLOTS)), first);
    assert_eq!(page_of(new_node(&heap, 0, 2)), first, "a small cell");
    heap.verify().expect("verifier");
}

/// About one page of dead medium cells with one live cell of 272 bytes in every 13.7 KB. No small cell
/// asks for a hole, and no run is long enough for the overflow TLAB: the next round takes new pages.
fn sparse_page(heap: &Heap) -> Vec<GlobalHandle> {
    (0..17)
        .map(|_| {
            let g = root(heap, 32);
            garbage(heap, 8 * (NODE_BYTES + 64));
            g
        })
        .collect()
}

/// Pages with old cells that all live: the heap cannot shrink. It gets a major GC each time that it
/// has grown by half, not one after the other.
#[test]
#[cfg_attr(miri, ignore = "hundreds of pages")]
fn a_sparse_heap_that_cannot_shrink_gets_few_major_gcs() {
    const BUDGET: usize = 2 * PAGE_SIZE;
    let heap = gen_heap(|c| c.initial_budget = BUDGET);
    let mut kept = Vec::new();
    let mut majors = Vec::new();
    for round in 0..120u32 {
        kept.append(&mut sparse_page(&heap));
        let major = heap.policy_state().next_major;
        heap.collect_auto_with_words(!major, &[]);
        if major {
            majors.push((round, swept(&heap).small_pages));
        }
    }
    let s = swept(&heap);
    assert!(s.small_pages > 60, "the heap is sparse: {s:?}");
    assert!(
        s.last_marked_bytes < MIB && !majors.is_empty() && majors.len() <= 14,
        "{majors:?} {s:?}"
    );
    // Each one came after a growth by half (the first: after the pages of four budgets).
    for w in majors.windows(2) {
        assert!(w[1].1 * 10 >= w[0].1 * 13, "{majors:?}");
    }
    heap.verify().expect("verifier");
}

/// The same pages, but the old cells die: the major GC gives the pages back, so the heap stays small
/// although its old bytes never reach the major limit.
#[test]
#[cfg_attr(miri, ignore = "hundreds of pages")]
fn a_sparse_heap_of_dead_old_cells_stays_small() {
    const BUDGET: usize = 2 * PAGE_SIZE;
    let heap = gen_heap(|c| c.initial_budget = BUDGET);
    let mut most = 0;
    let mut majors = 0;
    for _ in 0..300 {
        let young = sparse_page(&heap);
        let p = heap.policy_state();
        assert!(p.old_bytes < p.major_limit, "{p:?}");
        majors += u32::from(p.next_major);
        heap.collect_auto_with_words(!p.next_major, &[]);
        for g in young {
            heap.drop_global(g);
        }
        most = most.max(swept(&heap).small_pages);
    }
    assert!(
        most <= 24 && majors >= 5,
        "{most} pages, {majors} major GCs"
    );
}

/// One turn of an event loop: `bytes` of garbage, one cell that lives until the turn ends.
#[inline(never)]
fn turn(heap: &Heap, bytes: usize) {
    let g = root(heap, SLOTS);
    garbage(heap, bytes);
    heap.drop_global(g);
}

/// Runs `n` turns with the hook of the event loop; gives the GCs that ran inside a turn.
fn turns(heap: &Heap, n: usize, bytes: usize) -> u64 {
    let mut inside = 0;
    for _ in 0..n {
        let before = heap.stats().collections;
        turn(heap, bytes);
        inside += heap.stats().collections - before;
        clear_stack();
        if heap.end_turn() {
            heap.collect_between_turns();
        }
    }
    inside
}

/// Every budget GC of a loop with turns of 20 KB, 300 KB or 3 MB runs between two turns: none of them
/// keeps a cell of a turn, and the heap has no old bytes.
#[test]
#[cfg_attr(miri, ignore = "8 MiB of allocations per GC")]
fn the_gcs_of_an_event_loop_run_between_its_turns() {
    for (bytes, n) in [(20 << 10, 2_200), (300 << 10, 150), (3 * MIB, 16)] {
        let heap = gen_heap(|_| {});
        heap.set_gc_at_polls(true);
        assert_eq!(turns(&heap, n, bytes), 0, "a GC in a turn of {bytes} bytes");
        let s = heap.stats();
        assert!((3..=9).contains(&s.collections), "{bytes}: {s:?}");
        assert_eq!(s.quiet_collections, s.collections);
        assert!(heap.policy_state().old_bytes < 64 << 10, "{s:?}");
        assert!(swept(&heap).small_pages < 48, "{bytes}: {s:?}");
    }
}

/// A turn that allocates more than the budget has its GCs inside; nothing is due after a turn that
/// leaves room for the next one, and nothing at all under GC-stress.
#[test]
#[cfg_attr(miri, ignore = "8 MiB of allocations per GC")]
fn no_gc_between_turns_when_the_next_turn_fits() {
    let heap = gen_heap(|_| {});
    assert!(turns(&heap, 2, 20 * MIB) >= 4);
    let heap = gen_heap(|_| {});
    turn(&heap, 5 * MIB);
    assert!(!heap.end_turn(), "less than three quarters of the budget");
    turn(&heap, MIB * 5 / 4);
    assert!(
        !heap.end_turn(),
        "6.3 MiB, and a turn of 1.3 MiB fits once more"
    );
    turn(&heap, MIB / 2);
    assert!(
        !heap.end_turn(),
        "6.8 MiB, and a turn of 0.5 MiB fits twice"
    );
    turn(&heap, MIB * 9 / 10);
    assert!(heap.end_turn(), "7.7 MiB: the next turn passes the budget");
    let heap = gen_heap(|c| c.gc_stress = 1 << 30);
    turn(&heap, 9 * MIB);
    assert!(!heap.end_turn());
}

/// A host that calls no hook has each budget GC where it was: at the end of the budget, in a turn, and none
/// of them is a quiet one. The question of an idle host changes nothing.
#[test]
#[cfg_attr(miri, ignore = "60 MiB of allocations")]
fn a_host_without_the_hooks_has_its_gcs_at_the_end_of_the_budget() {
    let heap = gen_heap(|_| {});
    let budget = heap.policy_state().budget;
    // The bytes handed out up to the last GC: from there the counter of the policy starts again. A count at
    // the end of a turn alone is up to one hole off, and a hole can be a page.
    let at_gc = || (heap.stats().allocated_bytes as usize) - heap.policy_state().allocated_since_gc;
    let (mut last, mut at) = (heap.stats(), 0);
    for _ in 0..600 {
        turn(&heap, 100 << 10);
        let s = heap.stats();
        if s.collections > last.collections {
            let since = at_gc() - at;
            // The GC comes when the next cell does not fit any more; the hole before it may pass the end.
            assert!(
                since + NODE_BYTES > budget && since <= budget + PAGE_SIZE,
                "{since} of {budget}"
            );
            assert_eq!(heap.policy_state().budget, budget);
            (last, at) = (s, at_gc());
        }
        heap.idle_trim_due();
    }
    assert!(last.collections >= 5, "{last:?}");
    assert_eq!(last.quiet_collections, 0, "{last:?}");
}

/// A loop with long turns, each with up to 3 MiB alive. What a GC marks is its pause: with the hook of the
/// event loop, and without it, no GC marks more than what is alive where it runs, and that is nothing
/// between two turns. The hook gives at most one GC more for each turn. (The biggest GCs of the two runs
/// are no measure: each run meets the end of its budgets at other steps of a turn.)
#[test]
#[cfg_attr(miri, ignore = "hundreds of MiB of allocations")]
fn long_turns_have_no_longer_gcs_with_the_hook() {
    let run = |hook: bool| {
        let heap = gen_heap(|_| {});
        heap.set_gc_at_polls(true);
        let (mut most, mut gcs) = (0, 0);
        // `alive`: the cells that the turn holds now. Some more may hang on stale words of the stack.
        let mut see = |alive: usize| {
            let s = heap.stats();
            if s.collections > gcs {
                (most, gcs) = (most.max(s.last_marked_bytes), s.collections);
                let bound = (alive + 16) * NODE_BYTES;
                assert!(s.last_marked_bytes <= bound, "{hook} {alive}: {s:?}");
            }
        };
        for _ in 0..30 {
            let mut live = Vec::new();
            for _ in 0..48 {
                live.extend((0..(64 << 10) / NODE_BYTES).map(|_| root(&heap, SLOTS)));
                garbage(&heap, 200 << 10);
                see(live.len());
            }
            live.into_iter().for_each(|g| heap.drop_global(g));
            clear_stack();
            if hook && heap.end_turn() {
                heap.collect_between_turns();
            }
            see(0);
        }
        (most, gcs)
    };
    let (without, with) = (run(false), run(true));
    assert!(without.0 > MIB, "the case needs GCs in a turn: {without:?}");
    assert!(with.1 <= without.1 + 30, "{without:?} {with:?}");
}

/// IDLE-TRIM: due once for each time that the heap has worked, only for a heap of more than two first
/// budgets with little alive, and a full GC then gives the pages back.
#[test]
#[cfg_attr(miri, ignore = "20 MiB of allocations")]
fn an_idle_heap_gives_its_pages_back_once() {
    let heap = gen_heap(|c| c.initial_budget = 4 * MIB);
    assert!(!heap.idle_trim_due(), "a new heap");
    turn(&heap, 3 * MIB);
    assert!(!heap.idle_trim_due(), "a small heap");
    minor(&heap);
    let rooted = |heap: &Heap| -> Vec<_> {
        (0..3 * MIB / NODE_BYTES)
            .map(|_| root(heap, SLOTS))
            .collect()
    };
    // Cells that die old: 9 MiB of them, and no GC finds more than 3 MiB alive.
    let burst = |heap: &Heap| {
        for _ in 0..3 {
            let live = rooted(heap);
            minor(heap);
            live.into_iter().for_each(|g| heap.drop_global(g));
        }
    };
    burst(&heap);
    clear_stack();
    assert!(heap.idle_trim_due(), "{:?}", heap.policy_state());
    heap.trim_idle();
    assert!(heap.stats().committed_bytes < 5 * MIB, "{:?}", heap.stats());
    assert!(!heap.idle_trim_due(), "once");
    burst(&heap);
    assert!(heap.idle_trim_due(), "it worked again");
    heap.trim_idle();
    // Much alive at the last major GC: the next one would mark as much.
    let heap = gen_heap(|c| c.initial_budget = 4 * MIB);
    for _ in 0..3 {
        rooted(&heap);
    }
    heap.collect_auto_with_words(false, &[]);
    for _ in 0..2 {
        rooted(&heap);
        minor(&heap);
    }
    garbage(&heap, 5 * MIB);
    let p = heap.policy_state();
    assert!(p.major_limit > 16 * MIB && p.old_bytes < 16 * MIB, "{p:?}");
    assert!(heap.stats().committed_bytes > p.major_limit, "{p:?}");
    assert!(!heap.idle_trim_due(), "{p:?}");
    // Much old, and no major GC has seen it: all of it may be alive.
    let heap = gen_heap(|c| c.initial_budget = 4 * MIB);
    for n in 1..=6 {
        rooted(&heap);
        minor(&heap);
        let p = heap.policy_state();
        assert_eq!(p.major_limit, 8 * MIB);
        let due = p.old_bytes <= 16 * MIB && heap.stats().committed_bytes > p.major_limit;
        assert_eq!(heap.idle_trim_due(), due, "{p:?}");
        assert_eq!(due, (3..=5).contains(&n), "{n}: {p:?}");
    }
}

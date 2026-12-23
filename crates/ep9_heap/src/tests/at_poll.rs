//! The budget GC at a poll of the owner (`Heap::set_gc_at_polls`, `PollGc`): the request, the
//! bound without a poll, the GCs that never wait, and the units until the next poll.

use std::hint::black_box;

use super::*;
use crate::heap::units_to_trigger;
use crate::layout::PAGE_SIZE;

/// The first budget of these heaps: the bound (a sixteenth) is 2 pages.
const BUDGET: usize = 32 * PAGE_SIZE;
/// 61 slots: 504 B.
const SLOTS: usize = 61;

fn polled(tweak: impl FnOnce(&mut HeapConfig)) -> Heap {
    let heap = test_heap(|c| {
        c.generational = true;
        c.initial_budget = BUDGET;
        tweak(c);
    });
    heap.set_gc_at_polls(true);
    heap
}

/// Allocates `cells` dead nodes.
fn garbage(heap: &Heap, cells: usize) {
    for i in 0..cells {
        black_box(new_node(heap, i as u32, SLOTS));
    }
}

/// Allocates dead nodes until `end`, which must come before 4 budgets.
fn garbage_until(heap: &Heap, mut end: impl FnMut() -> bool) {
    for i in 0..4 * BUDGET / 504 {
        black_box(new_node(heap, i as u32, SLOTS));
        if end() {
            return;
        }
    }
    panic!("4 budgets are spent: {:?}", heap.policy_state());
}

#[test]
#[cfg_attr(miri, ignore = "8 MiB of allocations")]
fn a_budget_gc_waits_for_the_poll_and_runs_once() {
    let heap = polled(|_| {});
    for n in 0..4 {
        assert!(!heap.gc_asked());
        heap.collect_asked();
        assert_eq!(heap.stats().collections, n, "no GC without a request");
        garbage_until(&heap, || heap.gc_asked());
        assert_eq!(heap.stats().collections, n, "the GC waits");
        let (young, budget) = (
            heap.policy_state().allocated_since_gc,
            heap.policy_state().budget,
        );
        assert!(
            young.abs_diff(budget) <= 2 * PAGE_SIZE,
            "asked at the trigger: {young} of {budget}"
        );
        heap.collect_asked();
        assert_eq!(heap.stats().collections, n + 1);
    }
    assert!(heap.stats().last_minor, "the kind of the budget GC");
}

#[test]
#[cfg_attr(miri, ignore = "8 MiB of allocations")]
fn without_a_poll_the_gc_runs_in_place_after_a_sixteenth_more() {
    let heap = polled(|_| {});
    let at = |heap: &Heap| {
        let mut young = 0;
        garbage_until(heap, || {
            let now = heap.policy_state().allocated_since_gc;
            let ran = now < young;
            young = young.max(now);
            ran
        });
        young
    };
    for n in 1..4 {
        let young = at(&heap);
        assert_eq!(heap.stats().collections, n);
        assert!(!heap.gc_asked(), "the GC in place answers the request");
        // The count takes a page at once.
        assert!(
            young > BUDGET + PAGE_SIZE && young <= BUDGET + BUDGET / 16 + PAGE_SIZE,
            "{young} bytes with a budget of {BUDGET}"
        );
    }
    heap.set_gc_at_polls(false);
    let young = at(&heap);
    assert!(
        young <= BUDGET + PAGE_SIZE,
        "{young}: no wait without polls"
    );
}

/// A cell of more than a page does not wait, also when it fits in the bound (2 pages).
#[test]
#[cfg_attr(miri, ignore = "8 MiB of allocations")]
fn a_large_cell_does_not_wait() {
    let heap = polled(|_| {});
    let near = |heap: &Heap| heap.policy_state().allocated_since_gc > BUDGET - PAGE_SIZE / 2;
    for (bytes, waits) in [(PAGE_SIZE / 2, true), (PAGE_SIZE + PAGE_SIZE / 4, false)] {
        garbage_until(&heap, || near(&heap));
        assert!(!heap.gc_asked(), "{:?}", heap.policy_state());
        let before = heap.stats().collections;
        new_node(&heap, 0, bytes / 8);
        assert_eq!(heap.gc_asked(), waits, "{bytes}");
        assert_eq!(heap.stats().collections, before + u64::from(!waits));
        heap.collect();
    }
}

#[test]
#[cfg_attr(miri, ignore = "8 MiB of allocations")]
fn every_other_gc_answers_the_request() {
    let heap = polled(|_| {});
    let runs: [fn(&Heap); 3] = [Heap::collect, Heap::collect_minor, |h| {
        h.set_gc_at_polls(true)
    }];
    for (i, run) in runs.into_iter().enumerate() {
        garbage_until(&heap, || heap.gc_asked());
        run(&heap);
        assert!(!heap.gc_asked(), "case {i}");
        let n = heap.stats().collections;
        heap.collect_asked();
        assert_eq!(heap.stats().collections, n, "case {i}: twice");
    }
}

/// The commit limit is below the bound: the GC runs where the memory ends, with a request open.
#[test]
#[cfg_attr(miri, ignore = "8 MiB of allocations")]
fn no_memory_does_not_wait() {
    let heap = polled(|c| c.max_heap_bytes = BUDGET + PAGE_SIZE / 2);
    garbage(&heap, 4 * BUDGET / 504);
    assert!(heap.stats().collections >= 3, "{:?}", heap.stats());
}

/// GC-stress collects at the same allocations with and without polls.
#[test]
fn gc_stress_does_not_wait() {
    for every in [1, 3] {
        let counts = [false, true].map(|on| {
            let heap = test_heap(|c| {
                c.generational = true;
                c.gc_stress = every;
            });
            heap.set_gc_at_polls(on);
            let at: Vec<u64> = (0..30)
                .map(|i| {
                    black_box(new_node(&heap, i, SLOTS));
                    assert!(!heap.gc_asked());
                    assert_eq!(heap.poll_units(10_000), 10_000);
                    heap.stats().collections
                })
                .collect();
            at
        });
        assert_eq!(counts[0], counts[1]);
        assert_eq!(counts[1][29], u64::from(30 / every));
    }
}

#[test]
fn the_units_end_right_after_the_trigger() {
    let mib = 1 << 20;
    // (left, rate) -> units of 16,000: a full period adds 1,000 to the quotient.
    for (left, rate, units) in [
        (8 * mib, mib, 16_000),
        (mib, mib, 16_000),
        (0, 0, 16_000),
        (mib / 2, mib, 9_000),
        (mib / 16, mib, 2_000),
        (0, mib, 1_000),
        (mib - 1, mib, 16_000),
        (0, usize::MAX, 1_000),
    ] {
        assert_eq!(units_to_trigger(16_000, left, rate), units, "{left} {rate}");
    }
    assert_eq!(units_to_trigger(1, 0, 1), 1, "never 0");
}

/// A program that allocates at one speed and polls: every GC runs at a poll, close to the
/// trigger, though a full period allocates 5 MB.
#[test]
#[cfg_attr(miri, ignore = "80 MB of allocations")]
fn a_steady_program_polls_right_after_the_trigger() {
    let heap = polled(|_| {});
    let (mut at_polls, mut periods) = (0, 0);
    while at_polls < 10 {
        let units = heap.poll_units(10_000);
        assert!((1..=10_000).contains(&units));
        periods += 1;
        garbage(&heap, units as usize);
        if heap.gc_asked() {
            heap.collect_asked();
            at_polls += 1;
        }
    }
    let in_place = heap.stats().collections - at_polls;
    // The first period of a heap has no speed yet.
    assert!(
        in_place <= 1,
        "{in_place} GCs in place, {at_polls} at polls"
    );
    assert!(periods <= 60, "{periods} polls for 10 GCs");
}

/// A poll that is no place for a GC: 32 polls after one unit, then a sixteenth of the period, but
/// each 64th period is full. So a long phase with no loop and no allocation pays little, and its
/// calls are sampled.
#[test]
#[cfg_attr(miri, ignore = "8 MiB of allocations")]
fn polls_that_run_no_gc_come_again_soon() {
    let heap = polled(|_| {});
    assert_eq!(heap.poll_units(10_000), 10_000);
    garbage_until(&heap, || heap.gc_asked());
    for _ in 0..32 {
        assert_eq!(heap.poll_units(10_000), 1);
    }
    for _ in 0..3 {
        for _ in 0..63 {
            assert_eq!(heap.poll_units(10_000), 625);
        }
        assert_eq!(heap.poll_units(10_000), 10_000);
    }
    assert!(heap.gc_asked(), "the request stays");
    heap.collect_asked();
    assert_eq!(heap.poll_units(10_000), 10_000);
}

/// A program allocates until the trigger is near, then never again: no GC comes, so only the polls
/// can find out. The periods are full again after 63 short ones, and stay full.
#[test]
#[cfg_attr(miri, ignore = "8 MiB of allocations")]
fn the_periods_are_full_again_when_the_allocation_ends() {
    let heap = polled(|_| {});
    assert_eq!(heap.poll_units(10_000), 10_000);
    // Three quarters of the budget in the first period: the rest is a third of that.
    garbage(&heap, BUDGET / 4 * 3 / 504);
    for _ in 0..63 {
        let units = heap.poll_units(10_000);
        assert!((3_000..5_000).contains(&units), "{units}");
    }
    for _ in 0..100 {
        assert_eq!(heap.poll_units(10_000), 10_000);
    }
    assert!(!heap.gc_asked() && heap.stats().collections == 0);
}

/// The budget gets smaller than the bytes of one period (the old cells died), and a GC ends each
/// period: none of them measures a new speed, but each 64th one is full.
#[test]
#[cfg_attr(miri, ignore = "30 MiB of allocations")]
fn each_64th_period_is_full_when_every_period_has_a_gc() {
    let heap = polled(|_| {});
    let kept = heap.new_global(new_node(&heap, 0, 20 << 17).to_value());
    heap.collect_with_words(&[]);
    let budget = heap.policy_state().budget;
    assert!(budget > 2 * BUDGET, "{budget}");
    assert_eq!(heap.poll_units(10_000), 10_000);
    garbage(&heap, BUDGET / 4 * 5 / 504);
    assert_eq!(heap.poll_units(10_000), 10_000);
    heap.drop_global(kept);
    heap.collect_with_words(&[]);
    assert_eq!(heap.policy_state().budget, BUDGET);
    for _ in 0..3 {
        for _ in 0..63 {
            let units = heap.poll_units(10_000);
            assert!((8_000..9_000).contains(&units), "{units}");
            heap.collect_with_words(&[]);
        }
        assert_eq!(heap.poll_units(10_000), 10_000);
        heap.collect_with_words(&[]);
    }
}

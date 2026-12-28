//! What a heap keeps from GC to GC, and what a new large cell holds.
//!
//! | Part | Rule |
//! |---|---|
//! | [`crate::Heap::fix_root_range`] | a minor GC skips a range that its owner has filled, once a GC visited it; every other GC visits it |
//! | LARGE-KEEP (memory/kept.rs) | the large objects that an automatic GC freed keep their pages for the next large objects, for some GCs or until a trim |
//! | HUGE-GROUP (memory/group.rs) | small pages come 8 at a time, and the heap still commits no more than the program fills before the next GC |
//! | STR-FILL ([`crate::Heap::set_raw_text`]) | the text of a new cell of a raw text kind that is not from the TLAB is not written; all other words hold `undefined` |

use core::ptr::NonNull;
use std::panic::{AssertUnwindSafe, catch_unwind};

use ep9_value::Value;

use super::*;
use crate::layout::{MAX_SMALL_SIZE, PAGE_SIZE};
use crate::memory::{GROUPS_FROM, KEPT_CYCLES, MAX_KEPT_LARGE};
use crate::{RootId, RootStrength};

/// Raw text: word0, the byte count at +8, then bytes.
const TEXT: KindId = KindId::new(33).unwrap();

fn text_size(c: CellPtr) -> usize {
    // SAFETY: the tests write the count right after the allocation.
    16 + unsafe { c.field::<u64>(8).read() } as usize
}

fn heap(checked: bool) -> Heap {
    let heap = test_heap(|c| {
        c.generational = true;
        c.verify_after_gc = checked;
    });
    heap.register_kind(
        TEXT,
        CellKind {
            name: "test-text",
            size: CellSize::Dynamic(text_size),
            trace: leaf_trace,
        },
    )
    .unwrap();
    heap
}

fn node(heap: &Heap, slots: usize) -> CellPtr {
    let c = heap.alloc(NODE, NODE_HEADER + 8 * slots).unwrap();
    // SAFETY: the new cell has its meta word at +8.
    unsafe { c.field::<u64>(8).write(slots as u64) };
    c
}

/// A cell of [`TEXT`] with `len` bytes, not written.
fn text(heap: &Heap, len: usize) -> CellPtr {
    let c = heap.alloc(TEXT, 16 + len).unwrap();
    // SAFETY: as in `node`.
    unsafe { c.field::<u64>(8).write(len as u64) };
    c
}

fn word(c: CellPtr, at: usize) -> u64 {
    // SAFETY: the callers read inside the live cell.
    unsafe { c.field::<u64>(at).read() }
}

/// The words `from..to` of `c` are all `bits`. Miri is slow, so it reads each 97th word only.
fn all_words(c: CellPtr, (from, to): (usize, usize), bits: u64) -> bool {
    let step = if cfg!(miri) { 97 } else { 1 };
    (from..to).step_by(step).all(|i| word(c, 8 * i) == bits)
}

/// `n` undefined slots for [`range`]. A test makes them before its heap, so the heap goes first.
fn slots(n: usize) -> Box<[Slot]> {
    (0..n).map(|_| Slot::new(Value::UNDEFINED)).collect()
}

/// Makes `slots` a strong root range of `heap`.
fn range(heap: &Heap, slots: &[Slot]) -> RootId {
    // SAFETY: the slots hold Values, and they live longer than the heap ([`slots`]).
    unsafe { heap.add_root_range(NonNull::from(slots), RootStrength::Strong) }
}

const UNDEFINED: u64 = Value::UNDEFINED.to_bits();

// ---- fixed root ranges ----------------------------------------------------------------------

#[test]
fn a_fixed_range_keeps_its_cells_in_every_gc() {
    for checked in [false, true] {
        let slots = slots(3);
        let heap = heap(checked);
        let id = range(&heap, &slots);
        slots[0].init(node(&heap, 1).to_value());
        // A GC while the owner still fills the range: the first cell gets old, the next is young.
        heap.collect_minor_with_words(&[]);
        slots[1].init(node(&heap, 1).to_value());
        // SAFETY: no store into the slots comes after this.
        assert!(unsafe { heap.fix_root_range(id) });
        let cells = [slots[0].bits() as usize, slots[1].bits() as usize];
        for minor in [true, true, false, true, true, false, false, true] {
            let dead = node(&heap, 1).addr();
            if minor {
                heap.collect_minor_with_words(&[]);
            } else {
                heap.collect_with_words(&[]);
            }
            heap.finish_sweeping();
            assert!(cells.iter().all(|&c| heap.is_cell(c)), "{minor}");
            assert!(!heap.is_cell(dead));
            heap.verify().expect("the heap is sound");
        }
        assert!(heap.remove_root(id));
        heap.collect_with_words(&[]);
        heap.finish_sweeping();
        assert!(cells.iter().all(|&c| !heap.is_cell(c)), "no root any more");
    }
}

/// The skip is real: a store that breaks the contract is lost in a plain minor GC, and a GC that
/// verifies finds it.
#[test]
fn a_store_after_fix_breaks_the_contract() {
    for checked in [false, true] {
        let slots = slots(2);
        let heap = heap(checked);
        let id = range(&heap, &slots);
        // SAFETY: the store below breaks the contract on purpose; no test reads the freed cell.
        assert!(unsafe { heap.fix_root_range(id) });
        heap.collect_minor_with_words(&[]);
        let young = node(&heap, 1);
        slots[0].init(young.to_value());
        let gc = catch_unwind(AssertUnwindSafe(|| heap.collect_minor_with_words(&[])));
        if checked {
            let e = gc.expect_err("the verifier finds it");
            let e = e.downcast::<String>().expect("a message");
            assert!(e.contains("a store after fix_root_range"), "{e}");
        } else {
            gc.expect("a plain GC checks nothing");
            heap.finish_sweeping();
            assert!(!heap.is_cell(young.addr()), "the range was skipped");
        }
        slots[0].init(Value::UNDEFINED);
    }
}

/// Before the first GC after `fix_root_range`, the range may hold young cells: it is visited.
#[test]
fn the_first_minor_gc_visits_a_fixed_range() {
    let slots = slots(1);
    let heap = heap(false);
    let id = range(&heap, &slots);
    heap.collect_minor_with_words(&[]);
    let c = node(&heap, 1);
    slots[0].init(c.to_value());
    // SAFETY: no store into the slots comes after this.
    assert!(unsafe { heap.fix_root_range(id) });
    heap.collect_minor_with_words(&[]);
    heap.finish_sweeping();
    assert!(heap.is_cell(c.addr()));
}

#[test]
fn only_a_strong_range_can_be_fixed() {
    let slots = slots(1);
    let heap = heap(false);
    let id = range(&heap, &slots);
    // SAFETY: the slots live longer than the heap; `fix_root_range` refuses each of these.
    unsafe {
        let weak = heap.add_root_range(NonNull::from(&*slots), RootStrength::Weak);
        assert!(!heap.fix_root_range(weak));
        assert!(!heap.fix_root_range(heap.add_root_source(|_| {})));
        assert!(heap.fix_root_range(id));
        assert!(!heap.fix_root_range(id), "it is fixed already");
        assert!(heap.remove_root(id));
        assert!(!heap.fix_root_range(id));
    }
}

/// The young cells of a fixed range are on a list for the next GC. They leave it with their range: the
/// slots can be freed after that.
#[test]
fn a_removed_range_leaves_no_young_slot() {
    for minor in [true, false] {
        let heap = heap(true);
        let old = slots(3);
        let id = range(&heap, &old);
        let cells = [(); 3].map(|()| node(&heap, 1));
        for (s, c) in old.iter().zip(cells) {
            s.init(c.to_value());
        }
        let other = slots(1);
        let kept = node(&heap, 1);
        other[0].init(kept.to_value());
        let id2 = range(&heap, &other);
        // SAFETY: no store into the slots comes after this, and the second range is removed before
        // its slots go.
        assert!(unsafe { heap.fix_root_range(id) && heap.fix_root_range(id2) });
        assert!(heap.remove_root(id));
        drop(old);
        if minor {
            heap.collect_minor_with_words(&[]);
        } else {
            heap.collect_with_words(&[]);
        }
        heap.finish_sweeping();
        assert!(cells.iter().all(|c| !heap.is_cell(c.addr())), "{minor}");
        assert!(heap.is_cell(kept.addr()), "{minor}");
        assert!(heap.remove_root(id2) && !heap.remove_root(id2));
    }
}

/// A fixed range with old and young cells: a minor GC keeps both kinds, and a verify between the fix
/// and the GC changes nothing.
#[test]
fn a_fixed_range_of_old_and_young_cells() {
    let slots = slots(40);
    let heap = heap(false);
    let id = range(&heap, &slots);
    for s in slots.iter().step_by(2) {
        s.init(node(&heap, 1).to_value());
    }
    heap.collect_minor_with_words(&[]);
    for s in slots.iter().skip(1).step_by(4) {
        s.init(node(&heap, 1).to_value());
    }
    // SAFETY: no store into the slots comes after this.
    assert!(unsafe { heap.fix_root_range(id) });
    heap.verify().expect("the heap is sound");
    for _ in 0..3 {
        heap.collect_minor_with_words(&[]);
        heap.finish_sweeping();
        let live = |s: &Slot| s.bits() == UNDEFINED || heap.is_cell(s.bits() as usize);
        assert!(slots.iter().all(live));
    }
}

// ---- the page groups ------------------------------------------------------------------------

/// The groups that can still be one huge page.
fn huge(heap: &Heap) -> usize {
    heap.inner.borrow().mem.huge_groups()
}

fn used(heap: &Heap) -> usize {
    heap.inner.borrow().mem.used_bytes()
}

/// Allocates medium cells, which stay alive, until the heap has taken a new page for them. They take a
/// page of the lazy sweep only if it has a long free run.
fn next_page(heap: &Heap) {
    let before = used(heap);
    while used(heap) == before {
        heap.new_global(node(heap, 100).to_value());
    }
}

/// A heap that takes groups, and has filled the pages that come alone with live cells.
fn filled(budget: usize) -> Heap {
    let heap = test_heap(|c| {
        c.huge_pages = true;
        c.initial_budget = budget;
    });
    while used(&heap) < GROUPS_FROM {
        assert_eq!(huge(&heap), 0);
        next_page(&heap);
    }
    heap
}

/// The program must fill a group before the next GC, so the GC budget needs room for all of it.
#[test]
#[cfg_attr(miri, ignore = "needs more than the stand-in reservation")]
fn no_group_at_the_end_of_the_gc_budget() {
    for (budget, groups) in [(9 << 20, 0), (11 << 20, 1), (13 << 20, 2)] {
        let heap = filled(budget);
        while heap.stats().collections == 0 {
            next_page(&heap);
            let most = used(&heap) + if groups == 0 { 0 } else { 2 << 20 };
            assert!(committed(&heap) <= most, "a group that nobody fills");
        }
        assert_eq!(huge(&heap), groups, "budget {budget}");
    }
}

/// While a sweep is open or its pages have room, the program may soon get old pages back.
#[test]
#[cfg_attr(miri, ignore = "needs more than the stand-in reservation")]
fn no_group_before_the_pages_of_the_last_sweep_are_full() {
    let test = |concurrent: bool| {
        let heap = filled(256 << 20);
        // One full group more: the search for a run does not sweep all of these pages at once.
        while huge(&heap) == 0 || committed(&heap) > used(&heap) {
            next_page(&heap);
        }
        heap.collect_with_words(&[]);
        let open = |heap: &Heap| {
            let (queued, _) = heap.queued_and_recyclable();
            (queued > 0, heap.sweeping_concurrently())
        };
        assert_eq!(open(&heap), (!concurrent, concurrent));
        next_page(&heap);
        assert_eq!(open(&heap), (!concurrent, concurrent), "still open");
        assert_eq!((huge(&heap), committed(&heap)), (1, used(&heap)));
        // The sweep is done, and the end of some page is free.
        heap.finish_sweeping();
        assert!(heap.queued_and_recyclable().1 > 0);
        next_page(&heap);
        assert_eq!((huge(&heap), committed(&heap)), (1, used(&heap)));
        // Small cells fill the ends of the pages. Then the next page comes with a group.
        while heap.queued_and_recyclable().1 > 0 {
            heap.new_global(node(&heap, 1).to_value());
        }
        next_page(&heap);
        assert_eq!(huge(&heap), 2);
        assert_eq!(committed(&heap), used(&heap) + 7 * PAGE_SIZE);
    };
    test(false);
    #[cfg(not(miri))]
    crate::parallel::test_controls::with_helpers(1, || {
        crate::parallel::test_controls::with_sweeper(1, false, || test(true));
    });
}

/// The most committed bytes of a program that keeps every 5th node, over some GC cycles, with a
/// verify after each GC. `groups`: HUGE-GROUP on.
fn most_committed(groups: bool, limit: usize) -> usize {
    let heap = test_heap(|c| {
        c.generational = true;
        c.verify_after_gc = true;
        c.huge_pages = groups;
        c.initial_budget = 6 << 20;
        c.max_heap_bytes = limit;
    });
    let roots = heap.scratch_roots();
    let (mut most, mut most_huge) = (0, 0);
    let mut kept = Vec::new();
    for i in 0..300_000 {
        let c = node(&heap, 20);
        if i % 5 == 0 {
            roots.push(c.to_value());
            kept.push(c.addr());
        }
        if i % 128 == 0 {
            most = most.max(committed(&heap));
            most_huge = most_huge.max(huge(&heap));
        }
    }
    assert!(heap.stats().collections >= 3);
    assert_eq!(most_huge > 0, groups);
    assert!(kept.iter().all(|&a| heap.is_cell(a)));
    heap.verify().expect("the heap is sound");
    most
}

#[test]
#[cfg_attr(miri, ignore = "needs more than the stand-in reservation")]
fn page_groups_do_not_raise_the_peak() {
    let (single, groups) = (
        most_committed(false, usize::MAX),
        most_committed(true, usize::MAX),
    );
    // A group is full before the next GC, so the peak is the same but for the place of the cells.
    let bound = single + (1 << 20);
    assert!(groups <= bound, "{groups} with groups, {single} without");
    // A limit of a little more than the program needs is enough with groups too.
    let limit = single + single / 8;
    assert!(most_committed(true, limit) <= limit);
}

/// LARGE-HUGE: a large cell whose bytes are all written at once starts at a multiple of 2 MiB and gets huge
/// pages. A cell that has to be zero gets none, because the program may never touch most of it. A heap
/// without huge pages has none at all, and where the OS gives none the cell takes the lowest free place.
#[test]
#[cfg_attr(miri, ignore = "needs more than the stand-in reservation")]
fn a_long_cell_that_is_written_at_once_gets_huge_pages() {
    const HUGE: usize = 2 << 20;
    const SIZE: usize = 5 << 20;
    for (config, os) in [(false, true), (true, false), (true, true)] {
        crate::memory::HUGE_PAGES.set(os);
        let on = config && os;
        let heap = test_heap(|c| {
            c.huge_pages = config;
            c.initial_budget = 256 << 20;
        });
        // The first chunk is not free, so the lowest free place is no multiple of 2 MiB.
        heap.new_global(node(&heap, 1).to_value());
        let place = |c: CellPtr| c.addr() / PAGE_SIZE * PAGE_SIZE % HUGE;
        let filled = node(&heap, SIZE / 8);
        assert_eq!((huge(&heap), place(filled) == 0), (2 * usize::from(on), on));
        let size = NODE_HEADER + SIZE;
        // SAFETY: the words of the cell are written before anything else happens.
        let caller = unsafe {
            let c = heap.alloc_unfilled(NODE, size).unwrap();
            c.field::<u64>(8).write((SIZE / 8) as u64);
            (0..SIZE / 8).for_each(|i| c.field::<u64>(NODE_HEADER + 8 * i).write(UNDEFINED));
            c
        };
        assert_eq!((huge(&heap), place(caller) == 0), (4 * usize::from(on), on));
        let before = huge(&heap);
        let zero = heap.alloc_zeroed(NODE, size).unwrap();
        assert_eq!(huge(&heap), before, "zeroed");
        assert_eq!(word(zero, SIZE), 0);
    }
}

// ---- the kept large ranges ------------------------------------------------------------------

fn committed(heap: &Heap) -> usize {
    heap.stats().committed_bytes
}

fn kept(heap: &Heap) -> usize {
    heap.inner.borrow().mem.kept_large_bytes()
}

#[test]
fn the_next_large_object_takes_the_pages_of_the_last_one() {
    for minor in [false, true] {
        let heap = heap(true);
        let slots = 3 * PAGE_SIZE / 8;
        let first = node(&heap, slots).addr();
        let before = committed(&heap);
        // Each turn fills 768 KiB, which is slow under Miri.
        for turn in 0..if cfg!(miri) { 1 } else { 4 } {
            heap.collect_auto_with_words(minor, &[]);
            assert!(!heap.is_cell(first), "turn {turn}");
            assert!(kept(&heap) > 3 * PAGE_SIZE, "turn {turn}");
            assert_eq!(committed(&heap), before, "turn {turn}");
            let c = node(&heap, slots);
            assert_eq!((c.addr(), kept(&heap)), (first, 0), "turn {turn}");
            // It holds what a cell in new pages holds.
            assert!(all_words(c, (2, slots + 2), UNDEFINED));
            assert_eq!(committed(&heap), before, "turn {turn}");
            heap.verify().expect("the heap is sound");
        }
    }
}

/// How often the heap took memory from the OS.
fn commits(heap: &Heap) -> usize {
    heap.inner.borrow().mem.commits()
}

/// A heap for the loops below: page groups, no zapping (it is slow).
fn loop_heap(budget: usize) -> Heap {
    test_heap(|c| {
        c.generational = true;
        c.zap = false;
        c.huge_pages = true;
        c.initial_budget = budget;
    })
}

/// A loop that makes cells of 16 KB and some small ones, all dead at once. A group of small pages came
/// in, and most of its pages wait in the cache: they are above the bytes that the program uses. They did
/// push out 56 of 510 ranges in each GC cycle, and the cells took them from the OS again.
#[test]
#[cfg_attr(miri, ignore = "needs more than the stand-in reservation")]
fn a_loop_takes_no_memory_from_the_os_once_it_is_warm() {
    let heap = loop_heap(8 << 20);
    // In a bigger program the next small page brings a group once the heap uses 8 MiB. Here it comes by
    // hand, in the first GC cycle.
    while heap.inner.borrow().mem.used_bytes() < GROUPS_FROM {
        node(&heap, 2048);
    }
    assert!(heap.inner.borrow_mut().mem.commit_group(2 << 20));
    let mut at = Vec::new();
    let mut gcs = heap.stats().collections;
    while at.len() < 16 {
        node(&heap, 2048);
        (0..4).for_each(|_| _ = node(&heap, 2));
        if heap.stats().collections > gcs {
            gcs = heap.stats().collections;
            at.push(commits(&heap));
        }
    }
    let cached = heap.inner.borrow().mem.cached_pages();
    assert!(cached > 0, "the case needs cached pages");
    // A cell that a stale word on the stack holds in a minor GC is old then, so its range comes back at
    // the next major GC: some cells per GC may need new pages.
    let new_pages = at[15] - at[7];
    assert!(new_pages < 8 * 10, "{at:?}");
    heap.verify().expect("the heap is sound");
}

/// A cache of cells: each new cell takes the place of an old one, which a major GC frees some GCs later. 100
/// cells of 64 KB need more ranges at one time than the first bound of the kept bytes had room for. With
/// 75 cells of 16 KB a range waits for more GCs than the first bound of the age gave it (then more than half
/// of the cells took new pages; now 1 of 12, because the keep peak sinks between two major GCs).
#[test]
#[cfg_attr(miri, ignore = "needs more than the stand-in reservation")]
fn a_cache_takes_the_pages_of_its_dead_cells() {
    for (cells, words) in [(100, 8192), (75, 2048)] {
        let slots = slots(cells);
        let heap = loop_heap(2 << 20);
        range(&heap, &slots);
        let mut most = 0;
        let mut turn = |rounds: usize| {
            for i in 0..rounds * cells {
                slots[i % cells].init(node(&heap, words).to_value());
                most = most.max(committed(&heap));
            }
            (commits(&heap), most)
        };
        // The heap is warm when it has seen some major GCs.
        let warm = turn(20);
        let after = turn(40);
        let (made, new) = (40 * cells, after.0 - warm.0);
        assert!(new < made / 4, "{new} of {made} cells took new pages");
        let grown = after.1 - warm.1;
        assert!(grown <= 2 << 20, "{grown} bytes more than before");
        heap.verify().expect("the heap is sound");
    }
}

/// Cells of many sizes find a range of about their size.
#[test]
#[cfg_attr(miri, ignore = "needs more than the stand-in reservation")]
fn cells_of_many_sizes_share_the_ranges() {
    let heap = loop_heap(2 << 20);
    let mut x = 42_u32;
    let mut turn = |cells: usize| {
        for _ in 0..cells {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            node(&heap, 1024 + (x >> 8) as usize % 6144);
        }
        commits(&heap)
    };
    let warm = turn(3000);
    let made = 3000;
    let more = turn(made) - warm;
    assert!(more < made / 5, "{more} of {made} cells took new pages");
    heap.verify().expect("the heap is sound");
}

#[test]
fn the_kept_pages_go_after_some_gcs_and_at_a_trim() {
    let heap = heap(true);
    let base = committed(&heap);
    node(&heap, PAGE_SIZE / 4);
    heap.collect_auto_with_words(false, &[]);
    // Nobody takes them.
    for _ in 0..KEPT_CYCLES {
        assert!(kept(&heap) > 0);
        heap.collect_auto_with_words(false, &[]);
    }
    assert_eq!((kept(&heap), committed(&heap)), (0, base));
    // An explicit GC keeps nothing.
    node(&heap, PAGE_SIZE / 4);
    heap.collect_with_words(&[]);
    assert_eq!((kept(&heap), committed(&heap)), (0, base));
}

#[test]
#[cfg_attr(miri, ignore = "allocates > 8 MiB")]
fn an_object_over_the_bound_is_not_kept() {
    let heap = heap(false);
    let base = committed(&heap);
    node(&heap, MAX_KEPT_LARGE / 8);
    heap.collect_auto_with_words(false, &[]);
    assert_eq!((kept(&heap), committed(&heap)), (0, base));
}

/// IDLE-TRIM with much alive, where a full GC would mark a lot: the ranges go with no GC, but for two first
/// budgets of them. Once for each time that the heap works, and only if a first budget or more goes.
#[test]
#[cfg_attr(miri, ignore = "30 MiB of allocations")]
fn an_idle_heap_with_much_alive_gives_its_ranges_back() {
    const MIB: usize = 1 << 20;
    let slots = slots(300);
    let heap = test_heap(|c| {
        c.generational = true;
        c.initial_budget = 2 * MIB;
    });
    range(&heap, &slots);
    // 11 MiB: more than the 4 first budgets that the GC of an idle heap may find alive.
    let (live, burst) = slots.split_at(180);
    for s in live {
        s.init(node(&heap, 8192).to_value());
    }
    heap.collect_auto_with_words(false, &[]);
    let burst = |cells: usize| {
        for s in &burst[..cells] {
            s.init(node(&heap, 8192).to_value());
        }
        burst.iter().for_each(|s| s.init(Value::UNDEFINED));
        heap.collect_auto_with_words(false, &[]);
    };
    for _ in 0..2 {
        burst(120);
        let (ranges, all, gcs) = (kept(&heap), committed(&heap), heap.stats().collections);
        assert!(ranges > 6 * MIB, "{ranges}");
        assert!(heap.idle_trim_due());
        heap.trim_idle();
        let left = kept(&heap);
        assert!((3 * MIB..=4 * MIB).contains(&left), "{left}");
        assert_eq!(committed(&heap), all - (ranges - left));
        assert_eq!(heap.stats().collections, gcs, "no GC");
        assert!(!heap.idle_trim_due(), "once");
    }
    burst(70);
    assert!(
        (4 * MIB..=6 * MIB).contains(&kept(&heap)),
        "{}",
        kept(&heap)
    );
    assert!(!heap.idle_trim_due(), "the next work takes them");
    heap.verify().expect("the heap is sound");
}

/// PAGE-BUDGET: the page cache holds the budget of the next GC, however large it is. An idle heap gives
/// the free pages above 64 MiB back with no GC, once for each time that it works.
#[test]
#[cfg_attr(miri, ignore = "the stand-in reservation has 32 chunks")]
fn an_idle_heap_gives_the_free_pages_of_a_large_budget_back() {
    use crate::memory::{IDLE_CACHED_HEADROOM_PAGES, IDLE_CACHED_PAGES};
    let budget = |first: usize| test_heap(|c| c.initial_budget = first * PAGE_SIZE);
    let heap = budget(400);
    heap.collect_auto_with_words(true, &[]);
    assert_eq!(heap.inner.borrow().mem.max_cached_pages(), 400);

    let heap = budget(32);
    heap.inner.borrow_mut().mem.set_max_cached_pages(400);
    for _ in 0..2 {
        let work = |pages: usize| {
            let mem = &mut heap.inner.borrow_mut().mem;
            let pages: Vec<usize> = (0..pages)
                .map(|_| mem.alloc_small_page().unwrap())
                .collect();
            pages.into_iter().for_each(|p| mem.free_small_page(p));
            mem.cached_pages()
        };
        let edge = IDLE_CACHED_PAGES + IDLE_CACHED_HEADROOM_PAGES;
        assert_eq!(work(edge), edge);
        assert!(!heap.idle_trim_due(), "the next work takes them");
        assert_eq!(work(edge + 1), edge + 1);
        assert!(heap.idle_trim_due());
        let gcs = heap.stats().collections;
        heap.trim_idle();
        assert_eq!(heap.inner.borrow().mem.cached_pages(), IDLE_CACHED_PAGES);
        assert_eq!(heap.stats().collections, gcs, "no GC");
        assert!(!heap.idle_trim_due(), "once");
    }
    heap.verify().expect("the heap is sound");
}

/// PAGE-BUDGET, IDLE-TRIM: the 8 MiB headroom above 64 MiB does not grow with `initial_budget`. Even an
/// S0 heap (which has no idle full-GC fallback) with an unchanged 1 GiB `initial_budget` trims 75 MiB
/// of swept cached small pages back down to 64 MiB with no GC.
#[test]
#[cfg_attr(miri, ignore = "allocates 75 MiB")]
fn an_idle_heap_with_a_large_initial_budget_still_trims() {
    use crate::memory::{IDLE_CACHED_HEADROOM_PAGES, IDLE_CACHED_PAGES};
    for generational in [false, true] {
        let heap = test_heap(|c| {
            c.generational = generational;
            c.initial_budget = 1 << 30;
        });
        while heap.stats().small_pages < 300 {
            for _ in 0..500 {
                new_node(&heap, 0, 200);
            }
        }
        heap.collect_auto_with_words(false, &[]);
        heap.finish_sweeping();
        let cached = || heap.inner.borrow().mem.cached_pages();
        assert_eq!(
            heap.inner.borrow().mem.max_cached_pages(),
            (1 << 30) / PAGE_SIZE,
            "gen {generational}"
        );
        assert!(
            cached() > IDLE_CACHED_PAGES + IDLE_CACHED_HEADROOM_PAGES,
            "gen {generational}: {}",
            cached()
        );
        let gcs = heap.stats().collections;
        assert!(heap.idle_trim_due(), "gen {generational}");
        heap.trim_idle();
        assert_eq!(cached(), IDLE_CACHED_PAGES, "gen {generational}");
        assert_eq!(heap.stats().collections, gcs, "gen {generational}: no GC");
        assert!(!heap.idle_trim_due(), "gen {generational}: once");
        heap.verify().expect("the heap is sound");
    }
}

/// IDLE-TRIM: after an explicit `collect()` (`trim_cache()` resets `max_cached_pages` to 4 MiB and
/// clears `keep_peak`), a live > 72 MiB heap with a lazy `sweep_queue` (0 helpers) cannot retain more
/// than 4 MiB of cached pages, so `idle_trim_due()` must stay `false` instead of waking the event loop
/// to sweep live pages for zero gain.
#[test]
#[cfg_attr(miri, ignore = "allocates 75 MiB")]
fn an_explicit_gc_with_lazy_sweep_does_not_schedule_idle_trim() {
    for generational in [false, true] {
        let heap = test_heap(|c| {
            c.generational = generational;
            c.initial_budget = 400 * PAGE_SIZE;
        });
        let mut roots = Vec::new();
        while heap.stats().small_pages < 300 {
            let live = new_node(&heap, 1, 200);
            roots.push(heap.new_global(live.to_value()));
            for _ in 0..80 {
                new_node(&heap, 0, 200);
            }
        }
        crate::parallel::test_controls::with_helpers(0, || heap.collect_with_words(&[]));
        assert!(heap.unswept_pages() >= 300, "gen {generational}");
        assert!(!heap.sweeping_concurrently(), "gen {generational}");
        assert!(
            !heap.idle_trim_due(),
            "gen {generational}: cache cap is 4 MiB after explicit GC, so sweeping cannot exceed 72 MiB"
        );
        heap.finish_sweeping();
        heap.verify().expect("the heap is sound");
        for r in roots {
            heap.drop_global(r);
        }
    }
}

/// PAGE-BUDGET, IDLE-TRIM: with a large `initial_budget` (128 MiB, `major_limit` 256 MiB), an enlarged
/// free cache (~120 MiB) on top of ~184 MiB of occupied pages pushes `committed_bytes` (~304 MiB) past
/// `major_limit`, even though releasing the excess cache down to 64 MiB leaves ~248 MiB (`<= major_limit`).
/// `trim_idle()` must release the cache with 0 GCs instead of running an avoidable major GC, while
/// still running a major GC once occupied pages plus the 64 MiB idle floor genuinely pass `major_limit`.
#[test]
#[cfg_attr(miri, ignore = "allocates > 300 MiB")]
fn an_enlarged_free_cache_does_not_trigger_an_idle_major_gc() {
    use crate::memory::IDLE_CACHED_PAGES;
    const MIB: usize = 1 << 20;
    let first = 128 * MIB;
    let heap = test_heap(|c| {
        c.generational = true;
        c.initial_budget = first;
    });
    heap.register_kind(
        TEXT,
        CellKind {
            name: "test-text",
            size: CellSize::Dynamic(text_size),
            trace: leaf_trace,
        },
    )
    .unwrap();
    heap.set_raw_text(TEXT);

    // 184 MiB of live large objects -> promoted to old (major_limit stays 2 * first = 256 MiB).
    let mut roots = Vec::with_capacity(184);
    for _ in 0..184 {
        let live = text(&heap, MIB - 4096);
        roots.push(heap.new_global(live.to_value()));
    }
    heap.collect_auto_with_words(true, &[]);
    heap.finish_sweeping();

    // Build ~120 MiB of dead small pages (below the 128 MiB budget) so one automatic minor GC
    // sweeps and caches them under the enlarged page-cache cap.
    let target_pages = heap.stats().small_pages + 120 * 4;
    while heap.stats().small_pages < target_pages {
        for _ in 0..32 {
            text(&heap, 8000);
        }
    }
    heap.collect_auto_with_words(true, &[]);
    heap.finish_sweeping();

    let p = heap.policy_state();
    let st = heap.stats();
    let cached_bytes = heap.inner.borrow().mem.cached_bytes();
    assert_eq!(p.major_limit, 2 * first, "{p:?}");
    assert!(p.old_bytes <= 4 * first, "{p:?}");
    assert!(st.allocated_bytes >= first as u64, "{st:?}");
    assert!(cached_bytes >= 100 * MIB, "cached {cached_bytes}");
    assert!(
        st.committed_bytes > p.major_limit,
        "committed {} must exceed major_limit {}",
        st.committed_bytes,
        p.major_limit
    );
    assert!(
        st.committed_bytes - (cached_bytes - IDLE_CACHED_PAGES * PAGE_SIZE) <= p.major_limit,
        "after trimming to 64 MiB committed must fit major_limit: {st:?} cached {cached_bytes} {p:?}"
    );

    assert!(heap.idle_trim_due());
    let gcs = st.collections;
    heap.trim_idle();
    assert_eq!(
        heap.stats().collections,
        gcs,
        "releasing excess cache clears major_limit with no major GC"
    );
    assert_eq!(heap.inner.borrow().mem.cached_pages(), IDLE_CACHED_PAGES);
    assert!(heap.stats().committed_bytes <= p.major_limit);
    assert!(!heap.idle_trim_due(), "nothing left to trim");

    // Hysteresis band (64..=72 MiB cached): 190 MiB occupied + 68..70 MiB cached exceeds
    // major_limit (256 MiB) while staying <= 72 MiB (`idle_ranges_due` is false). `trim_idle()`
    // still releases the excess cache down to 64 MiB (254 MiB <= 256 MiB) with 0 GCs.
    for _ in 0..6 {
        let live = text(&heap, MIB - 4096);
        roots.push(heap.new_global(live.to_value()));
    }
    let band_pages = heap.stats().small_pages + 68 * 4;
    while heap.stats().small_pages < band_pages {
        for _ in 0..32 {
            text(&heap, 8000);
        }
    }
    heap.collect_auto_with_words(true, &[]);
    heap.finish_sweeping();
    let band_cached = heap.inner.borrow().mem.cached_pages();
    assert!(
        band_cached > IDLE_CACHED_PAGES
            && band_cached <= IDLE_CACHED_PAGES + crate::memory::IDLE_CACHED_HEADROOM_PAGES,
        "cached pages {band_cached} must sit in the 64..=72 MiB band"
    );
    assert!(heap.stats().committed_bytes > p.major_limit);
    assert!(heap.idle_trim_due());
    let gcs = heap.stats().collections;
    heap.trim_idle();
    assert_eq!(
        heap.stats().collections,
        gcs,
        "64..=72 MiB cache release clears major_limit with no major GC"
    );
    assert_eq!(heap.inner.borrow().mem.cached_pages(), IDLE_CACHED_PAGES);
    assert!(heap.stats().committed_bytes <= p.major_limit);
    assert!(!heap.idle_trim_due(), "nothing left to trim");

    // Positive control: once occupied pages + remaining idle cache genuinely exceed major_limit,
    // `trim_idle()` does run a major GC.
    while heap.stats().committed_bytes <= p.major_limit {
        text(&heap, MIB - 4096);
    }
    assert!(heap.idle_trim_due());
    let gcs = heap.stats().collections;
    heap.trim_idle();
    assert_eq!(
        heap.stats().collections,
        gcs + 1,
        "major GC when occupied passes limit"
    );
    assert!(!heap.stats().last_minor);
    heap.verify().expect("the heap is sound");
    for r in roots {
        heap.drop_global(r);
    }
}

// ---- raw text -------------------------------------------------------------------------------

#[test]
fn the_text_of_a_large_raw_cell_is_not_written() {
    let heap = heap(true);
    let len = 2 * PAGE_SIZE + 3;
    let words = (16 + len).div_ceil(8);
    // Without `set_raw_text` a large cell of the kind is filled as every cell is.
    let filled = text(&heap, len);
    assert!(all_words(filled, (2, words), UNDEFINED));
    heap.set_raw_text(TEXT);
    let c = text(&heap, len);
    assert!(all_words(c, (2, words - 1), 0), "new pages hold 0");
    assert_eq!(word(c, 8 * (words - 1)), UNDEFINED, "the word with the end");
    // A cell of the TLAB, and a large cell of another kind, are filled.
    let small = text(&heap, 200);
    assert!(all_words(small, (2, 27), UNDEFINED));
    let other = node(&heap, MAX_SMALL_SIZE);
    assert!(all_words(other, (2, MAX_SMALL_SIZE), UNDEFINED));
    heap.collect_auto_with_words(false, &[]);
    heap.verify().expect("the heap is sound");
    // In the pages of a freed object the text holds old bytes, and an object of another kind none.
    let again = text(&heap, len);
    assert_ne!(word(again, 16), UNDEFINED);
    heap.collect_auto_with_words(false, &[]);
    let node = node(&heap, words - 2);
    assert!(all_words(node, (2, words), UNDEFINED));
}

/// STR-FILL in a small page: the text of a cell of the overflow TLAB is not written, its last word is.
#[test]
fn the_text_of_a_medium_raw_cell_is_not_written() {
    let heap = heap(true);
    heap.set_raw_text(TEXT);
    // The first cell of a line or less makes the TLAB. The next ones do not fit its filled part or are
    // too big for its hole, so they go to the overflow TLAB of another page.
    let cells: Vec<_> = (0..40).map(|_| text(&heap, 8000)).collect();
    let raw = cells.iter().filter(|&&c| word(c, 16) == 0).count();
    assert!(raw > 0, "no cell in new pages of the overflow TLAB");
    for &c in &cells {
        assert!([0, UNDEFINED].contains(&word(c, 16)));
        assert_eq!(word(c, 8 * (8016 / 8 - 1)), UNDEFINED);
    }
    heap.collect_auto_with_words(false, &[]);
    heap.verify().expect("the heap is sound");
}

// ---- zeroed and unfilled cells --------------------------------------------------------------

/// Every byte after word0 is 0, wherever the cell comes from: the TLAB, the overflow TLAB, new pages, the
/// pages of a freed cell.
#[test]
fn a_zeroed_cell_holds_zeros() {
    let heap = heap(true);
    for turn in 0..3 {
        for size in [
            16,
            24,
            200,
            256,
            264,
            4096,
            8192,
            8200,
            20_000,
            PAGE_SIZE + 40,
        ] {
            let c = heap.alloc_zeroed(TEXT, size).unwrap();
            assert!(all_words(c, (1, size.div_ceil(8)), 0), "{turn} {size}");
            // SAFETY: the count of a `TEXT` cell.
            unsafe { c.field::<u64>(8).write(size as u64 - 16) };
            // Old bytes for the next turn.
            if size > 16 {
                // SAFETY: the bytes of the live cell after its count.
                unsafe { c.field::<u8>(16).write_bytes(0xAB, size - 16) };
            }
        }
        heap.collect_auto_with_words(false, &[]);
        heap.verify().expect("the heap is sound");
    }
    assert!(matches!(
        heap.alloc_zeroed(KindId::new(200).unwrap(), 9000),
        Err(crate::AllocError::UnknownKind(_))
    ));
}

/// The OS refuses a decommit when the process has as many mappings as it may have. The pages of a dead
/// cell then go in another way (Linux), or they stay with their bytes: a zeroed cell holds 0 in each case.
#[test]
#[cfg(not(miri))]
fn a_zeroed_cell_holds_zeros_when_the_os_refuses_a_decommit() {
    use crate::memory::test_decommit_fail;
    for refused in 1..=2 {
        let heap = heap(true);
        for turn in 0..3 {
            for size in [9000, 20_000, PAGE_SIZE + 40] {
                let c = heap.alloc_zeroed(TEXT, size).unwrap();
                assert!(all_words(c, (1, size.div_ceil(8)), 0), "{turn} {size}");
                // SAFETY: the count of the live `TEXT` cell, and the bytes after it.
                unsafe {
                    c.field::<u64>(8).write(size as u64 - 16);
                    c.field::<u8>(16).write_bytes(0xAB, size - 16);
                }
            }
            // An explicit GC keeps no range: each one goes to the OS.
            test_decommit_fail::with(refused, || heap.collect_with_words(&[]));
            assert_eq!(kept(&heap), 0);
            let zeros = heap.inner.borrow().mem.new_pages_hold_zeros();
            assert_eq!(zeros, refused == 1 && cfg!(target_os = "linux"));
        }
    }
}

/// The caller of `alloc_unfilled` writes the words. Until then a cell that is not from the TLAB holds the
/// zap word in a debug build, so that the verifier finds a word that the caller forgot.
#[test]
fn an_unfilled_cell_holds_what_its_caller_writes() {
    let slots = slots(1);
    let heap = heap(true);
    range(&heap, &slots);
    for n in [1, 40, 1000, 1100, 5000] {
        // SAFETY: every word after word0 is written below.
        let c = unsafe { heap.alloc_unfilled(NODE, NODE_HEADER + 8 * n) }.unwrap();
        // SAFETY: a live cell.
        assert_eq!(unsafe { c.header() }.kind(), NODE.get());
        if cfg!(debug_assertions) && n > MAX_SMALL_SIZE / 8 {
            assert_eq!(word(c, NODE_HEADER), crate::layout::ZAP_WORD);
        }
        // SAFETY: the meta word and the slots of the new cell.
        unsafe {
            c.field::<u64>(8).write(n as u64);
            c.slots(NODE_HEADER, n)
                .iter()
                .enumerate()
                .for_each(|(i, s)| s.init(Value::int32(i as i32)));
        }
        slots[0].init(c.to_value());
        heap.collect_auto_with_words(true, &[]);
        heap.collect_auto_with_words(false, &[]);
        assert_eq!(
            word(c, NODE_HEADER + 8 * (n - 1)),
            Value::int32(n as i32 - 1).to_bits()
        );
        heap.verify().expect("the heap is sound");
    }
    // A fixed size and a wrong size give the results of `alloc`.
    // SAFETY: a cell of the TLAB is filled, so nothing is left to write; no cell comes with an error.
    unsafe {
        assert!(heap.alloc_unfilled(LEAF, 24).is_ok());
        assert!(matches!(
            heap.alloc_unfilled(LEAF, 9000),
            Err(crate::AllocError::WrongSize(_))
        ));
    }
}

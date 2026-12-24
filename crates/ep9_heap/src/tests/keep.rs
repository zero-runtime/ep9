//! What a heap keeps from GC to GC, and what a new large cell holds.
//!
//! | Part | Rule |
//! |---|---|
//! | [`crate::Heap::fix_root_range`] | a minor GC skips a range that its owner has filled, once a GC visited it; every other GC visits it |
//! | LARGE-KEEP (memory/kept.rs) | the large objects that an automatic GC freed keep their pages for the next large objects, for some GCs or until a trim |
//! | HUGE-GROUP (memory/group.rs) | small pages come 8 at a time, and the heap still commits no more than the program fills before the next GC |
//! | STR-FILL ([`crate::Heap::set_raw_text`]) | the text of a new large cell of a raw text kind is not written; all other words hold `undefined` |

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
    // A small cell of the kind, and a large cell of another kind, are filled.
    let small = text(&heap, 256);
    assert!(all_words(small, (2, 34), UNDEFINED));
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

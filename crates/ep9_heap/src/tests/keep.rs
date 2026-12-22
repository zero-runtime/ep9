//! What a heap keeps from GC to GC, and what a new large cell holds.
//!
//! | Part | Rule |
//! |---|---|
//! | [`crate::Heap::fix_root_range`] | a minor GC skips a range that its owner has filled, once a GC visited it; every other GC visits it |
//! | LARGE-KEEP (memory.rs) | the biggest large object that an automatic GC freed keeps its pages for the next large object, until the next GC or a trim |
//! | STR-FILL ([`crate::Heap::set_raw_text`]) | the text of a new large cell of a raw text kind is not written; all other words hold `undefined` |

use core::ptr::NonNull;
use std::panic::{AssertUnwindSafe, catch_unwind};

use ep9_value::Value;

use super::*;
use crate::layout::{MAX_SMALL_SIZE, PAGE_SIZE};
use crate::memory::MAX_KEPT_LARGE;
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

// ---- the kept large range -------------------------------------------------------------------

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
fn the_kept_pages_go_at_the_next_gc_and_at_a_trim() {
    let heap = heap(true);
    let base = committed(&heap);
    node(&heap, PAGE_SIZE / 4);
    heap.collect_auto_with_words(false, &[]);
    assert!(kept(&heap) > 0);
    // Nobody took them in a whole GC cycle.
    heap.collect_auto_with_words(false, &[]);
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

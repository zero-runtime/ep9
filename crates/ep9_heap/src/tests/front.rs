//! The start of a cell moves (`Heap::trim_front`, `Heap::grow_front`) and the logs of a move of
//! words inside a cell (`Heap::note_moved`, `Heap::note_copied`): small and large cells, young, old
//! and remembered ones, a GC of each kind right after, a pointer to the old start.

use core::sync::atomic::Ordering::Relaxed;

use ep9_value::Value;

use super::*;
use crate::gc_state;
use crate::layout::{CARD_SIZE, LARGE_CELL_OFFSET, Large, PAGE_MASK, PAGE_SIZE};

/// The slots of a small and of a large node.
const SIZES: [usize; 2] = [600, if cfg!(miri) { 1_100 } else { 9_000 }];

fn heap(generational: bool) -> Heap {
    test_heap(|c| {
        c.generational = generational;
        c.verify_after_gc = true;
    })
}

fn state(c: CellPtr) -> u8 {
    // SAFETY: callers pass live cells.
    unsafe { c.header() }.gc_state()
}

fn large(heap: &Heap, c: CellPtr) -> Large {
    let base = heap_ptr(heap, c.addr() & PAGE_MASK).cast();
    // SAFETY: `c` is a live large cell: its header is at the base of its first chunk.
    unsafe { Large::from_base(core::ptr::NonNull::new(base).unwrap()) }
}

fn dirty_cards(heap: &Heap, c: CellPtr) -> Vec<usize> {
    crate::remembered::cards(large(heap, c).header()).map_or(Vec::new(), |t| {
        (0..t.len()).filter(|&i| t[i].load(Relaxed) != 0).collect()
    })
}

fn listed(heap: &Heap, c: CellPtr) -> usize {
    let inner = heap.inner.borrow();
    let page = inner.mem.page(inner.mem.chunk_index(c.addr()).unwrap());
    // SAFETY: no store runs while the test reads the list.
    let all = unsafe { page.header().remembered.offsets() };
    all.iter()
        .filter(|&&o| page.addr() + o as usize == c.addr())
        .count()
}

/// Writes the meta word of a node: `n` slots.
fn set_slots(c: CellPtr, id: u32, n: usize) {
    // SAFETY: `c` is a live NODE; offset 8 is its meta word.
    unsafe { c.field::<u64>(8).write(((id as u64) << 32) | n as u64) };
}

/// The first `k` slots of the node `c` go, as `shift` does it. `None`: nothing changed.
fn shift(heap: &Heap, c: CellPtr, k: usize) -> Option<CellPtr> {
    let (id, n) = (node_id(c), children_room(c));
    // SAFETY: a live node with more than `k` slots, and `c` is not used after it.
    let new = unsafe { heap.trim_front(c, 8 * k) }?;
    set_slots(new, id, n - k);
    Some(new)
}

/// The slots of a live node.
fn children_room(c: CellPtr) -> usize {
    // SAFETY: a live NODE cell.
    (unsafe { c.field::<u64>(8).read() } & 0xFFFF_FFFF) as usize
}

/// A node of `n` slots, slot `i` = int32 `i`, or a new leaf for each `i` of `cells`.
fn numbered(heap: &Heap, n: usize, cells: &[usize]) -> CellPtr {
    let c = new_node(heap, 7, n);
    for i in 0..n {
        slot(c, i).init(Value::int32(i as i32));
    }
    let g = heap.new_global(c.to_value());
    for &i in cells {
        let leaf = heap.alloc(LEAF, 24).unwrap();
        store(heap, c, i, leaf.to_value());
    }
    heap.drop_global(g);
    c
}

/// Slot `i` of `c` is what slot `i + gone` of `numbered(.., cells)` was.
fn check(heap: &Heap, c: CellPtr, gone: usize, cells: &[usize]) {
    for i in 0..children_room(c) {
        let v = slot(c, i).get();
        if cells.contains(&(i + gone)) {
            assert!(heap.is_cell(v.to_bits() as usize), "slot {i}");
        } else {
            assert_eq!(v.to_bits(), Value::int32((i + gone) as i32).to_bits());
        }
    }
}

#[test]
fn the_start_moves_and_each_kind_of_gc_keeps_the_rest() {
    for generational in [false, true] {
        for n in SIZES {
            // (how many GCs come first, whether a store logs the cell before the move)
            for (old, log) in [(false, false), (true, false), (true, true)] {
                let heap = heap(generational);
                let cells = [0, 5, n - 1];
                let c = numbered(&heap, n, &cells);
                let g = heap.new_global(c.to_value());
                if old {
                    heap.collect_with_words(&[]);
                    assert_eq!(state(c), gc_state::BLACK);
                }
                if log {
                    let young = heap.alloc(LEAF, 24).unwrap();
                    store(&heap, c, 5, young.to_value());
                }
                let before = state(c);
                let mut now = c;
                let mut gone = 0;
                for k in [1, 1, 2, 1, 40] {
                    let new = shift(&heap, now, k).expect("nothing sweeps");
                    assert_eq!(new.addr(), now.addr() + 8 * k);
                    assert!(!heap.is_cell(now.addr()) && heap.is_cell(new.addr()));
                    heap.set_global(g, new.to_value());
                    (now, gone) = (new, gone + k);
                    heap.verify().expect("the heap is whole after each move");
                }
                assert_eq!(state(now), before, "as old as before");
                if generational && log && n < 1000 {
                    assert_eq!((listed(&heap, now), listed(&heap, c)), (1, 0));
                }
                check(&heap, now, gone, &cells);
                for minor in [true, false, true] {
                    if minor && generational {
                        heap.collect_minor_with_words(&[]);
                    } else {
                        heap.collect_with_words(&[c.addr()]);
                    }
                    assert!(heap.is_cell(now.addr()));
                    check(&heap, now, gone, &cells);
                    heap.verify().expect("verifier");
                }
                heap.drop_global(g);
                heap.collect_with_words(&[c.addr(), c.addr() + 16]);
                assert!(!heap.is_cell(now.addr()), "the old start keeps nothing");
            }
        }
    }
}

#[test]
fn a_young_cell_that_only_a_trimmed_old_host_names_lives() {
    for n in SIZES {
        for log_first in [false, true] {
            let heap = heap(true);
            let c = numbered(&heap, n, &[]);
            let g = heap.new_global(c.to_value());
            heap.collect_with_words(&[]);
            let young = heap.alloc(LEAF, 24).unwrap();
            let mut now = c;
            if log_first {
                store(&heap, now, 100, young.to_value());
                now = shift(&heap, now, 60).unwrap();
            } else {
                now = shift(&heap, now, 60).unwrap();
                store(&heap, now, 40, young.to_value());
            }
            heap.set_global(g, now.to_value());
            heap.verify().expect("V1: the logs name the host");
            heap.collect_minor_with_words(&[]);
            assert!(heap.is_cell(young.addr()));
            assert_eq!(slot(now, 40).bits(), young.to_value().to_bits());
            heap.verify().expect("verifier");
        }
    }
}

#[test]
fn the_list_of_a_page_keeps_each_host_once() {
    let heap = heap(true);
    let hosts: Vec<CellPtr> = (0..5).map(|_| numbered(&heap, 100, &[])).collect();
    let roots: Vec<_> = hosts
        .iter()
        .map(|h| heap.new_global(h.to_value()))
        .collect();
    heap.collect_with_words(&[]);
    let young = heap.alloc(LEAF, 24).unwrap();
    let mut now = hosts.clone();
    for &h in &now {
        store(&heap, h, 99, young.to_value());
    }
    // Two of them in turn, then the first one.
    for i in [2, 3, 2, 3, 2, 0] {
        now[i] = shift(&heap, now[i], 3).unwrap();
        heap.set_global(roots[i], now[i].to_value());
        heap.verify().expect("each GREY host is listed once");
    }
    assert!(now.iter().all(|&h| listed(&heap, h) == 1));
    heap.collect_minor_with_words(&[]);
    assert!(heap.is_cell(young.addr()));
    heap.verify().expect("verifier");
}

#[test]
fn a_small_cell_trimmed_to_nothing_gives_its_lines_back() {
    let heap = heap(false);
    let c = numbered(&heap, 900, &[]);
    let g = heap.new_global(c.to_value());
    let end = shift(&heap, c, 900).unwrap();
    assert_eq!(children_room(end), 0);
    heap.set_global(g, end.to_value());
    heap.collect_with_words(&[]);
    assert!(heap.is_cell(end.addr()));
    // The cells that come next use the lines in front of it.
    let next: Vec<usize> = (0..300).map(|i| new_node(&heap, i, 1).addr()).collect();
    assert!(next.iter().any(|a| (c.addr()..end.addr()).contains(a)));
    heap.verify().expect("verifier");
}

#[test]
fn a_large_cell_keeps_its_front_and_takes_it_back() {
    for generational in [false, true] {
        let heap = heap(generational);
        let n = if cfg!(miri) { 40_000 } else { 100_000 };
        let c = numbered(&heap, n, &[]);
        let g = heap.new_global(c.to_value());
        heap.collect_with_words(&[]);
        // The start stays in the first chunk.
        let most = Heap::MAX_FRONT_ROOM / 8;
        // SAFETY: `c` is live; nothing changes.
        assert!(unsafe { heap.trim_front(c, 8 * (most + 1)) }.is_none());
        assert_eq!(c.addr() & !PAGE_MASK, LARGE_CELL_OFFSET);
        let end = shift(&heap, c, most).expect("the last start of the first chunk");
        assert_eq!(end.addr() & !PAGE_MASK, PAGE_SIZE - 16);
        heap.set_global(g, end.to_value());
        heap.verify().expect("verifier");
        assert_eq!(heap.find_cell(c.addr() + 64), None);
        assert_eq!(heap.find_cell(end.addr() + 8 * 5_000), Some(end));
        // SAFETY: a live cell each time; the meta word and each slot that comes back are written.
        unsafe {
            assert_eq!(heap.front_room(end), 8 * most);
            assert!(heap.trim_front(end, 8).is_none());
            let back = heap.grow_front(end, 8 * 1000);
            set_slots(back, 7, n - most + 1000);
            for i in 0..1000 {
                slot(back, i).init(Value::int32((most - 1000 + i) as i32));
            }
            heap.set_global(g, back.to_value());
            check(&heap, back, most - 1000, &[]);
            assert_eq!(heap.front_room(back), 8 * (most - 1000));
        }
        heap.collect_with_words(&[]);
        heap.verify().expect("verifier");
        heap.drop_global(g);
        heap.collect_with_words(&[]);
        assert_eq!(heap.stats().large_cells, 0);
        // The range of the freed object is a new one again.
        let again = numbered(&heap, n, &[]);
        assert_eq!(again.addr() & !PAGE_MASK, LARGE_CELL_OFFSET);
        let _g = heap.new_global(again.to_value());
        heap.verify().expect("verifier");
    }
}

#[test]
fn a_large_cell_can_get_as_short_as_a_small_one() {
    let heap = heap(true);
    let c = numbered(&heap, 2000, &[1999]);
    let g = heap.new_global(c.to_value());
    let short = shift(&heap, c, 1990).unwrap();
    heap.set_global(g, short.to_value());
    heap.verify().expect("verifier");
    heap.collect_minor_with_words(&[]);
    heap.collect_with_words(&[]);
    check(&heap, short, 1990, &[1999]);
    heap.verify().expect("verifier");
}

#[test]
fn dirty_cards_go_with_the_words() {
    // Slot 0 of a new large node is 16 bytes into card 0.
    let per_card = CARD_SIZE / 8;
    for (trim, from, to, n) in [
        (0, 1, 0, 8_999),
        (0, 0, 1, 8_999),
        (0, 700, 100, 3_000),
        (0, 100, 700, 3_000),
        (130, 500, 3, 2_000),
        (130, 3, 500, 2_000),
    ] {
        let heap = heap(true);
        let c = numbered(&heap, 9_000, &[]);
        let g = heap.new_global(c.to_value());
        heap.collect_with_words(&[]);
        let mut now = c;
        if trim > 0 {
            now = shift(&heap, c, trim).unwrap();
            heap.set_global(g, now.to_value());
        }
        let young: Vec<usize> = [from, from + 777, from + n - 1]
            .iter()
            .map(|&i| {
                let leaf = heap.alloc(LEAF, 24).unwrap();
                store(&heap, now, i, leaf.to_value());
                leaf.addr()
            })
            .collect();
        assert!(dirty_cards(&heap, now).len() <= 3);
        let at = |i: usize| NODE_HEADER + 8 * i;
        // SAFETY: both ranges are slots of the live node.
        unsafe {
            heap.note_moved(now, at(from), at(to), 8 * n);
            core::ptr::copy(now.field::<u64>(at(from)), now.field::<u64>(at(to)), n);
        }
        for i in [to, to + 777, to + n - 1] {
            let card = (trim + 2 + i) / per_card;
            assert!(dirty_cards(&heap, now).contains(&card), "slot {i}");
        }
        assert!(
            dirty_cards(&heap, now).len() <= 9,
            "no more than the words need"
        );
        heap.verify()
            .expect("V1: each young cell is in a dirty card");
        heap.collect_minor_with_words(&[]);
        assert!(young.iter().all(|&a| heap.is_cell(a)));
        heap.verify().expect("verifier");
    }
}

#[test]
fn a_clean_large_host_gets_no_card_and_a_small_one_no_entry() {
    let heap = heap(true);
    for n in SIZES {
        let c = numbered(&heap, n, &[3]);
        let _g = heap.new_global(c.to_value());
        heap.collect_with_words(&[]);
        // SAFETY: slots of the live node.
        unsafe {
            heap.note_moved(c, 24, 16, 8 * (n - 1));
            core::ptr::copy(c.field::<u64>(24), c.field::<u64>(16), n - 1);
        }
        assert_eq!(state(c), gc_state::BLACK);
        if n > 1000 {
            assert!(dirty_cards(&heap, c).is_empty());
        }
        heap.collect_minor_with_words(&[]);
        assert!(heap.is_cell(slot(c, 2).bits() as usize));
        heap.verify().expect("verifier");
    }
}

#[test]
fn a_copy_logs_an_old_host_once() {
    let heap = heap(true);
    for n in SIZES {
        let c = numbered(&heap, n, &[]);
        let _g = heap.new_global(c.to_value());
        heap.collect_with_words(&[]);
        let from = numbered(&heap, 300, &[0, 150, 299]);
        let at = |i: usize| NODE_HEADER + 8 * i;
        // SAFETY: slots of two live nodes.
        unsafe {
            heap.note_copied(c, at(200), 8 * 300);
            core::ptr::copy(from.field::<u64>(at(0)), c.field::<u64>(at(200)), 300);
        }
        if n > 1000 {
            let (lo, hi) = (202 / 64, 501 / 64);
            assert_eq!(dirty_cards(&heap, c), (lo..=hi).collect::<Vec<_>>());
        } else {
            assert_eq!((state(c), listed(&heap, c)), (gc_state::GREY, 1));
        }
        heap.verify().expect("V1: the logs name the host");
        heap.collect_minor_with_words(&[]);
        for i in [200, 350, 499] {
            assert!(heap.is_cell(slot(c, i).bits() as usize));
        }
        heap.verify().expect("verifier");
    }
}

/// While the sweeper thread has pages, a small cell stays where it is; a large one moves.
#[test]
#[cfg(not(miri))]
fn no_small_cell_moves_while_the_sweeper_thread_works() {
    let heap = test_heap(|c| {
        c.generational = true;
        c.zap = false;
    });
    let (small, big) = (numbered(&heap, 600, &[]), numbered(&heap, 9_000, &[]));
    let roots = [small, big].map(|c| heap.new_global(c.to_value()));
    let mut seen = false;
    for _ in 0..20 {
        for i in 0..200_000 {
            std::hint::black_box(new_node(&heap, i, 3));
        }
        heap.collect_with_words(&[]);
        let works = heap.sweeper_works();
        let now = heap.global(roots[0]);
        let now = CellPtr::from_value(now).unwrap();
        // (the thread can end between the two questions, not start)
        let new = shift(&heap, now, 1);
        assert!(new.is_some() || works);
        seen |= new.is_none();
        if let Some(new) = new {
            heap.set_global(roots[0], new.to_value());
        }
        let now = CellPtr::from_value(heap.global(roots[1])).unwrap();
        let new = shift(&heap, now, 1).expect("the sweeper reads no large cell");
        heap.set_global(roots[1], new.to_value());
        heap.end_concurrent_sweep();
        assert!(!heap.sweeper_works());
        heap.verify().expect("verifier");
    }
    if heap.concurrent_jobs() > 0 {
        println!("a move was refused: {seen}");
    }
}

/// Random moves of many hosts of both sizes against a model, with GCs in between.
#[test]
fn random_moves_against_a_model() {
    let turns = if cfg!(miri) { 60 } else { 3_000 };
    for seed in 1..4u64 {
        let heap = heap(true);
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let mut rnd = |n: usize| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 8) as usize % n
        };
        let mut model: Vec<Vec<u64>> = Vec::new();
        let mut roots = Vec::new();
        for i in 0..6 {
            let n = [50, 600, 1_000, 3_000, 9_000, 40_000][i];
            let n = if cfg!(miri) { n.min(1_300) } else { n };
            let c = numbered(&heap, n, &[]);
            roots.push(heap.new_global(c.to_value()));
            model.push((0..n).map(|i| slot(c, i).bits()).collect());
        }
        for _ in 0..turns {
            let h = rnd(6);
            let c = CellPtr::from_value(heap.global(roots[h])).unwrap();
            let m = &mut model[h];
            match rnd(6) {
                0 if m.len() > 1 => {
                    let most = if rnd(9) == 0 { 500 } else { 3 };
                    let k = 1 + rnd((m.len() - 1).min(most));
                    if let Some(new) = shift(&heap, c, k) {
                        heap.set_global(roots[h], new.to_value());
                        m.drain(..k);
                    }
                }
                1 if !m.is_empty() => {
                    let leaf = heap.alloc(LEAF, 24).unwrap();
                    let i = rnd(m.len());
                    store(&heap, c, i, leaf.to_value());
                    m[i] = leaf.to_value().to_bits();
                }
                2 if m.len() > 2 => {
                    let (from, to) = (rnd(m.len()), rnd(m.len()));
                    let n = rnd(m.len() - from.max(to) + 1);
                    let at = |i: usize| NODE_HEADER + 8 * i;
                    // SAFETY: slots of the live node.
                    unsafe {
                        heap.note_moved(c, at(from), at(to), 8 * n);
                        core::ptr::copy(c.field::<u64>(at(from)), c.field::<u64>(at(to)), n);
                    }
                    m.copy_within(from..from + n, to);
                }
                3 => {
                    // SAFETY: the live node; every slot that comes back is written.
                    unsafe {
                        let room = heap.front_room(c) / 8;
                        if room > 0 {
                            let k = 1 + rnd(room);
                            let new = heap.grow_front(c, 8 * k);
                            set_slots(new, 7, m.len() + k);
                            for i in 0..k {
                                slot(new, i).init(Value::int32(i as i32));
                            }
                            heap.set_global(roots[h], new.to_value());
                            m.splice(..0, (0..k).map(|i| Value::int32(i as i32).to_bits()));
                        }
                    }
                }
                4 if rnd(20) == 0 => {
                    if rnd(3) == 0 {
                        heap.collect_with_words(&[]);
                    } else {
                        heap.collect_minor_with_words(&[]);
                    }
                }
                _ => {}
            }
        }
        heap.collect_minor_with_words(&[]);
        heap.verify().expect("verifier");
        for (m, &g) in model.iter().zip(&roots) {
            let c = CellPtr::from_value(heap.global(g)).unwrap();
            assert_eq!(m.len(), children_room(c));
            for (i, &v) in m.iter().enumerate() {
                assert_eq!(slot(c, i).bits(), v);
            }
        }
    }
}

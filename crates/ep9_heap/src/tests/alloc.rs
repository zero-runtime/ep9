//! Allocation: TLAB bump, holes, overflow, LOS, pre-fill, kinds, limits, fixed offsets.

use std::hint::black_box;

use ep9_value::encoding::VALUE_UNDEFINED;
use ep9_value::{ShapeId, Value};

use super::*;
use crate::heap::{TLAB_FILL_MAX, TLAB_FILL_STEP, fill_undefined};
use crate::layout::{FIRST_CELL_OFFSET, LARGE_CELL_OFFSET, LINE_SIZE, PAGE_MASK, PAGE_SIZE};
use crate::{AllocError, KindError, gc_state};

/// Reads the heap's raw TLAB fields at their fixed offsets, as JIT code would.
fn raw_tlab(heap: &Heap) -> (usize, usize) {
    let base = core::ptr::from_ref(heap).cast::<u8>();
    // SAFETY: offsets 8 and 16 of the heap are `Cell<usize>` fields (asserted at compile
    // time); this thread owns the heap and nothing writes them during the read.
    unsafe {
        (
            base.add(Heap::TLAB_CURSOR_OFFSET).cast::<usize>().read(),
            base.add(Heap::TLAB_LIMIT_OFFSET).cast::<usize>().read(),
        )
    }
}

#[test]
fn new_cell_is_white_prefilled_and_findable() {
    let heap = test_heap(|_| {});
    let c = new_node(&heap, 77, 5);
    // SAFETY: `c` is live (a local on this stack; no GC point since).
    let h = unsafe { c.header() };
    assert_eq!(h.shape_id(), ShapeId::new(0));
    assert_eq!(h.gc_state(), gc_state::WHITE);
    assert_eq!(h.kind(), NODE.get());
    assert_eq!(h.flags(), 0);
    assert_eq!(node_id(c), 77);
    for i in 0..5 {
        assert_eq!(slot(c, i).bits(), VALUE_UNDEFINED, "slot {i} pre-filled");
    }
    assert!(heap.is_cell(c.addr()));
    assert!(!heap.is_cell(c.addr() + 8));
    assert_eq!(heap.find_cell(c.addr() + 8 * 3), Some(c));
    // SAFETY: `c` is live.
    assert_eq!(unsafe { heap.cell_size(c) }, NODE_HEADER + 40);
    assert_eq!(CellPtr::from_value(c.to_value()), Some(c));
}

#[test]
fn tlab_bumps_and_fixed_offsets_match() {
    let heap = test_heap(|_| {});
    assert_eq!(
        raw_tlab(&heap),
        (0, 0),
        "no TLAB before the first allocation"
    );
    let a = new_node(&heap, 1, 0); // 16 B
    let b = new_node(&heap, 2, 1); // 24 B
    let c = new_node(&heap, 3, 30); // 256 B
    assert_eq!(
        a.addr() & !PAGE_MASK,
        FIRST_CELL_OFFSET,
        "first cell of a fresh page"
    );
    assert_eq!(b.addr(), a.addr() + 16);
    assert_eq!(c.addr(), b.addr() + 24);
    let (cursor, limit) = raw_tlab(&heap);
    assert_eq!(cursor, c.addr() + 256);
    assert_eq!(
        heap.inner.borrow().tlab_end,
        (a.addr() & PAGE_MASK) + PAGE_SIZE,
        "the fresh page is one hole"
    );
    // The limit is the end of the part of the hole that holds `undefined` (GCPAR3).
    assert_eq!(limit, a.addr() + TLAB_FILL_STEP, "one fill step");
    black_box((a, b, c));
}

#[test]
#[cfg_attr(miri, ignore = "slow under Miri")]
fn large_cells_get_their_own_chunks() {
    let heap = test_heap(|_| {});
    let n = 1100; // 16 + 8800 B > 8 KiB
    let big = new_node(&heap, 5, n);
    assert_eq!(big.addr() & !PAGE_MASK, LARGE_CELL_OFFSET);
    assert_eq!(heap.stats().large_cells, 1);
    assert!(heap.is_cell(big.addr()));
    assert_eq!(
        heap.find_cell(big.addr() + NODE_HEADER + 8 * (n - 1)),
        Some(big)
    );
    assert_eq!(
        heap.find_cell(big.addr() + NODE_HEADER + 8 * n),
        None,
        "past the end"
    );
    for i in [0, n / 2, n - 1] {
        assert_eq!(slot(big, i).bits(), VALUE_UNDEFINED);
    }
    // A 3-chunk object: interior pointers into the last chunk find it.
    let huge_n = (2 * PAGE_SIZE + 4096) / 8;
    let huge = new_node(&heap, 6, huge_n);
    let last = huge.addr() + NODE_HEADER + 8 * (huge_n - 1);
    assert!(last - huge.addr() > 2 * PAGE_SIZE - LARGE_CELL_OFFSET);
    assert_eq!(heap.find_cell(last), Some(huge));
    assert_eq!(slot(huge, huge_n - 1).bits(), VALUE_UNDEFINED);
    assert_eq!(heap.stats().large_cells, 2);
    heap.verify().expect("verifier");
    black_box((big, huge));
}

#[test]
fn errors() {
    let heap = test_heap(|_| {});
    let unknown = KindId::new(99).unwrap();
    assert_eq!(
        heap.alloc(unknown, 16),
        Err(AllocError::UnknownKind(unknown))
    );
    assert_eq!(heap.alloc(NODE, usize::MAX), Err(AllocError::TooLarge));
    assert_eq!(heap.alloc(LEAF, usize::MAX), Err(AllocError::TooLarge));
    assert_eq!(
        heap.alloc(unknown, usize::MAX),
        Err(AllocError::UnknownKind(unknown))
    );
    let dup = heap.register_kind(
        NODE,
        CellKind {
            name: "dup",
            size: CellSize::Fixed(16),
            trace: |_, _| {},
        },
    );
    assert_eq!(dup, Err(KindError::Taken(NODE)));
}

/// A kind with a fixed size takes only sizes that round to it, on every path: the sweep uses
/// the kind's size, so a 16 B LEAF (24 B kind) would overlap the next cell, and the zap of the
/// dead one would overwrite the live neighbour's header.
#[test]
fn fixed_size_kind_rejects_other_sizes() {
    let heap = test_heap(|_| {});
    let first = heap.alloc(LEAF, 24).unwrap();
    let tlab = raw_tlab(&heap);
    // TLAB, overflow TLAB (> 256 B) and LOS (> 8 KiB) sizes.
    for size in [16, 32, 1024, 9000] {
        assert_eq!(
            heap.alloc(LEAF, size),
            Err(AllocError::WrongSize(LEAF)),
            "size {size}"
        );
    }
    assert_eq!(raw_tlab(&heap), tlab, "a rejected size takes no memory");
    assert_eq!(heap.stats().large_cells, 0);
    // A size that rounds to the fixed size is the same cell.
    let next = heap.alloc(LEAF, 20).unwrap();
    assert_eq!(next.addr(), first.addr() + 24);
    // A dynamic kind takes any size.
    assert!(heap.alloc(NODE, 1024).is_ok());
    black_box((first, next));
}

/// Fill pages with 256 B cells, keep every other one: each page then has 1-line holes. A 1 KiB
/// cell does not fit a hole and goes to the overflow allocator (a fresh page); a 256 B cell
/// reuses a hole.
#[test]
#[cfg_attr(miri, ignore = "slow under Miri")]
fn holes_and_overflow() {
    let heap = test_heap(|_| {});
    let keep = heap.new_global(Value::UNDEFINED);
    // The list is a LOS cell, so the small page holds only the 256 B cells.
    let list = new_node(&heap, 0, 1100);
    heap.set_global(keep, list.to_value());
    let mut first_page = 0;
    for i in 0..600 {
        let c = new_node(&heap, i + 1, 30); // exactly one line
        assert_eq!(c.addr() % LINE_SIZE, 0, "256 B cells stay line aligned");
        if i == 0 {
            first_page = c.addr() & PAGE_MASK;
        }
        if i % 2 == 0 {
            store(&heap, list, i as usize, c.to_value());
        }
    }
    heap.collect();
    heap.finish_sweeping();
    // Small cells now reuse holes in the first page (low pages are swept first).
    let small = new_node(&heap, 9000, 30);
    assert_eq!(
        small.addr() & PAGE_MASK,
        first_page,
        "a hole of the old page"
    );
    // A medium cell of 1 KiB does not fit a 1-line hole: overflow page.
    let medium = new_node(&heap, 9001, 126);
    assert_ne!(medium.addr() & PAGE_MASK, first_page);
    assert_eq!(
        medium.addr() & !PAGE_MASK,
        FIRST_CELL_OFFSET,
        "a fresh overflow page"
    );
    // The kept cells are intact.
    for i in (0..600).step_by(2) {
        let c = CellPtr::from_value(slot(list, i).get()).unwrap();
        assert_eq!(node_id(c), i as u32 + 1);
    }
    heap.verify().expect("verifier");
    heap.drop_global(keep);
    black_box((small, medium));
}

/// GCZIP: GC-stress retires the overflow TLAB at every collection. Before, each medium cell
/// then took a fresh page, so `n` old medium cells kept `n` pages, and every stress GC walked
/// them all (V1 and the checked sweep). Now a medium cell takes a free-line run of a
/// recyclable page first: 200 rooted cells of 496 B (2 lines each, 100 KiB) fit one page.
/// S0 and S1, with the verify after each GC (as the CLI and the test262 runner run GC-stress).
/// Without GC-stress a medium cell still starts a fresh overflow page (`holes_and_overflow`).
#[test]
#[cfg_attr(miri, ignore = "slow under Miri")]
fn gc_stress_medium_cells_share_a_page() {
    for generational in [false, true] {
        let heap = test_heap(|c| {
            c.generational = generational;
            c.gc_stress = 1;
            c.verify_after_gc = true;
        });
        let keep = heap.new_global(Value::UNDEFINED);
        // The list is a LOS cell, so the small pages hold only the medium cells.
        let list = new_node(&heap, 0, 1100);
        heap.set_global(keep, list.to_value());
        let n = 200u32;
        for i in 0..n {
            let c = new_node(&heap, i + 1, 60); // 496 B: medium
            store(&heap, list, i as usize, c.to_value());
        }
        let st = heap.stats();
        assert!(
            st.collections >= u64::from(n),
            "GC-stress: a GC per allocation"
        );
        assert_eq!(
            st.small_pages, 1,
            "S1 {generational}: {n} medium cells of 496 B fit one page"
        );
        // The cells are intact and do not overlap (the verify checks the cell order).
        for i in 0..n {
            let c = CellPtr::from_value(slot(list, i as usize).get()).unwrap();
            assert_eq!(node_id(c), i + 1);
        }
        heap.verify().expect("verifier");
        heap.drop_global(keep);
    }
}

/// The allocation fast path (GCPAR3): the TLAB fills its hole with `undefined` ahead of the
/// cursor (one 4 KiB step, then a longer one when a cell passes the limit), so a TLAB cell
/// writes only word0 and its VO bit. Checked on a fresh page (zero memory before) and on a
/// reused hole whose dead cells still hold other bits (no zap), on the fast path and on the
/// slow path (GC stress), and for cells past several steps. Before GCPAR3 each cell filled
/// only its own words, so the rest of the hole kept the old bits.
#[test]
#[cfg_attr(miri, ignore = "slow under Miri")]
fn a_tlab_fills_its_hole_with_undefined() {
    fn hole_is_undefined(heap: &Heap, what: &str) {
        let (cursor, limit) = raw_tlab(heap);
        let (end, filled) = {
            let inner = heap.inner.borrow();
            (inner.tlab_end, inner.tlab_filled)
        };
        // GC stress keeps the limit at 0; else the limit is the end of the filled part.
        assert!(limit == 0 || limit == filled, "{what}: limit {limit:#x}");
        assert!(filled <= end, "{what}");
        let end = filled;
        assert!(cursor != 0 && cursor <= end, "{what}: a TLAB");
        for a in (cursor..end).step_by(8) {
            // SAFETY: [cursor, end) is the committed, unused rest of the TLAB hole.
            let w = unsafe { heap_ptr(heap, a).cast::<u64>().read() };
            assert_eq!(w, VALUE_UNDEFINED, "{what}: word {a:#x} of the hole");
        }
    }
    for stress in [0, 1] {
        let heap = test_heap(|c| {
            c.zap = false;
            c.gc_stress = stress;
        });
        let keep = heap.new_global(Value::UNDEFINED);
        let list = new_node(&heap, 0, 1100); // a LOS cell
        heap.set_global(keep, list.to_value());
        let a = new_node(&heap, 1, 2);
        hole_is_undefined(&heap, "fresh page");
        // Cells past several fill steps (a fresh page is one hole of 256 KiB).
        for i in 0..100 {
            let c = new_node(&heap, 5000 + i, 30);
            for j in 0..30 {
                assert_eq!(slot(c, j).bits(), VALUE_UNDEFINED, "cell {i} slot {j}");
            }
        }
        hole_is_undefined(&heap, "after 25 KiB");
        // Fill the page with cells whose slots hold numbers; keep every 4th one.
        for i in 0..800 {
            let c = new_node(&heap, i + 2, 30); // 256 B, one line
            for j in 0..30 {
                store(&heap, c, j, Value::int32(j as i32 + 1));
            }
            if i % 4 == 0 {
                store(&heap, list, i as usize / 4, c.to_value());
            }
        }
        heap.collect_with_words(&[]);
        heap.finish_sweeping();
        // The next hole is a free run of the old page: dead cells with number bits.
        let b = new_node(&heap, 9000, 4);
        for j in 0..4 {
            assert_eq!(
                slot(b, j).bits(),
                VALUE_UNDEFINED,
                "slot {j} of a reused hole"
            );
        }
        hole_is_undefined(&heap, "reused hole");
        heap.verify().expect("verifier");
        heap.drop_global(keep);
        black_box((a, b));
    }
}

/// `fill_undefined` writes its words and no other one: short runs (a loop of stores) and long ones
/// (`rep stosq` on x86-64), on both sides of the limit between them, at each start in a line.
#[test]
fn fill_undefined_writes_its_words_only() {
    const OTHER: u64 = 0x0123_4567_89AB_CDEF;
    for words in [0, 1, 2, 31, 127, 128, 129, 512, 1000] {
        for start in 0..8 {
            let mut mem = vec![OTHER; start + words + 9];
            // SAFETY: the words [start, start + words) lie in `mem`, which this test owns.
            unsafe { fill_undefined(mem.as_mut_ptr().add(start), words) };
            for (i, &w) in mem.iter().enumerate() {
                let want = if (start..start + words).contains(&i) {
                    VALUE_UNDEFINED
                } else {
                    OTHER
                };
                assert_eq!(w, want, "word {i} of a run of {words} from {start}");
            }
        }
    }
}

/// LONG-FILL: the steps of a hole double from 4 KiB to 64 KiB and end at its end, and the next hole
/// starts with 4 KiB again. Under GC-stress each cell gets a new hole, so each step is a first one.
#[test]
#[cfg_attr(miri, ignore = "slow under Miri")]
fn the_fill_steps_of_a_hole_grow() {
    let heap = test_heap(|_| {});
    let first = new_node(&heap, 1, 30).addr(); // 256 B, one line
    let (mut from, mut steps) = (first, Vec::new());
    let end = heap.inner.borrow().tlab_end;
    loop {
        let (cursor, limit) = raw_tlab(&heap);
        if cursor == end {
            break;
        }
        if limit != from {
            steps.push((limit - from) / 1024);
            from = limit;
        }
        new_node(&heap, 1, 30);
    }
    let whole = (end - first) / 1024;
    let mut want = vec![4, 8, 16, 32, 64, 64];
    want.push(whole - want.iter().sum::<usize>());
    assert_eq!(steps, want);
    let next = new_node(&heap, 1, 30).addr();
    assert_eq!(raw_tlab(&heap).1, next + TLAB_FILL_STEP, "a new hole");
    assert!(want.iter().all(|k| k * 1024 <= TLAB_FILL_MAX));

    let heap = test_heap(|c| c.gc_stress = 1);
    for _ in 0..3 {
        let a = new_node(&heap, 1, 30).addr();
        assert_eq!(heap.inner.borrow().tlab_filled, a + TLAB_FILL_STEP);
    }
}

#[test]
#[cfg_attr(miri, ignore = "slow under Miri")]
fn out_of_memory_after_one_collection() {
    let heap = test_heap(|c| c.max_heap_bytes = 4 * PAGE_SIZE);
    let mut handles = Vec::new();
    let err = loop {
        match heap.alloc(NODE, 100 * 1024) {
            Ok(c) => {
                // SAFETY: a new NODE cell; meta word written before the next GC point.
                unsafe { c.field::<u64>(8).write((100 * 1024 - 16) / 8) };
                handles.push(heap.new_global(c.to_value()));
            }
            Err(e) => break e,
        }
        assert!(handles.len() < 100, "the limit must stop allocation");
    };
    assert_eq!(err, AllocError::OutOfMemory);
    assert!(
        heap.stats().collections >= 1,
        "a collection ran before the failure"
    );
    assert!(heap.stats().committed_bytes <= 4 * PAGE_SIZE);
    for h in handles.drain(..) {
        heap.drop_global(h);
    }
    // With the roots gone, the next allocation collects and succeeds.
    let c = heap.alloc(LEAF, 24).expect("memory is free again");
    black_box(c);
}

/// A LOS cell in chunk 0 and a small page in chunk 1 both die: chunk 0 is decommitted, chunk 1
/// stays cached. Under a limit of one page + 128 KiB, a new small page must reuse the cached
/// chunk instead of committing chunk 0.
#[test]
#[cfg_attr(miri, ignore = "slow under Miri")]
fn cached_page_is_reused_under_the_limit() {
    let heap = test_heap(|c| c.max_heap_bytes = PAGE_SIZE + 128 * 1024);
    let big = new_node(&heap, 1, 12_000);
    let small = heap.alloc(LEAF, 24).unwrap();
    assert!(small.addr() > big.addr());
    black_box((big, small));
    heap.collect_with_words(&[]);
    heap.finish_sweeping();
    let s = heap.stats();
    assert_eq!((s.large_cells, s.small_pages), (0, 0));
    assert_eq!(s.committed_bytes, PAGE_SIZE, "one cached page");
    let c = heap.alloc(LEAF, 24).expect("the cached page is reused");
    assert_eq!(c.addr() & PAGE_MASK, small.addr() & PAGE_MASK);
    assert_eq!(heap.stats().committed_bytes, PAGE_SIZE);
}

#[test]
fn gc_stress_keeps_the_limit_at_zero() {
    let heap = test_heap(|c| c.gc_stress = 1);
    let before = heap.stats().collections;
    for i in 0..10 {
        let c = new_node(&heap, i, 2);
        assert_eq!(
            raw_tlab(&heap).1,
            0,
            "stress: the inline path always misses"
        );
        black_box(c);
    }
    assert_eq!(
        heap.stats().collections - before,
        10,
        "one GC per allocation"
    );
    heap.set_gc_stress(0);
    let c = new_node(&heap, 99, 2);
    assert_ne!(raw_tlab(&heap).1, 0, "stress off: the TLAB limit is back");
    black_box(c);
}

/// One unrooted leaf, the only cell of a fresh small page, allocated in a frame of its own.
/// Returns its address in malloc memory, which the conservative scan never reads.
#[inline(never)]
fn leaf_garbage(heap: &Heap) -> Vec<usize> {
    vec![heap.alloc(LEAF, 24).expect("leaf").addr()]
}

/// Rooted leaves in one page, one after each 8 KB of dead ones.
#[inline(never)]
fn leaves_in_a_page(heap: &Heap) -> (Vec<crate::GlobalHandle>, Vec<usize>) {
    let (mut roots, mut addrs) = (Vec::new(), Vec::new());
    for i in 0..crate::layout::PAGE_CELL_BYTES / 24 - 8 {
        let c = heap.alloc(LEAF, 24).expect("leaf");
        if i % 340 == 0 {
            roots.push(heap.new_global(c.to_value()));
            addrs.push(c.addr());
        }
    }
    (roots, addrs)
}

/// A large cell needs the commit room of a small page that dies in the large allocation's own
/// GC. The page waits in the lazy sweep queue, so the allocation must sweep it before it gives
/// OutOfMemory. Verifier off: it finishes the sweep and would hide the failure.
#[test]
fn a_large_cell_sweeps_dead_pages_before_out_of_memory() {
    let heap = test_heap(|c| c.max_heap_bytes = PAGE_SIZE);
    let dead = leaf_garbage(&heap);
    paint_stack(&dead);
    clear_stack();
    assert_eq!(heap.stats().committed_bytes, PAGE_SIZE);
    let before = heap.stats().collections;
    let big = heap.alloc(NODE, NODE_HEADER + 8 * 2000);
    if let Ok(c) = big {
        // SAFETY: a new NODE cell; meta word written before the next GC point.
        unsafe { c.field::<u64>(8).write(2000) };
    }
    let st = heap.stats();
    assert_eq!(st.last_marked_cells, 0, "the GC found no live cell");
    assert_eq!(st.collections, before + 1, "one GC");
    let big = big.expect("the dead page makes room");
    assert_eq!((st.small_pages, st.large_cells), (0, 1));
    assert!(st.committed_bytes <= PAGE_SIZE);
    assert!(!heap.is_cell(dead[0]) && heap.is_cell(big.addr()));
    heap.verify().expect("verifier");
}

/// As above for a medium cell (> 256 B). The overflow TLAB takes a fresh page, or a long run of a
/// swept page: a leaf in every 8 KB leaves none before the GC of the allocation.
/// A first GC retires the TLAB while the leaves are still rooted.
#[test]
fn a_medium_cell_sweeps_dead_pages_before_out_of_memory() {
    let heap = test_heap(|c| c.max_heap_bytes = PAGE_SIZE);
    let (roots, dead) = leaves_in_a_page(&heap);
    paint_stack(&dead);
    heap.collect_with_words(&[]);
    for g in roots {
        heap.drop_global(g);
    }
    clear_stack();
    let before = heap.stats().collections;
    let m = heap.alloc(NODE, NODE_HEADER + 8 * 128);
    if let Ok(c) = m {
        // SAFETY: a new NODE cell; meta word written before the next GC point.
        unsafe { c.field::<u64>(8).write(128) };
    }
    let st = heap.stats();
    assert_eq!(st.last_marked_cells, 0, "the GC found no live cell");
    assert_eq!(st.collections, before + 1, "one GC");
    let m = m.expect("the dead page makes room");
    assert_eq!(st.small_pages, 1);
    assert_eq!(st.committed_bytes, PAGE_SIZE);
    assert_eq!(
        m.addr() & PAGE_MASK,
        dead[0] & PAGE_MASK,
        "the dead page is reused"
    );
    assert!(heap.is_cell(m.addr()));
    heap.verify().expect("verifier");
}

/// Allocates `count` unrooted 4,016-byte medium cells (overflow TLAB pages) in a separate frame
/// so the conservative stack scan does not retain them across subsequent collections.
#[inline(never)]
#[cfg(not(miri))]
fn medium_garbage_until_gc(heap: &Heap, max_allocs: u32) -> u64 {
    let before = heap.stats().collections;
    for i in 0..max_allocs {
        let c = new_node(heap, i, 500); // 4,016 B -> overflow pages
        black_box(c);
        if heap.stats().collections > before {
            return heap.stats().collections;
        }
    }
    heap.stats().collections
}

/// F1 PAGE-POOL-GROW: an automatic budget GC expands the small-page cache up to
/// `(budget / PAGE_SIZE).clamp(16, 256)` so > 16 ordinary pages stay cached and are reused
/// without decommit/recommit churn (both S1 and S0).
#[test]
#[cfg_attr(miri, ignore = "allocates > 8 MiB")]
fn adaptive_page_cache_retains_more_than_floor_after_budget_gc() {
    #[cfg(not(miri))]
    {
        use crate::memory::MIN_CACHED_FREE_PAGES;
        const MIB: usize = 1 << 20;

        for generational in [true, false] {
            let heap = test_heap(|c| {
                c.generational = generational;
                c.initial_budget = 8 * MIB;
            });
            let gcs = medium_garbage_until_gc(&heap, 4_000);
            clear_stack();
            assert_eq!(gcs, 1, "gen {generational}: one automatic budget GC");
            heap.finish_sweeping();
            let (cap, cached, cached_bytes) = {
                let inner = heap.inner.borrow();
                (
                    inner.mem.max_cached_pages(),
                    inner.mem.cached_pages(),
                    inner.mem.cached_bytes(),
                )
            };
            assert_eq!(cap, 8 * MIB / PAGE_SIZE, "gen {generational}: cap = 32");
            assert!(
                cached > MIN_CACHED_FREE_PAGES,
                "gen {generational}: expected > {MIN_CACHED_FREE_PAGES} cached pages, got {cached}"
            );
            assert_eq!(cached_bytes, cached * PAGE_SIZE);
            // Reusing the cached pages needs no new reservation growth or commits.
            let high_before = heap.inner.borrow().mem.high();
            let committed_before = heap.stats().committed_bytes;
            for i in 0..500u32 {
                black_box(new_node(&heap, 10_000 + i, 500));
            }
            assert_eq!(heap.inner.borrow().mem.high(), high_before);
            assert_eq!(heap.stats().committed_bytes, committed_before);
            heap.verify().expect("verifier");
        }
    }
}

/// F1 PAGE-POOL-GROW: explicit `Heap::collect()` trims the adaptive small-page cache back down
/// to `MIN_CACHED_FREE_PAGES` (16 pages = 4 MiB) and immediately reduces `committed_bytes`, and
/// pages swept afterward also obey the floor.
#[test]
#[cfg_attr(miri, ignore = "allocates > 8 MiB")]
fn explicit_collect_trims_adaptive_cache_to_floor() {
    #[cfg(not(miri))]
    {
        use crate::memory::MIN_CACHED_FREE_PAGES;
        const MIB: usize = 1 << 20;

        let heap = test_heap(|c| {
            c.generational = true;
            c.initial_budget = 8 * MIB;
        });
        assert_eq!(medium_garbage_until_gc(&heap, 4_000), 1);
        clear_stack();
        heap.finish_sweeping();
        let cached_before = heap.inner.borrow().mem.cached_pages();
        let committed_before = heap.stats().committed_bytes;
        assert!(
            cached_before > MIN_CACHED_FREE_PAGES,
            "need expanded cache before trim: {cached_before}"
        );
        // Explicit collect trims existing cached pages immediately (even before finish_sweeping).
        heap.collect();
        let (cap_mid, cached_mid, committed_mid) = {
            let inner = heap.inner.borrow();
            (
                inner.mem.max_cached_pages(),
                inner.mem.cached_pages(),
                inner.mem.committed_bytes(),
            )
        };
        assert_eq!(cap_mid, MIN_CACHED_FREE_PAGES);
        assert!(cached_mid <= MIN_CACHED_FREE_PAGES);
        assert!(
            committed_mid < committed_before,
            "trim must reduce committed bytes: {committed_before} -> {committed_mid}"
        );
        heap.finish_sweeping();
        assert!(heap.inner.borrow().mem.cached_pages() <= MIN_CACHED_FREE_PAGES);
        assert!(heap.stats().committed_bytes < committed_before);
        heap.verify().expect("verifier");
    }
}

/// F1 PAGE-POOL-GROW (H08:68): shape pages are NEVER cached even after an automatic budget GC
/// expands `max_cached_pages` above `MIN_CACHED_FREE_PAGES`.
#[test]
#[cfg_attr(miri, ignore = "allocates > 8 MiB")]
fn shape_pages_stay_decommitted_after_adaptive_cache_expansion() {
    #[cfg(not(miri))]
    {
        use crate::layout::{MAX_SMALL_SIZE, PAGE_CELL_BYTES};
        use crate::memory::{Chunk, MIN_CACHED_FREE_PAGES};
        use crate::{CellKind, CellSize, Space};
        const MIB: usize = 1 << 20;
        const BIG_SHAPE: KindId = KindId::new(21).unwrap();

        fn no_trace(_: CellPtr, _: &mut crate::Tracer<'_>) {}

        #[inline(never)]
        fn alloc_dead_shapes(heap: &Heap, n: usize) {
            for _ in 0..n {
                black_box(heap.alloc_shape(BIG_SHAPE, MAX_SMALL_SIZE).unwrap());
            }
        }

        let heap = test_heap(|c| {
            c.generational = true;
            c.initial_budget = 8 * MIB;
            c.shape_space_bytes = 4 * MIB;
            c.cage.align = 1 << 32;
        });
        heap.register_kind_in(
            BIG_SHAPE,
            CellKind {
                name: "test-big-shape",
                size: CellSize::Fixed(MAX_SMALL_SIZE),
                trace: no_trace,
            },
            Space::Shape,
        )
        .unwrap();
        // Expand cache via an automatic budget GC.
        assert_eq!(medium_garbage_until_gc(&heap, 4_000), 1);
        clear_stack();
        heap.finish_sweeping();
        assert!(heap.inner.borrow().mem.max_cached_pages() > MIN_CACHED_FREE_PAGES);
        // Allocate 3 full shape pages of garbage, then trigger a second automatic budget GC.
        let per_page = PAGE_CELL_BYTES / MAX_SMALL_SIZE;
        alloc_dead_shapes(&heap, per_page * 3);
        clear_stack();
        assert_eq!(heap.stats().shape_pages, 3);
        let gcs = medium_garbage_until_gc(&heap, 4_000);
        clear_stack();
        assert!(gcs >= 2);
        heap.finish_sweeping();
        let inner = heap.inner.borrow();
        assert!(inner.mem.max_cached_pages() > MIN_CACHED_FREE_PAGES);
        assert_eq!(
            inner
                .mem
                .small_pages()
                .filter(|&i| inner.mem.is_shape_chunk(i))
                .count(),
            0,
            "all dead shape pages swept"
        );
        for idx in 0..3 {
            assert!(inner.mem.is_shape_chunk(idx));
            assert_eq!(
                inner.mem.chunk(idx),
                Chunk::Free { committed: false },
                "shape chunk {idx} must be decommitted, never cached"
            );
        }
        drop(inner);
        heap.verify().expect("verifier");
    }
}

/// F1 PAGE-POOL-GROW: allocating a large object via `Heap::alloc` evicts cached small pages
/// above `MIN_CACHED_FREE_PAGES` so LOS commits do not stack RSS on top of the expanded cache:
/// one page per page of the object, or (WARM-PAGES) as many as keep the committed bytes at the
/// bytes that the heap had in use before.
#[test]
#[cfg_attr(miri, ignore = "allocates > 8 MiB")]
fn large_allocation_evicts_expanded_page_cache_above_floor() {
    #[cfg(not(miri))]
    {
        use crate::memory::MIN_CACHED_FREE_PAGES;
        const MIB: usize = 1 << 20;

        #[inline(never)]
        fn dead_los(heap: &Heap) {
            black_box(new_node(heap, 99, 130_000)); // ~1 MiB (4 chunks)
        }

        let heap = test_heap(|c| {
            c.generational = true;
            c.initial_budget = 8 * MIB;
        });
        // Occupy chunks 0..4 with a LOS cell so the subsequent small pages take chunks 4..;
        // the budget GC frees the LOS (leaving 0..4 uncached free) and caches the small pages.
        dead_los(&heap);
        clear_stack();
        assert_eq!(medium_garbage_until_gc(&heap, 4_000), 1);
        clear_stack();
        heap.finish_sweeping();
        // Every chunk that the heap ever took: at most this many bytes were in use at the GC.
        let peak = heap.inner.borrow().mem.high() * PAGE_SIZE;
        let cached_before = heap.inner.borrow().mem.cached_pages();
        let committed_before = heap.stats().committed_bytes;
        assert!(
            cached_before >= MIN_CACHED_FREE_PAGES + 4,
            "need at least 4 pages above floor: {cached_before}"
        );
        // Allocate a ~1 MiB (4-chunk) LOS object into the uncached 0..4 run.
        let big = new_node(&heap, 1, 130_000);
        let cached_after = heap.inner.borrow().mem.cached_pages();
        let committed_after = heap.stats().committed_bytes;
        let evicted = cached_before - cached_after;
        assert!(
            evicted == 4 || (evicted < 4 && committed_after <= peak),
            "4-chunk LOS must evict 4 cached pages above floor, or fit in the {peak} bytes of the \
             peak: {cached_before} -> {cached_after}, {committed_after} committed"
        );
        assert!(
            cached_after >= MIN_CACHED_FREE_PAGES,
            "offset eviction must stop at floor: {cached_after}"
        );
        assert!(
            committed_after <= committed_before.max(peak),
            "LOS commit must not increase committed bytes above cached pool: {committed_before} -> {committed_after}"
        );
        black_box(big);
        heap.verify().expect("verifier");
    }
}

/// F1 PAGE-POOL-GROW: `max_heap_bytes` / OOM limits are never violated by an expanded cache,
/// and hitting OOM trims the cache cap back to the floor.
#[test]
#[cfg_attr(miri, ignore = "allocates > 8 MiB")]
fn expanded_cache_never_violates_max_heap_bytes_or_oom() {
    #[cfg(not(miri))]
    {
        use crate::memory::MIN_CACHED_FREE_PAGES;
        const MIB: usize = 1 << 20;
        let limit = 6 * MIB;

        let heap = test_heap(|c| {
            c.generational = true;
            c.initial_budget = 5 * MIB;
            c.max_heap_bytes = limit;
        });
        assert_eq!(medium_garbage_until_gc(&heap, 3_000), 1);
        clear_stack();
        heap.finish_sweeping();
        let cached_before = heap.inner.borrow().mem.cached_pages();
        assert!(
            cached_before > MIN_CACHED_FREE_PAGES,
            "expected > 16 cached pages under 6 MiB limit: {cached_before}"
        );
        assert!(heap.stats().committed_bytes <= limit);
        // Allocate a ~5 MiB LOS object: requires evicting cached pages below the 16-page floor.
        let big = new_node(&heap, 1, (5 * MIB - NODE_HEADER) / 8);
        let g = heap.new_global(big.to_value());
        assert!(heap.stats().committed_bytes <= limit);
        // A second ~5 MiB LOS object cannot fit under the 6 MiB limit -> OutOfMemory, and the
        // OOM recovery path trims `max_cached_pages` back to `MIN_CACHED_FREE_PAGES`.
        assert_eq!(
            heap.alloc(NODE, 5 * MIB),
            Err(AllocError::OutOfMemory),
            "must fail with OutOfMemory above max_heap_bytes"
        );
        assert!(heap.stats().committed_bytes <= limit);
        assert_eq!(
            heap.inner.borrow().mem.max_cached_pages(),
            MIN_CACHED_FREE_PAGES
        );
        heap.drop_global(g);
        heap.verify().expect("verifier");
    }
}

/// F1 PAGE-POOL-GROW: when a large allocation triggers an automatic budget GC and commits
/// while dead small pages are still queued for lazy sweep, `alloc_large` reduces
/// `max_cached_pages` so finishing the sweep cannot refill the cache on top of the LOS commit.
#[test]
#[cfg_attr(miri, ignore = "allocates > 8 MiB")]
fn large_allocation_triggering_budget_gc_bounds_deferred_sweep_cache() {
    #[cfg(not(miri))]
    {
        const MIB: usize = 1 << 20;

        #[inline(never)]
        fn medium_garbage_bytes(heap: &Heap, target_bytes: usize) {
            let mut n = 0usize;
            while n < target_bytes {
                black_box(new_node(heap, n as u32, 500)); // 4,016 B -> overflow pages
                n += 4_016;
            }
        }

        let heap = test_heap(|c| {
            c.generational = true;
            c.initial_budget = 8 * MIB;
        });
        // Allocate ~7 MiB (~28 small pages), just below the 8 MiB budget (0 GCs so far).
        medium_garbage_bytes(&heap, 7 * MIB);
        clear_stack();
        assert_eq!(heap.stats().collections, 0);
        // A ~2 MiB (8-chunk) LOS pushes past the 8 MiB budget: triggers budget GC #1 (which
        // queues the ~28 dead small pages for lazy sweep with `cached == 0`), then commits the
        // LOS before sweeping runs.
        let big = new_node(&heap, 1, (2 * MIB - 128) / 8);
        let g = heap.new_global(big.to_value());
        assert_eq!(heap.stats().collections, 1);
        assert!(
            heap.unswept_pages() >= 20,
            "small pages must still be queued for lazy sweep"
        );
        assert_eq!(
            heap.inner.borrow().mem.max_cached_pages(),
            8 * MIB / PAGE_SIZE - 8,
            "8-chunk LOS must reduce max_cached_pages from 32 to 24"
        );
        heap.finish_sweeping();
        let (cached_pages, cached_bytes) = {
            let inner = heap.inner.borrow();
            (inner.mem.cached_pages(), inner.mem.cached_bytes())
        };
        assert!(
            cached_pages <= 24,
            "deferred sweep must not refill cache past 24 pages: {cached_pages}"
        );
        assert!(
            cached_bytes + 2 * MIB <= 8 * MIB,
            "cached ({cached_bytes}) + LOS (2 MiB) must stay within the 8 MiB cap"
        );
        heap.drop_global(g);
        heap.verify().expect("verifier");
    }
}

/// F1 PAGE-POOL-GROW: when a commit fails after an automatic major GC with empty sweep queues
/// and an expanded cache, `sweep_before_out_of_memory` trims the cache and triggers the
/// one-shot retry so the allocation succeeds instead of returning `OutOfMemory`.
#[test]
#[cfg_attr(miri, ignore = "allocates > 8 MiB")]
fn oom_recovery_retries_after_trimming_expanded_cache_with_empty_queues() {
    #[cfg(not(miri))]
    {
        use crate::memory::{MIN_CACHED_FREE_PAGES, test_commit_fail};
        use crate::{CellKind, CellSize, Space};
        const MIB: usize = 1 << 20;
        const SHAPE: KindId = KindId::new(22).unwrap();

        fn no_trace(_: CellPtr, _: &mut crate::Tracer<'_>) {}

        #[inline(never)]
        fn fill_just_below_budget(heap: &Heap, budget: usize) {
            let mut i = 0u32;
            while heap.policy_state().allocated_since_gc + PAGE_SIZE <= budget {
                black_box(new_node(heap, i, 500)); // 4,016 B -> overflow pages
                i += 1;
            }
            // Push `allocated_since_gc` right to `budget` (still 0 GCs) so the next 24 B
            // shape allocation triggers the major budget GC.
            let rem = budget.saturating_sub(heap.policy_state().allocated_since_gc);
            if rem >= 256 {
                black_box(new_node(heap, i, 30)); // opens one small-page TLAB hole
            }
        }

        let heap = test_heap(|c| {
            // S0 + verify_after_gc: the budget GC is major (`collected == true`) and verifies
            // by sweeping every dead small page directly into `mem.cached`, leaving all sweep
            // queues empty with > 16 cached pages when `alloc_shape_page` tries to commit.
            c.generational = false;
            c.verify_after_gc = true;
            c.initial_budget = 8 * MIB;
            c.shape_space_bytes = 4 * MIB;
            c.cage.align = 1 << 32;
        });
        heap.register_kind_in(
            SHAPE,
            CellKind {
                name: "test-retry-shape",
                size: CellSize::Fixed(24),
                trace: no_trace,
            },
            Space::Shape,
        )
        .unwrap();
        fill_just_below_budget(&heap, 8 * MIB);
        clear_stack();
        assert_eq!(heap.stats().collections, 0);
        // Trigger budget GC #1 inside `alloc_shape` and fail the first OS commit once:
        // sweep queues are already empty, so only cache trimming makes recovery retry.
        let shape = test_commit_fail::once(|| heap.alloc_shape(SHAPE, 24))
            .expect("retry after cache trim must succeed");
        assert_eq!(heap.stats().collections, 1, "major budget GC ran once");
        assert_eq!(heap.unswept_pages(), 0);
        assert_eq!(
            heap.inner.borrow().mem.max_cached_pages(),
            MIN_CACHED_FREE_PAGES,
            "recovery trimmed cache cap to floor"
        );
        assert!(heap.inner.borrow().mem.cached_pages() <= MIN_CACHED_FREE_PAGES);
        assert!(heap.is_cell(shape.addr()));
        heap.verify().expect("verifier");
    }
}

/// F1 PAGE-POOL-GROW: a burst of sub-page large objects (each just above 8 KiB) totaling
/// `<= 256 KiB` of OS-rounded commits reduces the adaptive cache by only 1 page (both when
/// pages are already cached and when sweeping is deferred), instead of draining the cache.
#[test]
#[cfg_attr(miri, ignore = "allocates > 8 MiB")]
fn sub_page_large_object_burst_does_not_drain_adaptive_cache() {
    #[cfg(not(miri))]
    {
        const MIB: usize = 1 << 20;

        #[inline(never)]
        fn medium_garbage_bytes(heap: &Heap, target_bytes: usize) {
            let mut n = 0usize;
            while n < target_bytes {
                black_box(new_node(heap, n as u32, 500)); // 4,016 B -> overflow pages
                n += 4_016;
            }
        }

        let heap = test_heap(|c| {
            c.generational = true;
            c.initial_budget = 8 * MIB;
        });
        // Trigger budget GC #1 with ~8 MiB of dead small pages queued for deferred sweep.
        medium_garbage_bytes(&heap, 7 * MIB + 3 * PAGE_SIZE);
        clear_stack();
        // Push past budget with a burst of ~12 KiB LOS objects whose aggregate OS-rounded
        // commit is exactly 256 KiB (1 heap page), while sweeping is still deferred.
        let os_page = heap.inner.borrow().mem.os_page();
        let commit_each = (LARGE_CELL_OFFSET + NODE_HEADER + 8 * 1_500).next_multiple_of(os_page);
        assert!(commit_each <= 16 * 1024);
        let count = PAGE_SIZE / commit_each;
        assert!(count >= 16);
        // Trigger budget GC #1 with one final medium allocation, then allocate `count` sub-page
        // LOS objects before sweeping finishes.
        assert_eq!(medium_garbage_until_gc(&heap, 500), 1);
        clear_stack();
        assert!(heap.unswept_pages() >= 28);
        let peak = heap.stats().committed_bytes;
        let mut roots = Vec::with_capacity(count);
        for i in 0..count {
            let c = new_node(&heap, i as u32 + 1, 1_500);
            roots.push(heap.new_global(c.to_value()));
        }
        assert_eq!(heap.stats().collections, 1);
        assert_eq!(
            heap.inner.borrow().mem.max_cached_pages(),
            8 * MIB / PAGE_SIZE - 1,
            "256 KiB aggregate sub-page LOS commits must drop cap by only 1 (32 -> 31)"
        );
        heap.finish_sweeping();
        let cached = heap.inner.borrow().mem.cached_pages();
        // The page cap keeps 31. WARM-PAGES keeps the 32nd page too when the pages and the burst
        // are not more than the heap had in use at the GC.
        assert!(
            (28..=32).contains(&cached),
            "deferred sweep must retain 31 or 32 cached pages, got {cached}"
        );
        let committed = heap.stats().committed_bytes;
        assert!(
            cached <= 31 || committed <= peak,
            "{committed} bytes committed, {peak} at the GC"
        );
        for g in roots {
            heap.drop_global(g);
        }
        heap.verify().expect("verifier");
    }
}

/// Word0 of a new node, as the callers of `alloc_in_tlab` make it.
fn node_word0() -> u64 {
    ep9_value::Word0::pack(ShapeId::new(0), gc_state::WHITE, NODE.get(), 0)
}

/// The next node of a room, with the id `id` and `n` slots.
fn room_node(room: &mut crate::TlabRoom<'_>, id: u32, n: usize) -> CellPtr {
    // SAFETY: the callers ask for a room of all their nodes; word0 is one of a NODE cell, and its meta
    // word is written before any GC.
    unsafe {
        let c = room.cell(NODE_HEADER + 8 * n, node_word0());
        c.field::<u64>(8).write((u64::from(id) << 32) | n as u64);
        c
    }
}

#[test]
fn a_room_gives_cells_in_a_row_and_takes_the_rest_back() {
    let heap = test_heap(|_| {});
    // SAFETY: nothing else allocates while a room is there.
    let room = |size| unsafe { heap.room_in_tlab(size) };
    assert!(room(64).is_none(), "no TLAB before the first allocation");
    assert_eq!(raw_tlab(&heap), (0, 0), "and a no changes nothing");
    let first = new_node(&heap, 0, 0);
    let (cursor, limit) = raw_tlab(&heap);
    let mut r = room(200).expect("one page is free");
    let (a, b) = (room_node(&mut r, 1, 3), room_node(&mut r, 2, 5));
    assert_eq!(
        raw_tlab(&heap),
        (cursor, limit),
        "the cursor moves at the end"
    );
    drop(r);
    assert_eq!((a.addr(), b.addr()), (cursor, cursor + 40));
    assert_eq!(
        raw_tlab(&heap),
        (cursor + 40 + 56, limit),
        "104 bytes are back"
    );
    let next = new_node(&heap, 3, 1);
    assert_eq!(next.addr(), b.addr() + 56);
    for (c, id, n) in [(a, 1, 3), (b, 2, 5), (next, 3, 1)] {
        assert!(heap.is_cell(c.addr()));
        assert_eq!(node_id(c), id);
        assert!((0..n).all(|i| slot(c, i).bits() == VALUE_UNDEFINED), "{id}");
    }
    // A room with no cell changes nothing.
    let before = raw_tlab(&heap);
    drop(room(8192));
    assert_eq!(raw_tlab(&heap).0, before.0);
    store(&heap, a, 0, b.to_value());
    black_box((first, a, b, next));
}

/// Rooms of many sizes up to the end of the hole, and past it: the filled part grows a step at a
/// time, each cell is whole, and a collection finds all of them.
#[test]
fn rooms_go_on_to_the_end_of_the_hole() {
    let heap = test_heap(|_| {});
    let root = new_node(&heap, 0, 1);
    // Miri scans no stack, so a handle holds the list.
    let keep = heap.new_global(root.to_value());
    let mut last = root;
    let (mut rooms, mut nones, mut id) = (0, 0, 0);
    let mut nodes = vec![root.addr()];
    while nones < 3 && id < 40_000 {
        let n = [2, 7, 30, 100, 1][id as usize % 5];
        let size = 3 * (NODE_HEADER + 8 * n);
        // SAFETY: nothing else allocates while the room is there.
        let Some(mut room) = (unsafe { heap.room_in_tlab(size) }) else {
            // The end of a hole: the usual way takes the next one.
            nones += 1;
            id += 1;
            let c = new_node(&heap, id, 1);
            slot(last, 0).init(c.to_value());
            last = c;
            nodes.push(c.addr());
            continue;
        };
        rooms += 1;
        for _ in 0..1 + id % 3 {
            id += 1;
            let c = room_node(&mut room, id, n);
            assert!((0..n).all(|i| slot(c, i).bits() == VALUE_UNDEFINED));
            slot(last, 0).init(c.to_value());
            last = c;
            nodes.push(c.addr());
        }
    }
    assert!(
        rooms > 300 && nones == 3,
        "{rooms} rooms, {nones} times none"
    );
    assert!(nodes.iter().all(|&a| heap.is_cell(a)));
    heap.collect();
    heap.verify().expect("a sound heap");
    let mut c = root;
    for (i, &a) in nodes.iter().enumerate() {
        assert_eq!((c.addr(), node_id(c)), (a, i as u32));
        match CellPtr::from_value(slot(c, 0).get()) {
            Some(next) => c = next,
            None => assert_eq!(i + 1, nodes.len()),
        }
    }
    heap.drop_global(keep);
}

#[test]
fn gc_stress_gives_no_room() {
    let heap = test_heap(|c| c.gc_stress = 1);
    let c = new_node(&heap, 1, 1);
    // SAFETY: nothing else allocates.
    assert!(unsafe { heap.room_in_tlab(16) }.is_none());
    black_box(c);
}

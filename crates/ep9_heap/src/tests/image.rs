//! The image of a heap (image.rs): a heap made from it holds the same cells at the same offsets, its
//! next cells, its budget and its collections are those of the first heap, a graph stays alive through
//! minor and major GCs and under GC-stress, and an image that does not fit changes nothing.

use ep9_value::Value;

use super::*;
use crate::barrier::is_cell_bits;
use crate::image::{AllocState, CellImage, FIRST_BITMAP_WORD, ImagePage, bitmap_words};
use crate::layout::{FIRST_CELL_OFFSET, GRANULE, PAGE_CELL_BYTES, PAGE_SIZE};
use crate::{Space, gc_state};

const SHAPE: KindId = KindId::new(20).unwrap();
const REGION: usize = 1 << 20;

fn shape_trace(c: CellPtr, t: &mut Tracer<'_>) {
    // SAFETY: a live SHAPE cell has Value slots at +8 and +16.
    unsafe {
        t.visit(c.slot(8));
        t.visit_weak(c.slot(16));
    }
}

fn image_heap(tweak: impl FnOnce(&mut HeapConfig)) -> Heap {
    let heap = test_heap(|c| {
        c.shape_space_bytes = REGION;
        c.generational = true;
        tweak(c);
    });
    let shape = CellKind {
        name: "test-shape",
        size: CellSize::Fixed(24),
        trace: shape_trace,
    };
    heap.register_kind_in(SHAPE, shape, Space::Shape).unwrap();
    heap
}

/// The offset of the first word of a kind that is a Value; every word from there on is one.
fn first_value(kind: u8) -> usize {
    match kind {
        k if k == NODE.get() => NODE_HEADER,
        k if k == LEAF.get() => usize::MAX,
        _ => 8,
    }
}

/// The bytes of an image, one entry per page: (cells, starts, pointers).
type Pages = Vec<(Vec<u8>, Vec<u8>, Vec<u8>)>;

struct Written {
    shape: Pages,
    pages: Pages,
    state: AllocState,
}

/// The words of a cell, a pointer as its offset from the cage base; and the offsets of the pointers.
fn words_of(heap: &Heap, c: CellPtr, size: usize) -> (Vec<u64>, Vec<usize>) {
    let base = heap.cage_base() as u64;
    // SAFETY: `live_cells` gave the cell and its size.
    let kind = unsafe { c.header() }.kind();
    let mut pointers = Vec::new();
    let words = (0..size)
        .step_by(8)
        .map(|at| {
            // SAFETY: as above, `at` is a word of the cell.
            let w = unsafe { c.field::<u64>(at).read() };
            if at == 0 {
                // The gc_state of a new cell.
                return w & !(0xFF << 32) | u64::from(gc_state::WHITE) << 32;
            }
            if at >= first_value(kind) && is_cell_bits(w) {
                pointers.push(at);
                return w - base;
            }
            w
        })
        .collect();
    (words, pointers)
}

/// Every live cell: its offset from the cage base and its words.
fn dump(heap: &Heap) -> Vec<(usize, Vec<u64>)> {
    let cells = heap.live_cells().unwrap();
    let of =
        |&(c, size): &(CellPtr, usize)| (c.addr() - heap.cage_base(), words_of(heap, c, size).0);
    cells.iter().map(of).collect()
}

fn write(heap: &Heap) -> Written {
    let state = heap.alloc_state().expect("a simple heap");
    // SAFETY: the tests keep no cell but by handles.
    unsafe { heap.collect_roots_only() };
    let mut w = Written {
        shape: vec![Default::default(); state.shape_pages],
        pages: vec![Default::default(); state.pages],
        state,
    };
    let bit = |bits: &mut [u8], off: usize| {
        let i = off / GRANULE - FIRST_BITMAP_WORD * 64;
        bits[i / 8] |= 1 << (i % 8);
    };
    let cells = heap.live_cells().unwrap();
    // The first pass finds the length of each page, the second one writes it.
    for pass in 0..2 {
        for &(c, size) in &cells {
            let off = c.addr() - heap.cage_base();
            let page = match off.checked_sub(REGION) {
                None => &mut w.shape[off / PAGE_SIZE],
                Some(o) => &mut w.pages[o / PAGE_SIZE],
            };
            let at = off % PAGE_SIZE;
            if pass == 0 {
                page.0.resize(at + size - FIRST_CELL_OFFSET, 0);
                continue;
            }
            let bytes = 8 * bitmap_words(page.0.len());
            page.1.resize(bytes, 0);
            page.2.resize(bytes, 0);
            let (words, pointers) = words_of(heap, c, size);
            for (i, word) in words.iter().enumerate() {
                let to = at - FIRST_CELL_OFFSET + 8 * i;
                page.0[to..to + 8].copy_from_slice(&word.to_ne_bytes());
            }
            bit(&mut page.1, at);
            for p in pointers {
                bit(&mut page.2, at + p);
            }
        }
    }
    w
}

fn with_image<R>(w: &Written, f: impl FnOnce(&CellImage<'_>) -> R) -> R {
    fn view(pages: &Pages) -> Vec<ImagePage<'_>> {
        pages
            .iter()
            .map(|p| ImagePage {
                cells: &p.0,
                starts: &p.1,
                pointers: &p.2,
            })
            .collect()
    }
    let (shape, pages) = (view(&w.shape), view(&w.pages));
    f(&CellImage {
        shape_pages: &shape,
        pages: &pages,
        state: w.state,
        shape_space_bytes: REGION,
    })
}

fn load(heap: &Heap, w: &Written) {
    // SAFETY: `write` made it from a heap with the kinds of `image_heap`.
    with_image(w, |image| unsafe { heap.adopt_image(image) }).expect("a new heap takes the image");
}

fn node(heap: &Heap, id: u64, n: usize) -> CellPtr {
    let c = heap.alloc(NODE, NODE_HEADER + 8 * n).unwrap();
    // SAFETY: the meta word of a new NODE cell.
    unsafe { c.field::<u64>(8).write(id << 32 | n as u64) };
    c
}

fn set(heap: &Heap, c: CellPtr, at: usize, v: Value) {
    // SAFETY: the tests name a Value slot of a live cell.
    unsafe { c.slot(at).set(c.header(), v, heap.barrier()) };
}

fn set_shape_of(heap: &Heap, c: CellPtr, shape: CellPtr) {
    // SAFETY: a live cell and a live shape cell.
    crate::set_shape(
        unsafe { c.header() },
        heap.shape_id_of(shape),
        heap.barrier(),
    );
}

/// A list of `n` nodes, each with a leaf, a weak box and one of 7 shapes; some garbage between them.
/// The first node is the only root.
fn build(heap: &Heap, n: u64) -> crate::GlobalHandle {
    let shapes: Vec<_> = (0..7)
        .map(|_| {
            let s = heap.alloc_shape(SHAPE, 24).unwrap();
            heap.new_global(s.to_value())
        })
        .collect();
    let head = heap.new_global(Value::NULL);
    for i in 0..n {
        node(heap, 900 + i, 3); // garbage
        let c = node(heap, i, 4 + (i as usize % 5));
        set(heap, c, 16, heap.global(head));
        heap.set_global(head, c.to_value());
        let shape = CellPtr::from_value(heap.global(shapes[i as usize % 7])).unwrap();
        set_shape_of(heap, c, shape);
        let leaf = heap.alloc(LEAF, 24).unwrap();
        // SAFETY: the raw words of a new LEAF: a value that looks like a cell pointer.
        unsafe { leaf.field::<u64>(8).write(0x1_0000 + i * 8) };
        set(heap, c, 24, leaf.to_value());
        let weak = heap.alloc(WEAKBOX, 24).unwrap();
        set(heap, weak, 8, leaf.to_value());
        set(heap, c, 32, weak.to_value());
        set(heap, c, 40, Value::int32(i as i32));
    }
    for s in shapes {
        heap.drop_global(s);
    }
    head
}

/// The offset of a rooted cell, as the owner of the roots keeps it in an image.
fn offset_of(heap: &Heap, h: crate::GlobalHandle) -> usize {
    CellPtr::from_value(heap.global(h)).unwrap().addr() - heap.cage_base()
}

fn root_at(heap: &Heap, offset: usize) -> crate::GlobalHandle {
    let (cells, base) = (heap.live_cells().unwrap(), heap.cage_base());
    let found = cells.iter().find(|c| c.0.addr() - base == offset);
    heap.new_global(found.expect("a cell starts there").0.to_value())
}

/// How many nodes fill more than one page.
const TWO_PAGES: u64 = 2200;

#[test]
fn a_new_heap_from_an_image_holds_the_same_cells() {
    for n in if cfg!(miri) {
        vec![40]
    } else {
        vec![1, 100, TWO_PAGES]
    } {
        let a = image_heap(|_| {});
        let head = build(&a, n);
        let w = write(&a);
        assert_eq!(w.pages.len(), if n == TWO_PAGES { 2 } else { 1 });
        let b = image_heap(|_| {});
        load(&b, &w);
        let root = root_at(&b, offset_of(&a, head));
        assert_eq!(dump(&a), dump(&b));
        b.verify().unwrap();
        // The root keeps all of it, through a minor and a major GC.
        b.collect_minor();
        b.collect();
        b.verify().unwrap();
        assert_eq!(dump(&a), dump(&b));
        b.drop_global(root);
        // SAFETY: as in `write`.
        unsafe { b.collect_roots_only() };
        assert!(
            b.live_cells().unwrap().is_empty(),
            "nothing else holds a cell"
        );
    }
}

#[test]
fn the_next_cells_and_the_budget_are_those_of_the_first_heap() {
    let n = if cfg!(miri) { 30 } else { 300 };
    let (a, b) = (image_heap(|_| {}), image_heap(|_| {}));
    let head = build(&a, n);
    let w = {
        let source = image_heap(|_| {});
        build(&source, n);
        write(&source)
    };
    load(&b, &w);
    let _root = root_at(&b, offset_of(&a, head));
    assert_eq!(a.alloc_state(), b.alloc_state());
    assert_eq!(a.stats().allocated_bytes, b.stats().allocated_bytes);
    let place = |h: &Heap, c: CellPtr| c.addr() - h.cage_base();
    for i in 0..if cfg!(miri) { 40 } else { 4000 } {
        let size = [1, 9, 40, 200][i % 4];
        let (x, y) = (node(&a, 7, size), node(&b, 7, size));
        assert_eq!(place(&a, x), place(&b, y), "cell {i}");
        if i % 16 == 0 {
            let (x, y) = (a.alloc_shape(SHAPE, 24), b.alloc_shape(SHAPE, 24));
            assert_eq!(place(&a, x.unwrap()), place(&b, y.unwrap()), "shape {i}");
        }
        assert_eq!(a.stats().collections, b.stats().collections);
    }
    b.verify().unwrap();
}

#[test]
fn an_image_works_under_gc_stress() {
    let a = image_heap(|_| {});
    let head = build(&a, 20);
    let (w, at) = (write(&a), offset_of(&a, head));
    let b = image_heap(|c| {
        c.gc_stress = 1;
        c.verify_after_gc = true;
    });
    load(&b, &w);
    let root = root_at(&b, at);
    let before = dump(&b);
    assert_eq!(before, dump(&a));
    for i in 0..50 {
        let c = node(&b, i, 2);
        set(&b, c, 16, b.global(root));
    }
    // SAFETY: as in `write`.
    unsafe { b.collect_roots_only() };
    assert_eq!(dump(&b), before);
}

/// A word on the stack keeps a dead cell through `collect`, and not through `collect_roots_only`.
#[test]
#[cfg(not(miri))]
fn a_collection_from_the_roots_only_does_not_read_the_stack() {
    let heap = image_heap(|_| {});
    let c = node(&heap, 1, 1);
    heap.collect();
    assert_eq!(heap.live_cells().unwrap().len(), 1);
    let at = core::hint::black_box(c).addr();
    // SAFETY: the test reads no cell after it.
    unsafe { heap.collect_roots_only() };
    assert_eq!(heap.live_cells().unwrap().len(), 0, "{at:#x}");
}

#[test]
fn edges_and_roots_are_recorded() {
    let heap = image_heap(|_| {});
    let head = build(&heap, 3);
    let c = CellPtr::from_value(heap.global(head)).unwrap();
    // SAFETY: a live cell.
    let edges = unsafe { heap.edges_of(c) };
    // SAFETY: Value slots of a live NODE and of a live WEAKBOX.
    let slot = |c: CellPtr, at| CellPtr::from_value(unsafe { c.slot(at) }.get()).unwrap();
    let weak = slot(c, 32);
    assert_eq!(edges, [slot(c, 16), slot(c, 24), weak]);
    // SAFETY: a live cell.
    let edges = unsafe { heap.edges_of(weak) };
    assert_eq!(edges, [slot(weak, 8)], "a weak slot is an edge");
    assert_eq!(heap.root_edges(), [c]);
    let slots = [Slot::new(c.to_value()), Slot::new(Value::int32(1))];
    // SAFETY: the array lives until the range is removed.
    let id = unsafe { heap.add_root_range((&slots[..]).into(), crate::RootStrength::Strong) };
    assert_eq!(heap.root_edges(), [c, c]);
    let ranges = heap.strong_ranges();
    assert_eq!((ranges.len(), ranges[0].len()), (1, 2));
    heap.remove_root(id);
}

#[test]
fn an_image_that_does_not_fit_changes_nothing() {
    let a = image_heap(|_| {});
    build(&a, 5);
    let w = write(&a);
    let refused = |heap: &Heap, w: &Written| {
        let before = heap.stats().allocated_bytes;
        // SAFETY: a refused image is not read.
        let r = with_image(w, |image| unsafe { heap.adopt_image(image) });
        assert_eq!(heap.stats().allocated_bytes, before);
        r.expect_err("refused")
    };
    let used = image_heap(|_| {});
    node(&used, 1, 1);
    assert_eq!(refused(&used, &w), "a heap that is not new");
    let small = image_heap(|c| c.shape_space_bytes = 2 * REGION);
    assert_eq!(refused(&small, &w), "the shape region");
    let full = image_heap(|c| c.max_heap_bytes = PAGE_SIZE);
    assert_eq!(refused(&full, &w), "the heap limit");
    let new = image_heap(|_| {});
    let mut cut = write(&{
        let h = image_heap(|_| {});
        build(&h, 5);
        h
    });
    cut.pages[0].1.pop();
    assert_eq!(refused(&new, &cut), "the size of a page");
    cut.pages[0].1.push(0);
    cut.state.cursor = FIRST_CELL_OFFSET;
    assert_eq!(refused(&new, &cut), "the place of the next cell");
    cut.state = w.state;
    cut.state.pages = 2;
    assert_eq!(refused(&new, &cut), "the place of the next cell");
    // It is still new.
    load(&new, &w);
    assert_eq!(new.stats().allocated_bytes, 2 * PAGE_CELL_BYTES as u64);
}

#[test]
fn a_heap_that_is_not_simple_has_no_alloc_state() {
    let heap = image_heap(|_| {});
    assert_eq!(heap.alloc_state(), None, "no page yet");
    build(&heap, 2);
    assert!(heap.alloc_state().is_some());
    let large = node(&heap, 1, 4000);
    assert_eq!(heap.alloc_state(), None, "a large object");
    let _h = heap.new_global(large.to_value());
    assert!(heap.live_cells().is_none());
    let heap = image_heap(|_| {});
    build(&heap, 2);
    heap.collect();
    assert_eq!(heap.alloc_state(), None, "after a collection");
}

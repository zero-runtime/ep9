//! The cells of a heap as an image (the startup snapshot, H13 part "snapshot build"): what its
//! writer reads from a heap, and the step that puts the pages of an image into a new heap.
//!
//! ```text
//!  writer (ep9_vm::snapshot)                       loader
//!  collect, live_cells   the cells, in order       adopt_image
//!  edges_of, root_edges  what the trace             new pages, as the allocator makes them
//!                        functions visit            + the bytes of the cells
//!  alloc_state           where the next cell        + a start bit for each cell
//!                        goes                       + the cage base on each cell pointer
//! ```
//!
//! An image names a cell by its offset from the cage base: shape pages are the chunks from 0 on,
//! ordinary pages the chunks from the end of the shape region on, as a new heap hands them out.
//! After [`Heap::adopt_image`] the heap is as if the same cells had been allocated in it with no
//! collection since: every cell is young, no page waits for a sweep, the next cell goes behind the
//! last one, and the budget of the first collection counts the pages of the image.

use core::ptr::NonNull;
use core::sync::atomic::Ordering::Relaxed;

use crate::barrier::Slot;
use crate::cell::CellPtr;
pub use crate::heap::AllocState;
use crate::heap::Heap;
use crate::layout::{BITMAP_WORDS, FIRST_CELL_OFFSET, GRANULE, PAGE_CELL_BYTES, PAGE_SIZE};
use crate::memory::Chunk;
use crate::trace::{Context, Mode, Tracer};

/// The first word of a page's bitmap that has a bit of a cell. The bitmaps of an image start here.
pub const FIRST_BITMAP_WORD: usize = FIRST_CELL_OFFSET / GRANULE / 64;

/// The words that a bitmap of an image has for a page with `used` bytes of cells.
pub const fn bitmap_words(used: usize) -> usize {
    ((FIRST_CELL_OFFSET + used) / GRANULE).div_ceil(64) - FIRST_BITMAP_WORD
}

/// One page of an image. A bitmap is a row of little-endian u64 words, one bit per 8 bytes of the
/// page, from [`FIRST_BITMAP_WORD`] on ([`bitmap_words`] of them).
#[derive(Clone, Copy, Debug)]
pub struct ImagePage<'a> {
    /// The bytes of the page from [`FIRST_CELL_OFFSET`] on, to the end of its last cell.
    pub cells: &'a [u8],
    /// A cell starts here.
    pub starts: &'a [u8],
    /// This word is a cell pointer, written as the offset from the cage base.
    pub pointers: &'a [u8],
}

/// The pages of an image.
#[derive(Clone, Copy, Debug)]
pub struct CellImage<'a> {
    pub shape_pages: &'a [ImagePage<'a>],
    pub pages: &'a [ImagePage<'a>],
    /// Where the next cell of each space goes. Its page counts are those of the two lists.
    pub state: AllocState,
    /// The bytes of the shape region: the offset of the first page of `pages`.
    pub shape_space_bytes: usize,
}

impl Heap {
    /// The live cells: those of the shape pages, then those of the other pages, by address, with
    /// their sizes. `None` if a large object is alive. Finishes the lazy sweep first; call it right
    /// after a collection, or a dead cell counts as alive.
    pub fn live_cells(&self) -> Option<Vec<(CellPtr, usize)>> {
        let mut inner = self.inner.borrow_mut();
        inner.finish_sweeping();
        let mut cells = Vec::new();
        for idx in 0..inner.mem.high() {
            match inner.mem.chunk(idx) {
                Chunk::Small => {
                    let page = inner.mem.page(idx);
                    for w in 0..BITMAP_WORDS {
                        let mut starts = page.vo_word(w).load(Relaxed);
                        while starts != 0 {
                            let bit = starts.trailing_zeros() as usize;
                            starts &= starts - 1;
                            let p = inner.mem.ptr(page.addr() + (w * 64 + bit) * GRANULE);
                            // SAFETY: the VO bit of the granule is set, so a cell starts there, and
                            // the sweep has freed the dead ones.
                            let cell = unsafe { CellPtr::from_raw(p.cast()) };
                            cells.push((cell, inner.kinds.cell_size(cell)?));
                        }
                    }
                }
                Chunk::LargeHead { .. } => return None,
                _ => {}
            }
        }
        Some(cells)
    }

    /// The cells that the trace function of `cell` visits, in its order (weak slots too, and not the
    /// shape that word0 names).
    ///
    /// # Safety
    /// `cell` is a live cell of this heap.
    pub unsafe fn edges_of(&self, cell: CellPtr) -> Vec<CellPtr> {
        let inner = self.inner.borrow();
        let mut t = Tracer::new(
            &inner.mem,
            &inner.kinds,
            Mode::Record,
            Vec::new(),
            Vec::new(),
        );
        // SAFETY: the caller's cell is live.
        let kind = unsafe { cell.header() }.kind();
        t.context = Context::Cell(cell, kind);
        let trace = inner
            .kinds
            .get(kind)
            .expect("the kind of a live cell")
            .trace;
        trace(cell, &mut t);
        t.into_recorded()
    }

    /// The cells that every strong root visits: handles, scratch roots, root ranges, root sources.
    pub fn root_edges(&self) -> Vec<CellPtr> {
        let inner = self.inner.borrow();
        let mut t = Tracer::new(
            &inner.mem,
            &inner.kinds,
            Mode::Record,
            Vec::new(),
            Vec::new(),
        );
        self.handles.borrow().visit_strong(&mut t);
        for &b in self.scratch.borrow().iter() {
            t.visit_bits(b);
        }
        self.roots.borrow_mut().visit_strong(&mut t, true);
        t.into_recorded()
    }

    /// The strong root ranges that are not fixed ([`Heap::fix_root_range`]), in the order in which
    /// they were added.
    pub fn strong_ranges(&self) -> Vec<NonNull<[Slot]>> {
        self.roots.borrow().strong_ranges()
    }

    /// Whether [`Heap::adopt_image`] can take `image`. The name of the first thing that does not
    /// fit is the error; nothing is changed.
    pub fn can_adopt(&self, image: &CellImage<'_>) -> Result<(), &'static str> {
        let fits = |p: &ImagePage<'_>| {
            let used = p.cells.len();
            used.is_multiple_of(GRANULE)
                && used <= PAGE_CELL_BYTES
                && p.starts.len() == 8 * bitmap_words(used)
                && p.pointers.len() == 8 * bitmap_words(used)
        };
        let cursor = |pages: &[ImagePage<'_>], at: usize| match pages.last() {
            Some(p) => {
                at.is_multiple_of(GRANULE)
                    && (FIRST_CELL_OFFSET + p.cells.len()..=PAGE_SIZE).contains(&at)
            }
            None => false,
        };
        let (shape, pages, state) = (image.shape_pages, image.pages, &image.state);
        if !shape.iter().chain(pages).all(fits) {
            return Err("the size of a page");
        }
        if (shape.len(), pages.len()) != (state.shape_pages, state.pages)
            || !cursor(shape, state.shape_cursor)
            || !cursor(pages, state.cursor)
        {
            return Err("the place of the next cell");
        }
        let inner = self.inner.borrow();
        if inner.mem.high() > inner.mem.shape_bytes() / PAGE_SIZE
            || inner.mem.small_pages().next().is_some()
            || inner.stats.collections != 0
        {
            return Err("a heap that is not new");
        }
        if image.shape_space_bytes != inner.mem.shape_bytes()
            || shape.len() * PAGE_SIZE > image.shape_space_bytes
        {
            return Err("the shape region");
        }
        if (shape.len() + pages.len()) * PAGE_SIZE > inner.mem.max_committed() {
            return Err("the heap limit");
        }
        Ok(())
    }

    /// Puts the pages of `image` into this new heap (module doc). An error: [`Heap::can_adopt`] (and
    /// nothing changed), or no memory for a page: then the heap holds pages with no cell. Not a GC
    /// point.
    ///
    /// # Safety
    /// The image was written from a heap with the same kinds: a set bit of `starts` is the start of a
    /// cell of a kind that this heap knows, whose size is that of the kind; the cells of a page do not
    /// overlap and end inside of `cells`; a word of a cell that is a cell pointer has its bit in
    /// `pointers` and holds the offset of a cell of the image from the cage base, and no other word
    /// has a bit; the ShapeId in each word0 is 0 or the offset of a shape cell of the image; each
    /// gc_state is WHITE. A word that the image cannot know (a native address) is written by the
    /// caller before anything reads it, and before the next GC point the caller stores the roots.
    pub unsafe fn adopt_image(&self, image: &CellImage<'_>) -> Result<(), &'static str> {
        self.can_adopt(image)?;
        let base = self.cage_base() as u64;
        self.with_new_pages(image, |from, page| {
            // SAFETY: `page` is the base of a new small page: PAGE_SIZE committed bytes that nothing
            // else uses, and `can_adopt` compared the lengths with the page. Bitmap word `w` is for
            // the 512 bytes at `w * 512`.
            unsafe {
                page.add(FIRST_CELL_OFFSET)
                    .copy_from_nonoverlapping(NonNull::from(from.cells).cast(), from.cells.len());
                for (w, bits) in words_of(from.pointers).enumerate() {
                    let first = page
                        .add((FIRST_BITMAP_WORD + w) * 64 * GRANULE)
                        .cast::<u64>();
                    let mut bits = bits;
                    while bits != 0 {
                        let p = first.add(bits.trailing_zeros() as usize);
                        p.write(p.read() + base);
                        bits &= bits - 1;
                    }
                }
            }
            words_of(from.starts)
        })
    }
}

/// The little-endian words of `bytes`.
fn words_of(bytes: &[u8]) -> impl Iterator<Item = u64> {
    let (words, _) = bytes.as_chunks::<8>();
    words.iter().map(|w| u64::from_le_bytes(*w))
}

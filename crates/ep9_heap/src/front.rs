//! The start of a cell moves: the first words of a list go, and the others stay where they are
//! (`shift` of an Array). And the logs of a move of words inside one cell.
//!
//! ```text
//! trim_front(cell, 16)      | w0 | n  | a | b | c | d |        n = 4
//!                           |  nobody's   | w0 | n | c | d |   the caller writes n = 2
//! ```
//!
//! | Cell | What changes | The words before the new start |
//! |---|---|---|
//! | small page | the VO bit and the mark bit go to the new start; a remembered host (GREY) gets its new offset in the list of its page | belong to nobody: no VO bit, so no walk, no scan and no sweep sees them. The next sweep of the page finds their lines free |
//! | large object | `LargeHeader::start` | stay in the area of the object: [`Heap::front_room`] says how many there are, [`Heap::grow_front`] takes them back |
//!
//! | Rule | Why |
//! |---|---|
//! | word0 goes along, with its gc_state | the cell is as old as before, and the logs name it if they did |
//! | the start of a large cell stays in the first chunk | `addr & PAGE_MASK` finds the header (the barrier and compiled code do that) |
//! | the cards count from the start of the area, not of the cell | a dirty card stays right when the start moves |
//! | no small cell while the sweeper THREAD has a page of this heap | it reads the bitmaps and the cell sizes of its pages; [`Heap::trim_front`] gives `None`, and the caller moves the words |
//!
//! None of this is a GC point. A pointer to the old start, on the stack too, names no cell after it.

use core::sync::atomic::Ordering::Relaxed;

use crate::barrier::{gc_state, threshold};
use crate::cell::CellPtr;
use crate::heap::Heap;
use crate::layout::{
    CARD_SIZE, LARGE_CELL_OFFSET, Large, MIN_CELL_SIZE, PAGE_KIND_LARGE, PAGE_KIND_SMALL,
    PAGE_MASK, PAGE_SIZE, Page, PageHeader,
};
use crate::remembered::dirty_card;

/// The page of a cell.
enum Home {
    Small(Page),
    Large(Large),
}

impl Heap {
    /// The most bytes that [`Heap::front_room`] can be.
    pub const MAX_FRONT_ROOM: usize = PAGE_SIZE - MIN_CELL_SIZE - LARGE_CELL_OFFSET;

    /// # Safety
    /// `cell` is a live cell of this heap.
    #[inline(always)]
    unsafe fn home(&self, cell: CellPtr) -> Home {
        let base = cell.addr() & PAGE_MASK;
        debug_assert!(self.contains(cell.addr()));
        // The cage base has the provenance of the whole reservation.
        let base = self
            .cage_ptr()
            .with_addr(core::num::NonZeroUsize::new(base).expect("a cage address"));
        // SAFETY: a live cell starts in the chunk at `base`: a small page, or the first chunk of a
        // large object. Both have their header there, with the kind byte at +4.
        unsafe {
            match base.cast::<PageHeader>().as_ref().kind {
                PAGE_KIND_LARGE => Home::Large(Large::from_base(base)),
                kind => {
                    debug_assert_eq!(kind, PAGE_KIND_SMALL);
                    Home::Small(Page::from_base(base))
                }
            }
        }
    }

    /// The first `by` bytes of `cell` go (module doc): the cell starts `by` bytes later, with the same
    /// word0. The new start, or `None` if nothing changed: the start of a large cell would leave
    /// its first chunk, or the sweeper thread works. Not a GC point.
    ///
    /// # Safety
    /// `cell` is a live cell of this heap, of a kind with a size that its words give; `by` is a
    /// multiple of 8 above 0, and at least 16 bytes of the cell stay. Before the next GC point the
    /// caller writes the word that gives the size, so that the cell ends where it did, and puts
    /// the new start in each slot and root that names the old one.
    #[inline]
    pub unsafe fn trim_front(&self, cell: CellPtr, by: usize) -> Option<CellPtr> {
        debug_assert!(by > 0 && by.is_multiple_of(8));
        // SAFETY: the caller's cell is live, and `by` bytes further on it still has 16 bytes.
        let (home, to) = unsafe { (self.home(cell), cell.field::<u8>(by)) };
        let old = cell.addr();
        match home {
            Home::Large(large) => {
                let start = large.start() + by;
                debug_assert!(by + MIN_CELL_SIZE <= large.cell_bytes());
                if start > PAGE_SIZE - MIN_CELL_SIZE {
                    return None;
                }
                large.header().start.store(start as u32, Relaxed);
            }
            Home::Small(page) => {
                if self.sweeper_works() {
                    return None;
                }
                page.clear_vo(old);
                page.set_vo(old + by);
                if page.unmark(old) {
                    page.mark(old + by);
                }
                // SAFETY: the live cell of the caller.
                if unsafe { cell.header() }.gc_state() == gc_state::GREY {
                    let at = (old - page.addr()) as u32;
                    page.header().remembered.replace(at, at + by as u32);
                }
            }
        }
        // SAFETY: both words lie in the cell, 8-aligned, and are not the same.
        unsafe { Some(move_word0(cell, to)) }
    }

    /// Bytes that the start of `cell` can go back ([`Heap::grow_front`]): 0 for a small cell, and for a
    /// large one what [`Heap::trim_front`] took.
    ///
    /// # Safety
    /// `cell` is a live cell of this heap.
    #[inline]
    pub unsafe fn front_room(&self, cell: CellPtr) -> usize {
        // SAFETY: caller contract.
        match unsafe { self.home(cell) } {
            Home::Large(large) => large.start() - LARGE_CELL_OFFSET,
            Home::Small(_) => 0,
        }
    }

    /// The reverse of [`Heap::trim_front`]: `cell` starts `by` bytes earlier. The new start. Not a GC
    /// point.
    ///
    /// # Safety
    /// As [`Heap::trim_front`], with `by` at most [`Heap::front_room`]. Before the next GC point the caller
    /// also writes each of the `by` bytes after the size word that the cell got: they hold old data.
    #[inline]
    pub unsafe fn grow_front(&self, cell: CellPtr, by: usize) -> CellPtr {
        debug_assert!(by > 0 && by.is_multiple_of(8));
        // SAFETY: caller contract.
        let Home::Large(large) = (unsafe { self.home(cell) }) else {
            panic!("a small cell has no room before its start");
        };
        let start = large.start();
        assert!(by <= start - LARGE_CELL_OFFSET);
        large.header().start.store((start - by) as u32, Relaxed);
        // SAFETY: the area of the cell starts at or before `start - by`.
        unsafe { move_word0(cell, large.cell_ptr().as_ptr()) }
    }

    /// Whether `bytes` more fit in the heap now, with no collection and no higher limit
    /// ([`Heap::max_heap_bytes`]): the question of a caller that can do without them.
    #[inline]
    pub fn has_room(&self, bytes: usize) -> bool {
        bytes <= self.inner.borrow().mem.uncommitted_bytes()
    }

    /// The logs for `bytes` bytes that go from offset `from` to offset `to` of `cell` with no barrier
    /// (before the move or after it). A small host needs nothing: a BLACK one holds no young cell, a
    /// GREY one is in its list, and a WHITE one is young. In a large old one each card that gets a word
    /// from a dirty card becomes dirty. Not a GC point.
    ///
    /// # Safety
    /// `cell` is a live cell of this heap, both ranges lie in it, and no marker runs next to this
    /// thread ([`Heap::moves_in_blocks`]).
    #[inline]
    pub unsafe fn note_moved(&self, cell: CellPtr, from: usize, to: usize, bytes: usize) {
        debug_assert!(self.moves_in_blocks());
        // SAFETY: the live cell of the caller.
        if bytes == 0 || unsafe { cell.header() }.gc_state() > self.barrier().threshold() {
            return;
        }
        // SAFETY: caller contract.
        if let Home::Large(large) = unsafe { self.home(cell) }
            && large.header().dirty.load(Relaxed) != 0
        {
            dirty_moved(large, from, to, bytes);
        }
    }

    /// The logs for `bytes` bytes of Values that go from another cell to offset `to` of `cell` with no
    /// barrier (before the copy or after it): one test for all. Not a GC point.
    ///
    /// # Safety
    /// As [`Heap::note_moved`].
    #[inline]
    pub unsafe fn note_copied(&self, cell: CellPtr, to: usize, bytes: usize) {
        debug_assert!(self.moves_in_blocks());
        // SAFETY: the live cell of the caller.
        let host = unsafe { cell.header() };
        if bytes == 0 || host.gc_state() > self.barrier().threshold() {
            return;
        }
        // SAFETY: caller contract.
        match unsafe { self.home(cell) } {
            Home::Small(_) => crate::remembered::log_store(host, cell.addr() + to),
            Home::Large(large) => {
                let at = large.start() - LARGE_CELL_OFFSET + to;
                for card in at / CARD_SIZE..=(at + bytes - 1) / CARD_SIZE {
                    dirty_card(large.header(), card);
                }
            }
        }
    }

    /// Whether words of a cell can move with plain copies of blocks: no marker reads them meanwhile
    /// (H11; true until S2b).
    #[inline(always)]
    pub fn moves_in_blocks(&self) -> bool {
        self.barrier().threshold() < threshold::MARKING
    }
}

/// [`Heap::note_moved`] in a large object with a dirty card.
#[cold]
#[inline(never)]
fn dirty_moved(large: Large, from: usize, to: usize, bytes: usize) {
    let at = large.start() - LARGE_CELL_OFFSET;
    let (from, to) = (at + from, at + to);
    let h = large.header();
    let Some(cards) = crate::remembered::cards(h) else {
        return;
    };
    // The cards that get a word of card `i` of the source.
    let targets = |i: usize| {
        let lo = (i * CARD_SIZE).max(from) - from + to;
        let hi = ((i + 1) * CARD_SIZE).min(from + bytes) - from + to;
        lo / CARD_SIZE..=(hi - 1) / CARD_SIZE
    };
    // Each source card is read before a target that is the same card can become dirty: the targets of a card
    // are not after it when the words go down, and not before it when they go up.
    let (first, last) = (from / CARD_SIZE, (from + bytes - 1) / CARD_SIZE);
    for k in 0..=last - first {
        let i = if to <= from { first + k } else { last - k };
        if cards[i].load(Relaxed) != 0 {
            for card in targets(i) {
                dirty_card(h, card);
            }
        }
    }
}

/// Copies word0 of `cell` to `to`, the new start of the cell.
///
/// # Safety
/// `to` is an 8-aligned word of the same heap, not the one of `cell`, that nothing else uses.
#[inline(always)]
unsafe fn move_word0(cell: CellPtr, to: *mut u8) -> CellPtr {
    // SAFETY: caller contract.
    unsafe {
        let to = to.cast::<u64>();
        to.write(cell.field::<u64>(0).read());
        CellPtr::from_raw(core::ptr::NonNull::new_unchecked(to).cast())
    }
}

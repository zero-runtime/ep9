//! [`Arena`]: the memory of one job, freed as one.
//!
//! ```text
//!  chunk 64 KiB   [head| a | b | c |....]      retired: full
//!  chunk 128 KiB  [head| d | e |>  free   ]    the newest: `cursor` to `end`
//!  above 1 MiB    [head| one large block  ]    a block of the pool of its own, which goes back at its free
//! ```

use std::alloc::Layout;
use std::cell::Cell;
use std::fmt;
use std::ptr::{self, NonNull};

use crate::ALONE;
use crate::blocks::{Blocks, HugeBlocks};
use crate::pool::{FREED, UNIT};
use crate::raw::{Raw, allocator, moved, slice};

/// The first chunk, and the largest one. Each new one has twice the size of the one before.
const FIRST: usize = UNIT;
const LAST: usize = 2 << 20;
/// A larger block is no part of a chunk.
const LARGE: usize = 1 << 20;
/// The start of a chunk or of a large block. The first bytes behind it have this alignment too.
const HEAD: usize = 64;

/// The memory of one job: a compile, one RegExp. An allocation moves a cursor; a free gives memory back only
/// for the newest block, which also grows and shrinks in place. The rest goes back with [`Arena::reset`] or
/// with the drop. A block above 1 MiB is an exception: it goes back at its free.
///
/// A thread that has many small jobs keeps one arena and resets it after each job.
///
/// ```
/// use ep9_mem::{AMap, AVec, Arena};
/// # use std::hash::RandomState;
/// let mut arena = Arena::new();
/// {
///     let mut nodes: AVec<u32> = Vec::new_in(&arena);
///     nodes.extend([1, 2, 3]);
///     let mut names: AMap<u32, u32, RandomState> = AMap::with_hasher_in(RandomState::new(), &arena);
///     names.insert(nodes[0], nodes[2]);
///     assert_eq!(names[&1], 3);
/// }
/// arena.reset(); // `nodes` and `names` are gone, or this does not compile
/// ```
///
/// ```compile_fail,E0502
/// let mut arena = ep9_mem::Arena::new();
/// let mut nodes = Vec::new_in(&arena);
/// arena.reset();
/// nodes.push(1);
/// ```
///
/// ```compile_fail,E0277
/// let arena = ep9_mem::Arena::new();
/// let nodes: ep9_mem::AVec<u32> = Vec::new_in(&arena);
/// std::thread::scope(|s| { s.spawn(move || drop(nodes)); }); // a vector does not leave its thread
/// ```
pub struct Arena {
    /// The next free byte of the newest chunk. Null: there is no chunk.
    cursor: Cell<*mut u8>,
    /// The end of that chunk, or less if the limit comes first.
    end: Cell<*mut u8>,
    chunk: Cell<Option<NonNull<Chunk>>>,
    large: Cell<Option<NonNull<Large>>>,
    /// The bytes used in all other chunks and in large blocks.
    past: Cell<usize>,
    limit: Cell<usize>,
    /// Larger blocks are large blocks. 0 with [`ALONE`].
    large_from: usize,
    huge: bool,
}

/// The head of a chunk.
struct Chunk {
    /// The one before.
    older: Option<NonNull<Chunk>>,
    /// All its bytes, with the head.
    size: usize,
    /// The bytes used behind the head, when it was retired.
    used: usize,
}

/// The head of a large block.
struct Large {
    newer: Option<NonNull<Large>>,
    older: Option<NonNull<Large>>,
    /// Of the block of the pool, with the head.
    layout: Layout,
}

const _: () = assert!(size_of::<Chunk>() <= HEAD && size_of::<Large>() <= HEAD);
const _: () = assert!(align_of::<Chunk>() <= HEAD && align_of::<Large>() <= HEAD);

/// `Vec` in an arena: 32 bytes. Make it with `Vec::new_in(&arena)`.
pub type AVec<'a, T> = Vec<T, &'a Arena>;
/// A map in an arena. Make it with `AMap::with_hasher_in(hasher, &arena)`.
pub type AMap<'a, K, V, S> = hashbrown::HashMap<K, V, S, &'a Arena>;

// SAFETY: the arena owns its chunks, and each block borrows the arena. So when it moves to another thread, no
// block is in use. `&Arena` is not `Send` (the cells), so no block leaves the thread of its arena.
unsafe impl Send for Arena {}

impl Arena {
    /// An empty arena. It takes memory at its first allocation.
    pub const fn new() -> Arena {
        Arena::with(false, if ALONE { 0 } else { LARGE })
    }

    /// Chunks of 2 MiB with huge pages: for a long job.
    pub const fn huge() -> Arena {
        Arena::with(true, if ALONE { 0 } else { LARGE })
    }

    const fn with(huge: bool, large_from: usize) -> Arena {
        Arena {
            cursor: Cell::new(ptr::null_mut()),
            end: Cell::new(ptr::null_mut()),
            chunk: Cell::new(None),
            large: Cell::new(None),
            past: Cell::new(0),
            limit: Cell::new(usize::MAX),
            large_from,
            huge,
        }
    }

    /// Ends the job: all blocks are gone. The first chunk stays for the next job (64 KiB, or 2 MiB with huge
    /// pages), the others go to the pool.
    pub fn reset(&mut self) {
        self.retire();
        while let Some(large) = self.large.get() {
            // SAFETY: a large block of this arena. `&mut self`: nothing uses a block of the arena.
            unsafe { self.free_large(large) };
        }
        let usual = if self.huge { LAST } else { FIRST };
        while let Some(chunk) = self.chunk.get() {
            // SAFETY: the head of a chunk of this arena, which nobody else reads or writes.
            let Chunk { older, size, used } = unsafe { chunk.read() };
            if older.is_none() && size == usual {
                let start = data(chunk);
                if cfg!(debug_assertions) {
                    // SAFETY: the bytes behind the head up to the last block; no block is in use.
                    unsafe { start.write_bytes(FREED, used) };
                }
                self.cursor.set(start);
                break;
            }
            self.chunk.set(older);
            // SAFETY: a chunk of this arena, with the size of its allocation; no block is in use.
            unsafe { self.free_chunk(chunk, size) };
        }
        if self.chunk.get().is_none() {
            self.cursor.set(ptr::null_mut());
        }
        self.past.set(0);
        self.set_end();
    }

    /// An allocation that would make [`Arena::used_bytes`] larger than this gives an error. The start value
    /// is no limit. [`Arena::reset`] keeps the limit.
    pub fn set_limit(&mut self, bytes: usize) {
        self.limit.set(bytes);
        self.set_end();
    }

    /// The bytes of all blocks since the last reset, with the gaps for their alignment. A block that was freed
    /// counts too, but for the newest one and for those above 1 MiB.
    pub fn used_bytes(&self) -> usize {
        self.past.get() + self.used_here()
    }

    /// The bytes used in the newest chunk.
    fn used_here(&self) -> usize {
        self.chunk
            .get()
            .map_or(0, |chunk| self.cursor.get().addr() - data(chunk).addr())
    }

    /// The end of the newest chunk, or the byte at which the limit is reached.
    fn set_end(&self) {
        let Some(chunk) = self.chunk.get() else {
            return self.end.set(ptr::null_mut());
        };
        // SAFETY: the head of a chunk of this arena.
        let size = unsafe { (*chunk.as_ptr()).size };
        let left = self.limit.get().saturating_sub(self.past.get());
        self.end
            .set(data(chunk).wrapping_add(left.min(size - HEAD)));
    }

    /// The newest chunk gets no more blocks.
    fn retire(&self) {
        if let Some(chunk) = self.chunk.get() {
            let used = self.used_here();
            // SAFETY: the head of a chunk of this arena.
            unsafe { (*chunk.as_ptr()).used = used };
            self.past.set(self.past.get() + used);
        }
    }

    /// Moves the cursor. `None`: the chunk has no room, or there is none.
    #[inline(always)]
    fn bump(&self, layout: Layout) -> Option<NonNull<[u8]>> {
        // No sum here overflows: an address is below 2^48, and the size of a layout, rounded up to its
        // alignment, is below 2^63, so the alignment is at most 2^62.
        let mask = layout.align() - 1;
        let at = self.cursor.get().map_addr(|a| (a + mask) & !mask);
        if at.addr() + layout.size() > self.end.get().addr() {
            return None;
        }
        self.cursor.set(at.wrapping_add(layout.size()));
        Some(slice(NonNull::new(at)?, layout.size()))
    }

    #[cold]
    #[inline(never)]
    fn take_slow(&self, layout: Layout) -> Option<NonNull<[u8]>> {
        let size = layout.size();
        if self.is_large(layout) {
            return self.take_large(layout);
        }
        if size > self.limit.get().saturating_sub(self.used_bytes()) {
            return None;
        }
        // SAFETY: the head of a chunk of this arena.
        let newest = self.chunk.get().map(|c| unsafe { (*c.as_ptr()).size });
        let next = match newest {
            _ if self.huge => LAST,
            Some(size) => (2 * size).min(LAST),
            None => FIRST,
        };
        // The head aligns the first block, but not for more than its own size.
        let gap = if layout.align() > HEAD {
            layout.align()
        } else {
            0
        };
        let size = next.max((HEAD + gap + size).next_power_of_two());
        let chunk = self.parent_take(chunk_layout(size)?)?.cast::<Chunk>();
        self.retire();
        let head = Chunk {
            older: self.chunk.get(),
            size,
            used: 0,
        };
        // SAFETY: a new block of `size` bytes, aligned to `HEAD`.
        unsafe { chunk.write(head) };
        self.chunk.set(Some(chunk));
        self.cursor.set(data(chunk));
        self.set_end();
        self.bump(layout)
    }

    /// The same answer for a block from its allocation to its free: the arena gives no byte more than asked.
    #[inline(always)]
    fn is_large(&self, layout: Layout) -> bool {
        layout.size() > self.large_from || layout.align() > UNIT
    }

    fn take_large(&self, layout: Layout) -> Option<NonNull<[u8]>> {
        if layout.size() > self.limit.get().saturating_sub(self.used_bytes()) {
            return None;
        }
        let whole = with_head(layout)?;
        let block = self.parent_take(whole)?.cast::<u8>();
        // SAFETY: the block has `whole.size()` bytes, and the head and the gap are less.
        let ptr = unsafe { block.add(gap(layout)) };
        // SAFETY: the bytes before `ptr` are at least a head and belong to nobody else.
        unsafe { self.link(head_of(ptr), whole) };
        self.count(0, layout.size());
        Some(slice(ptr, layout.size()))
    }

    /// Puts a large block into the list.
    ///
    /// # Safety
    /// `large` is the place of the head of a block that this arena owns.
    unsafe fn link(&self, large: NonNull<Large>, layout: Layout) {
        let older = self.large.replace(Some(large));
        let head = Large {
            newer: None,
            older,
            layout,
        };
        // SAFETY: the caller's; `older` is the head of another large block of this arena.
        unsafe {
            large.write(head);
            if let Some(older) = older {
                (*older.as_ptr()).newer = Some(large);
            }
        }
    }

    /// Takes a large block out of the list. Returns the layout of its block of the pool.
    ///
    /// # Safety
    /// `large` is in the list of this arena.
    unsafe fn unlink(&self, large: NonNull<Large>) -> Layout {
        // SAFETY: all heads in the list are of blocks that the arena owns.
        unsafe {
            let head = large.read();
            match head.newer {
                Some(newer) => (*newer.as_ptr()).older = head.older,
                None => self.large.set(head.older),
            }
            if let Some(older) = head.older {
                (*older.as_ptr()).newer = head.newer;
            }
            head.layout
        }
    }

    /// The large blocks have `more` bytes in place of `less`.
    fn count(&self, less: usize, more: usize) {
        self.past.set(self.past.get() - less + more);
        self.set_end();
    }

    /// # Safety
    /// `large` is in the list of this arena, and nothing uses its block. It is the start of its block of the
    /// pool, or lies `gap - HEAD` bytes behind it.
    unsafe fn free_large(&self, large: NonNull<Large>) {
        // SAFETY: the caller's.
        unsafe {
            let layout = self.unlink(large);
            self.parent_free(start_of(large, layout), layout);
        }
    }

    /// # Safety
    /// A chunk of this arena that has `size` bytes and is out of its list. No block of it is in use.
    unsafe fn free_chunk(&self, chunk: NonNull<Chunk>, size: usize) {
        if let Some(layout) = chunk_layout(size) {
            // SAFETY: the caller's; the chunk was allocated with this layout.
            unsafe { self.parent_free(chunk.cast(), layout) };
        }
    }

    fn parent_take(&self, layout: Layout) -> Option<NonNull<[u8]>> {
        match self.huge {
            true => HugeBlocks.take(layout),
            false => Blocks.take(layout),
        }
    }

    /// # Safety
    /// As [`Raw::free`], for a block of [`Arena::parent_take`].
    unsafe fn parent_free(&self, ptr: NonNull<u8>, layout: Layout) {
        // SAFETY: the caller's.
        unsafe {
            match self.huge {
                true => HugeBlocks.free(ptr, layout),
                false => Blocks.free(ptr, layout),
            }
        }
    }

    /// # Safety
    /// As [`Raw::grow`] for a larger size and [`Raw::shrink`] for a smaller one, for a block of
    /// [`Arena::parent_take`].
    unsafe fn parent_resize(
        &self,
        ptr: NonNull<u8>,
        old: Layout,
        new: Layout,
    ) -> Option<NonNull<[u8]>> {
        // SAFETY: the caller's.
        unsafe {
            match (self.huge, new.size() >= old.size()) {
                (true, true) => HugeBlocks.grow(ptr, old, new),
                (true, false) => HugeBlocks.shrink(ptr, old, new),
                (false, true) => Blocks.grow(ptr, old, new),
                (false, false) => Blocks.shrink(ptr, old, new),
            }
        }
    }

    /// A large block that stays one. `None`: nothing changed.
    ///
    /// # Safety
    /// As [`Raw::grow`] and [`Raw::shrink`].
    unsafe fn resize_large(
        &self,
        ptr: NonNull<u8>,
        old: Layout,
        new: Layout,
    ) -> Option<NonNull<[u8]>> {
        let more = new.size().saturating_sub(old.size());
        if more > self.limit.get().saturating_sub(self.used_bytes()) {
            return None;
        }
        let whole = with_head(new)?;
        let head = head_of(ptr);
        // SAFETY: the block is a large one of this arena. Out of the list, nobody else points at it, so it may
        // move. Its head moves with it, and `link` writes it again in both cases.
        unsafe {
            let before = self.unlink(head);
            let start = start_of(head, before);
            let Some(block) = self.parent_resize(start, before, whole) else {
                self.link(head, before);
                return None;
            };
            let ptr = block.cast::<u8>().add(gap(new));
            self.link(head_of(ptr), whole);
            self.count(old.size(), new.size());
            Some(slice(ptr, new.size()))
        }
    }

    /// The block ends at the cursor.
    #[inline(always)]
    fn is_newest(&self, ptr: NonNull<u8>, layout: Layout) -> bool {
        ptr.addr().get() + layout.size() == self.cursor.get().addr()
    }
}

/// The first byte behind the head of a chunk.
fn data(chunk: NonNull<Chunk>) -> *mut u8 {
    chunk.as_ptr().cast::<u8>().wrapping_add(HEAD)
}

fn chunk_layout(size: usize) -> Option<Layout> {
    Layout::from_size_align(size, HEAD).ok()
}

/// From the start of its block of the pool to a large block: room for the head, and the alignment.
fn gap(layout: Layout) -> usize {
    layout.align().max(HEAD)
}

/// The block of the pool for a large block.
fn with_head(layout: Layout) -> Option<Layout> {
    let gap = gap(layout);
    Layout::from_size_align(gap.checked_add(layout.size())?, gap).ok()
}

/// The head lies directly before the block.
fn head_of(ptr: NonNull<u8>) -> NonNull<Large> {
    // SAFETY: a large block has at least `HEAD` bytes of its own block of the pool before it (`gap`).
    unsafe { ptr.sub(HEAD) }.cast()
}

/// The start of the block of the pool with this layout, whose alignment is the gap.
fn start_of(large: NonNull<Large>, layout: Layout) -> NonNull<u8> {
    // SAFETY: the head lies `gap - HEAD` bytes behind the start.
    unsafe { large.cast::<u8>().sub(layout.align() - HEAD) }
}

// SAFETY: a block is a part of a chunk that no other block has: the cursor only moves over bytes that are in no
// block, and moves back only over the newest one. Or it is a large block of its own. Chunks and large blocks go
// back in `reset` and in the drop, which need the arena without a borrow, and a large block at its free. No
// method unwinds.
unsafe impl Raw for &Arena {
    #[inline]
    fn take(&self, layout: Layout) -> Option<NonNull<[u8]>> {
        if !self.is_large(layout)
            && let Some(block) = self.bump(layout)
        {
            return Some(block);
        }
        self.take_slow(layout)
    }

    #[inline]
    unsafe fn free(&self, ptr: NonNull<u8>, layout: Layout) {
        if self.is_large(layout) {
            // SAFETY: a large block of this arena that nothing uses any more (the caller).
            unsafe { self.free_large(head_of(ptr)) };
            return self.count(layout.size(), 0);
        }
        if cfg!(debug_assertions) {
            // SAFETY: nothing uses the block any more (the caller).
            unsafe { ptr.write_bytes(FREED, layout.size()) };
        }
        if self.is_newest(ptr, layout) {
            let less = self.cursor.get().wrapping_sub(layout.size());
            self.cursor.set(less);
        }
    }

    #[inline]
    unsafe fn grow(&self, ptr: NonNull<u8>, old: Layout, new: Layout) -> Option<NonNull<[u8]>> {
        if self.is_large(new) {
            if self.is_large(old) {
                // SAFETY: the caller's.
                return unsafe { self.resize_large(ptr, old, new) };
            }
        } else if self.is_newest(ptr, old) {
            let more = new.size() - old.size();
            // Not below 0: the cursor can stand behind the end after a lower limit.
            if more
                <= self
                    .end
                    .get()
                    .addr()
                    .saturating_sub(self.cursor.get().addr())
            {
                self.cursor.set(self.cursor.get().wrapping_add(more));
                // The cursor has the whole chunk, `ptr` only the old block.
                let at = self.cursor.get().wrapping_sub(new.size());
                return Some(slice(NonNull::new(at)?, new.size()));
            }
        }
        // SAFETY: the caller's.
        unsafe { moved(self, ptr, old, new) }
    }

    #[inline]
    unsafe fn shrink(&self, ptr: NonNull<u8>, old: Layout, new: Layout) -> Option<NonNull<[u8]>> {
        if self.is_large(old) {
            if self.is_large(new) {
                // SAFETY: the caller's.
                return unsafe { self.resize_large(ptr, old, new) };
            }
            // Both blocks are there for a moment. That must not fail at the limit.
            let limit = self.limit.replace(usize::MAX);
            self.set_end();
            // SAFETY: the caller's.
            let block = unsafe { moved(self, ptr, old, new) };
            self.limit.set(limit);
            self.set_end();
            // No memory for a chunk: `Vec::shrink_to_fit` would end the process. So the bytes stay where they are,
            // and the large block goes with the next reset. As a small block it is never the newest one: the
            // cursor is in another block of the pool, behind its head.
            return block.or_else(|| Some(slice(ptr, new.size())));
        }
        if self.is_newest(ptr, old) {
            let less = old.size() - new.size();
            self.cursor.set(self.cursor.get().wrapping_sub(less));
        }
        Some(slice(ptr, new.size()))
    }
}

allocator!(['a] &'a Arena);

impl Default for Arena {
    fn default() -> Self {
        Arena::new()
    }
}

impl fmt::Debug for Arena {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Arena")
            .field("used_bytes", &self.used_bytes())
            .field("huge", &self.huge)
            .finish_non_exhaustive()
    }
}

impl Drop for Arena {
    fn drop(&mut self) {
        while let Some(large) = self.large.get() {
            // SAFETY: a large block of this arena; at the drop nothing uses a block of it.
            unsafe { self.free_large(large) };
        }
        while let Some(chunk) = self.chunk.get() {
            // SAFETY: the head of a chunk of this arena; at the drop nothing uses a block of it.
            unsafe {
                let Chunk { older, size, .. } = chunk.read();
                self.chunk.set(older);
                self.free_chunk(chunk, size);
            }
        }
    }
}

#[cfg(test)]
mod tests;

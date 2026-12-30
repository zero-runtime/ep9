//! [`Room`]: one buffer that grows in place, and [`Text`]: the memory of a text of unknown length, which moves
//! into a room when it gets long.

use std::alloc::{AllocError, Layout};
use std::cell::Cell;
use std::mem::ManuallyDrop;
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use ep9_platform::Reservation;
use ep9_platform::va::HUGE_PAGE;

use crate::ALONE;
use crate::blocks::POOL;
use crate::pool::{Outside, UNIT};
use crate::raw::{Raw, allocator, host, moved, slice};
use crate::stats::Huge;

/// The steps in which a room takes memory from the system. Windows counts each of them for the process; other
/// systems count a page at its first use.
const STEP: usize = 1 << 20;

/// The first part of a room has small pages, the rest huge ones, where the system has them. So a buffer of up to
/// 512 KiB takes no 2 MiB, and one that gets longer pays for 128 small pages and then for one fault for each
/// 2 MiB. (Measured with 0 to 2 MiB on 5 processors: less makes a buffer of 0.2 to 0.7 MB up to 38% slower, more
/// makes those above 1 MB slower.)
const SMALL: usize = 512 << 10;

/// The memory of one buffer: a range of addresses of its own that can hold `limit` bytes. The buffer grows in
/// place and is never copied, and the pages behind its end cost nothing.
///
/// It has room for one block at a time, so it fits a `Vec`. A second block, or one above the limit, is an
/// error, which `Vec::try_reserve` gives to the caller.
///
/// `Vec` doubles its size when it grows. Near the limit that is an error although the items would fit, so the
/// limit is twice the largest length, or the caller grows with `try_reserve_exact`.
///
/// ```
/// use ep9_mem::Room;
/// let room = Room::kept(8 << 20).map_or_else(|| Room::new(8 << 20), Ok).unwrap();
/// let mut text = Vec::with_capacity_in(100, room);
/// text.extend_from_slice(b"it grows in place");
/// assert!(text.try_reserve(9 << 20).is_err());
/// let room = text.into_parts_with_allocator().3;
/// room.keep(1 << 20); // for the next text of this thread
/// ```
#[derive(Debug)]
pub struct Room {
    place: Place,
    /// Committed units, from the start.
    open: Cell<u32>,
    /// The most units that its block had. 0: no block is in use.
    used: Cell<u32>,
}

#[derive(Debug)]
enum Place {
    /// It has [`HUGE_PAGE`] bytes more than the limit, see [`start_of`].
    Range(Reservation),
    /// [`ALONE`], or a [`Text`] for which there was no range.
    Host(Host),
}

/// The block is one of the global allocator.
#[derive(Debug)]
struct Host {
    limit: usize,
    block: Cell<Option<(NonNull<u8>, Layout)>>,
}

// SAFETY: the room owns the block, and nobody else has the pointer when the room moves: a block in use is in the
// `Vec` that also has the room.
unsafe impl Send for Host {}

impl Host {
    /// Gives its block the size of `new`.
    ///
    /// # Safety
    /// As [`host::resize`], for the block of this room.
    unsafe fn resize(&self, new: Layout) -> Option<NonNull<[u8]>> {
        // Not the layout of the caller: [`Text::widen`] gives a block one byte less.
        let (ptr, old) = self.block.get()?;
        // SAFETY: the block of this room with its layout, and the caller's.
        let block = unsafe { host::resize(ptr, old, new) }?;
        self.block.set(Some((block.cast(), new)));
        Some(block)
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        if let Some((ptr, layout)) = self.block.take() {
            // SAFETY: the block of this room, with its layout. The room goes, so it is in use no more.
            unsafe { host::free(ptr, layout) };
        }
    }
}

const _: () = assert!(size_of::<Room>() == 48 && align_of::<Room>() <= Text::ALIGN);

/// The room that a thread keeps, and how long the blocks of such rooms were.
struct Kept {
    room: Cell<Option<Room>>,
    /// The most units that a block of it had.
    had: Cell<u32>,
    /// The same since the last [`Room::trim_kept`].
    lately: Cell<u32>,
}

thread_local! {
    static KEPT: Kept = const {
        Kept {
            room: Cell::new(None),
            had: Cell::new(0),
            lately: Cell::new(0),
        }
    };
}

/// The rooms of the process that have a range, also those that a thread keeps ([`Text::MOST_ROOMS`]).
static RANGES: AtomicUsize = AtomicUsize::new(0);

/// `bytes` in whole units.
fn units(bytes: usize) -> u32 {
    u32::try_from(bytes.div_ceil(UNIT)).unwrap_or(u32::MAX)
}

/// Where the block of a room starts in its range: so that [`SMALL`] ends at a multiple of [`HUGE_PAGE`].
fn start_of(range: &Reservation) -> usize {
    (range.base() + SMALL).next_multiple_of(HUGE_PAGE) - SMALL - range.base()
}

/// The bytes committed when `bytes` are needed: whole huge pages past [`SMALL`] when Linux huge pages are
/// enabled, since Linux makes a huge page only where all of it has access.
fn access(bytes: usize, limit: usize, huge: bool) -> usize {
    match bytes.checked_sub(SMALL) {
        Some(rest) if rest > 0 && huge => limit.min(SMALL + rest.next_multiple_of(HUGE_PAGE)),
        _ => bytes,
    }
}

impl Room {
    /// A room for up to `limit` bytes, rounded up to 64 KiB. It takes only addresses.
    pub fn new(limit: usize) -> Result<Room, AllocError> {
        let limit = limit.max(1).checked_next_multiple_of(UNIT);
        let limit = limit.filter(|&bytes| u32::try_from(bytes / UNIT).is_ok());
        let limit = limit.ok_or(AllocError)?;
        if ALONE {
            return Ok(Room::of_host(limit));
        }
        let size = limit.checked_add(HUGE_PAGE).ok_or(AllocError)?;
        let range = Reservation::reserve_counted(size).map_err(|_| AllocError)?;
        RANGES.fetch_add(1, Relaxed);
        Ok(Room {
            place: Place::Range(range),
            open: Cell::new(0),
            used: Cell::new(0),
        })
    }

    /// Its block is one of the global allocator.
    fn of_host(limit: usize) -> Room {
        Room {
            place: Place::Host(Host {
                limit,
                block: Cell::new(None),
            }),
            open: Cell::new(0),
            used: Cell::new(0),
        }
    }

    /// Keeps the room for the next user in this thread, with the pages of its first `bytes` bytes. The other
    /// pages go back. A thread keeps one room, the newest one, until it ends or [`crate::trim`]`(0)`.
    pub fn keep(self, bytes: usize) {
        let used = self.used.replace(0).min(units(bytes));
        if let Place::Host(host) = &self.place
            && let Some((ptr, layout)) = host.block.take()
        {
            // SAFETY: the block of this room, with its layout. The room moved in here, so its block ended.
            unsafe { host::free(ptr, layout) };
        }
        self.close(units(bytes));
        // At the end of a thread there is no place for it any more: then it goes.
        let _ = KEPT.try_with(|kept| {
            kept.had.set(kept.had.get().max(used));
            kept.lately.set(kept.lately.get().max(used));
            kept.room.set(Some(self));
        });
    }

    /// Drops the room that this thread keeps if no block since the last call had a quarter of the size that one
    /// had before. For the end of a GC.
    pub fn trim_kept() {
        let _ = KEPT.try_with(|kept| {
            // A room that is in use stays, and counts as used when it comes back.
            if kept.lately.replace(0) < kept.had.get().div_ceil(4) && kept.room.take().is_some() {
                kept.had.set(0);
            }
        });
    }

    /// The room that this thread keeps, if it can hold `limit` bytes. Its own limit can be larger. Its bytes
    /// are those of the last user.
    pub fn kept(limit: usize) -> Option<Room> {
        let room = KEPT.try_with(|kept| kept.room.take()).ok()??;
        (room.limit() >= limit).then_some(room)
    }

    fn limit(&self) -> usize {
        match &self.place {
            Place::Range(range) => range.size() - HUGE_PAGE,
            Place::Host(host) => host.limit,
        }
    }

    /// Commits the range up to `size` bytes at least. False: above the limit, or no memory.
    fn open(&self, range: &Reservation, size: usize) -> bool {
        let old = self.open.get() as usize * UNIT;
        if size <= old {
            return true;
        }
        let limit = self.limit();
        if size > limit {
            return false;
        }
        let new = match size <= SMALL {
            true => SMALL,
            false => size.next_multiple_of(STEP),
        }
        .min(limit);
        let huge = POOL.limits().huge == Huge::Auto && ep9_platform::has_huge_pages();
        let to = access(new, limit, huge);
        // If rounding up to a whole huge page passes `max_bytes`, fall back to `new` (small pages) so a host
        // limit does not refuse a request that fits.
        let (to, advise_huge) = if POOL.charge(to - old, Outside::Rooms) {
            (to, huge)
        } else if to > new && POOL.charge(new - old, Outside::Rooms) {
            (new, false)
        } else {
            return false;
        };
        let start = start_of(range);
        if range.commit(start + old, to - old).is_err() {
            POOL.uncharge(to - old, Outside::Rooms);
            return false;
        }
        if advise_huge && to > SMALL {
            // Advise only the newly committed huge-page slice so the trailing uncommitted tail stays plain
            // PROT_NONE and `decommit` merges back into it cleanly.
            let from = old.max(SMALL);
            if from < to {
                range.advise_huge(start + from, to - from);
            }
        }
        // `Room::new` checked that the units of the limit fit.
        self.open.set((to / UNIT) as u32);
        true
    }

    /// Gives the pages from `units` on back. The caller has the room alone, with no block in use.
    fn close(&self, units: u32) {
        let open = self.open.get();
        if let Place::Range(range) = &self.place
            && units < open
        {
            let limit = self.limit();
            let from = match units {
                0 => 0,
                _ => {
                    let huge = POOL.limits().huge == Huge::Auto && ep9_platform::has_huge_pages();
                    access((units as usize).saturating_mul(UNIT), limit, huge)
                }
            };
            let to = open as usize * UNIT;
            if from < to {
                let at = start_of(range) + from;
                // `decommit` (not `discard`) releases Linux `Committed_AS` on `reserve_counted` ranges and
                // merges the freed tail back into the trailing PROT_NONE mapping.
                // SAFETY: the room has no block in use (the callers), so nothing points into the range.
                if unsafe { range.decommit(at, to - from) }.is_ok() {
                    self.open.set((from / UNIT) as u32);
                    POOL.uncharge(to - from, Outside::Rooms);
                }
            }
        }
    }
}

/// The committed bytes of the room that this thread keeps.
pub(crate) fn kept_bytes() -> usize {
    let look = |kept: &Kept| {
        let room = kept.room.take()?;
        let bytes = room.open.get() as usize * UNIT;
        kept.room.set(Some(room));
        Some(bytes)
    };
    KEPT.try_with(look).ok().flatten().unwrap_or(0)
}

/// Drops the room that this thread keeps. Returns its committed bytes.
pub(crate) fn drop_kept() -> usize {
    let room = KEPT.try_with(|kept| {
        kept.had.set(0);
        kept.lately.set(0);
        kept.room.take()
    });
    match room {
        Ok(Some(room)) => room.open.get() as usize * UNIT,
        _ => 0,
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        POOL.uncharge(self.open.get() as usize * UNIT, Outside::Rooms);
        if let Place::Range(_) = self.place {
            // It goes with its field.
            RANGES.fetch_sub(1, Relaxed);
        }
    }
}

/// The first byte of the block.
fn first(range: &Reservation) -> Option<NonNull<u8>> {
    // The system made the range, so it is outside of all memory that Rust knows.
    let start = range.base() + start_of(range);
    NonNull::new(ptr::with_exposed_provenance_mut(start))
}

// SAFETY: a room gives out one block at a time, at the start of its range, and keeps the pages of the block
// until the drop or until it moves into `keep`. The block grows and shrinks at its place. With `ALONE` the block
// is one of the global allocator. No method unwinds.
unsafe impl Raw for Room {
    fn take(&self, layout: Layout) -> Option<NonNull<[u8]>> {
        if self.used.get() != 0 || layout.size() > self.limit() {
            return None;
        }
        let block = match &self.place {
            Place::Range(range) => {
                let start = first(range)?;
                let fits = start.addr().get().is_multiple_of(layout.align());
                if !fits || !self.open(range, layout.size()) {
                    return None;
                }
                slice(start, layout.size())
            }
            Place::Host(host) => {
                let block = host::take(layout)?;
                host.block.set(Some((block.cast(), layout)));
                block
            }
        };
        self.used.set(units(layout.size()));
        Some(block)
    }

    unsafe fn free(&self, ptr: NonNull<u8>, layout: Layout) {
        self.used.set(0);
        if let Place::Host(host) = &self.place {
            host.block.set(None);
            // SAFETY: the caller's; a `Vec` with a room gives the layout that it asked for.
            unsafe { host::free(ptr, layout) }
        }
    }

    unsafe fn grow(&self, ptr: NonNull<u8>, _: Layout, new: Layout) -> Option<NonNull<[u8]>> {
        if new.size() > self.limit() {
            return None;
        }
        let block = match &self.place {
            Place::Range(range) => self.open(range, new.size()).then(|| slice(ptr, new.size())),
            // SAFETY: the caller's.
            Place::Host(host) => unsafe { host.resize(new) },
        }?;
        self.used.set(self.used.get().max(units(new.size())));
        Some(block)
    }

    unsafe fn shrink(&self, ptr: NonNull<u8>, _: Layout, new: Layout) -> Option<NonNull<[u8]>> {
        match &self.place {
            Place::Range(_) => Some(slice(ptr, new.size())),
            // SAFETY: the caller's.
            Place::Host(host) => unsafe { host.resize(new) },
        }
    }
}

allocator!([] Room);

/// The memory of a text that is written from its start to an end that nobody knows. Up to 64 KiB it is a block of
/// the global allocator, then it has a [`Room`]: it is copied once and grows in place from there on. The room
/// stays for the next long text of the thread, with at most 16 MiB of its pages ([`Room::trim_kept`]).
///
/// ```text
///  range  | room, 1 page | text ...                      | addresses only, up to 2 GiB
///         |<-- 512 KiB of small pages -->|<-- huge pages, where the system has them
/// ```
///
/// No room (no addresses, no memory, too many rooms, or a host that set [`crate::Limits::max_bytes`]): then a long
/// block too is one of the global allocator, which does not count for that limit. So the length of a text, which JS
/// controls, ends the process only where the global allocator has no memory, and it takes nothing of that limit away
/// from others.
///
/// ```
/// use ep9_mem::Text;
/// let mut text = Vec::new_in(Text);
/// text.extend_from_slice(b"any length");
/// let wide = Text::widen(text, 1);
/// assert_eq!(wide[0], u16::from(b'a'));
/// ```
#[derive(Clone, Copy, Debug, Default)]
pub struct Text;

impl Text {
    /// A block of more bytes is long. (Measured with 32 to 256 KiB: a text just above it pays for the pages of
    /// the short block and for new ones, 5 to 13% of its time with 128 and 256 KiB, nothing with 64.)
    pub const SHORT: usize = 64 << 10;
    /// What a long block leaves for the next one.
    const KEEP: usize = 16 << 20;
    /// The room of a long block: 2 GiB, and a little for the head. Any string, also one of 2^29 two-byte units, has
    /// space for the last doubling of a `Vec`. (With 1 GiB the last step copied up to 800 MB.)
    const LIMIT: usize = (2 << 30) + STEP;
    /// With so many rooms in the process a long text gets no new one. (A script can open 25,000 texts inside of each
    /// other. A room is up to 4 mappings, of which Linux allows a process 65,530; it has 2 GiB of addresses; and
    /// one of 600 KB takes a huge page.)
    pub const MOST_ROOMS: usize = 128;
    /// The bytes before a long block. The first of them hold its room. With them the text starts 16 bytes into a
    /// page (4 KiB, or 16 KiB on macOS arm64), as a large block of glibc does. That matters: the bytes of a long
    /// string start near the start of a page too, a text copies long strings into itself, and at its end it is
    /// copied into one. With 64 bytes 100 KB of objects took 4 to 7% longer on 4 x86-64 processors, and one
    /// string of 100 KB 10 to 19% on 2 of them; with 4,112 bytes on macOS arm64 one string of 100 KB took 1.86
    /// to 2.05 times as long (0.79 to 1.48-1.64 ms; 0.79 ms with 16,400); half a page is 1 to 2% worse than 16
    /// bytes for some texts. (The likely reason: a load that has nearly the low page-offset bits of a store just
    /// before it waits for that store.)
    const HEAD: usize = if cfg!(all(target_vendor = "apple", target_arch = "aarch64")) {
        16384
    } else {
        4096
    } + Text::ALIGN;
    /// The alignment of a long block.
    const ALIGN: usize = 16;

    /// Each byte of `text` as a unit of 16 bits, with space for `more` units behind them. A long text stays at
    /// its place if its room has the space.
    pub fn widen(mut text: Vec<u8, Text>, more: usize) -> Vec<u16, Text> {
        let need = text.len().saturating_add(more);
        if text.capacity() > Text::SHORT {
            text.reserve_exact(need.saturating_mul(2) - text.len());
        }
        if text.capacity() / 2 * 2 <= Text::SHORT {
            let mut wide = Vec::with_capacity_in(need, Text);
            wide.extend(text.iter().map(|&byte| u16::from(byte)));
            return wide;
        }
        let mut text = ManuallyDrop::new(text);
        let (from, len, cap) = (text.as_mut_ptr(), text.len(), text.capacity() / 2);
        let to = from.cast::<u16>();
        // From the end to the start: the unit at `i` goes to the bytes `2 * i` and `2 * i + 1`.
        let mut at = len;
        while at > 0 {
            let mut part = [0u8; 64];
            let n = at.min(part.len());
            at -= n;
            // SAFETY: the block has at least `2 * need` bytes and starts at a multiple of `ALIGN`, so units fit
            // there. The bytes that are still to read end at `at`, and the units go to `2 * at` and above.
            unsafe {
                ptr::copy_nonoverlapping(from.add(at), part.as_mut_ptr(), n);
                for (i, &byte) in part[..n].iter().enumerate() {
                    to.add(at + i).write(u16::from(byte));
                }
            }
        }
        // SAFETY: the long block of `text`, which nobody has any more. All `len` units are written. The block has
        // `2 * cap` bytes or one more, and that is long too: such a block may go back with any long size, because
        // its room knows it.
        unsafe { Vec::from_raw_parts_in(to, len, cap, Text) }
    }

    /// Drops `text` with all its memory: the thread does not keep its room.
    pub fn give_back(text: Vec<u8, Text>) {
        if text.capacity() > Text::SHORT {
            let mut text = ManuallyDrop::new(text);
            let ptr = text.as_mut_ptr();
            // SAFETY: a long block, which nobody has after this call, so its room may move out of it.
            let room = unsafe { head_of(NonNull::new_unchecked(ptr)) }.1;
            drop(ManuallyDrop::into_inner(room));
        }
    }
}

/// Where a block is from. The size and the alignment say it, at the allocation and at each later call.
fn is_long(layout: Layout) -> bool {
    layout.size() > Text::SHORT && layout.align() <= Text::ALIGN
}

/// The layout of a long block with its room before it.
fn with_head(layout: Layout) -> Option<Layout> {
    Layout::from_size_align(layout.size().checked_add(Text::HEAD)?, Text::ALIGN).ok()
}

/// Puts `room` into the first bytes of its block, and gives the rest.
///
/// # Safety
/// `block` is the block of `room`, with a layout of [`with_head`].
unsafe fn put_head(block: NonNull<[u8]>, room: Room) -> NonNull<[u8]> {
    let ptr = block.cast::<u8>();
    // SAFETY: the block has more than `HEAD` bytes and that alignment, which is enough for a `Room`.
    unsafe {
        ptr.cast::<Room>().write(room);
        slice(ptr.add(Text::HEAD), block.len() - Text::HEAD)
    }
}

/// The block with the long text at `ptr`, and its room. The bytes of the room stay there too: only one of the
/// two may be used from now on.
///
/// # Safety
/// `ptr` is a long block of [`Text`] in use.
unsafe fn head_of(ptr: NonNull<u8>) -> (NonNull<u8>, ManuallyDrop<Room>) {
    // SAFETY: `put_head` wrote the room there.
    unsafe {
        let block = ptr.sub(Text::HEAD);
        (block, block.cast::<ManuallyDrop<Room>>().read())
    }
}

// SAFETY: a short block is one of the global allocator, a long one is the block of a room of its own, which lies
// before it. The layout says which of the two it is. No method unwinds.
unsafe impl Raw for Text {
    #[inline]
    fn take(&self, layout: Layout) -> Option<NonNull<[u8]>> {
        if is_long(layout) {
            take_long(layout)
        } else {
            host::take(layout)
        }
    }

    #[inline]
    unsafe fn free(&self, ptr: NonNull<u8>, layout: Layout) {
        // SAFETY: the caller's; the layout says which of the two it is.
        unsafe {
            if is_long(layout) {
                free_long(ptr);
            } else {
                host::free(ptr, layout);
            }
        }
    }

    #[inline]
    unsafe fn grow(&self, ptr: NonNull<u8>, old: Layout, new: Layout) -> Option<NonNull<[u8]>> {
        // SAFETY: as above.
        unsafe {
            if is_long(new) {
                resize_long(ptr, old, new)
            } else {
                host::resize(ptr, old, new)
            }
        }
    }

    #[inline]
    unsafe fn shrink(&self, ptr: NonNull<u8>, old: Layout, new: Layout) -> Option<NonNull<[u8]>> {
        // SAFETY: as above.
        unsafe {
            if is_long(old) {
                resize_long(ptr, old, new)
            } else {
                host::resize(ptr, old, new)
            }
        }
    }
}

#[cold]
#[inline(never)]
fn take_long(layout: Layout) -> Option<NonNull<[u8]>> {
    let layout = with_head(layout)?;
    let limit = Text::LIMIT.max(layout.size().saturating_mul(2));
    let block_in = |room: Room| Some((room.take(layout)?, room));
    // Not beside a limit of the host: see `Text`.
    let room = || match POOL.limits().max_bytes {
        usize::MAX => Room::kept(limit).or_else(|| {
            let free = RANGES.load(Relaxed) < Text::MOST_ROOMS;
            free.then(|| Room::new(limit).ok())?
        }),
        _ => None,
    };
    let (block, room) = room()
        .and_then(block_in)
        .or_else(|| block_in(Room::of_host(limit)))?;
    // SAFETY: the block of this room, with the layout of `with_head`.
    Some(unsafe { put_head(block, room) })
}

/// # Safety
/// `ptr` is a long block of [`Text`] that nothing uses any more.
#[cold]
#[inline(never)]
unsafe fn free_long(ptr: NonNull<u8>) {
    // SAFETY: the caller's. The room moves out of the block, which nobody looks at again.
    let room = ManuallyDrop::into_inner(unsafe { head_of(ptr) }.1);
    if cfg!(debug_assertions) {
        // A late use of the text faults at once.
        room.close(0);
    }
    if ALONE || (matches!(room.place, Place::Range(_)) && POOL.limits().max_bytes == usize::MAX) {
        room.keep(Text::KEEP);
    }
}

/// # Safety
/// As [`Raw::grow`] and [`Raw::shrink`]. One of the two layouts is long.
#[cold]
#[inline(never)]
unsafe fn resize_long(ptr: NonNull<u8>, old: Layout, new: Layout) -> Option<NonNull<[u8]>> {
    if is_long(old) && is_long(new) {
        let (from, to) = (with_head(old)?, with_head(new)?);
        // SAFETY: the caller's. The room comes out first, since the block may move, and goes into the new one. If
        // there is none, the old block is as it was, with its room, and the copy here is forgotten.
        unsafe {
            let (block, room) = head_of(ptr);
            let resized = match to.size() > from.size() {
                true => room.grow(block, from, to),
                false => room.shrink(block, from, to),
            };
            if let Some(block) = resized {
                return Some(put_head(block, ManuallyDrop::into_inner(room)));
            }
        }
    }
    // Into a room, out of it, or past its limit.
    // SAFETY: the caller's.
    unsafe { moved(&Text, ptr, old, new) }
}

allocator!([] Text);

#[cfg(test)]
mod tests;

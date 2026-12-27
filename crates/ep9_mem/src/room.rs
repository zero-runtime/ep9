//! [`Room`]: one buffer that grows in place.

use std::alloc::Layout;
use std::cell::Cell;
use std::ptr::{self, NonNull};

use ep9_platform::Reservation;

use crate::ALONE;
use crate::blocks::POOL;
use crate::pool::{Outside, UNIT};
use crate::raw::{Raw, allocator, host, slice};

/// The steps in which a room takes memory from the system. Windows counts each of them for the process; other
/// systems count a page at its first use.
const STEP: usize = 1 << 20;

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
    /// Its one block is in use.
    taken: Cell<bool>,
}

#[derive(Debug)]
enum Place {
    Range(Reservation),
    /// [`ALONE`].
    Host(Box<Host>),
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
    /// # Safety
    /// As [`host::resize`].
    unsafe fn resize(&self, ptr: NonNull<u8>, old: Layout, new: Layout) -> Option<NonNull<[u8]>> {
        // SAFETY: the caller's.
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

const _: () = assert!(size_of::<Room>() == 32);

thread_local! {
    /// The room that the thread keeps.
    static KEPT: Cell<Option<Room>> = const { Cell::new(None) };
}

impl Room {
    /// A room for up to `limit` bytes, rounded up to 64 KiB. It takes only addresses.
    pub fn new(limit: usize) -> Result<Room, std::alloc::AllocError> {
        let limit = limit.max(1).checked_next_multiple_of(UNIT);
        let limit = limit.filter(|&bytes| u32::try_from(bytes / UNIT).is_ok());
        let limit = limit.ok_or(std::alloc::AllocError)?;
        let place = match ALONE {
            true => Place::Host(Box::new(Host {
                limit,
                block: Cell::new(None),
            })),
            false => Place::Range(
                Reservation::reserve_counted(limit).map_err(|_| std::alloc::AllocError)?,
            ),
        };
        Ok(Room {
            place,
            open: Cell::new(0),
            taken: Cell::new(false),
        })
    }

    /// Keeps the room for the next user in this thread, with the pages of its first `bytes` bytes. The other
    /// pages go back. A thread keeps one room, the newest one, until it ends or [`crate::trim`]`(0)`.
    pub fn keep(self, bytes: usize) {
        self.taken.set(false);
        if let Place::Host(host) = &self.place
            && let Some((ptr, layout)) = host.block.take()
        {
            // SAFETY: the block of this room, with its layout. The room moved in here, so its block ended.
            unsafe { host::free(ptr, layout) };
        }
        let units = u32::try_from(bytes.div_ceil(UNIT)).unwrap_or(u32::MAX);
        self.close(units);
        // At the end of a thread there is no place for it any more: then it goes.
        let _ = KEPT.try_with(|kept| kept.set(Some(self)));
    }

    /// The room that this thread keeps, if it can hold `limit` bytes. Its own limit can be larger. Its bytes
    /// are those of the last user.
    pub fn kept(limit: usize) -> Option<Room> {
        let room = KEPT.try_with(Cell::take).ok()??;
        (room.limit() >= limit).then_some(room)
    }

    fn limit(&self) -> usize {
        match &self.place {
            Place::Range(range) => range.size(),
            Place::Host(host) => host.limit,
        }
    }

    /// Commits the range up to `size` bytes at least. False: above the limit, or no memory.
    fn open(&self, range: &Reservation, size: usize) -> bool {
        let old = self.open.get() as usize * UNIT;
        if size <= old {
            return true;
        }
        if size > range.size() {
            return false;
        }
        let new = size.next_multiple_of(STEP).min(range.size());
        if !POOL.charge(new - old, Outside::Rooms) {
            return false;
        }
        if range.commit(old, new - old).is_err() {
            POOL.uncharge(new - old, Outside::Rooms);
            return false;
        }
        // `Room::new` checked that the units of the limit fit.
        self.open.set((new / UNIT) as u32);
        true
    }

    /// Gives the pages from `units` on back. The caller has the room alone, with no block in use.
    fn close(&self, units: u32) {
        let open = self.open.get();
        if let Place::Range(range) = &self.place
            && units < open
        {
            let (at, len) = (units as usize * UNIT, (open - units) as usize * UNIT);
            // SAFETY: the room has no block in use (the callers), so nothing points into the range.
            if unsafe { range.decommit(at, len) }.is_ok() {
                self.open.set(units);
                POOL.uncharge(len, Outside::Rooms);
            }
        }
    }
}

/// The committed bytes of the room that this thread keeps.
pub(crate) fn kept_bytes() -> usize {
    let look = |kept: &Cell<Option<Room>>| {
        let room = kept.take()?;
        let bytes = room.open.get() as usize * UNIT;
        kept.set(Some(room));
        Some(bytes)
    };
    KEPT.try_with(look).ok().flatten().unwrap_or(0)
}

/// Drops the room that this thread keeps. Returns its committed bytes.
pub(crate) fn drop_kept() -> usize {
    match KEPT.try_with(Cell::take) {
        Ok(Some(room)) => room.open.get() as usize * UNIT,
        _ => 0,
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        // The range goes with its field.
        POOL.uncharge(self.open.get() as usize * UNIT, Outside::Rooms);
    }
}

// SAFETY: a room gives out one block at a time, at the start of its range, and keeps the pages of the block
// until the drop or until it moves into `keep`. The block grows and shrinks at its place. With `ALONE` the block
// is one of the global allocator. No method unwinds.
unsafe impl Raw for Room {
    fn take(&self, layout: Layout) -> Option<NonNull<[u8]>> {
        if self.taken.get() || layout.size() > self.limit() {
            return None;
        }
        let block = match &self.place {
            Place::Range(range) => {
                let start = NonNull::new(ptr::with_exposed_provenance_mut::<u8>(range.base()))?;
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
        self.taken.set(true);
        Some(block)
    }

    unsafe fn free(&self, ptr: NonNull<u8>, layout: Layout) {
        self.taken.set(false);
        if let Place::Host(host) = &self.place {
            host.block.set(None);
            // SAFETY: the caller's.
            unsafe { host::free(ptr, layout) }
        }
    }

    unsafe fn grow(&self, ptr: NonNull<u8>, old: Layout, new: Layout) -> Option<NonNull<[u8]>> {
        if new.size() > self.limit() {
            return None;
        }
        match &self.place {
            Place::Range(range) => {
                let start = NonNull::new(ptr::with_exposed_provenance_mut::<u8>(range.base()))?;
                self.open(range, new.size())
                    .then(|| slice(start, new.size()))
            }
            // SAFETY: the caller's.
            Place::Host(host) => unsafe { host.resize(ptr, old, new) },
        }
    }

    unsafe fn shrink(&self, ptr: NonNull<u8>, old: Layout, new: Layout) -> Option<NonNull<[u8]>> {
        match &self.place {
            Place::Range(_) => Some(slice(ptr, new.size())),
            // SAFETY: the caller's.
            Place::Host(host) => unsafe { host.resize(ptr, old, new) },
        }
    }
}

allocator!([] Room);

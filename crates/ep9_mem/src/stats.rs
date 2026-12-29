//! What a host of the engine sees of the memory here, and what it can set (H40, HH-15).

use crate::blocks::POOL;
use crate::{kept, pages, room};

/// Bytes, but for `kept_slabs`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    /// Addresses that the pool holds. They cost no memory.
    pub reserved: usize,
    /// Blocks of 64 KiB and more that are in use, in whole units of 64 KiB. With [`Source::Host`]: what was
    /// asked for.
    pub in_use: usize,
    /// Free blocks that still have their pages. At most [`Limits::keep_bytes`].
    pub free_warm: usize,
    /// The part of `in_use` and `free_warm` that may have huge pages.
    pub huge: usize,
    /// Memory of [`crate::Kept`] that is in use.
    pub kept_in_use: usize,
    /// The slabs that [`crate::Kept`] holds, in units of 64 KiB. A thread has at most one that nothing is in.
    pub kept_slabs: usize,
    /// Committed bytes of the [`crate::Room`]s, also of those that a thread keeps.
    pub rooms: usize,
}

/// Where blocks come from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Source {
    /// The pool of this crate.
    #[default]
    Own,
    /// The global allocator of the process: for a host whose allocator keeps free blocks itself. Nothing is
    /// kept here then. Blocks that are out go back to where they came from.
    Host,
}

/// Huge pages for the callers that ask for them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Huge {
    /// Where the system has them.
    #[default]
    Auto,
    /// Never. Set it before the first use: a block that has them keeps them.
    Never,
}

/// The limits of the process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The most bytes of free blocks that stay with their pages. A request for more than this sends all of them
    /// back.
    pub keep_bytes: usize,
    /// The most bytes of blocks, rooms and free blocks together. An allocation above it fails, as if the
    /// system had no memory. What lies in the malloc of the host does not count. A parse has no error for that,
    /// so it takes what it needs above this limit from the malloc of the host; the compile of a RegExp does
    /// the same through [`crate::Arena::no_host_limit`].
    pub max_bytes: usize,
    pub huge: Huge,
    pub source: Source,
}

impl Limits {
    /// 32 MiB of free blocks, no maximum.
    pub const fn new() -> Limits {
        Limits {
            // The blocks for texts of up to 510 KB, also if each one has another size. With 16 MiB, programs that
            // compile many such texts took 6 to 13% more time than with malloc (docs/adr/H41).
            keep_bytes: 32 << 20,
            max_bytes: usize::MAX,
            huge: Huge::Auto,
            source: Source::Own,
        }
    }
}

impl Default for Limits {
    fn default() -> Self {
        Limits::new()
    }
}

pub fn stats() -> Stats {
    kept::drain_process();
    let pool = POOL.stats();
    Stats {
        reserved: pool.reserved + pages::reserved_bytes(),
        free_warm: pool.free_warm + pages::warm_bytes(),
        kept_in_use: kept::in_use(),
        kept_slabs: kept::slabs(),
        ..pool
    }
}

/// What [`trim`]`(0)` would give back in this thread now. Much cheaper than [`stats`]: an event loop asks before
/// each wait.
pub fn trim_bytes() -> usize {
    room::kept_bytes()
        + kept::empty_bytes()
        + kept::retired_bytes()
        + pages::warm_bytes()
        + POOL.warm_bytes()
}

pub fn limits() -> Limits {
    POOL.limits()
}

/// Holds from now on, for all threads. Free blocks above a lower `keep_bytes` go back at once; memory that is
/// in use stays, also above a lower `max_bytes`.
pub fn set_limits(limits: Limits) {
    let (limit_gen, keep_now) = POOL.set_limits(limits);
    if limits.source == Source::Host {
        kept::drop_empty();
    }
    let static_cap = match limits.source {
        Source::Host => 0,
        Source::Own => limits.keep_bytes.min(limits.max_bytes),
    };
    pages::set_limit(limit_gen, static_cap, keep_now);
    // Re-enforce `POOL` warm cap after `pages::set_limit` in case `POOL` still exceeds `keep - pages`.
    let left = POOL.keep_limit().saturating_sub(pages::warm_bytes());
    if POOL.warm_bytes() > left {
        POOL.trim(left);
    }
    kept::drain_process();
}

/// Gives free blocks back to the system, the oldest first, until at most `keep` bytes are left. With 0 also
/// what this thread keeps: its room ([`crate::Room::keep`]), its slab of [`crate::Kept`] if nothing in it is
/// in use, and the cached clean mappings ([`crate::Pages`]). Returns the bytes that went back. For the idle
/// time of a program.
pub fn trim(keep: usize) -> usize {
    let mut back = 0;
    if keep == 0 {
        back += room::drop_kept();
        // To the pool, which counts it.
        kept::drop_empty();
        back += pages::trim(0);
    }
    kept::drain_process();
    back += POOL.trim(keep);
    if keep > 0 {
        let left = keep.saturating_sub(POOL.warm_bytes());
        back += pages::trim(left);
    }
    back
}

/// Gives the free blocks back that nobody took since the last call. For the end of a GC of any kind: what no job
/// needed between two of them is too much. With no such block it only takes the lock once. Returns the bytes
/// that went back.
///
/// Kept out of line (`#[inline(never)]`) because `ep9_heap::Heap::collect_kind` calls this right
/// after `with_spilled_registers`: inlining it would grow `collect_kind`'s stack frame before the
/// conservative native-stack scan captures `sp`, sweeping uninitialized words from returned frames.
#[inline(never)]
pub fn trim_unused() -> usize {
    kept::drain_process();
    pages::trim_unused() + POOL.trim_unused()
}

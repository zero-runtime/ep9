//! The memory of the engine outside of the GC heap (H41). A `Vec` or `Box` call site picks one of five
//! allocator kinds (`core::alloc::Allocator`), and fixed-size zeroed VM mappings (`VmStack`, `StubCache`)
//! use [`Pages`].
//!
//! ```text
//!  Vec<T, Kept>  Vec<T, &Arena>  AMap      Vec<u8, Room>    Vec<T, Blocks>  parser arena (&BLOCKS)   Pages (fixed VM mappings)
//!       |              |          |              |                |               |                       |
//!       |          chunks 64 KiB to 1 MiB   own range           blocks          chunks                    v
//!       |              +----------+--------------|----------------+---------------+                 PagesCache (clean zeroed,
//!       |                         |              |                                                  shares keep/max/trim)
//!       v                         v              v                                                        |
//!  slabs 64 KiB, 2 MiB -->  pool of blocks (1 for the process)  -->  ep9_platform::Reservation  <---------+
//! ```
//!
//! | Type | For | Size | `Send` | `Sync` |
//! |---|---|---|---|---|
//! | [`Blocks`], [`HugeBlocks`] | one large table; below 64 KiB it is the global allocator | 0 | yes | yes |
//! | `&`[`Arena`] | all memory of one job, freed as one | 8 | no | no |
//! | [`Kept`] | data that dies with its unit or its isolate, never scratch data | 0 | yes | yes |
//! | [`Room`] | one buffer that grows to an unknown size with no copy | 48 | yes | no |
//! | [`Text`] | a text of unknown length: malloc up to 64 KiB, then a [`Room`] of its own | 0 | yes | yes |
//! | [`Pages`] | fixed-size zeroed mappings recycled across isolates (`VmStack`, `StubCache`) | <= 64 | yes | yes |
//!
//! Rules (H41):
//! - No method of an allocator panics, unwinds or runs a GC. No memory is an `Err`; `Vec::try_reserve` gives
//!   it to the caller, `Vec::push` ends the process, as with malloc. So a size that JS controls goes through
//!   `try_reserve`, or it has memory that no limit of a host stops ([`BLOCKS`], [`Arena::no_host_limit`], [`Text`]).
//! - No library crate sets a global allocator, or an option of malloc.
//! - `Rc`, `Arc`, `String`, `VecDeque` and the maps of std have no allocator on stable Rust 1.101. They stay
//!   on the global allocator.
//! - The owner of memory reports it to the GC, never an allocator.
//!
//! What finds a mistake (a block that is used after it went back):
//!
//! | Build | What it does |
//! |---|---|
//! | debug | a freed block of the pool has no access and waits in a line of 64; a unit with no access lies behind each block below 2 MiB; the bytes of the chunk that a reset arena keeps and of a freed block of `Kept` are 0xDD; a block of 4 to 64 KiB of an arena is one of the global allocator, and nothing shows its use |
//! | Miri, or the feature `check` (for ASan and valgrind) | each block of each type is one block of the global allocator |
//! | release | nothing but a check that a freed block was in use |

pub use allocator_api2;
pub use hashbrown;

mod arena;
mod blocks;
mod kept;
#[cfg(test)]
mod model;
mod pages;
mod pool;
mod raw;
mod room;
mod stats;
#[cfg(test)]
mod tests;

pub use arena::{AMap, AVec, Arena};
pub use blocks::{BLOCKS, Blocks, HUGE_BLOCKS, HugeBlocks, HugeParseBlocks, ParseBlocks};
pub use kept::{CollectKept, KBox, KVec, Kept, kvec, kvec_from};
pub use pages::Pages;
pub use room::{Room, Text};
pub use stats::{
    Huge, Limits, Source, Stats, limits, set_limits, stats, trim, trim_bytes, trim_unused,
};

/// Each block is one block of the global allocator, so that a checking tool sees its bounds and its end.
pub(crate) const ALONE: bool = cfg!(any(miri, feature = "check"));

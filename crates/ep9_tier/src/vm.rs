//! The tier state of one isolate and the publish into the VM (T1 PR 3; the T1 S4 design,
//! section 3 "State per isolate" and section 12; routes TIER-JITDUMP-SEAT and
//! T1-PUBLISH-PROFILER-FAIL).
//!
//! | Rule | Where |
//! |---|---|
//! | The isolate's code chunk and its `CodeSpace` live in the isolate's tier slot, made at the first compile: an isolate that compiles nothing pays nothing, and no process-wide store holds a chunk | [`Held::take`] |
//! | S-5: the state is out of the slot for the length of one hook call (the space lives in it, and the publish needs the `TierCx`) | [`Held`] |
//! | A hook that panics while it holds the state leaks the state: a slot may name code in its space | `Drop for Held` |
//! | A hook that panics before [`Held::take`] or after [`Held::put_back`] leaks the space too: the VM's sample call holds the state out of the slot then, and drops it in the unwind while the isolate lives | `Drop for IsolateTier` |
//! | A put back into a full slot leaks the state too; the slot keeps the state it holds | [`Held::put_back`] |
//! | S-1: the slot write is `Registered::commit`, in the slot step of the sink only | `VmSink` |
//! | Safe code outside the crate cannot reach the registry and slot steps: `VmSink` is crate-private, and [`publish`] (unsafe) is its only maker | `VmSink` |
//! | S-2: a registration with no commit takes its registry entry back | `ep9_vm::tier::Registered` |
//! | The profiler step is advisory (H38 D6 failure rule) | `VmSink`: the closure returns nothing |
//! | The code form (the CALL car): the registry step registers the form of the code (form N for [`publish`]; [`publish_form`] names it) | `VmSink`: `TierCx::register_form` |

use core::mem::ManuallyDrop;
use core::ops::{Deref, DerefMut, Range};
use std::collections::HashMap;
use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};

use ep9_baseline::LoopNeeds;
use ep9_platform::CodeRange;
use ep9_vm::DispatchKind;
use ep9_vm::tier::{CodeForm, FunctionRef, InstallRefused, Registered, Round, TierCx};

use crate::end::{self, Brake, Chunk, Piece};
use crate::exec::ROUNDS;
use crate::space::{
    BandRollback, Closed, CodeSpace, MAX_SPLIT_CHUNK, PublishSink, Published, Reserved, UnwindSpec,
    Unwound,
};

/// The initial and default growth chunk size of one isolate: a multiple of the page size and
/// of the allocation granularity on every host (16 KiB, 64 KiB). The process code range has
/// 128 MiB, so 256 small isolates can hold a chunk at a time. An isolate grows on demand up
/// to [`ISOLATE_CODE_CAP`]; once full, a round ends cold code (H38-Q4, `crate::end`). The number is
/// from the T1 S6 size report (aarch64, `--tier-report`): the most text of 4 v8-v7 kernels
/// is 145,636 bytes with `--tier=baseline` (raytrace), doubled up to a power of 2.
pub const CHUNK_LEN: usize = 512 << 10;

/// Maximum code memory one isolate may commit across all its chunks (16 MiB).
///
/// An isolate starts with one chunk of [`CHUNK_LEN`] bytes (no extra RSS or Windows commit
/// charge for small isolates) and allocates additional chunks from [`CodeRange::process`] on
/// demand up to this cap (8 full-cap isolates, or 256 small isolates, fit in the 128 MiB
/// process code range).
pub const ISOLATE_CODE_CAP: usize = 16 << 20;

/// The code memory of T1 in the process, for all isolates: 3/4 of the process code range (H07-Q5),
/// which also holds unit text and the machine code of RegExp.
const PROCESS_SHARE: usize = 96 << 20;
/// The least share of an isolate.
const MIN_SHARE: usize = 2 << 20;
/// The isolates with a tier state in this process.
static ISOLATES: AtomicUsize = AtomicUsize::new(0);

/// What one of `isolates` isolates may commit when its own cap is `cap`.
pub(crate) fn share(cap: usize, isolates: usize) -> usize {
    cap.min((PROCESS_SHARE / isolates.max(1)).max(MIN_SHARE))
}

/// The length of a new chunk and the cap of a new state. With `end-stress` each object gets a chunk of its
/// own; with `small-cap` a program of a few hundred lines fills the memory.
const NEW: (usize, usize) = if cfg!(feature = "end-stress") {
    (1 << 10, 1 << 20)
} else if cfg!(feature = "small-cap") {
    (16 << 10, 256 << 10)
} else {
    (CHUNK_LEN, ISOLATE_CODE_CAP)
};

/// What the tier manager of one isolate counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// Publishes that reached the slot write.
    pub published: u64,
    /// Publishes that the registry step refused. Each leaves its object in the space as bytes
    /// that never run, until its chunk goes (H38-Q4).
    pub refused: u64,
}

/// True if `err` indicates that the preferred chunk allocation did not fit (either `OutOfMemory`
/// from `CodeRange::alloc` / the OS, or Windows `ERROR_COMMITMENT_LIMIT` (1455) from
/// `VirtualAlloc(MEM_COMMIT)`, which Rust std classifies outside `OutOfMemory`), so retrying
/// with a smaller page-aligned chunk can succeed.
fn is_chunk_oom(err: &io::Error) -> bool {
    err.kind() == io::ErrorKind::OutOfMemory || (cfg!(windows) && err.raw_os_error() == Some(1455))
}

/// Tries `try_alloc(preferred)`, retrying once with `minimum` if `preferred` fails with a
/// chunk-size OOM error (`is_chunk_oom`) and `minimum < preferred`.
fn alloc_with_fallback<T>(
    preferred: usize,
    minimum: usize,
    mut try_alloc: impl FnMut(usize) -> io::Result<T>,
) -> io::Result<T> {
    match try_alloc(preferred) {
        Ok(v) => Ok(v),
        Err(e) if is_chunk_oom(&e) && minimum < preferred => try_alloc(minimum),
        Err(e) => Err(e),
    }
}

/// A loop entry of published code (`ep9_baseline::LoopEntry`) at its address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LoopPlace {
    /// The bytecode offset of the loop header.
    pub off: u32,
    /// The address of the resume marker R.
    pub at: usize,
    /// What the frame has to show.
    pub needs: LoopNeeds,
}

/// The tier state of one isolate, in its tier slot (`TierCx::state`): the code spaces owning
/// the isolate's chunks of the process code range (starting with one [`CHUNK_LEN`] chunk and
/// growing on demand up to [`ISOLATE_CODE_CAP`]), and the counts. It drops with the isolate,
/// after `Cx`, when no code of the isolate runs (`ep9_vm` `tier.rs`): for each space, the
/// unwind registrations, then the code memory, then the chunk (all pages go back to the
/// range).
///
/// A drop while the thread panics leaks every space. A hook that panics before [`Held::take`]
/// or after [`Held::put_back`] unwinds out of the VM's sample call, which holds the state out
/// of the slot for the hook call, so the state drops while the isolate lives and a dispatch
/// slot may name code in any of its spaces; an embedder can catch the panic and call that
/// code. Only a build that unwinds gets there (debug and test builds; the release profile
/// aborts, H23).
#[derive(Debug)]
pub struct IsolateTier {
    /// Dropped by `Drop for IsolateTier` only when the thread does not panic.
    /// Always contains at least one [`CodeSpace`].
    spaces: ManuallyDrop<Vec<CodeSpace>>,
    /// Maximum bytes this isolate may commit across all chunks in `spaces`.
    cap: usize,
    counts: Counts,
    /// When the next round may run.
    brake: Brake,
    /// The loop entries of each code object that has some, by the address of its first byte.
    loops: HashMap<usize, Box<[LoopPlace]>>,
    /// What T2 knows of the functions of the isolate.
    #[cfg(any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    ))]
    pub(crate) opt: crate::t2::Functions,
    /// Linux THP: 2 MiB-aligned bases of code regions written since the last `MADV_COLLAPSE`.
    #[cfg(target_os = "linux")]
    dirty_huge: Vec<usize>,
    /// Linux THP: non-compiling hot polls since the last publish while `dirty_huge` is non-empty.
    #[cfg(target_os = "linux")]
    idle_polls: u32,
}

impl IsolateTier {
    /// A state with one initial code space of [`CHUNK_LEN`] bytes from the process code range
    /// and growth cap [`ISOLATE_CODE_CAP`].
    pub fn new() -> io::Result<IsolateTier> {
        Self::with_cap(NEW.1)
    }

    /// A state with growth cap `cap` bytes. The initial chunk is `min(CHUNK_LEN, cap)`
    /// rounded down to whole pages (at least one page).
    fn with_cap(cap: usize) -> io::Result<IsolateTier> {
        let ps = ep9_platform::page_size();
        let cap_pages = cap - (cap % ps);
        if cap_pages == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the isolate code cap must be at least one page",
            ));
        }
        let default_chunk = NEW.0.checked_next_multiple_of(ps).unwrap_or(cap_pages);
        let initial = default_chunk.min(cap_pages);
        let range = CodeRange::process().map_err(io::Error::other)?;
        let space = CodeSpace::new(range.alloc(initial)?)?;
        ISOLATES.fetch_add(1, Ordering::Relaxed);
        Ok(IsolateTier {
            spaces: ManuallyDrop::new(vec![space]),
            cap,
            counts: Counts::default(),
            brake: Brake::default(),
            loops: HashMap::new(),
            #[cfg(any(
                all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
                all(windows, target_arch = "x86_64")
            ))]
            opt: crate::t2::Functions::default(),
            #[cfg(target_os = "linux")]
            dirty_huge: Vec::new(),
            #[cfg(target_os = "linux")]
            idle_polls: 0,
        })
    }

    /// Creates a tier state with a custom code-memory cap for deterministic tests.
    #[cfg(test)]
    pub(crate) fn new_with_cap(cap: usize) -> io::Result<IsolateTier> {
        Self::with_cap(cap)
    }

    /// Reserves room for one object of `text_len` bytes with `unwind`, growing on demand by
    /// allocating another chunk from [`CodeRange::process`] up to this isolate's cap.
    ///
    /// Commits the reservation immediately (matching [`CodeSpace::reserve`]). Callers whose
    /// finalization step can fail before writing should use [`IsolateTier::reserve_pending`] so
    /// an unwritten reservation rewinds its cursor and releases any newly allocated chunk.
    pub fn reserve(&mut self, text_len: usize, unwind: UnwindSpec) -> io::Result<Reserved<'_>> {
        self.reserve_pending(text_len, unwind)
            .map(PendingReserve::into_reserved)
    }

    /// Reserves room for one object of `text_len` bytes with `unwind` as a cancellable
    /// [`PendingReserve`], growing on demand by allocating another chunk from
    /// [`CodeRange::process`] up to this isolate's cap.
    ///
    /// Checks existing chunks newest-first so common sequential allocations stay in the latest
    /// chunk while leftover space in earlier chunks is still reused after an oversized object.
    /// If the preferred [`CHUNK_LEN`] growth allocation fails with `OutOfMemory`, retries with
    /// the page-aligned minimum (`CodeSpace::min_chunk_len`) before refusing.
    ///
    /// Dropping the returned [`PendingReserve`] without writing rewinds the chunk cursor and
    /// releases any chunk allocated solely for this reservation.
    ///
    /// Errors: `InvalidInput` for `text_len == 0`; `OutOfMemory` when no existing chunk fits
    /// and allocating another chunk would exceed the cap or the process code range is full.
    pub fn reserve_pending(
        &mut self,
        text_len: usize,
        unwind: UnwindSpec,
    ) -> io::Result<PendingReserve<'_>> {
        if text_len == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "an object needs a non-empty text",
            ));
        }
        if let Some(idx) = self.spaces.iter().rposition(|s| s.fits(text_len, &unwind)) {
            let prev_next = self.spaces[idx].unsplit_used();
            let (offset, obj_len) = self.spaces[idx].reserve_parts(text_len, &unwind)?;
            return Ok(PendingReserve {
                tier: Some(self),
                idx,
                grew: false,
                offset,
                text_len,
                obj_len,
                unwind: Some(unwind),
                kind: Some(PendingKind::Unsplit { prev_next }),
            });
        }
        let needed = CodeSpace::min_chunk_len(text_len, &unwind).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::OutOfMemory,
                "the object does not fit the isolate code cap",
            )
        })?;
        let ps = ep9_platform::page_size();
        let remaining = self.share().saturating_sub(self.committed());
        let budget_pages = remaining - (remaining % ps);
        if needed > budget_pages {
            return Err(io::Error::new(
                io::ErrorKind::OutOfMemory,
                "the isolate code cap is full",
            ));
        }
        let default_chunk = NEW.0.checked_next_multiple_of(ps).unwrap_or(budget_pages);
        let chunk_len = needed.max(default_chunk).min(budget_pages);
        let range = CodeRange::process().map_err(io::Error::other)?;
        let space =
            alloc_with_fallback(chunk_len, needed, |len| CodeSpace::new(range.alloc(len)?))?;
        let actual_len = space.capacity();
        debug_assert!(actual_len == chunk_len || actual_len == needed);
        self.spaces.push(space);
        let idx = self.spaces.len() - 1;
        let (offset, obj_len) = self.spaces[idx].reserve_parts(text_len, &unwind)?;
        Ok(PendingReserve {
            tier: Some(self),
            idx,
            grew: true,
            offset,
            text_len,
            obj_len,
            unwind: Some(unwind),
            kind: Some(PendingKind::Unsplit { prev_next: 0 }),
        })
    }

    /// Reserves room for an unsplit object inside an existing banded chunk's hot bands only (no
    /// chunk growth). Used as a contiguous fallback at the isolate cap when split placement fails
    /// because cold bands are full while spare hot-band room remains.
    #[cfg_attr(windows, allow(dead_code))]
    pub(crate) fn reserve_existing_hot(
        &mut self,
        text_len: usize,
        unwind: UnwindSpec,
    ) -> io::Result<PendingReserve<'_>> {
        if text_len == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "an object needs a non-empty text",
            ));
        }
        let Some(idx) = self
            .spaces
            .iter()
            .rposition(|s| s.fits_hot(text_len, &unwind))
        else {
            return Err(io::Error::new(
                io::ErrorKind::OutOfMemory,
                "no existing banded hot space fits",
            ));
        };
        let r = self.spaces[idx].reserve_hot_parts(text_len, &unwind)?;
        self.brake.room(true);
        Ok(PendingReserve {
            tier: Some(self),
            idx,
            grew: false,
            offset: r.offset,
            text_len,
            obj_len: r.obj_len,
            unwind: Some(unwind),
            kind: Some(PendingKind::Hot {
                band: r.band,
                rollback: r.rollback,
            }),
        })
    }

    /// Tries to allocate and commit a fresh banded chunk for a split object `(hot_len, cold_len)`
    /// within this isolate's share budget.
    #[cfg_attr(windows, allow(dead_code))]
    fn try_grow_split_space(
        &self,
        hot_len: usize,
        cold_len: usize,
        hot_unwind: &UnwindSpec,
        cold_unwind: &UnwindSpec,
    ) -> io::Result<CodeSpace> {
        let needed = CodeSpace::min_split_chunk_len(hot_len, cold_len, hot_unwind, cold_unwind)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::OutOfMemory,
                    "the split object does not fit a split chunk",
                )
            })?;
        let ps = ep9_platform::page_size();
        let remaining = self.share().saturating_sub(self.committed());
        let budget_pages = remaining - (remaining % ps);
        if needed > budget_pages {
            return Err(io::Error::new(
                io::ErrorKind::OutOfMemory,
                "the isolate code cap is full",
            ));
        }
        let default_chunk = NEW.0.checked_next_multiple_of(ps).unwrap_or(budget_pages);
        let chunk_len = needed
            .max(default_chunk)
            .min(budget_pages)
            .min(MAX_SPLIT_CHUNK);
        let range = CodeRange::process().map_err(io::Error::other)?;
        alloc_with_fallback(chunk_len, needed, |len| CodeSpace::new(range.alloc(len)?))
    }

    /// Reserves room for a split hot/cold object `(hot_len, cold_len)`, falling back to an
    /// existing banded chunk's spare hot band (contiguous, no chunk growth) if split placement
    /// fails at the isolate cap. Returns `Err(None)` if `full_unwind()` returns `None`, or
    /// `Err(Some(err))` on reservation failure.
    #[cfg_attr(windows, allow(dead_code))]
    pub(crate) fn reserve_pending_split_or_existing_hot(
        &mut self,
        hot_len: usize,
        cold_len: usize,
        hot_unwind: UnwindSpec,
        cold_unwind: UnwindSpec,
        full_unwind: impl FnOnce() -> Option<UnwindSpec>,
    ) -> Result<PendingReserve<'_>, Option<io::Error>> {
        if hot_len == 0 || cold_len == 0 {
            return Err(Some(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a split object needs non-empty hot and cold texts",
            )));
        }
        if let Some(idx) = self
            .spaces
            .iter()
            .rposition(|s| s.fits_split(hot_len, cold_len, &hot_unwind, &cold_unwind))
        {
            let r = self.spaces[idx]
                .reserve_split_parts(hot_len, cold_len, &hot_unwind, &cold_unwind)
                .map_err(Some)?;
            return Ok(PendingReserve {
                tier: Some(self),
                idx,
                grew: false,
                offset: r.hot_off,
                text_len: hot_len,
                obj_len: r.hot_obj,
                unwind: Some(hot_unwind),
                kind: Some(PendingKind::Split {
                    hot_band: r.hot_band,
                    cold_band: r.cold_band,
                    cold_offset: r.cold_off,
                    cold_text_len: cold_len,
                    cold_obj_len: r.cold_obj,
                    cold_unwind,
                    rollback: r.rollback,
                }),
            });
        }
        match self.try_grow_split_space(hot_len, cold_len, &hot_unwind, &cold_unwind) {
            Ok(space) => {
                self.spaces.push(space);
                let idx = self.spaces.len() - 1;
                let r = self.spaces[idx]
                    .reserve_split_parts(hot_len, cold_len, &hot_unwind, &cold_unwind)
                    .map_err(Some)?;
                Ok(PendingReserve {
                    tier: Some(self),
                    idx,
                    grew: true,
                    offset: r.hot_off,
                    text_len: hot_len,
                    obj_len: r.hot_obj,
                    unwind: Some(hot_unwind),
                    kind: Some(PendingKind::Split {
                        hot_band: r.hot_band,
                        cold_band: r.cold_band,
                        cold_offset: r.cold_off,
                        cold_text_len: cold_len,
                        cold_obj_len: r.cold_obj,
                        cold_unwind,
                        rollback: r.rollback,
                    }),
                })
            }
            Err(split_err) => {
                let Some(full_spec) = full_unwind() else {
                    return Err(None);
                };
                self.reserve_existing_hot(hot_len + cold_len, full_spec)
                    .map_err(|_| Some(split_err))
            }
        }
    }

    /// Reserves room for an unsplit small object inside a hot band of a banded chunk
    /// (`<= MAX_SPLIT_CHUNK`), so small functions share chunks seamlessly with split functions
    /// while paying only one write window and one unwind registration.
    #[cfg_attr(windows, allow(dead_code))]
    pub(crate) fn reserve_pending_hot(
        &mut self,
        text_len: usize,
        unwind: UnwindSpec,
    ) -> io::Result<PendingReserve<'_>> {
        if text_len == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "an object needs a non-empty text",
            ));
        }
        if let Some(idx) = self
            .spaces
            .iter()
            .rposition(|s| s.fits_hot(text_len, &unwind))
        {
            let r = self.spaces[idx].reserve_hot_parts(text_len, &unwind)?;
            return Ok(PendingReserve {
                tier: Some(self),
                idx,
                grew: false,
                offset: r.offset,
                text_len,
                obj_len: r.obj_len,
                unwind: Some(unwind),
                kind: Some(PendingKind::Hot {
                    band: r.band,
                    rollback: r.rollback,
                }),
            });
        }
        let needed = CodeSpace::min_hot_chunk_len(text_len, &unwind).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::OutOfMemory,
                "the object does not fit a banded chunk",
            )
        })?;
        let ps = ep9_platform::page_size();
        let remaining = self.share().saturating_sub(self.committed());
        let budget_pages = remaining - (remaining % ps);
        if needed > budget_pages {
            return Err(io::Error::new(
                io::ErrorKind::OutOfMemory,
                "the isolate code cap is full",
            ));
        }
        let default_chunk = NEW.0.checked_next_multiple_of(ps).unwrap_or(budget_pages);
        let chunk_len = needed
            .max(default_chunk)
            .min(budget_pages)
            .min(MAX_SPLIT_CHUNK);
        let range = CodeRange::process().map_err(io::Error::other)?;
        let space =
            alloc_with_fallback(chunk_len, needed, |len| CodeSpace::new(range.alloc(len)?))?;
        self.spaces.push(space);
        let idx = self.spaces.len() - 1;
        let r = self.spaces[idx].reserve_hot_parts(text_len, &unwind)?;
        Ok(PendingReserve {
            tier: Some(self),
            idx,
            grew: true,
            offset: r.offset,
            text_len,
            obj_len: r.obj_len,
            unwind: Some(unwind),
            kind: Some(PendingKind::Hot {
                band: r.band,
                rollback: r.rollback,
            }),
        })
    }

    /// Reserves room for a split hot/cold object `(hot_len, cold_len)` inside a banded chunk
    /// (`<= MAX_SPLIT_CHUNK`), growing a new chunk up to the isolate's cap when needed.
    #[cfg_attr(windows, allow(dead_code))]
    pub(crate) fn reserve_pending_split(
        &mut self,
        hot_len: usize,
        cold_len: usize,
        hot_unwind: UnwindSpec,
        cold_unwind: UnwindSpec,
    ) -> io::Result<PendingReserve<'_>> {
        if hot_len == 0 || cold_len == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a split object needs non-empty hot and cold texts",
            ));
        }
        if let Some(idx) = self
            .spaces
            .iter()
            .rposition(|s| s.fits_split(hot_len, cold_len, &hot_unwind, &cold_unwind))
        {
            let r = self.spaces[idx].reserve_split_parts(
                hot_len,
                cold_len,
                &hot_unwind,
                &cold_unwind,
            )?;
            return Ok(PendingReserve {
                tier: Some(self),
                idx,
                grew: false,
                offset: r.hot_off,
                text_len: hot_len,
                obj_len: r.hot_obj,
                unwind: Some(hot_unwind),
                kind: Some(PendingKind::Split {
                    hot_band: r.hot_band,
                    cold_band: r.cold_band,
                    cold_offset: r.cold_off,
                    cold_text_len: cold_len,
                    cold_obj_len: r.cold_obj,
                    cold_unwind,
                    rollback: r.rollback,
                }),
            });
        }
        let needed = CodeSpace::min_split_chunk_len(hot_len, cold_len, &hot_unwind, &cold_unwind)
            .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::OutOfMemory,
                "the split object does not fit a split chunk",
            )
        })?;
        let ps = ep9_platform::page_size();
        let remaining = self.share().saturating_sub(self.committed());
        let budget_pages = remaining - (remaining % ps);
        if needed > budget_pages {
            return Err(io::Error::new(
                io::ErrorKind::OutOfMemory,
                "the isolate code cap is full",
            ));
        }
        let default_chunk = NEW.0.checked_next_multiple_of(ps).unwrap_or(budget_pages);
        let chunk_len = needed
            .max(default_chunk)
            .min(budget_pages)
            .min(MAX_SPLIT_CHUNK);
        let range = CodeRange::process().map_err(io::Error::other)?;
        let space =
            alloc_with_fallback(chunk_len, needed, |len| CodeSpace::new(range.alloc(len)?))?;
        self.spaces.push(space);
        let idx = self.spaces.len() - 1;
        let r =
            self.spaces[idx].reserve_split_parts(hot_len, cold_len, &hot_unwind, &cold_unwind)?;
        Ok(PendingReserve {
            tier: Some(self),
            idx,
            grew: true,
            offset: r.hot_off,
            text_len: hot_len,
            obj_len: r.hot_obj,
            unwind: Some(hot_unwind),
            kind: Some(PendingKind::Split {
                hot_band: r.hot_band,
                cold_band: r.cold_band,
                cold_offset: r.cold_off,
                cold_text_len: cold_len,
                cold_obj_len: r.cold_obj,
                cold_unwind,
                rollback: r.rollback,
            }),
        })
    }

    /// Rolls back an unwritten pending reservation: pops and drops a newly grown chunk, or
    /// rewinds the existing chunk's bump cursor to `prev_next`.
    fn rollback_pending(&mut self, idx: usize, prev_next: usize, grew: bool) {
        if grew {
            debug_assert!(self.spaces.len() > 1);
            debug_assert_eq!(idx, self.spaces.len() - 1);
            let space = self.spaces.pop().expect("newly grown chunk");
            drop(space);
        } else {
            self.spaces[idx].rewind(prev_next);
        }
    }

    /// Rolls back an unwritten banded (hot-only or split) pending reservation.
    fn rollback_pending_bands(&mut self, idx: usize, rollback: BandRollback, grew: bool) {
        if grew {
            debug_assert!(self.spaces.len() > 1);
            debug_assert_eq!(idx, self.spaces.len() - 1);
            let space = self.spaces.pop().expect("newly grown chunk");
            drop(space);
        } else {
            self.spaces[idx].rewind_bands(rollback);
        }
    }

    /// The active (most recently allocated) code space.
    pub fn space(&mut self) -> &mut CodeSpace {
        self.spaces
            .last_mut()
            .expect("IsolateTier holds at least one CodeSpace")
    }

    /// The active (most recently allocated) code space, to read.
    pub fn code_space(&self) -> &CodeSpace {
        self.spaces
            .last()
            .expect("IsolateTier holds at least one CodeSpace")
    }

    /// All code spaces owned by this isolate, in allocation order.
    pub fn spaces(&self) -> &[CodeSpace] {
        &self.spaces
    }

    /// Total bytes committed across all code spaces of this isolate (computed live from
    /// [`IsolateTier::spaces`] so cap enforcement can never drift out of sync).
    pub fn committed(&self) -> usize {
        self.spaces
            .iter()
            .fold(0usize, |acc, s| acc.saturating_add(s.capacity()))
    }

    /// Maximum bytes this isolate may commit across all its code spaces. With many isolates in the
    /// process it gets less: an equal part of 96 MiB, but at least 2 MiB.
    pub fn cap(&self) -> usize {
        self.cap
    }

    /// The cap of this isolate now.
    fn share(&self) -> usize {
        share(self.cap, ISOLATES.load(Ordering::Relaxed))
    }

    /// True if an object of `text_len` bytes with `unwind` has room now. If it finds none and a round is
    /// due, a round runs first. The code of its function ended `ends` times.
    pub(crate) fn make_room(
        &mut self,
        cx: &mut TierCx<'_>,
        text_len: usize,
        unwind: &UnwindSpec,
        ends: u32,
    ) -> bool {
        // No round makes room for an object that is larger than the cap.
        let need = CodeSpace::min_chunk_len(text_len, unwind).unwrap_or(usize::MAX);
        let can = need <= self.share();
        if cfg!(feature = "end-stress") {
            self.round(cx, need);
        }
        let mut found = self.has_room(text_len, unwind);
        if !found && can && self.brake.due(ends) {
            self.round(cx, need);
            found = self.has_room(text_len, unwind);
        }
        if can {
            self.brake.room(found);
        }
        found
    }

    /// True if the object fits, in a new chunk if it must be.
    fn has_room(&mut self, text_len: usize, unwind: &UnwindSpec) -> bool {
        // This reservation goes back at once, with its new chunk: the object may still fail.
        self.spaces.iter().any(|s| s.fits(text_len, unwind))
            || self.reserve_pending(text_len, unwind.clone()).is_ok()
    }

    /// [`IsolateTier::make_room`] for a hot-only banded object.
    #[cfg_attr(windows, allow(dead_code))]
    pub(crate) fn make_room_hot(
        &mut self,
        cx: &mut TierCx<'_>,
        text_len: usize,
        unwind: &UnwindSpec,
        ends: u32,
    ) -> bool {
        let need = CodeSpace::min_hot_chunk_len(text_len, unwind).unwrap_or(usize::MAX);
        let can = need <= self.share();
        if cfg!(feature = "end-stress") {
            self.round(cx, need);
        }
        let mut found = self.has_room_hot(text_len, unwind);
        if !found && can && self.brake.due(ends) {
            self.round(cx, need);
            found = self.has_room_hot(text_len, unwind);
        }
        if can {
            self.brake.room(found);
        }
        found
    }

    fn has_room_hot(&mut self, text_len: usize, unwind: &UnwindSpec) -> bool {
        self.spaces.iter().any(|s| s.fits_hot(text_len, unwind))
            || self.reserve_pending_hot(text_len, unwind.clone()).is_ok()
    }

    /// [`IsolateTier::make_room`] for a split hot/cold object.
    #[cfg_attr(windows, allow(dead_code))]
    pub(crate) fn make_room_split(
        &mut self,
        cx: &mut TierCx<'_>,
        hot_len: usize,
        cold_len: usize,
        hot_unwind: &UnwindSpec,
        cold_unwind: &UnwindSpec,
        ends: u32,
    ) -> bool {
        let need = CodeSpace::min_split_chunk_len(hot_len, cold_len, hot_unwind, cold_unwind)
            .unwrap_or(usize::MAX);
        let can = need <= self.share();
        if cfg!(feature = "end-stress") {
            self.round(cx, need);
        }
        let mut found = self.has_room_split(hot_len, cold_len, hot_unwind, cold_unwind);
        if !found && can && self.brake.due(ends) {
            self.round(cx, need);
            found = self.has_room_split(hot_len, cold_len, hot_unwind, cold_unwind);
        }
        if can {
            self.brake.room(found);
        }
        found
    }

    fn has_room_split(
        &mut self,
        hot_len: usize,
        cold_len: usize,
        hot_unwind: &UnwindSpec,
        cold_unwind: &UnwindSpec,
    ) -> bool {
        self.spaces
            .iter()
            .any(|s| s.fits_split(hot_len, cold_len, hot_unwind, cold_unwind))
            || self
                .reserve_pending_split(hot_len, cold_len, hot_unwind.clone(), cold_unwind.clone())
                .is_ok()
    }

    /// Linux THP: records newly written 2 MiB windows and triggers `MADV_COLLAPSE` only on
    /// completed 2 MiB windows that no longer overlap the current write or the active newest
    /// chunk (avoiding repeated collapse/split thrashing during compile bursts).
    #[cfg(target_os = "linux")]
    pub(crate) fn note_published(
        &mut self,
        hot: Range<usize>,
        cold: Option<Range<usize>>,
        stubs: Option<&ep9_platform::jit::OwnedCodeMemory<'static>>,
    ) {
        const MASK: usize = !(ep9_platform::jit::HUGE_PAGE_SIZE - 1);
        let add_windows = |dst: &mut Vec<usize>, r: Range<usize>| {
            if r.is_empty() {
                return;
            }
            let first = r.start & MASK;
            let last = (r.end - 1) & MASK;
            let mut b = first;
            loop {
                if !dst.contains(&b) {
                    dst.push(b);
                }
                if b == last {
                    break;
                }
                b += ep9_platform::jit::HUGE_PAGE_SIZE;
            }
        };
        let mut active = Vec::with_capacity(4);
        add_windows(&mut active, hot.clone());
        if let Some(c) = cold.clone() {
            add_windows(&mut active, c);
        }
        for &b in &active {
            if !self.dirty_huge.contains(&b) {
                self.dirty_huge.push(b);
            }
        }
        // Keep windows overlapping the active newest chunk open for further writes before collapsing.
        if let Some(newest) = self.spaces.last() {
            let r = newest.chunk_range();
            add_windows(&mut active, r.clone());
            // Also record the newest chunk's start window so a chunk that completes a 2 MiB
            // window (crossing a 2 MiB boundary) marks that window dirty even if this publish
            // wrote into the upper part of the chunk.
            if !r.is_empty() {
                let first = r.start & MASK;
                if !self.dirty_huge.contains(&first) {
                    self.dirty_huge.push(first);
                }
            }
        }
        self.idle_polls = 0;
        let finished: Vec<usize> = self
            .dirty_huge
            .iter()
            .copied()
            .filter(|b| !active.contains(b))
            .collect();
        if !finished.is_empty() {
            self.collapse_huge_subset(&finished, stubs);
        }
    }

    /// Linux THP: collapses any pending dirty 2 MiB windows once a compile burst quiets down.
    /// For full-cap steady-state workloads (`>= 1 MiB` already committed in a 2 MiB window),
    /// pre-commits the trailing sub-1 MiB gap as a usable `CodeSpace` so sampled T1 workloads
    /// like `tsc`/`babel`/`prettier` also collapse into 2 MiB huge pages.
    #[cfg(target_os = "linux")]
    pub(crate) fn note_idle_poll(
        &mut self,
        stubs: Option<&ep9_platform::jit::OwnedCodeMemory<'static>>,
    ) {
        const IDLE_COLLAPSE_POLLS: u32 = 32;
        if self.dirty_huge.is_empty() {
            return;
        }
        self.idle_polls += 1;
        if self.idle_polls >= IDLE_COLLAPSE_POLLS {
            let all = core::mem::take(&mut self.dirty_huge);
            #[cfg(not(any(feature = "end-stress", feature = "small-cap")))]
            self.complete_partial_huge(&all, stubs);
            self.collapse_huge_subset(&all, stubs);
            self.idle_polls = 0;
        }
    }

    #[cfg(target_os = "linux")]
    fn merged_protect_ranges(
        &self,
        stubs: Option<&ep9_platform::jit::OwnedCodeMemory<'static>>,
    ) -> Vec<(usize, usize)> {
        let mut ranges: Vec<(usize, usize)> =
            Vec::with_capacity(self.spaces.len() + usize::from(stubs.is_some()));
        if let Some(s) = stubs
            && s.memory().mode() == ep9_platform::jit::WxMode::Protect
        {
            let start = s.memory().exec_base();
            ranges.push((start, start + s.memory().len()));
        }
        for sp in &*self.spaces {
            let m = sp.owned_memory().memory();
            if m.mode() == ep9_platform::jit::WxMode::Protect {
                let start = m.exec_base();
                ranges.push((start, start + m.len()));
            }
        }
        ranges.sort_unstable_by_key(|&(s, _)| s);
        let mut merged: Vec<(usize, usize)> = Vec::with_capacity(ranges.len());
        for (s, e) in ranges {
            if let Some(last) = merged.last_mut()
                && s <= last.1
            {
                last.1 = last.1.max(e);
            } else {
                merged.push((s, e));
            }
        }
        merged
    }

    #[cfg(all(
        target_os = "linux",
        not(any(feature = "end-stress", feature = "small-cap"))
    ))]
    fn complete_partial_huge(
        &mut self,
        targets: &[usize],
        stubs: Option<&ep9_platform::jit::OwnedCodeMemory<'static>>,
    ) {
        if !ep9_platform::jit::huge_collapse_supported()
            || self.cap < ISOLATE_CODE_CAP
            || self.spaces.len() < 2
            || ISOLATES.load(Ordering::Relaxed) > 4
        {
            return;
        }
        const HUGE: usize = ep9_platform::jit::HUGE_PAGE_SIZE;
        let Ok(range) = CodeRange::process() else {
            return;
        };
        for &b in targets {
            let Some(end) = b.checked_add(HUGE) else {
                continue;
            };
            let merged = self.merged_protect_ranges(stubs);
            if merged.iter().any(|&(s, e)| s <= b && end <= e) {
                continue;
            }
            let Some(&(_, gap_start)) = merged.iter().find(|&&(s, e)| s <= b && e > b && e < end)
            else {
                continue;
            };
            let covered = gap_start - b;
            let gap = end - gap_start;
            if covered < HUGE / 2 || gap > MAX_SPLIT_CHUNK {
                continue;
            }
            if merged.iter().any(|&(s, e)| e > gap_start && s < end) {
                continue;
            }
            if self.committed().saturating_add(gap) > self.share() {
                continue;
            }
            let Ok(chunk) = range.alloc(gap) else {
                continue;
            };
            if chunk.addr_range() != (gap_start..end) {
                drop(chunk);
                continue;
            }
            if let Ok(space) = CodeSpace::new(chunk) {
                self.spaces.push(space);
            }
        }
    }

    #[cfg(target_os = "linux")]
    fn collapse_huge_subset(
        &mut self,
        targets: &[usize],
        stubs: Option<&ep9_platform::jit::OwnedCodeMemory<'static>>,
    ) {
        if targets.is_empty() {
            return;
        }
        let merged = self.merged_protect_ranges(stubs);
        let ready: Vec<usize> = targets
            .iter()
            .copied()
            .filter(|&b| {
                b.checked_add(ep9_platform::jit::HUGE_PAGE_SIZE)
                    .is_some_and(|end| merged.iter().any(|&(s, e)| s <= b && end <= e))
            })
            .collect();
        if !ready.is_empty() {
            let mut mems: Vec<&ep9_platform::jit::OwnedCodeMemory<'_>> =
                Vec::with_capacity(self.spaces.len() + usize::from(stubs.is_some()));
            if let Some(s) = stubs {
                mems.push(s);
            }
            mems.extend(self.spaces.iter().map(CodeSpace::owned_memory));
            let _ = ep9_platform::jit::collapse_huge_pages(&mems, &ready);
        }
        // Drop all inspected targets from `dirty_huge`: covered ones are now collapsed, and
        // uncovered ones cannot become covered until a future chunk is allocated inside them.
        self.dirty_huge.retain(|b| !targets.contains(b));
    }

    /// Looks at all chunks but the newest one (or all chunks when `include_newest` is true,
    /// because a round just freed room and the caller is about to append a new chunk): a later
    /// round knows which of their functions ran since then.
    fn look(&mut self, cx: &mut TierCx<'_>, include_newest: bool) {
        let len = self.spaces.len();
        let upto = if include_newest { len } else { len - 1 };
        let spaces = &mut self.spaces[..upto];
        spaces.iter_mut().for_each(|s| s.looked = true);
        let chunks: Vec<_> = spaces.iter().map(CodeSpace::chunk_range).collect();
        cx.look(&chunks);
    }

    /// Ends the code of the chunks that `end::plan` picks and gives the ones back that nothing names any
    /// more (the module `crate::end`). `need`: the length of the chunk that the caller wants.
    fn round(&mut self, cx: &mut TierCx<'_>, need: usize) {
        let from = std::time::Instant::now();
        let cap = self.share();
        let before = self.committed();
        let chunks = self.spaces.len();
        let ended = cx.round(|r| self.end_chunks(r, cap, need));
        self.opt.unroot(cx);
        let freed = before - self.committed();
        self.look(cx, freed > 0);
        self.brake.ran(freed, cap);
        ROUNDS.add(from.elapsed(), ended, chunks - self.spaces.len());
    }

    /// The part of a round that ends code and gives chunks back: the count of the functions that went
    /// back to T0.
    ///
    /// A `CodeSpace` drops here while the isolate lives. That is right only for a chunk for which
    /// `Round::unused` says true: no dispatch slot, registry entry, frame or stack word names an
    /// address in it, and no JS runs before the hook returns.
    fn end_chunks(&mut self, r: &mut Round<'_>, cap: usize, need: usize) -> usize {
        let newest = self.spaces.len() - 1;
        let mut chunks: Vec<_> = (self.spaces.iter().enumerate())
            .map(|(i, s)| Chunk {
                range: s.chunk_range(),
                hot_len: s.hot_capacity(),
                may_go: s.looked && i != newest,
            })
            .collect();
        // Split chunks hold cold blocks outside the registered hot `CodeEntry` ranges: pin any
        // chunk whose cold region is referenced by a VM frame return pc or native stack word
        // before planning eviction so none of its functions get uninstalled while held.
        let mut cold_idx = Vec::new();
        let mut cold_ranges = Vec::new();
        for (i, s) in self.spaces.iter().enumerate() {
            if chunks[i].may_go {
                let cold = s.cold_taken();
                if !cold.is_empty() {
                    cold_idx.push(i);
                    cold_ranges.push(cold);
                }
            }
        }
        if !cold_ranges.is_empty() {
            let cold_unused = r.unused(&cold_ranges);
            for (i, unused) in cold_idx.into_iter().zip(cold_unused) {
                if !unused {
                    chunks[i].may_go = false;
                }
            }
        }
        let ranges: Vec<_> = chunks.iter().map(|c| c.range.clone()).collect();
        let uses = r.uses(&ranges);
        let pieces: Vec<_> = (uses.iter())
            .map(|u| Piece {
                range: u.range(),
                ran: u.ran(),
                held: u.held(),
            })
            .collect();
        let mut go = end::plan(&chunks, &pieces, cap, need);
        let mut ended = 0;
        for &i in &go {
            let inside = end::inside(&ranges[i], &uses, |u| u.range().start);
            ended += uses[inside].iter().filter(|u| r.end(u)).count();
        }
        go.sort_unstable();
        // Without the free end: the end of a chunk is the start of the next one, whose first function has its
        // entry there. For split chunks, check both hot and cold taken spans before releasing.
        let mut going = Vec::with_capacity(go.len() * 2);
        let mut spans = Vec::with_capacity(go.len());
        for &i in &go {
            let from = going.len();
            going.push(self.spaces[i].taken());
            let cold = self.spaces[i].cold_taken();
            if !cold.is_empty() {
                going.push(cold);
            }
            spans.push((i, from..going.len()));
        }
        let unused = r.unused(&going);
        for (i, span) in spans.into_iter().rev() {
            if unused[span].iter().all(|&u| u) {
                let gone = self.spaces[i].chunk_range();
                self.loops.retain(|start, _| !gone.contains(start));
                self.opt.leave(&gone);
                release(self.spaces.remove(i));
            }
        }
        ended
    }

    /// The code object that starts at `start` was published with these loop entries. (The object that was at
    /// this address before is gone.)
    pub(crate) fn set_loops(&mut self, start: usize, loops: Box<[LoopPlace]>) {
        if loops.is_empty() {
            self.loops.remove(&start);
        } else {
            self.loops.insert(start, loops);
        }
    }

    /// The entry for the loop header at bytecode offset `header` in the code object that starts at `start`.
    pub(crate) fn loop_at(&self, start: usize, header: u32) -> Option<&LoopPlace> {
        let all = self.loops.get(&start)?;
        let i = all.binary_search_by_key(&header, |l| l.off).ok()?;
        all.get(i)
    }

    /// The counts.
    pub fn counts(&self) -> Counts {
        self.counts
    }

    /// Counts the result of one [`publish`].
    pub fn count(&mut self, r: &Result<Published, PublishError>) {
        match r {
            Ok(_) => self.counts.published += 1,
            Err(_) => self.counts.refused += 1,
        }
    }
}

impl Drop for IsolateTier {
    /// Drops all code spaces, or leaks them while the thread panics (the doc of
    /// [`IsolateTier`]).
    fn drop(&mut self) {
        if !std::thread::panicking() {
            // SAFETY: this is the one drop of `spaces`; nothing reads the field after it.
            unsafe { ManuallyDrop::drop(&mut self.spaces) }
            ISOLATES.fetch_sub(1, Ordering::Relaxed);
        }
    }
}

/// A function whose code ended `ends` times asks for code: is a translate worth it? False while the code
/// memory of the isolate is full and no round is due. An isolate with no state yet has room.
pub(crate) fn asks(cx: &mut TierCx<'_>, ends: u32) -> bool {
    let state = cx.state().as_deref_mut();
    let tier = state.and_then(|s| s.downcast_mut::<IsolateTier>());
    tier.is_none_or(|t| t.brake.asks(ends))
}

/// Gives the chunk of `space` back: the unwind registrations, the code memory, then the pages.
fn release(space: CodeSpace) {
    #[cfg(any(feature = "end-stress", feature = "small-cap"))]
    let chunk = space.chunk_range();
    drop(space);
    #[cfg(any(feature = "end-stress", feature = "small-cap"))]
    quarantine(chunk);
}

/// Keeps the pages of the range `gone`, which was just given back, from the next owner for a while:
/// a jump to code that ended is then a fault on Linux and Windows, and not a jump into other code. (On
/// macOS the pages stay readable until somebody takes them.)
#[cfg(any(feature = "end-stress", feature = "small-cap"))]
fn quarantine(gone: Range<usize>) {
    use ep9_platform::CodeChunk;
    use std::collections::VecDeque;
    use std::sync::{Mutex, PoisonError};
    static HELD: Mutex<VecDeque<CodeChunk<'static>>> = Mutex::new(VecDeque::new());
    /// The bytes in quarantine.
    const MOST: usize = 32 << 20;
    let Ok(range) = CodeRange::process() else {
        return;
    };
    // `alloc` gives the lowest free run. Take runs until it is the one that is gone; the others go back.
    let mut others = Vec::new();
    while let Ok(chunk) = range.alloc(gone.len()) {
        if chunk.addr_range() == gone {
            let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
            held.push_back(chunk);
            let mut bytes: usize = held.iter().map(|c| c.addr_range().len()).sum();
            while bytes > MOST {
                bytes -= held.pop_front().map_or(bytes, |c| c.addr_range().len());
            }
            break;
        }
        if chunk.addr_range().start > gone.start {
            break;
        }
        others.push(chunk);
    }
}

/// Placement mode and rollback state of a [`PendingReserve`].
#[derive(Debug)]
enum PendingKind {
    Unsplit {
        prev_next: usize,
    },
    Hot {
        band: usize,
        rollback: BandRollback,
    },
    Split {
        hot_band: usize,
        cold_band: usize,
        cold_offset: usize,
        cold_text_len: usize,
        cold_obj_len: usize,
        cold_unwind: UnwindSpec,
        rollback: BandRollback,
    },
}

/// An unwritten reservation in [`IsolateTier`] (from [`IsolateTier::reserve_pending`] or
/// [`Held::reserve_pending`]).
///
/// Before writing, callers can finalize against [`PendingReserve::addr`]. If finalization fails
/// and the `PendingReserve` is dropped (or cancelled via [`PendingReserve::cancel`]), the chunk
/// bump cursor is rewound and any chunk allocated solely for this reservation is popped and
/// returned to [`CodeRange::process`] immediately, so failed compiles never strand capacity.
#[derive(Debug)]
pub struct PendingReserve<'s> {
    tier: Option<&'s mut IsolateTier>,
    idx: usize,
    grew: bool,
    offset: usize,
    text_len: usize,
    obj_len: usize,
    unwind: Option<UnwindSpec>,
    kind: Option<PendingKind>,
}

impl<'s> PendingReserve<'s> {
    /// The executable address of text byte 0.
    pub fn addr(&self) -> usize {
        let tier = self
            .tier
            .as_deref()
            .expect("pending reservation already consumed");
        tier.spaces[self.idx].base() + self.offset
    }

    /// The executable address range of the cold part, when reserved as a split object.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(crate) fn cold_range(&self) -> Option<Range<usize>> {
        let Some(PendingKind::Split {
            cold_offset,
            cold_text_len,
            ..
        }) = self.kind
        else {
            return None;
        };
        let tier = self
            .tier
            .as_deref()
            .expect("pending reservation already consumed");
        let start = tier.spaces[self.idx].base() + cold_offset;
        Some(start..start + cold_text_len)
    }

    /// The `(cut, gap)` split descriptor for [`ep9_masm::JitEnv::split`].
    pub(crate) fn split_gap(&self) -> (u32, i64) {
        match self.kind {
            Some(PendingKind::Split { cold_offset, .. }) => (
                self.text_len as u32,
                (cold_offset as i64) - (self.offset as i64) - (self.text_len as i64),
            ),
            _ => (u32::MAX, 0),
        }
    }

    /// The text length that [`PendingReserve::write`] takes.
    pub fn text_len(&self) -> usize {
        match self.kind {
            Some(PendingKind::Split { cold_text_len, .. }) => self.text_len + cold_text_len,
            _ => self.text_len,
        }
    }

    /// Commits the reservation (disabling rollback on drop) and turns it into a [`Reserved`]
    /// handle for writing.
    pub fn into_reserved(mut self) -> Reserved<'s> {
        assert!(
            matches!(self.kind, Some(PendingKind::Unsplit { .. })),
            "banded reservation must use write()"
        );
        self.kind = None;
        let tier = self
            .tier
            .take()
            .expect("pending reservation already consumed");
        let unwind = self
            .unwind
            .take()
            .expect("pending reservation already consumed");
        tier.spaces[self.idx].make_reserved(self.offset, self.text_len, self.obj_len, unwind)
    }

    /// Writes `text` (and on Windows the UNWIND_INFO after it) in one write window (or two for a
    /// split hot/cold reservation), then closes it. Keeps rollback armed until the write window
    /// opens: if `text.len() != self.text_len()` or opening the write window fails before touching
    /// code memory, rewinds the cursor(s) or releases the newly grown chunk.
    pub fn write(mut self, text: &[u8]) -> io::Result<Closed<'s>> {
        let kind = self
            .kind
            .take()
            .expect("pending reservation already consumed");
        match kind {
            PendingKind::Unsplit { prev_next } => {
                self.kind = Some(PendingKind::Unsplit { prev_next });
                self.write_with(text, CodeSpace::write_bytes)
            }
            PendingKind::Hot { band, rollback } => {
                let tier = self
                    .tier
                    .take()
                    .expect("pending reservation already consumed");
                let unwind = self
                    .unwind
                    .take()
                    .expect("pending reservation already consumed");
                let (idx, grew) = (self.idx, self.grew);
                match tier.spaces[idx].write_hot_bytes(
                    band,
                    self.offset,
                    self.text_len,
                    self.obj_len,
                    &unwind,
                    text,
                ) {
                    Ok(()) => Ok(tier.spaces[idx].make_closed_hot(
                        band,
                        self.offset,
                        self.text_len,
                        self.obj_len,
                        unwind,
                    )),
                    Err((bytes_written, e)) => {
                        if !bytes_written {
                            tier.rollback_pending_bands(idx, rollback, grew);
                        }
                        Err(e)
                    }
                }
            }
            PendingKind::Split { .. } => {
                self.kind = Some(kind);
                self.write_split_with(text, CodeSpace::write_split_bytes)
            }
        }
    }

    /// Implementation of [`PendingReserve::write`] for split reservations, parameterized by the
    /// low-level write step so unit tests can inject cold-window failures after hot close.
    #[allow(clippy::type_complexity)]
    fn write_split_with(
        mut self,
        text: &[u8],
        write_fn: impl FnOnce(
            &mut CodeSpace,
            usize,
            usize,
            usize,
            usize,
            &UnwindSpec,
            usize,
            usize,
            usize,
            usize,
            &UnwindSpec,
            &[u8],
        ) -> Result<(), (bool, io::Error)>,
    ) -> io::Result<Closed<'s>> {
        let Some(PendingKind::Split {
            hot_band,
            cold_band,
            cold_offset,
            cold_text_len,
            cold_obj_len,
            cold_unwind,
            rollback,
        }) = self.kind.take()
        else {
            unreachable!("write_split_with is only called for split reservations");
        };
        let tier = self
            .tier
            .take()
            .expect("pending reservation already consumed");
        let hot_unwind = self
            .unwind
            .take()
            .expect("pending reservation already consumed");
        let (idx, grew) = (self.idx, self.grew);
        match write_fn(
            &mut tier.spaces[idx],
            hot_band,
            self.offset,
            self.text_len,
            self.obj_len,
            &hot_unwind,
            cold_band,
            cold_offset,
            cold_text_len,
            cold_obj_len,
            &cold_unwind,
            text,
        ) {
            Ok(()) => Ok(tier.spaces[idx].make_closed_split(
                hot_band,
                self.offset,
                self.text_len,
                self.obj_len,
                hot_unwind,
                cold_band,
                cold_offset,
                cold_text_len,
                cold_obj_len,
                cold_unwind,
            )),
            Err((bytes_written, e)) => {
                // If this split reservation allocated a fresh chunk (containing nothing published),
                // release it on any write failure so a failed cold window never strands the chunk.
                if !bytes_written || grew {
                    tier.rollback_pending_bands(idx, rollback, grew);
                }
                Err(e)
            }
        }
    }

    /// Implementation of [`PendingReserve::write`] for unsplit reservations, parameterized by the
    /// low-level write step so unit tests can inject pre-copy (`open_write`) vs post-copy
    /// (`close`) failures.
    fn write_with(
        mut self,
        text: &[u8],
        write_fn: impl FnOnce(
            &mut CodeSpace,
            usize,
            usize,
            usize,
            &UnwindSpec,
            &[u8],
        ) -> Result<(), (bool, io::Error)>,
    ) -> io::Result<Closed<'s>> {
        let Some(PendingKind::Unsplit { prev_next }) = self.kind.take() else {
            unreachable!("write_with is only called for unsplit reservations");
        };
        let tier = self
            .tier
            .take()
            .expect("pending reservation already consumed");
        let unwind = self
            .unwind
            .take()
            .expect("pending reservation already consumed");
        let (idx, grew) = (self.idx, self.grew);
        match write_fn(
            &mut tier.spaces[idx],
            self.offset,
            self.text_len,
            self.obj_len,
            &unwind,
            text,
        ) {
            Ok(()) => {
                Ok(tier.spaces[idx].make_closed(self.offset, self.text_len, self.obj_len, unwind))
            }
            Err((bytes_written, e)) => {
                if !bytes_written {
                    tier.rollback_pending(idx, prev_next, grew);
                }
                Err(e)
            }
        }
    }

    /// Cancels the unwritten reservation, rewinding the chunk cursor and releasing any chunk
    /// allocated solely for it. Equivalent to dropping `self`.
    pub fn cancel(self) {
        drop(self);
    }
}

impl Drop for PendingReserve<'_> {
    fn drop(&mut self) {
        if let Some(tier) = self.tier.take()
            && let Some(kind) = self.kind.take()
        {
            match kind {
                PendingKind::Unsplit { prev_next } => {
                    tier.rollback_pending(self.idx, prev_next, self.grew);
                }
                PendingKind::Hot { rollback, .. } | PendingKind::Split { rollback, .. } => {
                    tier.rollback_pending_bands(self.idx, rollback, self.grew);
                }
            }
        }
    }
}

/// The isolate's [`IsolateTier`] while a hook holds it out of the tier slot (rule S-5): the
/// code space lives in the state, and [`publish`] needs the `TierCx`. [`Held::put_back`] puts
/// it back. A `Held` dropped with no `put_back` (a panic in the hook), or put back into a full
/// slot, leaks the state: a slot may name code in its space, so the space must not be freed
/// while the isolate lives.
#[derive(Debug)]
pub struct Held(Option<Box<IsolateTier>>);

impl Held {
    /// Takes the isolate's state out of the tier slot of `cx`; at the first call it makes the
    /// state ([`IsolateTier::new`]: the chunk and the code space). `InvalidData` if the slot
    /// holds a state of another type (the slot keeps it); the error of `IsolateTier::new` if
    /// the code range has no room (the slot stays empty, so a later call tries again).
    pub fn take(cx: &mut TierCx<'_>) -> io::Result<Held> {
        let slot = cx.state();
        let tier = match slot.take() {
            None => Box::new(IsolateTier::new()?),
            Some(any) => match any.downcast::<IsolateTier>() {
                Ok(tier) => tier,
                Err(other) => {
                    *slot = Some(other);
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "the tier slot holds a state of another tier manager",
                    ));
                }
            },
        };
        Ok(Held(Some(tier)))
    }

    /// Puts the state back into the tier slot of `cx`. If the slot holds a state already (a
    /// second [`Held::take`] in the same hook found the slot empty, made a new state and put
    /// it back first), the slot keeps that state and this one is not put back: it leaks, as a
    /// `Held` dropped with no `put_back` does (`Drop for Held`). A dispatch slot may name code
    /// in either space, so neither space is freed while the isolate lives. The check runs in
    /// every build.
    pub fn put_back(mut self, cx: &mut TierCx<'_>) {
        let slot = cx.state();
        if slot.is_some() {
            // `self` drops here with its state: `Drop for Held` leaks it.
            return;
        }
        *slot = self.0.take().map(|t| t as Box<dyn core::any::Any>);
    }

    /// Forwards to [`IsolateTier::reserve`]: reserves room for one object, growing the
    /// isolate's code chunks on demand up to its cap.
    pub fn reserve(&mut self, text_len: usize, unwind: UnwindSpec) -> io::Result<Reserved<'_>> {
        (**self).reserve(text_len, unwind)
    }

    /// Forwards to [`IsolateTier::reserve_pending`]: reserves room as a cancellable
    /// [`PendingReserve`] that rewinds or releases a newly grown chunk if dropped unwritten.
    pub fn reserve_pending(
        &mut self,
        text_len: usize,
        unwind: UnwindSpec,
    ) -> io::Result<PendingReserve<'_>> {
        (**self).reserve_pending(text_len, unwind)
    }

    /// Forwards to [`IsolateTier::reserve_pending_split_or_existing_hot`].
    #[cfg_attr(windows, allow(dead_code))]
    pub(crate) fn reserve_pending_split_or_existing_hot(
        &mut self,
        hot_len: usize,
        cold_len: usize,
        hot_unwind: UnwindSpec,
        cold_unwind: UnwindSpec,
        full_unwind: impl FnOnce() -> Option<UnwindSpec>,
    ) -> Result<PendingReserve<'_>, Option<io::Error>> {
        (**self).reserve_pending_split_or_existing_hot(
            hot_len,
            cold_len,
            hot_unwind,
            cold_unwind,
            full_unwind,
        )
    }

    /// Forwards to [`IsolateTier::reserve_pending_hot`].
    #[cfg_attr(windows, allow(dead_code))]
    pub(crate) fn reserve_pending_hot(
        &mut self,
        text_len: usize,
        unwind: UnwindSpec,
    ) -> io::Result<PendingReserve<'_>> {
        (**self).reserve_pending_hot(text_len, unwind)
    }
}

impl Deref for Held {
    type Target = IsolateTier;

    fn deref(&self) -> &IsolateTier {
        self.0.as_deref().expect("a held state")
    }
}

impl DerefMut for Held {
    fn deref_mut(&mut self) -> &mut IsolateTier {
        self.0.as_deref_mut().expect("a held state")
    }
}

impl Drop for Held {
    /// Not put back: leak the state, so no code that a slot names is freed.
    fn drop(&mut self) {
        if let Some(tier) = self.0.take() {
            core::mem::forget(tier);
        }
    }
}

/// The [`PublishSink`] of one function of the VM: the D6 registry, profiler and slot steps
/// through the `ep9_vm` seat (T1 PR 3, routes TIER-JITDUMP-SEAT and
/// T1-PUBLISH-PROFILER-FAIL).
///
/// | Step | What it does |
/// |---|---|
/// | registry | `TierCx::register_form` (the kind byte as a `DispatchKind`, the form of the sink): the checks, the tier word, the registry entry. A refusal is kept ([`VmSink::refusal`]) and stops the publish |
/// | profiler | calls the closure: advisory, it returns nothing |
/// | slot | `Registered::commit`: the slot write, last (R4) |
///
/// A sink dropped between its registry and slot steps (a panic in the profiler closure) drops
/// its `Registered`, which takes the registry entry back (rule S-2).
///
/// Crate-private: its registry and slot steps are safe trait methods that register and
/// install any range they get, so only [`publish`] (unsafe) makes a sink, and it gives the
/// sink to `Unwound::publish` only.
pub(crate) struct VmSink<'a, 't: 'r, 'r, P> {
    cx: &'a mut TierCx<'t>,
    f: FunctionRef<'r>,
    form: CodeForm,
    /// The deopt bytes of optimized code (T2), which can take the place of other code of `f`.
    deopt: Option<&'a [u8]>,
    /// The code gets the slot; false: only a frame that is in a loop enters it.
    slot: bool,
    pending: Option<Registered<'r>>,
    refused: Option<InstallRefused>,
    profiler: P,
}

impl<'a, 't: 'r, 'r, P: FnMut(Range<usize>, &str)> VmSink<'a, 't, 'r, P> {
    /// A sink that publishes code of the form `form` for `f`, with the profiler step
    /// `profiler`.
    ///
    /// # Safety
    /// Every range given to the registry step is the text of code with the ABI of `form` (the
    /// `NativeEntry` ABI for form N; for form T, the T0 handler ABI, jump rules, a valid DE pad
    /// at `code.start + direct_entry_off`, behind which the text writes all its registers before any GC
    /// point, and the place where a return goes on `SITE_MARK` behind each 0xFB resume marker,
    /// `TierCx::register_form`) that runs the bytecode of `f` and follows the `RuntimeTable`
    /// rules (the contract of `TierCx::install`), and it stays mapped and unchanged while the
    /// isolate lives: its space is in the isolate's tier state ([`Held::put_back`]). (A round
    /// unmaps a chunk that nothing names any more: `IsolateTier::round`.)
    pub(crate) unsafe fn new(
        cx: &'a mut TierCx<'t>,
        f: FunctionRef<'r>,
        form: CodeForm,
        profiler: P,
    ) -> Self {
        VmSink {
            cx,
            f,
            form,
            deopt: None,
            slot: true,
            pending: None,
            refused: None,
            profiler,
        }
    }

    /// The refusal of the registry step, if it refused.
    pub(crate) fn refusal(&self) -> Option<InstallRefused> {
        self.refused
    }
}

impl<'t: 'r, 'r, P: FnMut(Range<usize>, &str)> PublishSink for VmSink<'_, 't, 'r, P> {
    fn registry(&mut self, code: Range<usize>, kind: u8) -> io::Result<()> {
        let kind = DispatchKind::from_u8(kind).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "not a dispatch kind byte")
        })?;
        // SAFETY: the contract of `VmSink::new` covers every range given to this step. The
        // type is crate-private and `publish_form` is its only maker, which gives the sink to
        // `Unwound::publish` only, so `code` is the text of the object that it publishes.
        // For optimized code `publish_opt` has the contract of `TierCx::register_opt`.
        match unsafe {
            match self.deopt {
                Some(deopt) => self.cx.register_opt(self.f, self.form, code, deopt),
                None => self.cx.register_form(self.f, kind, self.form, code),
            }
        } {
            Ok(r) => {
                self.pending = Some(r);
                Ok(())
            }
            Err(e) => {
                self.refused = Some(e);
                Err(io::Error::other(format!("the VM refused the code: {e:?}")))
            }
        }
    }

    fn profiler(&mut self, code: Range<usize>, name: &str) {
        (self.profiler)(code, name);
    }

    fn slot(&mut self, entry: usize) {
        let r = self
            .pending
            .take()
            .expect("the D6 order: the registry step comes before the slot step");
        assert_eq!(r.entry().start, entry, "the slot names the registered code");
        if self.slot {
            r.commit()
        } else {
            r.keep()
        };
    }
}

/// Why [`publish`] stopped: at the registry step, the last step that can refuse. The object
/// stays in the space (H38-Q4); the function stays on T0 with its tier word as it was.
#[derive(Debug)]
pub enum PublishError {
    /// The VM refused the registry step (`TierCx::register`).
    Refused(InstallRefused),
    /// The sink failed before it asked the VM (a kind byte that is no dispatch kind).
    Sink(io::Error),
}

/// Publishes `object` for `f` in the D6 order through the crate's `VmSink`: the registry
/// entry (`TierCx::register`), the profiler step (`profiler(code, name)`, advisory), then the
/// slot write (`Registered::commit`), last. From then on calls of `f` enter the code.
///
/// # Safety
/// The object is code with the `NativeEntry` ABI that runs the bytecode of `f` and follows
/// the `RuntimeTable` rules (the contract of `TierCx::install`), and it stays mapped and
/// unchanged while the isolate lives: its space is in the isolate's tier state
/// ([`Held::put_back`]).
pub unsafe fn publish<'t: 'r, 'r>(
    object: Unwound<'_>,
    cx: &mut TierCx<'t>,
    f: FunctionRef<'r>,
    name: &str,
    profiler: impl FnMut(Range<usize>, &str),
) -> Result<Published, PublishError> {
    // SAFETY: the caller's contract (form N code).
    unsafe { publish_form(object, cx, f, name, CodeForm::Nested, profiler) }
}

/// [`publish`] for code of the form `form` (the CALL car): the registry step is
/// `TierCx::register_form`, which refuses a form that the kind cannot have (form T with an
/// AOT kind) before anything changes.
///
/// # Safety
/// As [`publish`], with the ABI of `form`: for `CodeForm::Threaded`, the object's entry has
/// the T0 handler ABI (`(cx, pc, fp, acc) -> u64`, entered by a jump from the handler of byte
/// 0xFD), leaves only by a jump through `Cx.table`, a direct form T jump or a return to a site, has a
/// valid DE pad at `code.start + direct_entry_off`, behind which it writes all its registers before any
/// GC point, and goes on after a return `SITE_MARK` behind every 0xFB resume marker
/// (`TierCx::register_form`).
pub unsafe fn publish_form<'t: 'r, 'r>(
    object: Unwound<'_>,
    cx: &mut TierCx<'t>,
    f: FunctionRef<'r>,
    name: &str,
    form: CodeForm,
    profiler: impl FnMut(Range<usize>, &str),
) -> Result<Published, PublishError> {
    // SAFETY: the caller's contract.
    let mut sink = unsafe { VmSink::new(cx, f, form, profiler) };
    object
        .publish(&mut sink, name)
        .map_err(|e| match sink.refusal() {
            Some(r) => PublishError::Refused(r),
            None => PublishError::Sink(e),
        })
}

/// [`publish_form`] for optimized code (T2) with the deopt bytes `deopt`: `f` can have other code, which
/// loses the slot (`TierCx::register_opt`). With no `slot` the code is one for a frame in a loop
/// (`Registered::keep`).
///
/// # Safety
/// As [`publish_form`], and as `TierCx::register_opt`: each exit of the code has a record in `deopt`, and the
/// values of that record are where it says.
pub(crate) unsafe fn publish_opt<'t: 'r, 'r>(
    object: Unwound<'_>,
    cx: &mut TierCx<'t>,
    f: FunctionRef<'r>,
    form: CodeForm,
    deopt: &[u8],
    slot: bool,
) -> Result<Published, PublishError> {
    // SAFETY: the caller's contract.
    let mut sink = unsafe { VmSink::new(cx, f, form, |_, _| {}) };
    sink.deopt = Some(deopt);
    sink.slot = slot;
    object
        .publish(&mut sink, "ep9 t2")
        .map_err(|e| match sink.refusal() {
            Some(r) => PublishError::Refused(r),
            None => PublishError::Sink(e),
        })
}

#[cfg(all(
    test,
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]
mod tests {
    use super::*;
    use ep9_platform::page_size;

    fn dummy_unwind() -> UnwindSpec {
        #[cfg(unix)]
        {
            // SAFETY: these unit tests only test chunk allocation and reservation bounds; no
            // unwind info is registered or executed.
            unsafe { UnwindSpec::cfi(ep9_platform::unwind::cfi::CfiProgram::new()) }
        }
        #[cfg(windows)]
        {
            // SAFETY: these unit tests only test chunk allocation and reservation bounds; no
            // unwind info is registered or executed.
            unsafe { UnwindSpec::win64(vec![0u8; 8]) }
        }
    }

    /// Alone an isolate gets its cap. From 7 isolates on it gets less: an equal part of 96 MiB, or 2 MiB.
    #[test]
    fn isolates_share_the_code_memory() {
        let mib = |n: usize| share(ISOLATE_CODE_CAP, n) as f64 / f64::from(1 << 20);
        assert_eq!(
            [0, 1, 6, 8, 48, 64, 1000].map(mib),
            [16., 16., 16., 12., 2., 2., 2.]
        );
        assert_eq!(share(1 << 20, 64), 1 << 20, "a small cap stays");
    }

    #[test]
    fn default_starts_with_one_chunk_and_full_cap() {
        let tier = IsolateTier::new().expect("default tier");
        assert_eq!(tier.spaces().len(), 1);
        assert_eq!(tier.committed(), CHUNK_LEN);
        assert_eq!(tier.cap(), ISOLATE_CODE_CAP);
        assert_eq!(tier.code_space().capacity(), CHUNK_LEN);
    }

    #[test]
    fn cap_below_one_page_is_rejected() {
        let ps = page_size();
        for cap in [0, 1, ps - 1] {
            let err = IsolateTier::new_with_cap(cap).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "cap={cap}");
        }
    }

    #[test]
    fn reserve_invalid_and_overflow_do_not_grow() {
        let mut tier = IsolateTier::new_with_cap(2 * CHUNK_LEN).expect("tier");
        let unwind = dummy_unwind();
        assert_eq!(
            tier.reserve(0, unwind.clone()).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(tier.spaces().len(), 1);
        assert_eq!(tier.committed(), CHUNK_LEN);

        for huge in [usize::MAX, usize::MAX - 3, ISOLATE_CODE_CAP + 1] {
            assert_eq!(
                tier.reserve(huge, unwind.clone()).unwrap_err().kind(),
                io::ErrorKind::OutOfMemory,
                "huge={huge:#x}"
            );
            assert_eq!(tier.spaces().len(), 1);
            assert_eq!(tier.committed(), CHUNK_LEN);
        }
    }

    #[test]
    fn oversized_reservation_allocates_exact_pages_and_reuses_remaining_space() {
        let ps = page_size();
        let unwind = dummy_unwind();
        let mut tier = IsolateTier::new_with_cap(3 * CHUNK_LEN).expect("tier");

        // Take a small object in chunk 0, leaving most of chunk 0 free.
        let r0_addr = tier
            .reserve(64, unwind.clone())
            .expect("chunk 0 small")
            .addr();
        let chunk0 = tier.spaces()[0].chunk_range();
        assert!(chunk0.contains(&r0_addr));
        assert_eq!(tier.spaces().len(), 1);

        // Reserve a single object larger than CHUNK_LEN (but <= remaining cap).
        let big_len = CHUNK_LEN + 1;
        let expected_chunk1 = CodeSpace::min_chunk_len(big_len, &unwind).expect("min_chunk_len");
        assert!(expected_chunk1 > CHUNK_LEN);
        assert_eq!(expected_chunk1 % ps, 0);

        let big_addr = tier
            .reserve(big_len, unwind.clone())
            .expect("oversized reservation succeeds")
            .addr();
        assert_eq!(tier.spaces().len(), 2);
        assert_eq!(tier.committed(), CHUNK_LEN + expected_chunk1);
        let chunk1 = tier.spaces()[1].chunk_range();
        assert_eq!(chunk1.len(), expected_chunk1);
        assert!(chunk1.contains(&big_addr));
        assert!(chunk0.end <= chunk1.start || chunk1.end <= chunk0.start);

        // A subsequent small reservation reuses remaining space in chunk 1 without growing.
        let small_addr = tier
            .reserve(64, unwind.clone())
            .expect("small reservation reuses remaining tail")
            .addr();
        assert_eq!(tier.spaces().len(), 2);
        assert!(chunk1.contains(&small_addr));

        // A medium reservation too large for chunk 1's small tail reuses chunk 0's free room
        // instead of allocating chunk 2.
        let medium_addr = tier
            .reserve(256 << 10, unwind.clone())
            .expect("medium reservation reuses chunk 0")
            .addr();
        assert_eq!(tier.spaces().len(), 2);
        assert!(chunk0.contains(&medium_addr));

        // An object larger than the remaining cap budget fails cleanly without growing.
        let remaining_cap = tier.cap() - tier.committed();
        assert_eq!(
            tier.reserve(remaining_cap + 1, unwind.clone())
                .unwrap_err()
                .kind(),
            io::ErrorKind::OutOfMemory
        );
        assert_eq!(tier.spaces().len(), 2);
    }

    #[test]
    fn cap_clamps_final_chunk_and_refuses_when_full() {
        let ps = page_size();
        let unwind = dummy_unwind();
        let cap = 2 * CHUNK_LEN + 2 * ps;
        let mut tier = IsolateTier::new_with_cap(cap).expect("tier");

        // Fill chunk 0 completely, leaving less than 1 object of room.
        let fill0 = CHUNK_LEN - 32;
        tier.reserve(fill0, unwind.clone()).expect("fill chunk 0");
        assert_eq!(tier.spaces().len(), 1);

        // Next large object triggers chunk 1 (CHUNK_LEN).
        tier.reserve(fill0, unwind.clone()).expect("fill chunk 1");
        assert_eq!(tier.spaces().len(), 2);
        assert_eq!(tier.committed(), 2 * CHUNK_LEN);

        // Next reservation triggers chunk 2 clamped to the remaining `2 * ps` cap budget.
        let r2_addr = tier
            .reserve(ps + 64, unwind.clone())
            .expect("clamped tail chunk")
            .addr();
        assert_eq!(tier.spaces().len(), 3);
        assert_eq!(tier.spaces()[2].capacity(), 2 * ps);
        assert_eq!(tier.committed(), cap);
        assert!(tier.spaces()[2].chunk_range().contains(&r2_addr));

        // Exceeding the remaining room in all 3 chunks now refuses with OutOfMemory.
        assert_eq!(
            tier.reserve(ps, unwind.clone()).unwrap_err().kind(),
            io::ErrorKind::OutOfMemory
        );
        assert_eq!(tier.spaces().len(), 3);
        assert_eq!(tier.committed(), cap);
    }

    #[test]
    fn pending_reserve_cancel_rewinds_existing_chunk_and_drops_new_chunk() {
        let unwind = dummy_unwind();
        let mut tier = IsolateTier::new_with_cap(4 * CHUNK_LEN).expect("tier");

        // Take one small object in chunk 0 so `used > 0`.
        let r0 = tier.reserve(64, unwind.clone()).expect("chunk 0 base");
        drop(r0);
        let used_after_r0 = tier.spaces()[0].used();
        assert!(used_after_r0 >= 64);

        // 1. Existing chunk rollback (`grew == false`): dropping unwritten PendingReserve
        //    restores chunk 0's cursor exactly.
        let chunk0 = tier.spaces()[0].chunk_range();
        let pending_existing = tier
            .reserve_pending(4096, unwind.clone())
            .expect("pending in chunk 0");
        assert!(chunk0.contains(&pending_existing.addr()));
        pending_existing.cancel();
        assert_eq!(tier.spaces().len(), 1);
        assert_eq!(tier.committed(), CHUNK_LEN);
        assert_eq!(tier.spaces()[0].used(), used_after_r0);

        // 2. Grown chunk rollback (`grew == true`): an oversized ~1.5 MiB reservation allocates
        //    a new chunk of `3 * CHUNK_LEN`, and cancelling it pops the chunk and restores
        //    `committed`. (Leave 64 bytes of headroom for Windows UNWIND_INFO bytes.)
        let oversized = 3 * CHUNK_LEN - 64;
        let pending_grown = tier
            .reserve_pending(oversized, unwind.clone())
            .expect("pending oversized");
        assert_eq!(pending_grown.text_len(), oversized);
        pending_grown.cancel();
        assert_eq!(tier.spaces().len(), 1);
        assert_eq!(tier.committed(), CHUNK_LEN);
        assert_eq!(tier.spaces()[0].used(), used_after_r0);

        // 3. Mismatched `write` length fails with InvalidInput AND rolls back the grown chunk.
        let pending_bad_write = tier
            .reserve_pending(oversized, unwind.clone())
            .expect("pending oversized for bad write");
        assert_eq!(
            pending_bad_write.write(&[0u8; 4]).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(tier.spaces().len(), 1);
        assert_eq!(tier.committed(), CHUNK_LEN);
        assert_eq!(tier.spaces()[0].used(), used_after_r0);
    }

    #[test]
    fn open_write_failure_rolls_back_but_post_copy_failure_retains() {
        let unwind = dummy_unwind();
        let mut tier = IsolateTier::new_with_cap(4 * CHUNK_LEN).expect("tier");
        let r0 = tier.reserve(64, unwind.clone()).expect("base reserve");
        drop(r0);
        let used_after_r0 = tier.spaces()[0].used();

        // 1. Pre-copy (`open_write`) failure in existing chunk rewinds the cursor.
        let p_existing = tier
            .reserve_pending(128, unwind.clone())
            .expect("pending existing");
        let err = p_existing
            .write_with(&[0u8; 128], |_, _, _, _, _, _| {
                Err((
                    false,
                    io::Error::new(io::ErrorKind::PermissionDenied, "mprotect"),
                ))
            })
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(tier.spaces().len(), 1);
        assert_eq!(tier.committed(), CHUNK_LEN);
        assert_eq!(tier.spaces()[0].used(), used_after_r0);

        // 2. Pre-copy (`open_write`) failure on a newly grown chunk pops and drops the chunk.
        let oversized = 2 * CHUNK_LEN - 64;
        let p_grown = tier
            .reserve_pending(oversized, unwind.clone())
            .expect("pending grown");
        let err = p_grown
            .write_with(&[], |_, _, _, _, _, _| {
                Err((
                    false,
                    io::Error::new(io::ErrorKind::PermissionDenied, "mprotect"),
                ))
            })
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(tier.spaces().len(), 1);
        assert_eq!(tier.committed(), CHUNK_LEN);
        assert_eq!(tier.spaces()[0].used(), used_after_r0);

        // 3. Post-copy (`close`) failure retains the chunk and cursor (no free of one object after
        //    a write, H38-Q4).
        let p_close = tier
            .reserve_pending(oversized, unwind.clone())
            .expect("pending close fail");
        let err = p_close
            .write_with(&[], |_, _, _, _, _, _| {
                Err((true, io::Error::other("close failed")))
            })
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::Other);
        assert_eq!(tier.spaces().len(), 2);
        assert_eq!(tier.committed(), 3 * CHUNK_LEN);
    }

    #[test]
    fn replacing_active_space_cannot_bypass_cap() {
        let unwind = dummy_unwind();
        let mut tier = IsolateTier::new_with_cap(2 * CHUNK_LEN).expect("tier");
        assert_eq!(tier.committed(), CHUNK_LEN);

        // Replace chunk 0 via `space()` with a larger 2 * CHUNK_LEN space that fills the cap.
        let range = CodeRange::process().expect("process code range");
        let big = CodeSpace::new(range.alloc(2 * CHUNK_LEN).expect("2-chunk alloc"))
            .expect("2-chunk space");
        *tier.space() = big;

        // `committed()` reflects the live sum of all chunks, and growth is blocked at the cap.
        assert_eq!(tier.committed(), 2 * CHUNK_LEN);
        let fill = 2 * CHUNK_LEN - 64;
        let _ = tier
            .reserve(fill, unwind.clone())
            .expect("fills replaced chunk");
        assert_eq!(
            tier.reserve(128, unwind.clone()).unwrap_err().kind(),
            io::ErrorKind::OutOfMemory
        );
        assert_eq!(tier.spaces().len(), 1);
        assert_eq!(tier.committed(), 2 * CHUNK_LEN);
    }

    #[test]
    fn alloc_with_fallback_retries_oom_and_windows_commit_limit() {
        let mut seen = Vec::new();
        let got = alloc_with_fallback(CHUNK_LEN, 16 << 10, |len| {
            seen.push(len);
            if len == CHUNK_LEN {
                Err(io::Error::new(io::ErrorKind::OutOfMemory, "tight"))
            } else {
                Ok(len)
            }
        });
        assert_eq!(got.expect("fallback succeeds"), 16 << 10);
        assert_eq!(seen, [CHUNK_LEN, 16 << 10]);

        // Non-OOM errors do not trigger a retry.
        let mut seen = Vec::new();
        let err = alloc_with_fallback::<usize>(CHUNK_LEN, 16 << 10, |len| {
            seen.push(len);
            Err(io::Error::new(io::ErrorKind::PermissionDenied, "denied"))
        })
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(seen, [CHUNK_LEN]);

        // Equal preferred and minimum does not retry twice.
        let mut calls = 0;
        let err = alloc_with_fallback::<usize>(16 << 10, 16 << 10, |_| {
            calls += 1;
            Err(io::Error::new(io::ErrorKind::OutOfMemory, "full"))
        })
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::OutOfMemory);
        assert_eq!(calls, 1);

        // Windows ERROR_COMMITMENT_LIMIT (1455) is classified as retryable for a smaller chunk.
        #[cfg(windows)]
        {
            let mut seen = Vec::new();
            let got = alloc_with_fallback(CHUNK_LEN, 16 << 10, |len| {
                seen.push(len);
                if len == CHUNK_LEN {
                    Err(io::Error::from_raw_os_error(1455))
                } else {
                    Ok(len)
                }
            });
            assert_eq!(got.expect("windows 1455 fallback"), 16 << 10);
            assert_eq!(seen, [CHUNK_LEN, 16 << 10]);
        }
    }

    #[test]
    fn banded_hot_and_split_pending_reserve_and_rollback() {
        let unwind = dummy_unwind();
        let cold_unwind = unwind.clone();
        let mut tier = IsolateTier::new_with_cap(4 * CHUNK_LEN).expect("tier");

        // 1. Hot-only banded reservation on empty chunk 0, cancelled -> reverts to unbanded empty.
        let chunk0 = tier.spaces()[0].chunk_range();
        let p_hot = tier
            .reserve_pending_hot(64, unwind.clone())
            .expect("pending hot");
        assert!(chunk0.contains(&p_hot.addr()));
        assert_eq!(p_hot.text_len(), 64);
        p_hot.cancel();
        assert!(!tier.spaces()[0].is_banded());
        assert_eq!(tier.spaces()[0].used(), 0);

        // 2. Write a real hot-only object in chunk 0, then cancel a split reservation in the SAME
        //    chunk -> chunk 0 keeps the hot object and pops the newly created cold band.
        let p_hot = tier
            .reserve_pending_hot(64, unwind.clone())
            .expect("pending hot write");
        let _closed = p_hot.write(&[0x90; 64]).expect("write hot");
        assert!(tier.spaces()[0].is_banded());
        let used_hot = tier.spaces()[0].used();
        let p_split = tier
            .reserve_pending_split(128, 512, unwind.clone(), cold_unwind.clone())
            .expect("pending split");
        assert_eq!(p_split.text_len(), 640);
        p_split.cancel();
        assert_eq!(tier.spaces().len(), 1);
        assert_eq!(tier.spaces()[0].used(), used_hot);
        assert!(tier.spaces()[0].cold_taken().is_empty());

        // 3. Bad-length write on a grown split chunk rolls back and pops the grown chunk.
        let big_hot = 300 << 10;
        let big_cold = 300 << 10;
        let p_grow = tier
            .reserve_pending_split(big_hot, big_cold, unwind.clone(), cold_unwind.clone())
            .expect("grown split");
        assert!(!chunk0.contains(&p_grow.addr()));
        assert_eq!(p_grow.text_len(), big_hot + big_cold);
        assert_eq!(
            p_grow.write(&[0u8; 8]).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(tier.spaces().len(), 1);
        assert_eq!(tier.committed(), CHUNK_LEN);
        assert_eq!(tier.spaces()[0].used(), used_hot);
    }

    #[test]
    fn contiguous_hot_fallback_uses_spare_hot_band_at_cap() {
        let unwind = dummy_unwind();
        let mut tier = IsolateTier::new_with_cap(CHUNK_LEN).expect("1-chunk cap");
        if tier.spaces()[0].capacity() < CHUNK_LEN {
            let range = CodeRange::process().expect("process code range");
            *tier.space() =
                CodeSpace::new(range.alloc(CHUNK_LEN).expect("512k chunk")).expect("space");
        }

        // Reserve one small split object so H0 (64 KiB) has ~60 KiB spare and C0 (64 KiB) starts
        // cold bands. Then fill the remaining cold bands until the gap and cold bands are full.
        let p0 = tier
            .reserve_pending_split(1024, 60 << 10, unwind.clone(), unwind.clone())
            .expect("initial split");
        let _ = p0.write(&vec![0x90; 1024 + (60 << 10)]).expect("write p0");
        while let Ok(p) = tier.reserve_pending_split(1024, 60 << 10, unwind.clone(), unwind.clone())
        {
            let _ = p.write(&vec![0x90; 1024 + (60 << 10)]).expect("fill cold");
        }
        // Fill any leftover cold slack (< 60 KiB) with smaller cold objects until a 4 KiB cold tail
        // no longer fits anywhere in the 1-chunk cap.
        while let Ok(p) = tier.reserve_pending_split(64, 4 << 10, unwind.clone(), unwind.clone()) {
            let _ = p.write(&vec![0x90; 64 + (4 << 10)]).expect("drain cold");
        }

        // Split reservation fails at the cap because cold bands and middle gap are exhausted,
        // while `reserve_pending_split_or_existing_hot` falls back contiguously inside H0.
        assert_eq!(
            tier.reserve_pending_split(2048, 4 << 10, unwind.clone(), unwind.clone())
                .unwrap_err()
                .kind(),
            io::ErrorKind::OutOfMemory
        );
        let fallback = tier
            .reserve_pending_split_or_existing_hot(
                2048,
                4 << 10,
                unwind.clone(),
                unwind.clone(),
                || Some(unwind.clone()),
            )
            .expect("contiguous fallback fits spare hot band");
        assert_eq!(fallback.split_gap(), (u32::MAX, 0));
        let _ = fallback
            .write(&vec![0x90; 2048 + (4 << 10)])
            .expect("write fallback");
        assert_eq!(tier.spaces().len(), 1);
    }

    #[test]
    fn split_write_failure_on_grown_chunk_releases_chunk() {
        let unwind = dummy_unwind();
        let mut tier = IsolateTier::new_with_cap(4 * CHUNK_LEN).expect("tier");
        let before_spaces = tier.spaces().len();
        let before_committed = tier.committed();

        // Reserve a split object larger than chunk 0 so a fresh chunk is allocated (`grew == true`).
        let big_hot = 300 << 10;
        let big_cold = 300 << 10;
        let p_grow = tier
            .reserve_pending_split(big_hot, big_cold, unwind.clone(), unwind.clone())
            .expect("grown split");
        // Inject a failure after hot close (`bytes_written == true`, e.g. cold `open_write` failed):
        // because the fresh chunk holds nothing published, it is released instead of stranded.
        let err = p_grow
            .write_split_with(&[], |_, _, _, _, _, _, _, _, _, _, _, _| {
                Err((
                    true,
                    io::Error::new(io::ErrorKind::PermissionDenied, "cold open_write"),
                ))
            })
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(tier.spaces().len(), before_spaces);
        assert_eq!(tier.committed(), before_committed);
    }
}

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
use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};

use ep9_platform::CodeRange;
use ep9_vm::DispatchKind;
use ep9_vm::tier::{CodeForm, FunctionRef, InstallRefused, Registered, Round, TierCx};

use crate::end::{self, Brake, Chunk, Piece};
use crate::exec::ROUNDS;
use crate::space::{Closed, CodeSpace, PublishSink, Published, Reserved, UnwindSpec, Unwound};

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
            let prev_next = self.spaces[idx].used();
            let (offset, obj_len) = self.spaces[idx].reserve_parts(text_len, &unwind)?;
            return Ok(PendingReserve {
                tier: Some(self),
                idx,
                prev_next,
                grew: false,
                offset,
                text_len,
                obj_len,
                unwind: Some(unwind),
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
            prev_next: 0,
            grew: true,
            offset,
            text_len,
            obj_len,
            unwind: Some(unwind),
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

    /// Looks at all chunks but the newest one: a later round knows which of their functions ran since then.
    fn look(&mut self, cx: &mut TierCx<'_>) {
        let newest = self.spaces.len() - 1;
        let spaces = &mut self.spaces[..newest];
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
        self.look(cx);
        self.brake.ran(before - self.committed(), cap);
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
        let chunks: Vec<_> = (self.spaces.iter().enumerate())
            .map(|(i, s)| Chunk {
                range: s.chunk_range(),
                may_go: s.looked && i != newest,
            })
            .collect();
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
        // entry there.
        let going: Vec<_> = go.iter().map(|&i| self.spaces[i].taken()).collect();
        let unused = r.unused(&going);
        for (&i, _) in go.iter().zip(unused).rev().filter(|(_, unused)| *unused) {
            release(self.spaces.remove(i));
        }
        ended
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
    prev_next: usize,
    grew: bool,
    offset: usize,
    text_len: usize,
    obj_len: usize,
    unwind: Option<UnwindSpec>,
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

    /// The text length that [`PendingReserve::write`] takes.
    pub fn text_len(&self) -> usize {
        self.text_len
    }

    /// Commits the reservation (disabling rollback on drop) and turns it into a [`Reserved`]
    /// handle for writing.
    pub fn into_reserved(mut self) -> Reserved<'s> {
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

    /// Writes `text` (and on Windows the UNWIND_INFO after it) in one write window, then closes
    /// it. Keeps rollback armed until the write window opens: if `text.len() != self.text_len`
    /// or opening the write window fails before touching code memory, rewinds the cursor or
    /// releases the newly grown chunk.
    pub fn write(self, text: &[u8]) -> io::Result<Closed<'s>> {
        self.write_with(text, CodeSpace::write_bytes)
    }

    /// Implementation of [`PendingReserve::write`] parameterized by the low-level write step
    /// so unit tests can inject pre-copy (`open_write`) vs post-copy (`close`) failures.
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
        let tier = self
            .tier
            .take()
            .expect("pending reservation already consumed");
        let unwind = self
            .unwind
            .take()
            .expect("pending reservation already consumed");
        let (idx, prev_next, grew) = (self.idx, self.prev_next, self.grew);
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
        if let Some(tier) = self.tier.take() {
            tier.rollback_pending(self.idx, self.prev_next, self.grew);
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
    /// at `code.start + direct_entry_off`, and valid P/DP pads after each 0xFB resume marker,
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
        match unsafe { self.cx.register_form(self.f, kind, self.form, code) } {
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
        r.commit();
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
/// `TierCx::register_form`, which refuses a form that the kind or the target cannot run
/// (form T on Windows) before anything changes.
///
/// # Safety
/// As [`publish`], with the ABI of `form`: for `CodeForm::Threaded`, the object's entry has
/// the T0 handler ABI (`(cx, pc, fp, acc) -> u64`, entered by a jump from the handler of byte
/// 0xFD), leaves only by a jump through `Cx.table` or a direct form T jump, has a valid DE pad
/// at `code.start + direct_entry_off`, and has valid P/DP pads after every 0xFB resume marker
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
}

//! I2: the code space of T1 and the D6 publish order (H38 D6, R4), over the `ep9_platform`
//! code memory as built. Moved from `ep9_baseline` by T1 PR 3 (seam S-1, the T1 S4 design
//! section 12): the space owns its chunk now.
//!
//! ```text
//!   CodeRange::process().alloc(len) ──> CodeChunk<'static>
//!     CodeSpace::new(chunk)              takes the chunk; commit, WxMode::DEFAULT  (MapJit on macOS arm64 with per-thread MAP_JIT W^X, else Protect)
//!       reserve(text_len, unwind) ──> Reserved                   16-byte aligned; addr() = where text byte 0 runs
//!         write(text) ──> Closed                                 one write window, then close: RX + icache flush
//!           register_unwind() ──> Unwound                        .eh_frame FDE (unix) or function table (Windows)
//!             publish(sink, name) ──> Published                  sink: registry, profiler, then the slot (last)
//!               entry()                                          the only way to the entry address
//! ```
//!
//! - **Write once (R4).** Each step takes its value by move, and no API hands out a write view
//!   of bytes after `write`. A write into published code faults (the child test of
//!   `tests/space.rs`).
//! - **The D6 order.** Write, close, unwind, registry, profiler (I2b: `ep9_platform::perf`),
//!   slot last. The type of each step has only the next step, so no order but this one
//!   builds. With `MapJit`, no window of this thread is open when `Published` exists, so the
//!   code can run (the `ep9_platform::jit` module doc).
//! - **The failure rule of D6 (T1 PR 3).** The registry step is the last step that can refuse:
//!   a refusal stops the publish before the profiler step and the slot write, and the object's
//!   bytes and unwind registration stay until the space drops (H38-Q4). The profiler
//!   step is advisory: it returns nothing, so it cannot stop or undo a publish.
//! - **W^X per host.** `MapJit` only where the host has per-thread `MAP_JIT` W^X. A macOS VM
//!   (the GitHub macos-15 arm64 runner) can lack it: there `MAP_JIT` pages are RWX for every
//!   thread, so `ep9_platform` gives a plain code range and `Protect` (`CodeChunk::commit`).
//! - **Shared pages under `Protect` (MC-w63-6).** Objects are packed at 16 bytes, so a page
//!   holds several. A window opens whole pages: while it is open, the objects published
//!   earlier on its pages are RW and not executable for all threads. v1 writes and runs code
//!   on the isolate's own thread only (H38 D6), and a chunk belongs to one isolate, so no other
//!   thread runs those objects then. A second thread that runs code of this space needs
//!   `MapJit` or a page per object.
//! - **Drop order.** The space owns the unwind registration of its code, in a field declared before
//!   the code memory, so it drops before the memory (the contract of
//!   `ep9_platform::unwind::ChunkUnwind::register`); the memory (`OwnedCodeMemory`) releases the
//!   pages (a decommit, or on `MapJit` a free hint only), then gives the chunk's pages back to the
//!   range. Drop the space only when no thread runs or walks its code: the isolate's tier state holds
//!   it, and drops it with the isolate, or when nothing names the chunk (`crate::end`, H38-Q4).
//! - **Unwind info.** One registration covers the chunk and gets each object. On unix it is one FDE
//!   (the CIE of the host). On Windows x64 it is one function table with 1 entry for an object, and in
//!   form T up to 2 more for each pad P; the UNWIND_INFO bytes lie inside the object, after the text at a
//!   4-byte boundary. The offsets in the table and in a chained UNWIND_INFO count from the chunk.
//! - **Targets.** aarch64 and x86-64 on unix, x86-64 on Windows. On any other target
//!   [`CodeSpace::new`] gives `ErrorKind::Unsupported`.

use std::io;
use std::marker::PhantomData;
use std::ops::Range;

use ep9_platform::CodeChunk;
use ep9_platform::jit::{OwnedCodeMemory, WxMode};

/// True on the targets where the code space works (see the module doc).
const SUPPORTED: bool = cfg!(any(
    all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
    all(windows, target_arch = "x86_64")
));

/// The dispatch kind byte of T1 code: `DispatchKind::Baseline` of `ep9_vm` (H14; the byte
/// values are part of the H35 unit contract). The I4 tests check that the 2 values are equal.
pub const KIND_BASELINE: u8 = 1;

/// Each object starts at a multiple of this (H38-Q7 default: 16 bytes per function).
pub const OBJECT_ALIGN: usize = 16;

/// Largest chunk length eligible for hot/cold split: guarantees every hot <-> cold branch stays
/// strictly within AArch64's +-1 MiB `A64Branch19` / `A64Adr21` reach.
pub(crate) const MAX_SPLIT_CHUNK: usize = 1 << 20;

/// Band alignment inside a banded hot/cold chunk (4 KiB): separates hot and cold code on distinct
/// cache lines and 4 KiB OS pages while avoiding 16 KiB per-band rounding waste on macOS arm64.
const BAND_ALIGN: usize = 4 << 10;

/// Target band length for small objects in a full-sized (`>= 512 KiB`) chunk (~4-8 bands per chunk).
const BAND_MIN: usize = 64 << 10;

/// One monotonically filled sub-region inside a banded hot/cold [`CodeSpace`], owning its own
/// disjoint unwind registration over `[start..end)`.
#[derive(Debug)]
struct Band {
    /// Declared before `CodeSpace::mem` (via `Vec<Band>`) so unwind deregisters before code memory.
    unwind: Option<Registration>,
    /// Start offset within the chunk (`BAND_ALIGN`-aligned, hence `OBJECT_ALIGN`-aligned).
    start: usize,
    /// End offset of the band's unwind registration range (`<= capacity()`).
    end: usize,
    /// Highest offset usable by objects in this band (`end - OBJECT_ALIGN` for `cold_bands[0]`,
    /// `end` otherwise).
    usable_end: usize,
    /// Next free offset within `[start..=usable_end]`.
    next: usize,
}

impl Band {
    fn new(start: usize, end: usize, top_slack: usize) -> Self {
        debug_assert!(start < end && end - start >= top_slack);
        Band {
            unwind: None,
            start,
            end,
            usable_end: end - top_slack,
            next: start,
        }
    }

    fn fits_object(&self, text_len: usize, unwind: &UnwindSpec) -> Option<(usize, usize)> {
        if text_len == 0 {
            return None;
        }
        let offset = self.next.checked_next_multiple_of(OBJECT_ALIGN)?;
        let obj_len = unwind.object_len(text_len)?;
        if offset.checked_add(obj_len)? > self.usable_end {
            return None;
        }
        let band_len = self.end - self.start;
        CodeSpace::region_info_room(&self.unwind, unwind, band_len).then_some((offset, obj_len))
    }
}

/// Snapshot to rewind a banded reservation cancelled before any code bytes are written.
#[derive(Clone, Copy, Debug)]
pub(crate) struct BandRollback {
    hot_band: usize,
    hot_prev_next: usize,
    hot_pushed: bool,
    cold: Option<(usize, usize, bool)>,
}

/// Reserved hot-only placement inside a banded [`CodeSpace`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct HotReserve {
    pub(crate) band: usize,
    pub(crate) offset: usize,
    pub(crate) obj_len: usize,
    pub(crate) rollback: BandRollback,
}

/// Reserved split hot/cold placement inside a banded [`CodeSpace`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct SplitReserve {
    pub(crate) hot_band: usize,
    pub(crate) hot_off: usize,
    pub(crate) hot_obj: usize,
    pub(crate) cold_band: usize,
    pub(crate) cold_off: usize,
    pub(crate) cold_obj: usize,
    pub(crate) rollback: BandRollback,
}

#[derive(Clone, Copy)]
enum BandPlan {
    Reuse {
        band: usize,
        offset: usize,
        obj_len: usize,
    },
    New {
        band_len: usize,
        obj_len: usize,
    },
}

#[cfg(any(unix, windows))]
type Registration = ep9_platform::unwind::ChunkUnwind;
#[cfg(not(any(unix, windows)))]
type Registration = ();

/// The unwind info of one object's text.
#[derive(Clone, Debug)]
pub struct UnwindSpec {
    /// The CFI of the text after the CIE rules of the host.
    #[cfg(unix)]
    cfi: ep9_platform::unwind::cfi::CfiProgram,
    /// The most bytes that it takes in the registration of a chunk.
    #[cfg(unix)]
    most: usize,
    /// The UNWIND_INFO of the prolog.
    #[cfg(windows)]
    info: Vec<u8>,
    /// The pads of the text ([`UnwindSpec::win64_with_ranges`]), in text order.
    #[cfg(windows)]
    pads: Vec<Range<u32>>,
    /// The leaf routine ranges of the text ([`UnwindSpec::win64_with_ranges`]), in text order.
    #[cfg(windows)]
    leaves: Vec<Range<u32>>,
}

impl UnwindSpec {
    /// The DWARF CFI of the text, after the rules of `Cie::host()`: one FDE covers the whole
    /// text.
    ///
    /// # Safety
    /// `program` describes the text that the object gets, at each instruction (the system
    /// unwinder trusts it when it walks or unwinds through the code).
    #[cfg(unix)]
    pub unsafe fn cfi(program: ep9_platform::unwind::cfi::CfiProgram) -> UnwindSpec {
        let most = Registration::most(&program);
        UnwindSpec { cfi: program, most }
    }

    /// The Win64 UNWIND_INFO of the text (`ep9_platform::unwind::win64::UnwindInfoBuilder`):
    /// one RUNTIME_FUNCTION covers the whole text.
    ///
    /// # Safety
    /// `info` describes the prolog of the text that the object gets (the system unwinder
    /// trusts it when it walks or unwinds through the code).
    #[cfg(windows)]
    pub unsafe fn win64(info: Vec<u8>) -> UnwindSpec {
        UnwindSpec {
            info,
            pads: Vec::new(),
            leaves: Vec::new(),
        }
    }

    /// [`UnwindSpec::win64`] for a text that a jump enters at more places, each with the state of the
    /// entry: `pads`, in text order (`ep9_platform::unwind::win64::function_table`).
    ///
    /// # Safety
    /// As [`UnwindSpec::win64`], and `info` describes each of `pads` from its start on. Behind each one
    /// the whole frame holds. No return address of the text stands in front of a jump to a pad.
    #[cfg(windows)]
    pub unsafe fn win64_with_pads(info: Vec<u8>, pads: Vec<Range<u32>>) -> UnwindSpec {
        UnwindSpec {
            info,
            pads,
            leaves: Vec::new(),
        }
    }

    /// [`UnwindSpec::win64_with_pads`] with `leaves`, leaf routine ranges excluded from the enclosing
    /// function's `RUNTIME_FUNCTION` table so the Win64 leaf rule pops their return address first.
    ///
    /// # Safety
    /// As [`UnwindSpec::win64_with_pads`], and each range in `leaves` contains only leaf routines
    /// (return address at `[RSP]`, no frame of their own) with no return address standing before a
    /// jump into a leaf range.
    #[cfg(windows)]
    pub unsafe fn win64_with_ranges(
        info: Vec<u8>,
        pads: Vec<Range<u32>>,
        leaves: Vec<Range<u32>>,
    ) -> UnwindSpec {
        UnwindSpec { info, pads, leaves }
    }

    /// The most entries that [`UnwindSpec::table`] gives.
    #[cfg(windows)]
    fn most_entries(&self) -> usize {
        1 + 2 * self.pads.len() + self.leaves.len()
    }

    /// The function table of a text of `text_len` bytes at the offset `at` of its chunk, and the bytes for the
    /// place after it.
    #[cfg(windows)]
    fn table(
        &self,
        at: usize,
        text_len: usize,
    ) -> io::Result<(Vec<ep9_platform::unwind::win64::RuntimeFunction>, Vec<u8>)> {
        ep9_platform::unwind::win64::function_table(
            at,
            text_len,
            &self.info,
            &self.pads,
            &self.leaves,
        )
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "the text is too large, or its pads or leaves are not in it",
            )
        })
    }

    /// The bytes the object holds after its text: none on unix; on Windows the UNWIND_INFO,
    /// at a 4-byte boundary.
    fn object_len(&self, text_len: usize) -> Option<usize> {
        #[cfg(windows)]
        {
            let extra = ep9_platform::unwind::win64::data_len(&self.info, &self.pads, &self.leaves);
            text_len.checked_next_multiple_of(4)?.checked_add(extra)
        }
        #[cfg(not(windows))]
        {
            Some(text_len)
        }
    }
}

/// What publish tells the rest of the VM, in the D6 order: [`PublishSink::registry`], then
/// [`PublishSink::profiler`], then [`PublishSink::slot`] (last).
pub trait PublishSink {
    /// Adds the pc->code registry entry of the text (H14 `CodeRegistry`), with the dispatch
    /// kind byte ([`KIND_BASELINE`]). An error stops the publish before the profiler step and
    /// the slot write: this is the last step that can refuse. The object's bytes and its unwind
    /// registration then stay until the space drops (H38-Q4).
    fn registry(&mut self, code: Range<usize>, kind: u8) -> io::Result<()>;

    /// Writes the profiler records (jitdump and perf map, H24; I2b). Advisory (H38 D6, T1 PR
    /// 3): it returns nothing, and it cannot stop or undo a publish. A sink keeps its own
    /// failure state: after a failed write it writes no more, and it counts the records it did
    /// not write. The default writes none; the writers are in `ep9_platform::perf`, and the
    /// caller owns the switch (H24-Q2).
    fn profiler(&mut self, code: Range<usize>, name: &str) {
        let _ = (code, name);
    }

    /// Writes the dispatch slot: the last step, after which calls can reach the code.
    fn slot(&mut self, entry: usize);
}

/// The code memory of one chunk, filled with objects one after another. No object goes alone: a chunk
/// is given back whole (H38-Q4). It owns the chunk. See the module doc.
///
/// A chunk operates in one of two mutually exclusive modes (chosen lazily on its first reservation):
/// - **Unsplit:** `[0..capacity)` filled monotonically via `next` and `unwind`.
/// - **Banded hot/cold** (`capacity <= MAX_SPLIT_CHUNK`): hot bands grow contiguously upward from
///   `0` (`hot_ceil`) and cold bands grow contiguously downward from `capacity()` (`cold_floor`),
///   each band holding its own disjoint `ChunkUnwind` registration and adapting dynamically to any
///   hot/cold ratio without stranding chunk capacity.
pub struct CodeSpace {
    /// Unsplit registration (empty in banded mode). Declared before `mem`: drops before code memory.
    unwind: Option<Registration>,
    /// Hot bands growing upward from `0` (empty in unsplit mode). Declared before `mem`.
    hot_bands: Vec<Band>,
    /// Cold bands growing downward from `capacity()` (empty in unsplit mode). Declared before `mem`.
    cold_bands: Vec<Band>,
    /// The objects with registered unwind info in this space.
    objects: usize,
    /// The chunk and its code memory: drops the memory, then the chunk.
    mem: OwnedCodeMemory<'static>,
    /// The first free offset in unsplit mode (`0` in banded mode).
    next: usize,
    /// Upper boundary of `hot_bands` (`0` when empty).
    hot_ceil: usize,
    /// Lower boundary of `cold_bands` (`capacity()` when empty).
    cold_floor: usize,
    /// A round looked at the hotness of its functions (`crate::end`).
    pub(crate) looked: bool,
}

impl std::fmt::Debug for CodeSpace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let cold_used: usize = self.cold_bands.iter().map(|b| b.next - b.start).sum();
        f.debug_struct("CodeSpace")
            .field("base", &self.base())
            .field("capacity", &self.capacity())
            .field("used", &self.used())
            .field("hot_ceil", &self.hot_ceil)
            .field("cold_floor", &self.cold_floor)
            .field("cold_used", &cold_used)
            .field("registrations", &self.objects)
            .finish()
    }
}

impl CodeSpace {
    /// Takes the chunk and commits it whole as code memory with [`WxMode::DEFAULT`]
    /// (`OwnedCodeMemory`). The space gives the pages back to the range when it drops.
    /// `ErrorKind::Unsupported` on a target the module doc does not list; on an error the chunk
    /// drops, so its pages go back to the range.
    pub fn new(chunk: CodeChunk<'static>) -> io::Result<CodeSpace> {
        if !SUPPORTED {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "the T1 code space needs aarch64 or x86-64 on unix, or x86-64 on Windows",
            ));
        }
        let mem = OwnedCodeMemory::commit(chunk, WxMode::DEFAULT)?;
        let cap = mem.memory().len();
        Ok(CodeSpace {
            unwind: None,
            hot_bands: Vec::new(),
            cold_bands: Vec::new(),
            objects: 0,
            mem,
            next: 0,
            hot_ceil: 0,
            cold_floor: cap,
            looked: false,
        })
    }

    /// True if this chunk has allocated any hot or cold band.
    pub(crate) fn is_banded(&self) -> bool {
        !self.hot_bands.is_empty() || !self.cold_bands.is_empty()
    }

    /// True if this chunk can accept banded hot/cold reservations (either empty or already banded,
    /// and within `MAX_SPLIT_CHUNK`).
    fn can_use_bands(&self) -> bool {
        self.next == 0 && self.unwind.is_none() && self.capacity() <= MAX_SPLIT_CHUNK
    }

    /// Space not claimed by cold bands (`capacity()` when unsplit or no cold bands), used as the
    /// hot-code denominator for `crate::end`'s 1/4 active-code threshold.
    pub(crate) fn hot_capacity(&self) -> usize {
        self.cold_floor
    }

    /// The underlying committed code memory (for Linux 2 MiB THP collapse).
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(crate) fn owned_memory(&self) -> &OwnedCodeMemory<'static> {
        &self.mem
    }

    /// The executable address of the first byte.
    pub fn base(&self) -> usize {
        self.mem.memory().exec_base()
    }

    /// The length of the code memory in bytes.
    pub fn capacity(&self) -> usize {
        self.mem.memory().len()
    }

    /// The address range of the chunk (one per space: 2 spaces never share a chunk).
    pub fn chunk_range(&self) -> Range<usize> {
        self.mem.chunk().addr_range()
    }

    /// The address range of the hot (or unsplit) bytes taken so far.
    pub(crate) fn taken(&self) -> Range<usize> {
        let hi = if self.is_banded() {
            self.hot_bands
                .iter()
                .filter(|b| b.next > b.start)
                .map(|b| b.next)
                .max()
                .unwrap_or(0)
        } else {
            self.next
        };
        self.base()..self.base() + hi
    }

    /// The address range spanning all cold bytes taken so far (empty when unsplit or no cold
    /// objects). Always ends at least [`OBJECT_ALIGN`] bytes before `chunk_range().end` so an
    /// inclusive stack check never collides with the next chunk's first function entry.
    pub(crate) fn cold_taken(&self) -> Range<usize> {
        let mut lo = usize::MAX;
        let mut hi = 0usize;
        for b in &self.cold_bands {
            if b.next > b.start {
                lo = lo.min(b.start);
                hi = hi.max(b.next);
            }
        }
        if lo < hi {
            self.base() + lo..self.base() + hi
        } else {
            let end = self.base() + self.capacity();
            end..end
        }
    }

    /// The W^X mode of the code memory.
    pub fn mode(&self) -> WxMode {
        self.mem.memory().mode()
    }

    /// The bytes taken so far across hot and cold regions, padding included.
    pub fn used(&self) -> usize {
        if self.is_banded() {
            let hot: usize = self.hot_bands.iter().map(|b| b.next - b.start).sum();
            let cold: usize = self.cold_bands.iter().map(|b| b.next - b.start).sum();
            hot + cold
        } else {
            self.next
        }
    }

    /// The unsplit bump offset (`0` in banded mode).
    pub(crate) fn unsplit_used(&self) -> usize {
        self.next
    }

    /// The number of objects with unwind info in the space (each one that reached
    /// [`Closed::register_unwind`]).
    pub fn registrations(&self) -> usize {
        self.objects
    }

    /// Takes room for one object: `text_len` bytes of text at the next multiple of
    /// [`OBJECT_ALIGN`], plus the unwind bytes the object holds. Errors:
    /// `InvalidInput` for an empty text; `OutOfMemory` when the space is full (a refusal the
    /// caller keeps, H38-Q4).
    pub fn reserve(&mut self, text_len: usize, unwind: UnwindSpec) -> io::Result<Reserved<'_>> {
        if text_len == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "an object needs a non-empty text",
            ));
        }
        // Shared layout check with `CodeSpace::fits` and `CodeSpace::min_chunk_len`
        // (same alignment and platform unwind-info sizing).
        let Some((offset, obj_len)) = self.object_layout(text_len, &unwind) else {
            return Err(io::Error::new(
                io::ErrorKind::OutOfMemory,
                "the code space is full",
            ));
        };
        self.next = offset + obj_len;
        Ok(Reserved {
            space: self,
            offset,
            text_len,
            obj_len,
            unwind,
        })
    }
}

/// Room for one object, not written yet. [`Reserved::addr`] is the code address to finalize
/// the text for (`ep9_masm::JitEnv::code_address`).
#[derive(Debug)]
pub struct Reserved<'s> {
    space: &'s mut CodeSpace,
    offset: usize,
    text_len: usize,
    obj_len: usize,
    unwind: UnwindSpec,
}

impl<'s> Reserved<'s> {
    /// The executable address of text byte 0.
    pub fn addr(&self) -> usize {
        self.space.base() + self.offset
    }

    /// The text length that [`Reserved::write`] takes.
    pub fn text_len(&self) -> usize {
        self.text_len
    }

    /// Writes the text (and on Windows the UNWIND_INFO after it) in one write window, then
    /// closes it: the pages are executable again and the icache is flushed for the bytes.
    /// `InvalidInput` if `text` is not [`Reserved::text_len`] bytes long.
    pub fn write(self, text: &[u8]) -> io::Result<Closed<'s>> {
        if text.len() != self.text_len {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the text length differs from the reserved length",
            ));
        }
        #[cfg(windows)]
        let (_, data) = self.unwind.table(self.offset, self.text_len)?;
        let mut w = self.space.mem.open_write(self.offset, self.obj_len)?;
        let b = w.bytes();
        b[..text.len()].copy_from_slice(text);
        #[cfg(windows)]
        {
            let at = self.text_len.next_multiple_of(4);
            b[at..].copy_from_slice(&data);
        }
        w.close()?;
        Ok(Closed {
            space: self.space,
            hot_band: None,
            offset: self.offset,
            text_len: self.text_len,
            unwind: self.unwind,
            cold: None,
        })
    }
}

/// An object whose bytes are written and executable; its unwind info is not registered yet.
#[derive(Debug)]
pub struct Closed<'s> {
    space: &'s mut CodeSpace,
    /// `Some(idx)` for a hot band in banded mode, `None` for unsplit mode.
    hot_band: Option<usize>,
    offset: usize,
    text_len: usize,
    unwind: UnwindSpec,
    /// Optional split cold part `(cold_band, cold_offset, cold_text_len, cold_unwind)`.
    cold: Option<(usize, usize, usize, UnwindSpec)>,
}

impl<'s> Closed<'s> {
    /// The executable address of text byte 0.
    pub fn addr(&self) -> usize {
        self.space.base() + self.offset
    }

    /// Registers the object's unwind info with the system unwinder. The space keeps it until it drops.
    pub fn register_unwind(self) -> io::Result<Unwound<'s>> {
        let base = self.space.base();
        let start = base + self.offset;
        let space = self.space;
        match self.hot_band {
            Some(hb) => {
                let band = &mut space.hot_bands[hb];
                let range = base + band.start..base + band.end;
                register(&mut band.unwind, range, start, self.text_len, &self.unwind)?;
            }
            None => {
                let range = base..base + space.capacity();
                register(&mut space.unwind, range, start, self.text_len, &self.unwind)?;
            }
        }
        if let Some((cb, cold_off, cold_len, cold_unwind)) = self.cold {
            let band = &mut space.cold_bands[cb];
            let range = base + band.start..base + band.end;
            let cold_start = base + cold_off;
            register(&mut band.unwind, range, cold_start, cold_len, &cold_unwind)?;
        }
        space.objects += 1;
        Ok(Unwound {
            range: start..start + self.text_len,
            _space: PhantomData,
        })
    }
}

/// An object with its unwind info registered; not published yet. It borrows the space, so
/// the space lives until the publish.
#[derive(Debug)]
pub struct Unwound<'s> {
    range: Range<usize>,
    _space: PhantomData<&'s CodeSpace>,
}

impl Unwound<'_> {
    /// The text's executable range.
    pub fn range(&self) -> Range<usize> {
        self.range.clone()
    }

    /// Publishes in the D6 order: the registry entry (kind [`KIND_BASELINE`]), the profiler
    /// records, then the slot write last. An error of the registry step stops the publish
    /// before the profiler step and the slot write; the profiler step is advisory
    /// ([`PublishSink::profiler`]), so after the registry step the publish reaches the slot.
    pub fn publish(self, sink: &mut dyn PublishSink, name: &str) -> io::Result<Published> {
        sink.registry(self.range.clone(), KIND_BASELINE)?;
        sink.profiler(self.range.clone(), name);
        sink.slot(self.range.start);
        Ok(Published { range: self.range })
    }
}

/// A published object: a plain handle that owns nothing. The entry address stays valid while
/// the space lives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Published {
    range: Range<usize>,
}

impl Published {
    /// The entry address (text byte 0).
    pub fn entry(&self) -> usize {
        self.range.start
    }

    /// The text's executable range.
    pub fn range(&self) -> Range<usize> {
        self.range.clone()
    }
}

impl CodeSpace {
    /// Computes `(offset, obj_len)` for reserving an unsplit object of `text_len` bytes with
    /// `unwind` in an unsplit space, or `None` if it does not fit or the space is banded.
    fn object_layout(&self, text_len: usize, unwind: &UnwindSpec) -> Option<(usize, usize)> {
        if text_len == 0 || self.is_banded() {
            return None;
        }
        let offset = self.next.checked_next_multiple_of(OBJECT_ALIGN)?;
        let obj_len = unwind.object_len(text_len)?;
        let cap = self.capacity();
        let rem = cap.checked_sub(offset)?;
        (obj_len <= rem && Self::region_info_room(&self.unwind, unwind, cap))
            .then_some((offset, obj_len))
    }

    /// Minimum `OBJECT_ALIGN`-rounded bytes needed for a fresh band holding `text_len` bytes with
    /// `unwind` and optional `top_slack` bytes reserved at the band's upper end.
    fn band_min_bytes(text_len: usize, unwind: &UnwindSpec, top_slack: usize) -> Option<usize> {
        if text_len == 0 {
            return None;
        }
        let bytes = unwind.object_len(text_len)?.checked_add(top_slack)?;
        #[cfg(unix)]
        let bytes = bytes.max(Registration::chunk_len_for(unwind.most));
        #[cfg(windows)]
        let bytes = bytes.max(Registration::chunk_len_for(unwind.most_entries()));
        bytes.checked_next_multiple_of(OBJECT_ALIGN)
    }

    /// Target small-object band step for a chunk of `cap` bytes (`64 KiB` on 512 KiB chunks,
    /// scaling down to `BAND_ALIGN` on small chunks).
    fn band_step(cap: usize) -> usize {
        ((cap / 8) / BAND_ALIGN * BAND_ALIGN).clamp(BAND_ALIGN, BAND_MIN)
    }

    /// Chooses an `OBJECT_ALIGN`-aligned band length in `[min_need..=max_avail]`. Small objects
    /// (`<= step / 4`) claim `step` (page-aligned `64 KiB` on 512 KiB chunks, amortizing unwind
    /// registrations across ~4-8 bands); larger objects claim exact `OBJECT_ALIGN`-rounded
    /// `min_need` so multi-kilobyte cold tails never waste per-band page rounding.
    fn pick_band_len(cap: usize, min_need: usize, max_avail: usize) -> Option<usize> {
        let max_avail = max_avail - (max_avail % OBJECT_ALIGN);
        if min_need == 0 || min_need > max_avail {
            return None;
        }
        let step = Self::band_step(cap);
        let desired = if min_need <= step / 4 {
            step.min(max_avail)
        } else {
            min_need
        };
        Some(desired)
    }

    /// Plans placement inside `bands` (newest band first) or a fresh band from `max_avail`.
    fn plan_band(
        &self,
        bands: &[Band],
        text_len: usize,
        unwind: &UnwindSpec,
        top_slack_if_new: usize,
        max_avail: usize,
    ) -> Option<BandPlan> {
        for (i, b) in bands.iter().enumerate().rev() {
            if let Some((offset, obj_len)) = b.fits_object(text_len, unwind) {
                return Some(BandPlan::Reuse {
                    band: i,
                    offset,
                    obj_len,
                });
            }
        }
        let min_need = Self::band_min_bytes(text_len, unwind, top_slack_if_new)?;
        let obj_len = unwind.object_len(text_len)?;
        let band_len = Self::pick_band_len(self.capacity(), min_need, max_avail)?;
        Some(BandPlan::New { band_len, obj_len })
    }

    /// Plans a hot-only placement inside a banded chunk.
    fn hot_plan(&self, text_len: usize, unwind: &UnwindSpec) -> Option<BandPlan> {
        if text_len == 0 || !self.can_use_bands() {
            return None;
        }
        let avail = self.cold_floor.checked_sub(self.hot_ceil)?;
        self.plan_band(&self.hot_bands, text_len, unwind, 0, avail)
    }

    /// Plans a split hot/cold placement inside a banded chunk.
    fn split_plan(
        &self,
        hot_len: usize,
        cold_len: usize,
        hot_unwind: &UnwindSpec,
        cold_unwind: &UnwindSpec,
    ) -> Option<(BandPlan, BandPlan)> {
        if hot_len == 0 || cold_len == 0 || !self.can_use_bands() {
            return None;
        }
        let avail = self.cold_floor.checked_sub(self.hot_ceil)?;
        let cold_slack = if self.cold_bands.is_empty() {
            OBJECT_ALIGN
        } else {
            0
        };
        let existing_cold = self.cold_bands.iter().enumerate().rev().find_map(|(i, b)| {
            b.fits_object(cold_len, cold_unwind)
                .map(|(offset, obj_len)| BandPlan::Reuse {
                    band: i,
                    offset,
                    obj_len,
                })
        });
        let cold_min = if existing_cold.is_some() {
            0
        } else {
            Self::band_min_bytes(cold_len, cold_unwind, cold_slack)?
        };
        let hot_max = avail.checked_sub(cold_min)?;
        let cap = self.capacity();
        let step = Self::band_step(cap);
        let hot_budget = if existing_cold.is_none() && avail < 2 * step {
            let hot_min = Self::band_min_bytes(hot_len, hot_unwind, 0).unwrap_or(usize::MAX);
            if hot_min <= hot_max && hot_min <= step / 4 && cold_min <= step / 4 {
                let half = (avail / 2) - ((avail / 2) % OBJECT_ALIGN);
                half.clamp(hot_min, hot_max)
            } else {
                hot_max
            }
        } else {
            hot_max
        };
        let hot_plan = self.plan_band(&self.hot_bands, hot_len, hot_unwind, 0, hot_budget)?;
        let avail_after_hot = match hot_plan {
            BandPlan::Reuse { .. } => avail,
            BandPlan::New { band_len, .. } => avail.checked_sub(band_len)?,
        };
        let cold_plan = match existing_cold {
            Some(p) => p,
            None => {
                let band_len = Self::pick_band_len(cap, cold_min, avail_after_hot)?;
                let obj_len = cold_unwind.object_len(cold_len)?;
                BandPlan::New { band_len, obj_len }
            }
        };
        Some((hot_plan, cold_plan))
    }

    /// True if the unwind registration for a region of `region_len` bytes has room for `unwind`.
    fn region_info_room(
        reg: &Option<Registration>,
        unwind: &UnwindSpec,
        region_len: usize,
    ) -> bool {
        #[cfg(unix)]
        return match reg {
            Some(u) => u.fits(unwind.most),
            None => Registration::chunk_len_for(unwind.most) <= region_len,
        };
        #[cfg(windows)]
        return match reg {
            Some(u) => u.fits(unwind.most_entries()),
            None => Registration::chunk_len_for(unwind.most_entries()) <= region_len,
        };
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (reg, unwind, region_len);
            false
        }
    }

    /// True if [`CodeSpace::reserve`] will accept an unsplit object of `text_len` bytes with
    /// `unwind` in this chunk.
    pub(crate) fn fits(&self, text_len: usize, unwind: &UnwindSpec) -> bool {
        self.object_layout(text_len, unwind).is_some()
    }

    /// True if this chunk will accept a hot-only banded object of `text_len` bytes with `unwind`.
    pub(crate) fn fits_hot(&self, text_len: usize, unwind: &UnwindSpec) -> bool {
        self.hot_plan(text_len, unwind).is_some()
    }

    /// True if this chunk will accept a split hot/cold object `(hot_len, cold_len)`.
    pub(crate) fn fits_split(
        &self,
        hot_len: usize,
        cold_len: usize,
        hot_unwind: &UnwindSpec,
        cold_unwind: &UnwindSpec,
    ) -> bool {
        self.split_plan(hot_len, cold_len, hot_unwind, cold_unwind)
            .is_some()
    }

    /// Minimum page-aligned chunk length needed for a fresh [`CodeSpace`] (`next == 0`) to
    /// accept an unsplit object of `text_len` bytes with `unwind`, or `None` if `text_len == 0`
    /// or the size overflows.
    pub(crate) fn min_chunk_len(text_len: usize, unwind: &UnwindSpec) -> Option<usize> {
        if text_len == 0 {
            return None;
        }
        let len = unwind.object_len(text_len)?;
        #[cfg(unix)]
        let len = len.max(Registration::chunk_len_for(unwind.most));
        #[cfg(windows)]
        let len = len.max(Registration::chunk_len_for(unwind.most_entries()));
        len.checked_next_multiple_of(ep9_platform::page_size())
    }

    /// Minimum page-aligned banded chunk length (`<= MAX_SPLIT_CHUNK`) needed for a fresh
    /// [`CodeSpace`] to accept a hot-only banded object `(text_len, unwind)`.
    pub(crate) fn min_hot_chunk_len(text_len: usize, unwind: &UnwindSpec) -> Option<usize> {
        let ps = ep9_platform::page_size();
        let need = Self::band_min_bytes(text_len, unwind, 0)?.checked_next_multiple_of(ps)?;
        (need <= MAX_SPLIT_CHUNK).then_some(need)
    }

    /// Minimum page-aligned banded chunk length (`<= MAX_SPLIT_CHUNK`) needed for a fresh
    /// [`CodeSpace`] to accept a split object `(hot_len, cold_len)`.
    pub(crate) fn min_split_chunk_len(
        hot_len: usize,
        cold_len: usize,
        hot_unwind: &UnwindSpec,
        cold_unwind: &UnwindSpec,
    ) -> Option<usize> {
        let ps = ep9_platform::page_size();
        let hot_need = Self::band_min_bytes(hot_len, hot_unwind, 0)?;
        let cold_need = Self::band_min_bytes(cold_len, cold_unwind, OBJECT_ALIGN)?;
        let total = hot_need
            .checked_add(cold_need)?
            .checked_next_multiple_of(ps)?;
        (total <= MAX_SPLIT_CHUNK).then_some(total)
    }

    /// Applies `hot_plan` to `self.hot_bands`, returning `(band, offset, obj_len, prev_next, pushed)`.
    fn apply_hot_plan(&mut self, plan: BandPlan) -> (usize, usize, usize, usize, bool) {
        match plan {
            BandPlan::Reuse {
                band,
                offset,
                obj_len,
            } => {
                let b = &mut self.hot_bands[band];
                let prev = b.next;
                b.next = offset + obj_len;
                (band, offset, obj_len, prev, false)
            }
            BandPlan::New { band_len, obj_len } => {
                let start = self.hot_ceil;
                let end = start + band_len;
                debug_assert!(end <= self.cold_floor);
                let mut b = Band::new(start, end, 0);
                b.next = start + obj_len;
                self.hot_ceil = end;
                let idx = self.hot_bands.len();
                self.hot_bands.push(b);
                (idx, start, obj_len, start, true)
            }
        }
    }

    /// Applies `cold_plan` to `self.cold_bands`, returning `(band, offset, obj_len, prev_next, pushed)`.
    fn apply_cold_plan(&mut self, plan: BandPlan) -> (usize, usize, usize, usize, bool) {
        match plan {
            BandPlan::Reuse {
                band,
                offset,
                obj_len,
            } => {
                let b = &mut self.cold_bands[band];
                let prev = b.next;
                b.next = offset + obj_len;
                (band, offset, obj_len, prev, false)
            }
            BandPlan::New { band_len, obj_len } => {
                let end = self.cold_floor;
                let start = end - band_len;
                debug_assert!(start >= self.hot_ceil);
                let top_slack = if self.cold_bands.is_empty() {
                    OBJECT_ALIGN
                } else {
                    0
                };
                let mut b = Band::new(start, end, top_slack);
                b.next = start + obj_len;
                self.cold_floor = start;
                let idx = self.cold_bands.len();
                self.cold_bands.push(b);
                (idx, start, obj_len, start, true)
            }
        }
    }

    /// Reserves a hot-only object inside a banded chunk. Paired with [`CodeSpace::rewind_bands`].
    pub(crate) fn reserve_hot_parts(
        &mut self,
        text_len: usize,
        unwind: &UnwindSpec,
    ) -> io::Result<HotReserve> {
        if text_len == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "an object needs a non-empty text",
            ));
        }
        let Some(plan) = self.hot_plan(text_len, unwind) else {
            return Err(io::Error::new(
                io::ErrorKind::OutOfMemory,
                "the code space is full",
            ));
        };
        let (band, offset, obj_len, prev_next, pushed) = self.apply_hot_plan(plan);
        Ok(HotReserve {
            band,
            offset,
            obj_len,
            rollback: BandRollback {
                hot_band: band,
                hot_prev_next: prev_next,
                hot_pushed: pushed,
                cold: None,
            },
        })
    }

    /// Reserves a split hot/cold object inside a banded chunk. Paired with [`CodeSpace::rewind_bands`].
    pub(crate) fn reserve_split_parts(
        &mut self,
        hot_len: usize,
        cold_len: usize,
        hot_unwind: &UnwindSpec,
        cold_unwind: &UnwindSpec,
    ) -> io::Result<SplitReserve> {
        if hot_len == 0 || cold_len == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a split object needs non-empty hot and cold texts",
            ));
        }
        let Some((hot_plan, cold_plan)) =
            self.split_plan(hot_len, cold_len, hot_unwind, cold_unwind)
        else {
            return Err(io::Error::new(
                io::ErrorKind::OutOfMemory,
                "the code space is full",
            ));
        };
        let (hot_band, hot_off, hot_obj, hot_prev, hot_pushed) = self.apply_hot_plan(hot_plan);
        let (cold_band, cold_off, cold_obj, cold_prev, cold_pushed) =
            self.apply_cold_plan(cold_plan);
        Ok(SplitReserve {
            hot_band,
            hot_off,
            hot_obj,
            cold_band,
            cold_off,
            cold_obj,
            rollback: BandRollback {
                hot_band,
                hot_prev_next: hot_prev,
                hot_pushed,
                cold: Some((cold_band, cold_prev, cold_pushed)),
            },
        })
    }

    /// Restores band cursors (and pops any freshly pushed empty bands) after cancelling an
    /// unwritten banded reservation.
    pub(crate) fn rewind_bands(&mut self, rb: BandRollback) {
        if let Some((cb, prev_next, pushed)) = rb.cold {
            if pushed {
                debug_assert_eq!(cb, self.cold_bands.len() - 1);
                let popped = self.cold_bands.pop().expect("pushed cold band");
                debug_assert!(popped.unwind.is_none());
                self.cold_floor = self.cold_bands.last().map_or(self.capacity(), |b| b.start);
            } else {
                debug_assert!(prev_next <= self.cold_bands[cb].next);
                self.cold_bands[cb].next = prev_next;
            }
        }
        if rb.hot_pushed {
            debug_assert_eq!(rb.hot_band, self.hot_bands.len() - 1);
            let popped = self.hot_bands.pop().expect("pushed hot band");
            debug_assert!(popped.unwind.is_none());
            self.hot_ceil = self.hot_bands.last().map_or(0, |b| b.end);
        } else {
            debug_assert!(rb.hot_prev_next <= self.hot_bands[rb.hot_band].next);
            self.hot_bands[rb.hot_band].next = rb.hot_prev_next;
        }
    }

    /// Reserves `(offset, obj_len)` in this chunk and advances the cursor, without constructing
    /// [`Reserved`] yet. Paired with [`CodeSpace::rewind`] and [`CodeSpace::make_reserved`] for
    /// cancellable reservations before writing.
    pub(crate) fn reserve_parts(
        &mut self,
        text_len: usize,
        unwind: &UnwindSpec,
    ) -> io::Result<(usize, usize)> {
        if text_len == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "an object needs a non-empty text",
            ));
        }
        let Some((offset, obj_len)) = self.object_layout(text_len, unwind) else {
            return Err(io::Error::new(
                io::ErrorKind::OutOfMemory,
                "the code space is full",
            ));
        };
        self.next = offset + obj_len;
        Ok((offset, obj_len))
    }

    /// Restores the bump cursor to `prev_next` after cancelling an unwritten reservation.
    pub(crate) fn rewind(&mut self, prev_next: usize) {
        debug_assert!(prev_next <= self.next);
        self.next = prev_next;
    }

    /// Wraps an already-reserved `(offset, text_len, obj_len)` span in [`Reserved`].
    pub(crate) fn make_reserved(
        &mut self,
        offset: usize,
        text_len: usize,
        obj_len: usize,
        unwind: UnwindSpec,
    ) -> Reserved<'_> {
        debug_assert!(offset + obj_len <= self.next);
        Reserved {
            space: self,
            offset,
            text_len,
            obj_len,
            unwind,
        }
    }

    /// Opens the write window for an already-reserved `(offset, text_len, obj_len)` span,
    /// copies `text` (and Windows UNWIND_INFO), and closes the window.
    ///
    /// Returns `Err((bytes_written, err))` where `bytes_written` is `false` if length validation
    /// or `open_write` failed before touching any code bytes (so rollback is still safe), and
    /// `true` if `close` failed after bytes were written.
    pub(crate) fn write_bytes(
        &mut self,
        offset: usize,
        text_len: usize,
        obj_len: usize,
        unwind: &UnwindSpec,
        text: &[u8],
    ) -> Result<(), (bool, io::Error)> {
        if text.len() != text_len {
            return Err((
                false,
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "the text length differs from the reserved length",
                ),
            ));
        }
        #[cfg(windows)]
        let (_, data) = unwind.table(offset, text_len).map_err(|e| (false, e))?;
        let mut w = self
            .mem
            .open_write(offset, obj_len)
            .map_err(|e| (false, e))?;
        let b = w.bytes();
        b[..text.len()].copy_from_slice(text);
        #[cfg(not(windows))]
        let _ = unwind;
        #[cfg(windows)]
        {
            let at = text_len.next_multiple_of(4);
            b[at..].copy_from_slice(&data);
        }
        w.close().map_err(|e| (true, e))
    }

    /// Writes a hot-only object into `hot_band` in one write window (using band-relative offsets
    /// for Windows UNWIND_INFO).
    pub(crate) fn write_hot_bytes(
        &mut self,
        hot_band: usize,
        offset: usize,
        text_len: usize,
        obj_len: usize,
        unwind: &UnwindSpec,
        text: &[u8],
    ) -> Result<(), (bool, io::Error)> {
        if text.len() != text_len {
            return Err((
                false,
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "the text length differs from the reserved length",
                ),
            ));
        }
        #[cfg(windows)]
        let (_, data) = {
            let band_start = self.hot_bands[hot_band].start;
            unwind
                .table(offset - band_start, text_len)
                .map_err(|e| (false, e))?
        };
        #[cfg(not(windows))]
        let _ = (hot_band, unwind);
        let mut w = self
            .mem
            .open_write(offset, obj_len)
            .map_err(|e| (false, e))?;
        let b = w.bytes();
        b[..text.len()].copy_from_slice(text);
        #[cfg(windows)]
        {
            let at = text_len.next_multiple_of(4);
            b[at..].copy_from_slice(&data);
        }
        w.close().map_err(|e| (true, e))
    }

    /// Writes a split object's hot bytes `[..hot_len]` into `hot_band` and cold bytes
    /// `[hot_len..]` into `cold_band` (plus band-relative Windows UNWIND_INFO in each band) in
    /// two write windows, keeping W^X intact.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn write_split_bytes(
        &mut self,
        hot_band: usize,
        hot_off: usize,
        hot_len: usize,
        hot_obj: usize,
        hot_unwind: &UnwindSpec,
        cold_band: usize,
        cold_off: usize,
        cold_len: usize,
        cold_obj: usize,
        cold_unwind: &UnwindSpec,
        text: &[u8],
    ) -> Result<(), (bool, io::Error)> {
        if text.len() != hot_len + cold_len {
            return Err((
                false,
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "the text length differs from the reserved split lengths",
                ),
            ));
        }
        #[cfg(windows)]
        let (_, hot_data) = {
            let hot_base = self.hot_bands[hot_band].start;
            hot_unwind
                .table(hot_off - hot_base, hot_len)
                .map_err(|e| (false, e))?
        };
        #[cfg(windows)]
        let (_, cold_data) = {
            let cold_base = self.cold_bands[cold_band].start;
            cold_unwind
                .table(cold_off - cold_base, cold_len)
                .map_err(|e| (false, e))?
        };
        #[cfg(not(windows))]
        let _ = (hot_band, cold_band, hot_unwind, cold_unwind);
        let (hot_text, cold_text) = text.split_at(hot_len);
        {
            let mut w = self
                .mem
                .open_write(hot_off, hot_obj)
                .map_err(|e| (false, e))?;
            let b = w.bytes();
            b[..hot_text.len()].copy_from_slice(hot_text);
            #[cfg(windows)]
            {
                let at = hot_len.next_multiple_of(4);
                b[at..].copy_from_slice(&hot_data);
            }
            w.close().map_err(|e| (true, e))?;
        }
        {
            let mut w = self
                .mem
                .open_write(cold_off, cold_obj)
                .map_err(|e| (true, e))?;
            let b = w.bytes();
            b[..cold_text.len()].copy_from_slice(cold_text);
            #[cfg(windows)]
            {
                let at = cold_len.next_multiple_of(4);
                b[at..].copy_from_slice(&cold_data);
            }
            w.close().map_err(|e| (true, e))?;
        }
        Ok(())
    }

    /// Wraps an already-written and closed unsplit `(offset, text_len, obj_len)` span in [`Closed`].
    pub(crate) fn make_closed(
        &mut self,
        offset: usize,
        text_len: usize,
        obj_len: usize,
        unwind: UnwindSpec,
    ) -> Closed<'_> {
        debug_assert!(offset + obj_len <= self.next);
        Closed {
            space: self,
            hot_band: None,
            offset,
            text_len,
            unwind,
            cold: None,
        }
    }

    /// Wraps an already-written and closed hot-only banded span in [`Closed`].
    pub(crate) fn make_closed_hot(
        &mut self,
        hot_band: usize,
        offset: usize,
        text_len: usize,
        obj_len: usize,
        unwind: UnwindSpec,
    ) -> Closed<'_> {
        debug_assert!(offset + obj_len <= self.hot_bands[hot_band].next);
        Closed {
            space: self,
            hot_band: Some(hot_band),
            offset,
            text_len,
            unwind,
            cold: None,
        }
    }

    /// Wraps an already-written and closed split hot/cold banded span in [`Closed`].
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn make_closed_split(
        &mut self,
        hot_band: usize,
        hot_off: usize,
        hot_len: usize,
        hot_obj: usize,
        hot_unwind: UnwindSpec,
        cold_band: usize,
        cold_off: usize,
        cold_len: usize,
        cold_obj: usize,
        cold_unwind: UnwindSpec,
    ) -> Closed<'_> {
        debug_assert!(hot_off + hot_obj <= self.hot_bands[hot_band].next);
        debug_assert!(cold_off + cold_obj <= self.cold_bands[cold_band].next);
        Closed {
            space: self,
            hot_band: Some(hot_band),
            offset: hot_off,
            text_len: hot_len,
            unwind: hot_unwind,
            cold: Some((cold_band, cold_off, cold_len, cold_unwind)),
        }
    }
}

/// Adds the text of `text_len` bytes at `start` to the unwind info of the code in `chunk`.
#[cfg(any(
    all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
    all(windows, target_arch = "x86_64")
))]
fn register(
    info: &mut Option<Registration>,
    chunk: Range<usize>,
    start: usize,
    text_len: usize,
    unwind: &UnwindSpec,
) -> io::Result<()> {
    #[cfg(windows)]
    let at = start - chunk.start;
    let info = match info {
        Some(info) => info,
        // SAFETY: the code in the chunk stays mapped, and each object unchanged, while the space lives; the
        // space drops the registration before its code memory, and its user drops the space only when no
        // thread runs or walks the code (the `CodeSpace` doc). Only the thread of the isolate runs the code
        // and adds to it. One space owns the chunk, so no other registration covers a part of it.
        None => info.insert(unsafe { Registration::register(chunk) }?),
    };
    #[cfg(unix)]
    // SAFETY: `Reserved::write` wrote and closed the text at `start`, and nothing runs it before the
    // publish. The program describes it (the contract of `UnwindSpec::cfi`).
    unsafe {
        info.add(start, text_len, &unwind.cfi)
    }
    #[cfg(windows)]
    {
        let (entries, _) = unwind.table(at, text_len)?;
        // SAFETY: the unwind data that `Reserved::write` put after the text describes its prolog and its pads
        // (the contract of `UnwindSpec::win64_with_pads`), and it is of the same table as `entries`. Nothing
        // runs the text before the publish.
        unsafe { info.add(&entries) }
    }
}

/// No unwind registration on the other targets (`CodeSpace::new` refuses them first).
#[cfg(not(any(
    all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
    all(windows, target_arch = "x86_64")
)))]
fn register(
    _info: &mut Option<Registration>,
    _chunk: Range<usize>,
    _start: usize,
    _text_len: usize,
    _unwind: &UnwindSpec,
) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "no unwind registration on this target",
    ))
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
    use ep9_platform::{CodeRange, page_size};

    fn dummy_unwind() -> UnwindSpec {
        #[cfg(unix)]
        {
            // SAFETY: these unit tests only inspect layout and reserve bounds; no unwind
            // registration or execution happens.
            unsafe { UnwindSpec::cfi(ep9_platform::unwind::cfi::CfiProgram::new()) }
        }
        #[cfg(windows)]
        {
            // SAFETY: these unit tests only inspect layout and reserve bounds; no unwind
            // registration or execution happens.
            unsafe { UnwindSpec::win64(vec![0u8; 8]) }
        }
    }

    #[test]
    fn fits_and_min_chunk_len_match_reserve_edge_cases() {
        let ps = page_size();
        let unwind = dummy_unwind();
        let range = CodeRange::process().expect("process code range");
        let mut space = CodeSpace::new(range.alloc(ps).expect("1-page chunk")).expect("space");

        // Empty text never fits and has no minimum chunk length.
        assert!(!space.fits(0, &unwind));
        assert_eq!(CodeSpace::min_chunk_len(0, &unwind), None);
        assert_eq!(
            space.reserve(0, unwind.clone()).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );

        // Overflowing lengths must return false / None / OutOfMemory without panicking.
        // `usize::MAX - ps + 1` is the largest page multiple; `+ 1` past it overflows rounding.
        for huge in [
            usize::MAX,
            usize::MAX - 1,
            usize::MAX - 3,
            usize::MAX - ps + 2,
        ] {
            assert!(!space.fits(huge, &unwind), "huge={huge:#x}");
            assert_eq!(
                CodeSpace::min_chunk_len(huge, &unwind),
                None,
                "huge={huge:#x}"
            );
            assert_eq!(
                space.reserve(huge, unwind.clone()).unwrap_err().kind(),
                io::ErrorKind::OutOfMemory,
                "huge={huge:#x}"
            );
        }

        // Exact page boundary and unwind overhead: min_chunk_len must always produce a chunk
        // where `fits` is true and `reserve` succeeds.
        for len in [1, 3, 4, OBJECT_ALIGN, ps - 12, ps - 8, ps - 1, ps, ps + 1] {
            let chunk_len = CodeSpace::min_chunk_len(len, &unwind).expect("valid chunk len");
            assert_eq!(chunk_len % ps, 0, "len={len}: must be page-aligned");
            let mut fresh =
                CodeSpace::new(range.alloc(chunk_len).expect("fresh chunk")).expect("fresh space");
            assert!(
                fresh.fits(len, &unwind),
                "len={len}, chunk_len={chunk_len}: fresh space must fit"
            );
            fresh
                .reserve(len, unwind.clone())
                .expect("fresh space sized by min_chunk_len must accept reserve");
            // A chunk one page smaller (if non-zero) must NOT fit `len`.
            if chunk_len > ps {
                let smaller = CodeSpace::new(range.alloc(chunk_len - ps).expect("smaller chunk"))
                    .expect("smaller space");
                assert!(
                    !smaller.fits(len, &unwind),
                    "len={len}: chunk_len={chunk_len} must be minimal"
                );
            }
        }

        // Alignment padding after an unaligned reservation: exact boundary check.
        space.reserve(1, unwind.clone()).expect("first 1-byte obj");
        let aligned_next = space.used().next_multiple_of(OBJECT_ALIGN);
        let rem = space.capacity() - aligned_next;
        #[cfg(windows)]
        let max_text = rem - 8;
        #[cfg(not(windows))]
        let max_text = rem;
        assert!(space.fits(max_text, &unwind));
        assert!(!space.fits(max_text + 1, &unwind));
        assert_eq!(
            space
                .reserve(max_text + 1, unwind.clone())
                .unwrap_err()
                .kind(),
            io::ErrorKind::OutOfMemory
        );
        space
            .reserve(max_text, unwind.clone())
            .expect("exact remaining space must fit");
        assert!(!space.fits(1, &unwind));
    }
    /// A made-up text and unwind info that takes a much larger part of its chunk: `n` changes of the CFA, or
    /// `n` pads on Windows. No unwinder walks through the text.
    fn much_info(n: usize) -> (Vec<u8>, UnwindSpec) {
        #[cfg(unix)]
        let unwind = {
            let mut p = ep9_platform::unwind::cfi::CfiProgram::new();
            for i in 0..n as u64 {
                p.advance_loc(1).def_cfa_offset(16 + 16 * (i % 2));
            }
            // SAFETY: nothing runs the text, and no unwinder walks through it.
            unsafe { UnwindSpec::cfi(p) }
        };
        #[cfg(windows)]
        let unwind = {
            let mut info = ep9_platform::unwind::win64::UnwindInfoBuilder::new();
            let info = info.alloc(4, 40).encode();
            let pads = (1..=n as u32).map(|i| 8 * i..8 * i + 4).collect();
            // SAFETY: as above.
            unsafe { UnwindSpec::win64_with_pads(info, pads) }
        };
        (vec![0; 8 * n + 8], unwind)
    }

    fn add(space: &mut CodeSpace, text: &[u8], unwind: &UnwindSpec) {
        space
            .reserve(text.len(), unwind.clone())
            .and_then(|r| r.write(text))
            .and_then(Closed::register_unwind)
            .expect("the space said that the object fits");
    }

    /// The chunk is full when its unwind info is, with much room for text left.
    #[test]
    fn a_chunk_is_full_when_its_unwind_info_is() {
        let range = CodeRange::process().expect("process code range");
        let mut space = CodeSpace::new(range.alloc(512 << 10).expect("a chunk")).expect("space");
        let (text, unwind) = much_info(100);
        while space.fits(text.len(), &unwind) {
            add(&mut space, &text, &unwind);
        }
        let (n, used) = (space.registrations(), space.used());
        assert!(n > 10 && used < space.capacity() / 2, "{n} objects, {used}");
        assert_eq!(
            space.reserve(text.len(), unwind).unwrap_err().kind(),
            io::ErrorKind::OutOfMemory
        );
    }

    #[test]
    fn the_least_chunk_of_an_object_has_room_for_its_unwind_info() {
        let range = CodeRange::process().expect("process code range");
        let (text, unwind) = much_info(1_000);
        let len = CodeSpace::min_chunk_len(text.len(), &unwind).expect("a length");
        assert!(len > text.len().next_multiple_of(page_size()));
        let mut space = CodeSpace::new(range.alloc(len).expect("a chunk")).expect("space");
        assert!(space.fits(text.len(), &unwind));
        add(&mut space, &text, &unwind);
    }

    #[test]
    fn split_code_space_reserves_rewinds_and_keeps_top_slack() {
        let ps = page_size();
        let unwind = dummy_unwind();
        let cold_unwind = unwind.clone();
        let range = CodeRange::process().expect("process code range");
        let cap = (2 * ps).max(64 << 10);
        let mut space = CodeSpace::new(range.alloc(cap).expect("chunk")).expect("space");
        assert!(!space.is_banded());
        assert!(space.cold_taken().is_empty());

        // Lazily enables banded mode on an empty chunk and reverts cleanly on rewind_bands.
        assert!(space.fits_split(32, 48, &unwind, &cold_unwind));
        let r = space
            .reserve_split_parts(32, 48, &unwind, &cold_unwind)
            .expect("split reserve");
        assert!(space.is_banded());
        assert_eq!(r.hot_off, 0);
        assert!(r.hot_off + r.hot_obj <= space.hot_capacity());
        assert!(r.cold_off >= space.hot_capacity());
        assert!(r.cold_off + r.cold_obj <= space.capacity() - OBJECT_ALIGN);
        assert!(space.cold_taken().end <= space.chunk_range().end - OBJECT_ALIGN);
        space.rewind_bands(r.rollback);
        assert!(!space.is_banded());
        assert_eq!(space.used(), 0);
        assert!(space.cold_taken().is_empty());

        // Hot-only small reservations share a banded chunk with subsequent cold-heavy split
        // objects (including non-4K-multiple 56.5 KiB cold tails like x64 Form T `large()`).
        for (hot_sz, cold_sz, label) in [
            (55 << 10, 12 << 10, "hot-heavy"),
            (20 << 10, (56 << 10) + 512, "cold-heavy"),
        ] {
            let mut big =
                CodeSpace::new(range.alloc(512 << 10).expect("512k chunk")).expect("space");
            for _ in 0..3 {
                let hr = big
                    .reserve_hot_parts(512, &unwind)
                    .expect("small hot-only helper");
                assert!(hr.offset + hr.obj_len <= big.hot_capacity());
            }
            let mut count = 0usize;
            while big.fits_split(hot_sz, cold_sz, &unwind, &cold_unwind) {
                let sr = big
                    .reserve_split_parts(hot_sz, cold_sz, &unwind, &cold_unwind)
                    .expect("reserve split");
                assert!(sr.hot_off + sr.hot_obj <= big.hot_capacity());
                assert!(sr.cold_off >= big.hot_capacity());
                assert!(big.cold_taken().end <= big.chunk_range().end - OBJECT_ALIGN);
                count += 1;
            }
            assert!(
                (6..=8).contains(&count),
                "{label}: banded split should pack 6..=8 objects in 512 KiB, got {count} (hot_cap={})",
                big.hot_capacity()
            );
        }

        // Empty or oversized lengths fail cleanly without panicking.
        assert_eq!(
            CodeSpace::min_split_chunk_len(0, 16, &unwind, &cold_unwind),
            None
        );
        assert_eq!(
            CodeSpace::min_split_chunk_len(16, 0, &unwind, &cold_unwind),
            None
        );
        assert_eq!(
            CodeSpace::min_split_chunk_len(MAX_SPLIT_CHUNK, 16, &unwind, &cold_unwind),
            None
        );
        assert_eq!(CodeSpace::min_hot_chunk_len(0, &unwind), None);
        assert_eq!(
            CodeSpace::min_hot_chunk_len(MAX_SPLIT_CHUNK + 1, &unwind),
            None
        );
    }
}

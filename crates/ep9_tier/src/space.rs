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
//!   bytes and unwind registration stay in the space (no free in v1, H38-Q4). The profiler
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
//! - **Drop order.** The space owns every unwind registration, in a field declared before the
//!   code memory, so each registration drops before the memory (`ep9_platform` contract of
//!   `EhFrameRegistration::register` and `FunctionTableRegistration::register`); the memory
//!   (`OwnedCodeMemory`) releases the pages (a decommit, or on `MapJit` a free hint only), then
//!   gives the chunk's pages back to the range. Drop the space only when no thread runs or
//!   walks its code: the isolate's tier state holds it, and drops with the isolate. T1 v1 never
//!   frees code (H38-Q4).
//! - **Unwind info.** On unix one `.eh_frame` section per object (CIE of the host and one FDE
//!   for the text), so the spans of 2 registrations never overlap. On Windows x64 the
//!   UNWIND_INFO bytes lie inside the object, after the text at a 4-byte boundary, and one
//!   function table covers the object: 1 entry, and in form T up to 2 more for each pad P.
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

#[cfg(unix)]
type Registration = ep9_platform::unwind::EhFrameRegistration;
#[cfg(windows)]
type Registration = ep9_platform::unwind::FunctionTableRegistration;
#[cfg(not(any(unix, windows)))]
type Registration = ();

/// The unwind info of one object's text.
#[derive(Clone, Debug)]
pub struct UnwindSpec {
    /// The CFI of the text after the CIE rules of the host.
    #[cfg(unix)]
    cfi: ep9_platform::unwind::cfi::CfiProgram,
    /// The UNWIND_INFO of the prolog.
    #[cfg(windows)]
    info: Vec<u8>,
    /// The pads of the text ([`UnwindSpec::win64_with_pads`]), in text order.
    #[cfg(windows)]
    pads: Vec<Range<u32>>,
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
        UnwindSpec { cfi: program }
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
        UnwindSpec { info, pads }
    }

    /// The function table of a text of `text_len` bytes, and the bytes for the place after it.
    #[cfg(windows)]
    fn table(
        &self,
        text_len: usize,
    ) -> io::Result<(Vec<ep9_platform::unwind::win64::RuntimeFunction>, Vec<u8>)> {
        ep9_platform::unwind::win64::function_table(text_len, &self.info, &self.pads).ok_or_else(
            || {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "the text is too large, or its pads are not in it",
                )
            },
        )
    }

    /// The bytes the object holds after its text: none on unix; on Windows the UNWIND_INFO,
    /// at a 4-byte boundary.
    fn object_len(&self, text_len: usize) -> Option<usize> {
        #[cfg(windows)]
        {
            text_len.checked_next_multiple_of(4)?.checked_add(
                ep9_platform::unwind::win64::data_len(&self.info, &self.pads),
            )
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
    /// registration then stay in the space (no free in v1, H38-Q4).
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

/// The code memory of one chunk, filled with objects one after another (no free in v1,
/// H38-Q4). It owns the chunk. See the module doc.
pub struct CodeSpace {
    /// Declared before `mem`, so every registration drops before the code memory.
    unwind: Vec<Registration>,
    /// The chunk and its code memory: drops the memory, then the chunk.
    mem: OwnedCodeMemory<'static>,
    /// The first free offset.
    next: usize,
}

impl std::fmt::Debug for CodeSpace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CodeSpace")
            .field("base", &self.base())
            .field("capacity", &self.capacity())
            .field("used", &self.next)
            .field("registrations", &self.unwind.len())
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
        Ok(CodeSpace {
            unwind: Vec::new(),
            mem,
            next: 0,
        })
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

    /// The W^X mode of the code memory.
    pub fn mode(&self) -> WxMode {
        self.mem.memory().mode()
    }

    /// The bytes taken so far, padding included.
    pub fn used(&self) -> usize {
        self.next
    }

    /// The number of unwind registrations the space owns (one per object that reached
    /// [`Closed::register_unwind`]).
    pub fn registrations(&self) -> usize {
        self.unwind.len()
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
        let (_, data) = self.unwind.table(self.text_len)?;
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
            offset: self.offset,
            text_len: self.text_len,
            obj_len: self.obj_len,
            unwind: self.unwind,
        })
    }
}

/// An object whose bytes are written and executable; its unwind info is not registered yet.
#[derive(Debug)]
pub struct Closed<'s> {
    space: &'s mut CodeSpace,
    offset: usize,
    text_len: usize,
    obj_len: usize,
    unwind: UnwindSpec,
}

impl<'s> Closed<'s> {
    /// The executable address of text byte 0.
    pub fn addr(&self) -> usize {
        self.space.base() + self.offset
    }

    /// Registers the object's unwind info with the system unwinder. The space keeps the
    /// registration until it drops.
    pub fn register_unwind(self) -> io::Result<Unwound<'s>> {
        let start = self.space.base() + self.offset;
        let reg = register(start, self.text_len, self.obj_len, &self.unwind)?;
        let space = self.space;
        space.unwind.push(reg);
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
    /// Computes `(offset, obj_len)` for reserving an object of `text_len` bytes with `unwind`
    /// in this space, or `None` if `text_len == 0`, the size overflows, or the space lacks room.
    fn object_layout(&self, text_len: usize, unwind: &UnwindSpec) -> Option<(usize, usize)> {
        if text_len == 0 {
            return None;
        }
        let offset = self.next.checked_next_multiple_of(OBJECT_ALIGN)?;
        let obj_len = unwind.object_len(text_len)?;
        let rem = self.capacity().checked_sub(offset)?;
        (obj_len <= rem).then_some((offset, obj_len))
    }

    /// True if [`CodeSpace::reserve`] will accept an object of `text_len` bytes with `unwind`
    /// in this chunk.
    pub(crate) fn fits(&self, text_len: usize, unwind: &UnwindSpec) -> bool {
        self.object_layout(text_len, unwind).is_some()
    }

    /// Minimum page-aligned chunk length needed for a fresh [`CodeSpace`] (`next == 0`) to
    /// accept an object of `text_len` bytes with `unwind`, or `None` if `text_len == 0` or the
    /// size overflows.
    pub(crate) fn min_chunk_len(text_len: usize, unwind: &UnwindSpec) -> Option<usize> {
        if text_len == 0 {
            return None;
        }
        let obj_len = unwind.object_len(text_len)?;
        obj_len.checked_next_multiple_of(ep9_platform::page_size())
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
        let (_, data) = unwind.table(text_len).map_err(|e| (false, e))?;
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

    /// Wraps an already-written and closed `(offset, text_len, obj_len)` span in [`Closed`].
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
            offset,
            text_len,
            obj_len,
            unwind,
        }
    }
}

/// One `.eh_frame` section (the host CIE and one FDE for the text).
#[cfg(all(unix, any(target_arch = "aarch64", target_arch = "x86_64")))]
fn register(
    start: usize,
    text_len: usize,
    _obj_len: usize,
    unwind: &UnwindSpec,
) -> io::Result<Registration> {
    use ep9_platform::unwind::cfi::{Cie, EhFrameBuilder};
    let mut b = EhFrameBuilder::new(&Cie::host());
    b.add_fde(start, text_len, &unwind.cfi);
    // SAFETY: the FDE covers the text that `Reserved::write` wrote and closed at `start`, and
    // the program describes it (the contract of `UnwindSpec::cfi`). The text is never written
    // again and stays mapped while the space lives; the space drops the registration before
    // its code memory, and its user drops the space only when no thread runs or walks the
    // code (the `CodeSpace` doc). The objects of one space are disjoint, so the span of this
    // section overlaps no other live registration.
    unsafe { ep9_platform::unwind::EhFrameRegistration::register(b.finish()) }
}

/// One function table for the object (text and UNWIND_INFO).
#[cfg(all(windows, target_arch = "x86_64"))]
fn register(
    start: usize,
    text_len: usize,
    obj_len: usize,
    unwind: &UnwindSpec,
) -> io::Result<Registration> {
    let (entries, _) = unwind.table(text_len)?;
    // SAFETY: the UNWIND_INFO that `Reserved::write` put after the text describes its prolog and its
    // pads (the contract of `UnwindSpec::win64_with_pads`), and it is of the same table as `entries`.
    // Text and UNWIND_INFO are never written again and
    // stay mapped while the space lives; the space drops the registration before its code
    // memory. The objects of one space are disjoint, so no other table covers this range.
    unsafe {
        ep9_platform::unwind::FunctionTableRegistration::register(
            start..start + obj_len,
            entries.into_boxed_slice(),
        )
    }
}

/// No unwind registration on the other targets (`CodeSpace::new` refuses them first).
#[cfg(not(any(
    all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
    all(windows, target_arch = "x86_64")
)))]
fn register(
    _start: usize,
    _text_len: usize,
    _obj_len: usize,
    _unwind: &UnwindSpec,
) -> io::Result<Registration> {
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
}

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
//!   function table covers the object.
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
    /// The UNWIND_INFO of the text.
    #[cfg(windows)]
    info: Vec<u8>,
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
        UnwindSpec { info }
    }

    /// The bytes the object holds after its text: none on unix; on Windows the UNWIND_INFO,
    /// at a 4-byte boundary.
    pub(crate) fn object_len(&self, text_len: usize) -> Option<usize> {
        #[cfg(windows)]
        {
            text_len.next_multiple_of(4).checked_add(self.info.len())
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

    /// The bytes of an object of `text_len` bytes of text, if the space has room for it.
    fn fits(&self, text_len: usize, unwind: &UnwindSpec) -> Option<usize> {
        let offset = self.next.next_multiple_of(OBJECT_ALIGN);
        let room = self.capacity().checked_sub(offset)?;
        unwind.object_len(text_len).filter(|&len| len <= room)
    }

    /// [`CodeSpace::reserve`] of this object finds room.
    pub(crate) fn has_room(&self, text_len: usize, unwind: &UnwindSpec) -> bool {
        self.fits(text_len, unwind).is_some()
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
        let offset = self.next.next_multiple_of(OBJECT_ALIGN);
        let Some(obj_len) = self.fits(text_len, &unwind) else {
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
        let mut w = self.space.mem.open_write(self.offset, self.obj_len)?;
        let b = w.bytes();
        b[..text.len()].copy_from_slice(text);
        #[cfg(windows)]
        {
            let at = self.text_len.next_multiple_of(4);
            b[at..].copy_from_slice(&self.unwind.info);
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
    _unwind: &UnwindSpec,
) -> io::Result<Registration> {
    use ep9_platform::unwind::win64::RuntimeFunction;
    let big = |_| io::Error::new(io::ErrorKind::InvalidInput, "the object is too large");
    let entry = RuntimeFunction {
        begin: 0,
        end: u32::try_from(text_len).map_err(big)?,
        unwind_info: u32::try_from(text_len.next_multiple_of(4)).map_err(big)?,
    };
    // SAFETY: the UNWIND_INFO that `Reserved::write` put after the text describes its prolog
    // (the contract of `UnwindSpec::win64`). Text and UNWIND_INFO are never written again and
    // stay mapped while the space lives; the space drops the registration before its code
    // memory. The objects of one space are disjoint, so no other table covers this range.
    unsafe {
        ep9_platform::unwind::FunctionTableRegistration::register(
            start..start + obj_len,
            Box::new([entry]),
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

//! Executable memory with W^X in the code range (`jit` feature; H28, 04-execution sections 5
//! and 12). Validated by SP-JIT-mem (`spikes/sp-jit-mem`).
//!
//! ```text
//!   CodeRange::process() ──> the process code range (one per process, H07-Q6)
//!     alloc(len) ──> CodeChunk                               pages owned by one user
//!       commit(mode) ──> CodeMemory                          pages are executable and zero
//!         open_write(off, len) ──> WriteWindow               pages are writable, not executable
//!           bytes() ──> &mut [u8]                            write the code
//!         close()                                            executable again + icache flush
//!       exec_addr(off) ──> call it (the caller transmutes the address to a fn pointer)
//! ```
//!
//! `CodeChunk::commit` is the safe entry. The unsafe `CodeMemory::commit(range, offset, len,
//! mode)` takes any code-range [`Reservation`] (also a plain one).
//!
//! | Mode | Targets | While a window is open | Toggle cost |
//! |---|---|---|---|
//! | [`WxMode::MapJit`] | macOS arm64 (default where the host has per-thread `MAP_JIT` W^X) | this thread sees every `MAP_JIT` page as RW, other threads still RX | per-thread register write, no syscall |
//! | [`WxMode::Protect`] | all (default except a macOS arm64 host with per-thread `MAP_JIT` W^X) | the window's pages are RW for all threads | 2 syscalls (`mprotect` / `VirtualProtect`) |
//! | [`WxMode::DualMap`] | Linux | nothing changes: one memfd, an RX view in the code range, an RW view elsewhere | none |
//!
//! - **MapJit** needs a `MAP_JIT` code range: on a macOS arm64 host with per-thread W^X,
//!   [`crate::CodeRange::process`] maps it with `MAP_JIT` ([`crate::va`]); the other modes need
//!   a plain range (`commit` checks). `CodeChunk::commit` makes [`WxMode::DEFAULT`] fit any host.
//! - **DualMap** saves the two syscalls per window, but a binary translator (Rosetta for
//!   Linux) does not see writes through the RW view and runs stale code. Protect works there.
//! - **Protect on macOS arm64** works for a binary without the hardened runtime (measured on
//!   macOS 27.0.1). The hardened runtime needs `MAP_JIT`. SP-JIT-mem uses it only to compare costs.
//! - **icache.** `close` flushes the written range on every target: `sys_icache_invalidate` on
//!   macOS, `DC CVAU` + `IC IVAU` on Linux arm64 (as compiler-rt `__clear_cache`),
//!   `FlushInstructionCache` on Windows. x86-64 Linux needs no flush for the writing thread.
//! - Other threads that run code which a window changes need a context-synchronizing event
//!   (membarrier or a lock handshake) before they run it. That is ep9_masm's job.

use std::cell::Cell;
use std::fmt;
use std::io;
use std::marker::PhantomData;

use crate::va::{CodeChunk, Reservation, page_size};

#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix as os;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as os;

#[cfg(test)]
mod tests;

/// How a [`CodeMemory`] keeps W^X.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WxMode {
    /// macOS arm64: `MAP_JIT` pages and `pthread_jit_write_protect_np`, per thread.
    MapJit,
    /// `mprotect` (unix) or `VirtualProtect` (Windows): RW while a window is open, else RX.
    Protect,
    /// Linux: a memfd mapped twice, RX in the code range and RW elsewhere. Not coherent under
    /// a binary translator: x86-64 Linux on Rosetta ran stale code after a rewrite through
    /// the RW view (SP-JIT-mem). So it is not the default.
    DualMap,
}

impl WxMode {
    /// The mode ep9 asks for on this target (`Protect` on a host without per-thread W^X).
    #[cfg(all(target_vendor = "apple", target_arch = "aarch64"))]
    pub const DEFAULT: WxMode = WxMode::MapJit;
    /// The mode ep9 uses on this target.
    #[cfg(not(all(target_vendor = "apple", target_arch = "aarch64")))]
    pub const DEFAULT: WxMode = WxMode::Protect;

    /// The modes this host can use. The first one is the mode of the process code range:
    /// [`WxMode::DEFAULT`], except on a macOS arm64 host without per-thread `MAP_JIT` W^X
    /// (`pthread_jit_write_protect_supported_np()` is 0, as in a macOS VM). There `MAP_JIT`
    /// pages would be RWX for every thread, so the code range is a plain range, `MapJit` is
    /// not available, and [`CodeChunk::commit`] turns `MapJit` into `Protect`.
    pub fn available() -> &'static [WxMode] {
        #[cfg(all(target_vendor = "apple", target_arch = "aarch64"))]
        return if crate::sys::map_jit_wx_supported() {
            &[WxMode::MapJit, WxMode::Protect]
        } else {
            &[WxMode::Protect]
        };
        #[cfg(any(target_os = "linux", target_os = "android"))]
        return &[WxMode::Protect, WxMode::DualMap];
        #[cfg(not(any(
            all(target_vendor = "apple", target_arch = "aarch64"),
            target_os = "linux",
            target_os = "android"
        )))]
        return &[WxMode::Protect];
    }

    /// True if the mode needs a `MAP_JIT` code range ([`Reservation::is_map_jit`]).
    pub const fn needs_map_jit(self) -> bool {
        matches!(self, WxMode::MapJit)
    }

    pub const fn name(self) -> &'static str {
        match self {
            WxMode::MapJit => "map-jit",
            WxMode::Protect => "protect",
            WxMode::DualMap => "dual-map",
        }
    }
}

impl fmt::Display for WxMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

fn invalid(msg: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, msg)
}

/// Committed code pages inside a code-range reservation. Drop gives the pages back; the range
/// stays reserved.
pub struct CodeMemory<'r> {
    /// Where the code runs (inside the reservation).
    exec: usize,
    /// Where the code is written: `exec`, except for [`WxMode::DualMap`].
    write: usize,
    len: usize,
    mode: WxMode,
    os: os::State,
    _range: PhantomData<&'r Reservation>,
}

impl fmt::Debug for CodeMemory<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CodeMemory")
            .field("exec", &format_args!("{:#x}", self.exec))
            .field("write", &format_args!("{:#x}", self.write))
            .field("len", &self.len)
            .field("mode", &self.mode)
            .finish()
    }
}

impl<'r> CodeMemory<'r> {
    /// Commits `[range.base() + offset, + len)` for code. `offset` and `len` are non-zero page
    /// multiples. The pages start executable and not writable. New pages read as zero; pages
    /// that a dropped [`WxMode::MapJit`] memory used before hold unspecified bytes.
    ///
    /// # Safety
    /// No other `CodeMemory`, and nothing else, uses these pages while the result lives.
    pub unsafe fn commit(
        range: &'r Reservation,
        offset: usize,
        len: usize,
        mode: WxMode,
    ) -> io::Result<Self> {
        let exec = range.subrange(offset, len)?;
        if !WxMode::available().contains(&mode) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "this W^X mode is not built for this target, or not available on this host",
            ));
        }
        if mode.needs_map_jit() != range.is_map_jit() {
            return Err(invalid(if mode.needs_map_jit() {
                "MapJit needs a MAP_JIT code range (CodeRange::process on macOS arm64)"
            } else {
                "a MAP_JIT code range works only with WxMode::MapJit"
            }));
        }
        // SAFETY: `subrange` checked that the page-aligned range lies inside `range`, which
        // outlives the result; the caller guarantees nothing else uses these pages.
        let (write, os) = unsafe { os::commit(exec, len, mode)? };
        Ok(Self {
            exec,
            write,
            len,
            mode,
            os,
            _range: PhantomData,
        })
    }

    /// First byte of the memory, as code runs it.
    pub fn exec_base(&self) -> usize {
        self.exec
    }

    /// `exec_base() + offset`. Panics if `offset` is outside the memory.
    pub fn exec_addr(&self, offset: usize) -> usize {
        assert!(
            offset < self.len,
            "offset {offset} is outside the code memory"
        );
        self.exec + offset
    }

    /// True if `addr` lies in the executable view.
    pub fn contains(&self, addr: usize) -> bool {
        addr.wrapping_sub(self.exec) < self.len
    }

    pub fn len(&self) -> usize {
        self.len
    }

    /// Always false: `commit` rejects an empty range.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn mode(&self) -> WxMode {
        self.mode
    }

    /// Makes `[offset, offset + len)` writable until the window closes (see the mode table in
    /// the module doc). Do not run code of a `MapJit` memory on this thread while a window is
    /// open: this thread sees all `MAP_JIT` pages as not executable then.
    pub fn open_write(&mut self, offset: usize, len: usize) -> io::Result<WriteWindow<'_, 'r>> {
        if len == 0 || offset > self.len || len > self.len - offset {
            return Err(invalid("window is empty or outside the code memory"));
        }
        let ps = page_size();
        let first = offset / ps * ps;
        let pages = (offset + len).div_ceil(ps) * ps - first;
        // SAFETY: the pages are inside this memory (checked above); `&mut self` keeps every
        // other window of this memory closed.
        unsafe { os::begin_write(self.mode, self.exec + first, pages)? };
        Ok(WriteWindow {
            mem: self,
            offset,
            len,
            first,
            pages,
            dirty: false,
            open: true,
            _thread: PhantomData,
        })
    }
}

impl Drop for CodeMemory<'_> {
    fn drop(&mut self) {
        // SAFETY: this value owns the pages (commit contract); no window is open (`&mut`).
        let r = unsafe { os::release(self.exec, self.write, self.len, self.mode, &mut self.os) };
        debug_assert!(r.is_ok(), "code memory release failed: {r:?}");
    }
}

/// An open write window of a [`CodeMemory`]. `close` makes the pages executable again and
/// flushes the instruction cache for the bytes written. Drop closes too, but ignores errors.
/// Not `Send`: with [`WxMode::MapJit`] the writable state belongs to the opening thread.
pub struct WriteWindow<'m, 'r> {
    mem: &'m mut CodeMemory<'r>,
    offset: usize,
    len: usize,
    /// Page-aligned offset and length of the pages the window opened.
    first: usize,
    pages: usize,
    dirty: bool,
    open: bool,
    _thread: PhantomData<*const ()>,
}

impl WriteWindow<'_, '_> {
    /// The window's bytes, at the write address.
    pub fn bytes(&mut self) -> &mut [u8] {
        self.dirty = true;
        let p = std::ptr::with_exposed_provenance_mut::<u8>(self.mem.write + self.offset);
        // SAFETY: the bytes are committed and writable while the window is open, which
        // `&mut self` guarantees; `&mut CodeMemory` excludes every other Rust reference.
        unsafe { std::slice::from_raw_parts_mut(p, self.len) }
    }

    /// Ends the window: executable again, then an icache flush if [`WriteWindow::bytes`] was
    /// called.
    pub fn close(mut self) -> io::Result<()> {
        self.finish()
    }

    fn finish(&mut self) -> io::Result<()> {
        if !self.open {
            return Ok(());
        }
        self.open = false;
        let m = &*self.mem;
        // SAFETY: the same pages that `open_write` opened.
        unsafe { os::end_write(m.mode, m.exec + self.first, self.pages)? };
        if self.dirty {
            flush_icache(m.exec + self.offset, self.len);
        }
        Ok(())
    }
}

impl Drop for WriteWindow<'_, '_> {
    fn drop(&mut self) {
        // On error the pages stay writable and not executable: running them faults, so W^X
        // still holds.
        let _ = self.finish();
    }
}

impl CodeChunk<'_> {
    /// Commits the whole chunk as code memory ([`CodeMemory::commit`] at the chunk's offset).
    /// The result borrows the chunk, so the chunk outlives it, and only one code memory uses
    /// the chunk at a time. Errors as `CodeMemory::commit` (on macOS arm64 a `MAP_JIT` code
    /// range takes [`WxMode::MapJit`] only).
    ///
    /// On macOS arm64, `MapJit` on a plain code range (a host without per-thread `MAP_JIT`
    /// W^X, see [`WxMode::available`]) commits as [`WxMode::Protect`], so that
    /// [`WxMode::DEFAULT`] works on every host; [`CodeMemory::mode`] tells the mode. Protect
    /// needs a binary without the hardened runtime, and its window makes the window's pages,
    /// with any other code on them, RW and not executable for all threads.
    pub fn commit(&mut self, mode: WxMode) -> io::Result<CodeMemory<'_>> {
        let range = self.code_range().reservation();
        let mode = if cfg!(all(target_vendor = "apple", target_arch = "aarch64"))
            && mode == WxMode::MapJit
            && !range.is_map_jit()
        {
            WxMode::Protect
        } else {
            mode
        };
        // SAFETY: the chunk's pages belong to this chunk alone (`CodeRange::alloc` hands out
        // disjoint runs, and nothing outside this crate can reach the reservation). `&mut
        // self` is held for the result's lifetime, so no second code memory uses them, and the
        // range outlives the chunk.
        unsafe { CodeMemory::commit(range, self.offset(), self.len(), mode) }
    }
}

/// Size of a Linux 2 MiB transparent huge page (`collapse_huge_pages`).
pub const HUGE_PAGE_SIZE: usize = 2 << 20;

/// True on Linux unless the running kernel has rejected `MADV_COLLAPSE` with `EINVAL`; false on
/// non-Linux targets.
pub fn huge_collapse_supported() -> bool {
    #[cfg(target_os = "linux")]
    {
        os::huge_collapse_supported()
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// Advises the OS to synchronously collapse 2 MiB-aligned huge pages inside contiguous
/// committed [`WxMode::Protect`] regions owned by `memories` (Linux 6.1+ `MADV_COLLAPSE`).
///
/// Only collapses a 2 MiB window `[a, a + 2 MiB)` listed in `dirty_bases` when every byte of
/// that window is covered by the provided `memories` (shared references guarantee no write
/// window is open, so every page is `RX` and W^X permissions never change, H28). No-op on
/// non-Linux targets or kernels that reject `MADV_COLLAPSE`. Returns the number of 2 MiB huge
/// pages collapsed.
pub fn collapse_huge_pages(memories: &[&OwnedCodeMemory<'_>], dirty_bases: &[usize]) -> usize {
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (memories, dirty_bases);
        0
    }
    #[cfg(target_os = "linux")]
    {
        if dirty_bases.is_empty() || memories.is_empty() {
            return 0;
        }
        let mut ranges: Vec<(usize, usize)> = memories
            .iter()
            .filter(|m| m.memory().mode() == WxMode::Protect)
            .map(|m| {
                let start = m.memory().exec_base();
                (start, start + m.memory().len())
            })
            .collect();
        if ranges.is_empty() {
            return 0;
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
        let mut collapsed = 0;
        for &a in dirty_bases {
            if !a.is_multiple_of(HUGE_PAGE_SIZE) {
                continue;
            }
            let Some(end) = a.checked_add(HUGE_PAGE_SIZE) else {
                continue;
            };
            let covered = merged.iter().any(|&(s, e)| s <= a && end <= e);
            if covered {
                // SAFETY: `a` is 2 MiB-aligned and `[a, a + 2 MiB)` is completely covered by live
                // committed `WxMode::Protect` `OwnedCodeMemory` regions held by shared reference
                // (so no write window is open). `MADV_COLLAPSE` changes neither bytes nor W^X
                // page permissions.
                if unsafe { os::collapse_huge_2m(a) } {
                    collapsed += 1;
                }
            }
        }
        collapsed
    }
}

/// Makes the instruction fetch of this thread see bytes written to `[addr, addr + len)`.
/// `addr` is the executable address.
pub fn flush_icache(addr: usize, len: usize) {
    if len != 0 {
        os::flush_icache(addr, len);
    }
}

thread_local! {
    /// Open `MapJit` windows on this thread. The first opens write access, the last closes it.
    static MAP_JIT_WINDOWS: Cell<u32> = const { Cell::new(0) };
}

/// Counts nested `MapJit` windows; `toggle(true)` runs when the first opens, `toggle(false)`
/// when the last closes.
#[cfg_attr(
    not(all(target_vendor = "apple", target_arch = "aarch64")),
    allow(dead_code)
)]
fn map_jit_nest(open: bool, toggle: impl FnOnce(bool)) {
    MAP_JIT_WINDOWS.with(|n| {
        let v = n.get();
        if open {
            if v == 0 {
                toggle(true);
            }
            n.set(v + 1);
        } else {
            debug_assert!(v > 0, "MapJit window closed twice");
            if v == 1 {
                toggle(false);
            }
            n.set(v.saturating_sub(1));
        }
    });
}

/// A [`CodeChunk`] committed as code memory, in one value that owns both (the T1 S4 design,
/// section 12: the T1 code space owns its chunk, so the per-isolate tier state holds no
/// borrow). [`CodeChunk::commit`] gives a [`CodeMemory`] that borrows the chunk; this form
/// takes the chunk by value. Drop releases the pages first (the memory field is declared
/// first: a decommit, or on [`WxMode::MapJit`] a free hint only, so the old bytes can stay),
/// then the chunk gives them back to its range.
///
/// It gives out no `&mut` of the memory or of the chunk: a swap of 2 memories would part a
/// memory from the chunk that owns its pages.
pub struct OwnedCodeMemory<'r> {
    /// Declared before `chunk`, so it drops (releases the pages) before the chunk gives them
    /// back.
    mem: CodeMemory<'r>,
    chunk: CodeChunk<'r>,
}

impl fmt::Debug for OwnedCodeMemory<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OwnedCodeMemory")
            .field("mem", &self.mem)
            .field("chunk_offset", &self.chunk.offset())
            .finish()
    }
}

impl<'r> OwnedCodeMemory<'r> {
    /// Commits the whole chunk as code memory, with the mode rule and the errors of
    /// [`CodeChunk::commit`] (on macOS arm64, `MapJit` on a plain code range commits as
    /// `Protect`). On an error the chunk drops, so its pages go back to the range.
    pub fn commit(chunk: CodeChunk<'r>, mode: WxMode) -> io::Result<OwnedCodeMemory<'r>> {
        let range: &'r Reservation = chunk.code_range().reservation();
        let mode = if cfg!(all(target_vendor = "apple", target_arch = "aarch64"))
            && mode == WxMode::MapJit
            && !range.is_map_jit()
        {
            WxMode::Protect
        } else {
            mode
        };
        // SAFETY: the chunk's pages belong to this chunk alone (`CodeRange::alloc` hands out
        // disjoint runs, and nothing outside this crate can reach the reservation). The result
        // holds the chunk by value while the memory lives and gives out no `&mut` of either,
        // so no second code memory uses the pages; the memory drops before the chunk (field
        // order), and the range outlives both (`'r`).
        let mem = unsafe { CodeMemory::commit(range, chunk.offset(), chunk.len(), mode) }?;
        Ok(OwnedCodeMemory { mem, chunk })
    }

    /// The code memory.
    pub fn memory(&self) -> &CodeMemory<'r> {
        &self.mem
    }

    /// The chunk whose pages the memory uses.
    pub fn chunk(&self) -> &CodeChunk<'r> {
        &self.chunk
    }

    /// [`CodeMemory::open_write`] of the memory.
    pub fn open_write(&mut self, offset: usize, len: usize) -> io::Result<WriteWindow<'_, 'r>> {
        self.mem.open_write(offset, len)
    }
}

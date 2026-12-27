//! unix backend: macOS and Linux are tier 1. Other unix systems get the VA calls only.

use std::ffi::c_void;
use std::io;
use std::sync::OnceLock;

// Linux counts writable private mappings against the commit limit unless MAP_NORESERVE is set.
// macOS ignores the flag, so it is left out there.
#[cfg(any(target_os = "linux", target_os = "android"))]
const NORESERVE: libc::c_int = libc::MAP_NORESERVE;
#[cfg(not(any(target_os = "linux", target_os = "android")))]
const NORESERVE: libc::c_int = 0;

const ANON_PRIVATE: libc::c_int = libc::MAP_PRIVATE | libc::MAP_ANON | NORESERVE;

pub(crate) fn page_size() -> usize {
    static PAGE: OnceLock<usize> = OnceLock::new();
    *PAGE.get_or_init(|| {
        // SAFETY: sysconf has no preconditions.
        let v = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        assert!(v > 0, "sysconf(_SC_PAGESIZE) failed");
        v as usize
    })
}

/// unix maps at page granularity.
pub(crate) fn granularity() -> usize {
    page_size()
}

/// Maps `size` bytes of inaccessible address space. `hint` = 0 lets the kernel choose.
/// The kernel may place the mapping somewhere else than `hint`.
pub(crate) fn reserve(hint: usize, size: usize) -> io::Result<usize> {
    map_none(hint, size, ANON_PRIVATE)
}

/// [`reserve`] anywhere, with no `MAP_NORESERVE`: `mprotect` then counts the pages that it makes writable
/// ([`crate::Reservation::reserve_counted`]).
pub(crate) fn reserve_counted(size: usize) -> io::Result<usize> {
    map_none(0, size, ANON_PRIVATE & !NORESERVE)
}

fn map_none(hint: usize, size: usize, flags: libc::c_int) -> io::Result<usize> {
    // SAFETY: no caller passes MAP_FIXED, so mmap only uses free address space and no existing
    // mapping changes. The result is checked for MAP_FAILED.
    let p = unsafe { libc::mmap(hint as *mut c_void, size, libc::PROT_NONE, flags, -1, 0) };
    if p == libc::MAP_FAILED {
        Err(io::Error::last_os_error())
    } else {
        Ok(p as usize)
    }
}

/// Reserves exactly `[addr, addr + size)`. Returns `Ok(false)` if that range is not free.
///
/// `addr` and `size` are non-zero page multiples and do not wrap (`va::check_at`).
pub(crate) fn reserve_at(addr: usize, size: usize) -> io::Result<bool> {
    let got = match reserve(addr, size) {
        Ok(got) => got,
        // valgrind (3.19, 3.22) fails a hinted mmap with EINVAL when the range overlaps a
        // mapping it knows and it has no other free range of `size` bytes below its 128 GiB
        // client limit (ML_(generic_PRE_sys_mmap)); a 64 GiB cage never fits there. Other
        // addresses still work. The kernel never fails a valid hinted mmap because of the hint
        // (it picks another address, handled below), and the arguments are valid here, so
        // EINVAL means "not at this address", like ERROR_INVALID_ADDRESS on Windows.
        Err(e) if e.raw_os_error() == Some(libc::EINVAL) => return Ok(false),
        Err(e) => return Err(e),
    };
    if got == addr {
        return Ok(true);
    }
    // The range at `addr` was not free (or is above the user VA limit), so the kernel picked
    // another address. Give that mapping back.
    // SAFETY: `got` is the mapping that `reserve` created just now; nothing else knows it.
    unsafe { release(got, size)? };
    Ok(false)
}

/// macOS arm64 code range: maps exactly `[addr, addr + size)` with `MAP_JIT` and RWX.
/// Returns `Ok(false)` if that range is not free.
///
/// - XNU rejects `MAP_JIT | MAP_FIXED` (EINVAL), so the address is a hint, as in `reserve_at`.
/// - After a `MAP_JIT` page is RWX, XNU rejects every later `mprotect` of it (EACCES). So the
///   whole range is RWX from the start; `pthread_jit_write_protect_np` gives W^X per thread.
/// - Measured on macOS 27.0.1 (SP-JIT-mem, 2026-10-21).
#[cfg(all(
    any(feature = "jit", test),
    target_vendor = "apple",
    target_arch = "aarch64"
))]
pub(crate) fn reserve_map_jit_at(addr: usize, size: usize) -> io::Result<bool> {
    // SAFETY: without MAP_FIXED, mmap only uses free address space, so no existing mapping
    // changes. The result is checked for MAP_FAILED.
    let p = unsafe {
        libc::mmap(
            addr as *mut c_void,
            size,
            libc::PROT_READ | libc::PROT_WRITE | libc::PROT_EXEC,
            libc::MAP_PRIVATE | libc::MAP_ANON | libc::MAP_JIT,
            -1,
            0,
        )
    };
    if p == libc::MAP_FAILED {
        return Err(io::Error::last_os_error());
    }
    if p as usize == addr {
        return Ok(true);
    }
    // SAFETY: `p` is the mapping created just now; nothing else knows it.
    unsafe { release(p as usize, size)? };
    Ok(false)
}

/// # Safety
/// `[addr, addr + size)` is address space this process reserved, and no live reference
/// points into it.
pub(crate) unsafe fn release(addr: usize, size: usize) -> io::Result<()> {
    // SAFETY: the caller guarantees the range is ours and unused.
    let rc = unsafe { libc::munmap(addr as *mut c_void, size) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Makes the pages readable and writable. Contents stay; untouched pages read as zero.
///
/// # Safety
/// `[addr, addr + size)` is page-aligned and inside a reservation of this process.
pub(crate) unsafe fn commit(addr: usize, size: usize) -> io::Result<()> {
    // SAFETY: the caller guarantees the range is page-aligned and inside our reservation.
    let rc = unsafe {
        libc::mprotect(
            addr as *mut c_void,
            size,
            libc::PROT_READ | libc::PROT_WRITE,
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Asks for huge pages in the range ([`crate::Reservation::advise_huge`], [`crate::advise_huge_room`]).
///
/// # Safety
/// `[addr, addr + size)` is page-aligned and inside a reservation or an allocation of this process.
pub(crate) unsafe fn advise_huge(addr: usize, size: usize) {
    #[cfg(target_os = "linux")]
    // SAFETY: the caller guarantees the range. This advice changes no content and no protection.
    unsafe {
        // An error (a kernel without huge pages) leaves the small pages.
        libc::madvise(addr as *mut c_void, size, libc::MADV_HUGEPAGE);
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (addr, size);
}

/// Takes the pages of the range now ([`crate::Reservation::populate`]).
///
/// # Safety
/// `[addr, addr + size)` is page-aligned and inside a reservation of this process.
pub(crate) unsafe fn populate(addr: usize, size: usize) {
    #[cfg(target_os = "linux")]
    // SAFETY: the caller guarantees the range. This advice changes no content and no protection.
    unsafe {
        // An error (an older kernel, no memory) leaves the pages to their first use.
        libc::madvise(addr as *mut c_void, size, libc::MADV_POPULATE_WRITE);
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (addr, size);
}

/// Splits the huge page around `page` ([`crate::Reservation::split_huge`]).
///
/// # Safety
/// `page` is the start of a page inside a reservation of this process. Nothing reads its contents any
/// more.
pub(crate) unsafe fn split_huge(page: usize) {
    #[cfg(target_os = "linux")]
    // SAFETY: the caller guarantees the page. The other pages of the huge page keep their contents.
    unsafe {
        // Linux splits a huge page when only a part of it gets this advice (since 4.5). An unmap of a
        // part leaves the split to the time when memory runs short. If this fails (an old kernel, or
        // one that uses the page at this moment), the huge page stays, as without the call.
        libc::madvise(page as *mut c_void, crate::page_size(), libc::MADV_FREE);
    }
    #[cfg(not(target_os = "linux"))]
    let _ = page;
}

/// Drops the pages and makes the range inaccessible. The range stays reserved.
/// A later commit gives zero-filled pages.
///
/// # Safety
/// `[addr, addr + size)` is page-aligned, inside a reservation of this process, and no live
/// reference points into it.
pub(crate) unsafe fn decommit(addr: usize, size: usize) -> io::Result<()> {
    // SAFETY: the caller's.
    unsafe { map_none_at(addr, size, ANON_PRIVATE) }
}

/// [`decommit`] in a range of [`reserve_counted`]: a later commit counts again.
///
/// # Safety
/// As [`decommit`].
pub(crate) unsafe fn decommit_counted(addr: usize, size: usize) -> io::Result<()> {
    // SAFETY: the caller's.
    unsafe { map_none_at(addr, size, ANON_PRIVATE & !NORESERVE) }
}

/// # Safety
/// As [`decommit`].
unsafe fn map_none_at(addr: usize, size: usize, flags: libc::c_int) -> io::Result<()> {
    // A fresh MAP_FIXED mapping replaces the old pages in one call, on Linux and on macOS.
    // SAFETY: MAP_FIXED replaces only pages inside our own reservation (caller contract).
    let p = unsafe {
        libc::mmap(
            addr as *mut c_void,
            size,
            libc::PROT_NONE,
            flags | libc::MAP_FIXED,
            -1,
            0,
        )
    };
    if p == libc::MAP_FAILED {
        Err(io::Error::last_os_error())
    } else if p as usize != addr {
        Err(io::Error::other("mmap(MAP_FIXED) returned another address"))
    } else {
        Ok(())
    }
}

/// Drops the pages of a range that stays accessible ([`crate::Reservation::discard`]).
///
/// # Safety
/// `[addr, addr + size)` is page-aligned and inside a reservation of this process. Nothing reads the
/// old contents any more.
pub(crate) unsafe fn discard(addr: usize, size: usize) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        // SAFETY: the caller guarantees the range. For private anonymous memory of Linux this advice
        // is a promise: the pages go now, and the next read gives 0.
        let rc = unsafe { libc::madvise(addr as *mut c_void, size, libc::MADV_DONTNEED) };
        if rc == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        // The advice of the other systems may keep the old bytes.
        let _ = (addr, size);
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// Gives the pages back and leaves the range accessible, with bytes that nobody may rely on
/// ([`crate::Reservation::discard_lazy`]).
///
/// # Safety
/// As [`discard`].
pub(crate) unsafe fn discard_lazy(addr: usize, size: usize) -> io::Result<()> {
    #[cfg(target_vendor = "apple")]
    {
        // SAFETY: the caller guarantees the range and that nothing reads its old contents.
        unsafe { advise_free(addr, size, libc::MADV_FREE_REUSABLE) }
    }
    #[cfg(not(target_vendor = "apple"))]
    {
        let _ = (addr, size);
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// The range is in use again ([`crate::Reservation::reuse`]).
///
/// # Safety
/// `[addr, addr + size)` is page-aligned and inside a reservation of this process.
pub(crate) unsafe fn reuse(addr: usize, size: usize) {
    #[cfg(target_vendor = "apple")]
    // SAFETY: the caller guarantees the range. The advice changes no content and no protection. If it
    // fails, only the footprint that the system reports is too small.
    let _ = unsafe { advise_free(addr, size, libc::MADV_FREE_REUSE) };
    #[cfg(not(target_vendor = "apple"))]
    let _ = (addr, size);
}

/// `madvise`, again as long as the kernel is busy with the pages (`EAGAIN`).
///
/// # Safety
/// The range is the caller's, and the advice is right for it.
#[cfg(target_vendor = "apple")]
unsafe fn advise_free(addr: usize, size: usize, advice: libc::c_int) -> io::Result<()> {
    loop {
        // SAFETY: the caller's guarantee.
        if unsafe { libc::madvise(addr as *mut c_void, size, advice) } == 0 {
            return Ok(());
        }
        let e = io::Error::last_os_error();
        if e.raw_os_error() != Some(libc::EAGAIN) {
            return Err(e);
        }
    }
}

/// `(low, high)` of the calling thread's stack. `high` is the first byte above the stack.
#[cfg(target_vendor = "apple")]
pub(crate) fn stack_bounds() -> io::Result<(usize, usize)> {
    // SAFETY: pthread_self is the calling thread, which is alive. The two _np calls only read
    // its attributes.
    let (high, size) = unsafe {
        let t = libc::pthread_self();
        (
            libc::pthread_get_stackaddr_np(t) as usize,
            libc::pthread_get_stacksize_np(t),
        )
    };
    Ok((high - size, high))
}

/// `(low, high)` of the calling thread's stack. `high` is the first byte above the stack.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(crate) fn stack_bounds() -> io::Result<(usize, usize)> {
    use std::mem::MaybeUninit;
    let mut attr = MaybeUninit::<libc::pthread_attr_t>::uninit();
    // SAFETY: pthread_getattr_np initializes `attr` when it returns 0.
    let rc = unsafe { libc::pthread_getattr_np(libc::pthread_self(), attr.as_mut_ptr()) };
    if rc != 0 {
        return Err(io::Error::from_raw_os_error(rc));
    }
    let mut addr: *mut c_void = std::ptr::null_mut();
    let mut size: libc::size_t = 0;
    // SAFETY: `attr` was initialized above; the out pointers are valid locals.
    let rc = unsafe { libc::pthread_attr_getstack(attr.as_ptr(), &mut addr, &mut size) };
    // SAFETY: `attr` is initialized and is destroyed exactly once.
    unsafe { libc::pthread_attr_destroy(attr.as_mut_ptr()) };
    if rc != 0 {
        return Err(io::Error::from_raw_os_error(rc));
    }
    Ok((addr as usize, addr as usize + size))
}

#[cfg(not(any(target_vendor = "apple", target_os = "linux", target_os = "android")))]
pub(crate) fn stack_bounds() -> io::Result<(usize, usize)> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "stack bounds are implemented for macOS, Linux and Windows only",
    ))
}

/// Makes committed pages read and execute only (the last step of `unit_text`'s protect form).
///
/// # Safety
/// `[addr, addr + size)` is page-aligned, committed, inside a reservation of this process, and
/// no live reference writes into it.
pub(crate) unsafe fn protect_rx(addr: usize, size: usize) -> io::Result<()> {
    // SAFETY: the caller guarantees the range is ours, committed and page-aligned.
    let rc =
        unsafe { libc::mprotect(addr as *mut c_void, size, libc::PROT_READ | libc::PROT_EXEC) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(target_vendor = "apple")]
unsafe extern "C" {
    /// libkern (libSystem): makes instruction fetch see new bytes in `[start, start + len)`.
    fn sys_icache_invalidate(start: *mut c_void, len: usize);
}

/// Makes the instruction fetch of this thread see the bytes written to `[addr, addr + len)`
/// (`unit_text` without `jit`; the `jit` module has its own copy, `jit::flush_icache`).
#[cfg(target_vendor = "apple")]
pub(crate) fn flush_icache(addr: usize, len: usize) {
    // SAFETY: sys_icache_invalidate only runs cache maintenance on the range; it does not
    // write memory. A range that is not mapped is the caller's bug and faults.
    unsafe { sys_icache_invalidate(addr as *mut c_void, len) };
}

/// Makes the instruction fetch of this thread see the bytes written to `[addr, addr + len)`:
/// the compiler-rt `__clear_cache` sequence for AArch64 (it honors CTR_EL0.IDC and DIC), as
/// `jit::flush_icache`.
#[cfg(all(not(target_vendor = "apple"), target_arch = "aarch64"))]
pub(crate) fn flush_icache(addr: usize, len: usize) {
    use core::arch::asm;
    let ctr: u64;
    // SAFETY: reading CTR_EL0 is allowed at EL0 on Linux (the kernel traps and emulates it when
    // SCTLR_EL1.UCT is clear).
    unsafe { asm!("mrs {}, ctr_el0", out(reg) ctr, options(nomem, nostack, preserves_flags)) };
    let end = addr + len;
    if (ctr >> 28) & 1 == 0 {
        // IDC = 0: clean the data cache to the point of unification.
        let line = 4usize << ((ctr >> 16) & 0xf);
        let mut a = addr & !(line - 1);
        while a < end {
            // SAFETY: DC CVAU only cleans a cache line; the address is mapped (caller).
            unsafe { asm!("dc cvau, {}", in(reg) a, options(nostack, preserves_flags)) };
            a += line;
        }
    }
    // SAFETY: a barrier has no memory-safety effect.
    unsafe { asm!("dsb ish", options(nostack, preserves_flags)) };
    if (ctr >> 29) & 1 == 0 {
        // DIC = 0: invalidate the instruction cache to the point of unification.
        let line = 4usize << (ctr & 0xf);
        let mut a = addr & !(line - 1);
        while a < end {
            // SAFETY: IC IVAU only invalidates a cache line; the address is mapped (caller).
            unsafe { asm!("ic ivau, {}", in(reg) a, options(nostack, preserves_flags)) };
            a += line;
        }
        // SAFETY: a barrier has no memory-safety effect.
        unsafe { asm!("dsb ish", options(nostack, preserves_flags)) };
    }
    // SAFETY: an instruction barrier has no memory-safety effect.
    unsafe { asm!("isb", options(nostack, preserves_flags)) };
}

/// x86-64 keeps instruction fetch coherent with stores of the same thread.
#[cfg(all(not(target_vendor = "apple"), target_arch = "x86_64"))]
pub(crate) fn flush_icache(_addr: usize, _len: usize) {
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

/// `PROT_BTI` (Linux uapi `asm/mman.h` on arm64; the same value on Android). A local value:
/// the `libc` crate has it only for some C libraries.
#[cfg(all(
    any(target_os = "linux", target_os = "android"),
    target_arch = "aarch64"
))]
const PROT_BTI: libc::c_int = 0x10;

/// Makes committed pages read and execute, as BTI guarded pages where the OS and the CPU have
/// them (MC-w23-15: unit text with landing pads). Linux and Android on AArch64:
/// `mprotect(PROT_READ | PROT_EXEC | PROT_BTI)`; the kernel refuses `PROT_BTI` with `EINVAL`
/// on a CPU without BTI (or a kernel built without it), and then the pages are made plain RX.
/// Other targets: plain RX ([`protect_rx`]). Gives true when the pages are guarded.
///
/// # Safety
/// As [`protect_rx`].
pub(crate) unsafe fn protect_rx_bti(addr: usize, size: usize) -> io::Result<bool> {
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        target_arch = "aarch64"
    ))]
    {
        let prot = libc::PROT_READ | libc::PROT_EXEC | PROT_BTI;
        // SAFETY: the caller guarantees the range is ours, committed and page-aligned.
        if unsafe { libc::mprotect(addr as *mut c_void, size, prot) } == 0 {
            return Ok(true);
        }
        let e = io::Error::last_os_error();
        if e.raw_os_error() != Some(libc::EINVAL) {
            return Err(e);
        }
    }
    // SAFETY: as above.
    unsafe { protect_rx(addr, size) }.map(|()| false)
}

/// Unit tests only: when this variable is set, [`map_jit_wx_supported`] gives false, so a test
/// process acts as a macOS arm64 host without per-thread `MAP_JIT` W^X (the jit child tests).
#[cfg(all(test, target_vendor = "apple", target_arch = "aarch64"))]
pub(crate) const SIM_NO_MAP_JIT_WX: &str = "EP9_PLATFORM_SIM_NO_MAP_JIT_WX";

/// macOS arm64: true if the host gives per-thread W^X on `MAP_JIT` pages, so that
/// `pthread_jit_write_protect_np` switches the calling thread between RW and RX. Where it is
/// false, `MAP_JIT` pages are RWX for every thread and the toggle does nothing
/// (`pthread_jit_write_protect_np(3)`). Seen on the GitHub macos-15 arm64 runner, a macOS VM
/// (CI run 46679086616): a thread ran a published page and then wrote it, with no fault.
/// `va::Reservation::reserve_code_range_at` then maps a plain code range, and
/// `jit::CodeChunk::commit` keeps W^X there with `jit::WxMode::Protect`.
#[cfg(all(
    any(feature = "jit", test),
    target_vendor = "apple",
    target_arch = "aarch64"
))]
pub(crate) fn map_jit_wx_supported() -> bool {
    #[cfg(test)]
    if std::env::var_os(SIM_NO_MAP_JIT_WX).is_some() {
        return false;
    }
    // SAFETY: the call takes no arguments and only reads a capability of the host.
    unsafe { libc::pthread_jit_write_protect_supported_np() != 0 }
}

/// (see [`crate::raise_open_file_limit`]) The steps of node's start: the hard limit at once, or the
/// largest number that the system takes. macOS says "no limit" for the hard one and refuses a number
/// above `kern.maxfilesperproc`; about 20 calls find that number.
#[cfg(not(miri))]
pub(crate) fn raise_open_files() {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: getrlimit writes one `rlimit` behind a valid pointer.
    let read = unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &raw mut limit) };
    let (soft, hard) = (limit.rlim_cur, limit.rlim_max);
    if read != 0 || soft == hard {
        return;
    }
    let mut set = |soft| {
        limit.rlim_cur = soft;
        // SAFETY: setrlimit only reads the `rlimit` behind a valid pointer. A higher limit takes no
        // file away from this process.
        unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &raw const limit) == 0 }
    };
    if hard != libc::RLIM_INFINITY && set(hard) {
        return;
    }
    // `low` is taken, `high` is not (or is more than this process asks for).
    let (mut low, mut high) = (soft, hard.min(1 << 20));
    while low + 1 < high {
        let middle = low + (high - low) / 2;
        if set(middle) {
            low = middle;
        } else {
            high = middle;
        }
    }
}

/// Asks for no huge page in the range ([`crate::Reservation::advise_small`]).
///
/// # Safety
/// `[addr, addr + size)` is page-aligned and inside a reservation of this process.
pub(crate) unsafe fn advise_small(addr: usize, size: usize) {
    #[cfg(target_os = "linux")]
    // SAFETY: the caller guarantees the range. This advice changes no content and no protection.
    unsafe {
        // An error (a kernel without huge pages) changes nothing: the pages are small there.
        libc::madvise(addr as *mut c_void, size, libc::MADV_NOHUGEPAGE);
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (addr, size);
}

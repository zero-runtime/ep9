//! Windows backend (x86_64-pc-windows-msvc is tier 1).

use std::ffi::c_void;
use std::io;
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::{ERROR_INVALID_ADDRESS, GetLastError};
use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_DECOMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READ, PAGE_NOACCESS,
    PAGE_PROTECTION_FLAGS, PAGE_READWRITE, VirtualAlloc, VirtualFree, VirtualProtect,
};
use windows_sys::Win32::System::SystemInformation::{GetSystemInfo, SYSTEM_INFO};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetCurrentThreadStackLimits};

/// `(page size, allocation granularity, highest user address)`.
fn system_info() -> (usize, usize, usize) {
    static INFO: OnceLock<(usize, usize, usize)> = OnceLock::new();
    *INFO.get_or_init(|| {
        let mut si = SYSTEM_INFO::default();
        // SAFETY: GetSystemInfo writes the struct behind a valid pointer and cannot fail.
        unsafe { GetSystemInfo(&mut si) };
        (
            si.dwPageSize as usize,
            si.dwAllocationGranularity as usize,
            si.lpMaximumApplicationAddress as usize,
        )
    })
}

pub(crate) fn page_size() -> usize {
    system_info().0
}

/// Reservation base addresses are multiples of this (64 KiB on all current Windows).
pub(crate) fn granularity() -> usize {
    system_info().1
}

/// Highest byte a reservation can cover (`lpMaximumApplicationAddress`): 0x7FFF_FFFE_FFFF on
/// x64 Windows 8.1 and later, 64 KiB + 1 byte below 2^47.
fn max_address() -> usize {
    system_info().2
}

/// Reserves `size` bytes. `hint` = 0 lets the system choose. With a hint, the call fails
/// unless the whole range at `hint` is free.
pub(crate) fn reserve(hint: usize, size: usize) -> io::Result<usize> {
    // SAFETY: MEM_RESERVE only takes free address space; it never changes existing pages.
    let p = unsafe { VirtualAlloc(hint as *const c_void, size, MEM_RESERVE, PAGE_NOACCESS) };
    if p.is_null() {
        Err(io::Error::last_os_error())
    } else {
        Ok(p as usize)
    }
}

/// [`reserve`] anywhere: Windows counts each commit ([`crate::Reservation::reserve_counted`]).
pub(crate) fn reserve_counted(size: usize) -> io::Result<usize> {
    reserve(0, size)
}

/// Reserves exactly `[addr, addr + size)`. Returns `Ok(false)` if that range is not free or
/// ends above `max_address`.
///
/// `addr` and `size` are non-zero granularity multiples and do not wrap (`va::check_at`).
pub(crate) fn reserve_at(addr: usize, size: usize) -> io::Result<bool> {
    // VirtualAlloc fails a range that ends above the user address space with
    // ERROR_INVALID_PARAMETER, the same code as for a bad argument. A 64 GiB cage in the top
    // 4 GiB-aligned slot below 2^47 is such a range (CI run 39632519735). It is not free here.
    if addr + (size - 1) > max_address() {
        return Ok(false);
    }
    // SAFETY: as in `reserve`.
    let p = unsafe { VirtualAlloc(addr as *const c_void, size, MEM_RESERVE, PAGE_NOACCESS) };
    if p.is_null() {
        // SAFETY: GetLastError has no preconditions.
        let e = unsafe { GetLastError() };
        return if e == ERROR_INVALID_ADDRESS {
            Ok(false)
        } else {
            Err(io::Error::from_raw_os_error(e as i32))
        };
    }
    if p as usize == addr {
        return Ok(true);
    }
    // Not expected for an aligned `addr`, but never keep a range we did not ask for.
    // SAFETY: `p` is the reservation made just now.
    unsafe { release(p as usize, size)? };
    Ok(false)
}

/// `MEM_64K_PAGES` of memoryapi.h (windows-sys 0.61 has no name for it). A hint: Windows takes single
/// pages where it finds no free 64 KiB. Its documentation lists the flag for `VirtualAlloc2` only.
/// `VirtualAlloc` takes it too (Windows Server 2025), and [`reserve_heap_at`] does not rely on that.
const MEM_64K_PAGES: u32 = 0x2040_0000;

/// [`reserve_at`] for the heap cage, with [`MEM_64K_PAGES`]: the first touch of a 64 KiB unit gives
/// all of its 16 pages in one fault, so fresh heap pages cost less time (256 KiB: 19 to 22 µs, and
/// 26 to 28 µs in a plain range; the fault counter of the process counts pages in both). No privilege
/// is needed (large pages of 2 MiB need one). Commit, protection and decommit stay as in a plain
/// range.
///
/// | This Windows | The range |
/// |---|---|
/// | refuses the flag, or the range is not free | [`reserve_at`]: plain, or `Ok(false)` |
/// | takes the flag, but no commit or decommit of single 4 KiB pages ([`takes_small_pages`]) | the same |
/// | takes both (or does not look at the flag) | 64 KiB units (or plain) |
pub(crate) fn reserve_heap_at(addr: usize, size: usize) -> io::Result<bool> {
    reserve_units_at(addr, size, MEM_64K_PAGES, takes_small_pages)
}

/// [`reserve_heap_at`]. The flag and the check are arguments, so the tests can take each row of its
/// table on any Windows.
fn reserve_units_at(
    addr: usize,
    size: usize,
    flag: u32,
    small_pages: unsafe fn(usize) -> bool,
) -> io::Result<bool> {
    if addr + (size - 1) > max_address() {
        return Ok(false);
    }
    let kind = MEM_RESERVE | flag;
    // SAFETY: MEM_RESERVE only takes free address space, as in `reserve`.
    let p = unsafe { VirtualAlloc(addr as *const c_void, size, kind, PAGE_NOACCESS) } as usize;
    if p != 0 {
        // SAFETY: `p` is the base of the reservation made just now, and nothing uses it yet.
        if p == addr && unsafe { small_pages(p) } {
            return Ok(true);
        }
        // SAFETY: as above.
        unsafe { release(p, size)? };
    }
    reserve_at(addr, size)
}

/// Commits the first 64 KiB of a reservation, takes one page out of its middle, then the rest.
/// The heap commits and decommits page multiples, not 64 KiB multiples ([`crate::Reservation`]).
/// Afterwards nothing is committed.
///
/// # Safety
/// `base` is the base of a reservation of this process that nothing uses.
unsafe fn takes_small_pages(base: usize) -> bool {
    let (page, unit) = (page_size(), granularity());
    // SAFETY: the 3 ranges are page-aligned and inside the reservation, whose size is a
    // multiple of the granularity (`va::check_at`), and nothing uses them.
    unsafe {
        commit(base, unit).is_ok()
            && decommit(base + page, page).is_ok()
            && commit(base + page, page).is_ok()
            && decommit(base, unit).is_ok()
    }
}

/// # Safety
/// `addr` is the base of a reservation of this process, and no live reference points into it.
pub(crate) unsafe fn release(addr: usize, _size: usize) -> io::Result<()> {
    // SAFETY: the caller guarantees `addr` is the base of our reservation. MEM_RELEASE needs
    // size 0 and frees the whole reservation.
    let ok = unsafe { VirtualFree(addr as *mut c_void, 0, MEM_RELEASE) };
    if ok != 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Commits the pages as read-write. Contents of pages already committed stay.
///
/// # Safety
/// `[addr, addr + size)` is page-aligned and inside a reservation of this process.
pub(crate) unsafe fn commit(addr: usize, size: usize) -> io::Result<()> {
    // SAFETY: the caller guarantees the range is inside our reservation.
    let p = unsafe { VirtualAlloc(addr as *const c_void, size, MEM_COMMIT, PAGE_READWRITE) };
    if p.is_null() {
        Err(io::Error::last_os_error())
    } else if p as usize != addr {
        Err(io::Error::other(
            "VirtualAlloc(MEM_COMMIT) returned another address",
        ))
    } else {
        Ok(())
    }
}

/// Nothing: large pages of Windows need a privilege ([`crate::Reservation::advise_huge`]).
///
/// # Safety
/// None. (The unix form has a contract.)
pub(crate) unsafe fn advise_huge(_addr: usize, _size: usize) {}

/// Nothing: Windows gives no large page by itself ([`crate::Reservation::advise_small`]).
///
/// # Safety
/// None. (The unix form has a contract.)
pub(crate) unsafe fn advise_small(_addr: usize, _size: usize) {}

/// Nothing: Windows has no such call ([`crate::Reservation::populate`]).
///
/// # Safety
/// None. (The unix form has a contract.)
pub(crate) unsafe fn populate(_addr: usize, _size: usize) {}

/// Nothing: there are no huge pages to split ([`crate::Reservation::split_huge`]).
///
/// # Safety
/// None. (The unix form has a contract.)
pub(crate) unsafe fn split_huge(_page: usize) {}

/// Decommits the pages. The range stays reserved; a later commit gives zero-filled pages.
///
/// # Safety
/// `[addr, addr + size)` is page-aligned, inside a reservation of this process, and no live
/// reference points into it.
pub(crate) unsafe fn decommit(addr: usize, size: usize) -> io::Result<()> {
    // SAFETY: the caller guarantees the range is ours and unused.
    let ok = unsafe { VirtualFree(addr as *mut c_void, size, MEM_DECOMMIT) };
    if ok != 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// [`decommit`]: Windows counts each commit.
///
/// # Safety
/// As [`decommit`].
pub(crate) unsafe fn decommit_counted(addr: usize, size: usize) -> io::Result<()> {
    // SAFETY: the caller's.
    unsafe { decommit(addr, size) }
}

/// Not supported: `decommit` has no such limit here ([`crate::Reservation::discard`]).
///
/// # Safety
/// None. (The unix form has a contract.)
pub(crate) unsafe fn discard(_addr: usize, _size: usize) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Not supported, as [`discard`] ([`crate::Reservation::discard_lazy`]).
///
/// # Safety
/// None. (The unix form has a contract.)
pub(crate) unsafe fn discard_lazy(_addr: usize, _size: usize) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Nothing: no range is given back that way here ([`crate::Reservation::reuse`]).
///
/// # Safety
/// None. (The unix form has a contract.)
pub(crate) unsafe fn reuse(_addr: usize, _size: usize) {}

/// `(low, high)` of the calling thread's stack. `high` is the first byte above the stack.
pub(crate) fn stack_bounds() -> io::Result<(usize, usize)> {
    let (mut low, mut high) = (0usize, 0usize);
    // SAFETY: both out pointers are valid locals. The call cannot fail (Windows 8 and later).
    unsafe { GetCurrentThreadStackLimits(&mut low, &mut high) };
    Ok((low, high))
}

/// Makes committed pages read and execute only (the last step of `unit_text`'s protect form).
///
/// # Safety
/// `[addr, addr + size)` is page-aligned, committed, inside a reservation of this process, and
/// no live reference writes into it.
pub(crate) unsafe fn protect_rx(addr: usize, size: usize) -> io::Result<()> {
    let mut old: PAGE_PROTECTION_FLAGS = 0;
    // SAFETY: the caller guarantees the range is committed and ours; `old` is a valid local.
    let ok = unsafe { VirtualProtect(addr as *const c_void, size, PAGE_EXECUTE_READ, &mut old) };
    if ok != 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// [`protect_rx`]: Windows has no BTI guarded pages here (MC-w23-15). Gives false.
///
/// # Safety
/// As [`protect_rx`].
pub(crate) unsafe fn protect_rx_bti(addr: usize, size: usize) -> io::Result<bool> {
    // SAFETY: the caller's guarantee is that of `protect_rx`.
    unsafe { protect_rx(addr, size) }.map(|()| false)
}

/// Makes the instruction fetch see the bytes written to `[addr, addr + len)` (`unit_text`
/// without `jit`; the `jit` module has its own copy, `jit::flush_icache`).
pub(crate) fn flush_icache(addr: usize, len: usize) {
    // SAFETY: FlushInstructionCache only runs cache maintenance for our own process; it does
    // not write memory. The pseudo handle of GetCurrentProcess needs no close.
    unsafe { FlushInstructionCache(GetCurrentProcess(), addr as *const c_void, len) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::va::{CAGE_LIMIT, Cage, CageConfig, DEFAULT_CAGE_SIZE};

    /// x64 user space ends 64 KiB below 2^47, so a range that ends at 2^47 is never free.
    /// VirtualAlloc itself fails it with ERROR_INVALID_PARAMETER (87), not
    /// ERROR_INVALID_ADDRESS.
    #[test]
    fn range_ending_at_2_47_is_not_free() {
        assert!(max_address() < CAGE_LIMIT, "{:#x}", max_address());
        let g = granularity();
        for size in [g, DEFAULT_CAGE_SIZE] {
            assert!(
                !reserve_at(CAGE_LIMIT - size, size).unwrap(),
                "{size:#x} bytes below 2^47"
            );
        }
    }

    /// A form of [`reserve_at`].
    type ReserveAt = fn(usize, usize) -> io::Result<bool>;

    /// A Windows that refuses the flag (at reserve alone, `MEM_LARGE_PAGES` is an invalid parameter).
    fn flag_refused(addr: usize, size: usize) -> io::Result<bool> {
        let flag = windows_sys::Win32::System::Memory::MEM_LARGE_PAGES;
        // SAFETY: reserves free address space at an address that the system picks, or nothing.
        let p = unsafe { VirtualAlloc(std::ptr::null(), size, MEM_RESERVE | flag, PAGE_NOACCESS) };
        assert!(p.is_null(), "this flag is not refused");
        reserve_units_at(addr, size, flag, takes_small_pages)
    }

    /// A Windows that takes the flag, but no commit and decommit of single pages.
    fn small_pages_refused(addr: usize, size: usize) -> io::Result<bool> {
        reserve_units_at(addr, size, MEM_64K_PAGES, |_| false)
    }

    /// A reservation of `size` bytes that `at` made at a free address.
    fn reserved_by(at: ReserveAt, size: usize) -> usize {
        for _ in 0..100 {
            // A free address: reserve, then release. Another thread can take it in between.
            let addr = reserve(0, size).unwrap();
            // SAFETY: the base of the reservation made just now, which nothing uses.
            unsafe { release(addr, size).unwrap() };
            if at(addr, size).unwrap() {
                return addr;
            }
        }
        panic!("no address stayed free");
    }

    /// The heap cage: any page multiple can be committed and decommitted, and a range that is taken
    /// is not free. So it is in each row of the table of [`reserve_heap_at`].
    #[test]
    fn a_heap_range_takes_single_pages() {
        let (g, page) = (granularity(), page_size());
        let size = 64 * g;
        for at in [reserve_heap_at, flag_refused, small_pages_refused] {
            let addr = reserved_by(at, size);
            assert!(!at(addr, size).unwrap(), "taken");
            assert!(!reserve_at(addr, size).unwrap(), "taken");
            // SAFETY: page multiples inside the reservation, and no reference into it stays.
            unsafe {
                for (at, len) in [(0, page), (3 * g + page, 3 * page), (8 * g, 5 * g + page)] {
                    let p = (addr + at) as *mut u8;
                    commit(addr + at, len).unwrap();
                    assert!((0..len).all(|i| *p.add(i) == 0), "fresh pages are zero");
                    p.write_bytes(0xA5, len);
                    // A second commit keeps the contents.
                    commit(addr + at, len).unwrap();
                    assert!((0..len).all(|i| *p.add(i) == 0xA5));
                }
                // One page goes, its neighbours stay, and it comes back as zero.
                let p = (addr + 8 * g) as *mut u8;
                decommit(addr + 8 * g + page, page).unwrap();
                commit(addr + 8 * g + page, page).unwrap();
                assert!((0..page).all(|i| *p.add(page + i) == 0));
                assert!((0..page).all(|i| *p.add(i) == 0xA5 && *p.add(2 * page + i) == 0xA5));
                release(addr, size).unwrap();
            }
        }
    }

    /// Touches the first page of each of the 64 units at `base`: how many last pages came too.
    ///
    /// # Safety
    /// 64 units at `base` are committed, and nothing uses them.
    unsafe fn units_after_touch(base: usize) -> usize {
        /// `PSAPI_WORKING_SET_EX_INFORMATION`: bit 0 of the attributes is set for a page in memory.
        #[repr(C)]
        struct Page(usize, usize);
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn K32QueryWorkingSetEx(process: *mut c_void, pages: *mut Page, bytes: u32) -> i32;
        }
        let unit = granularity();
        let touch = |i: usize| {
            let mut page = Page(base + (i + 1) * unit - page_size(), 0);
            // SAFETY: committed (caller contract). The query writes the one entry behind a valid
            // pointer.
            let ok = unsafe {
                ((base + i * unit) as *mut u8).write_volatile(1);
                K32QueryWorkingSetEx(GetCurrentProcess(), &mut page, size_of::<Page>() as u32)
            };
            assert_ne!(ok, 0, "{}", io::Error::last_os_error());
            page.1 & 1
        };
        (0..64).map(touch).sum()
    }

    /// One touch gives a whole 64 KiB unit in the range of [`reserve_heap_at`] and in the heap of a
    /// cage, and one page in a plain range: without this test the heap could lose its units and no
    /// result would change. One unit of 64 is enough here, because the flag is a hint. A Windows that
    /// refuses it gives plain ranges everywhere.
    #[test]
    fn one_touch_gives_a_unit() {
        let size = 64 * granularity();
        // SAFETY: reserves free address space at an address that the system picks, and gives it back
        // before anything uses it.
        let known = unsafe {
            let kind = MEM_RESERVE | MEM_64K_PAGES;
            let p = VirtualAlloc(std::ptr::null(), size, kind, PAGE_NOACCESS) as usize;
            p != 0 && {
                let small = takes_small_pages(p);
                release(p, size).unwrap();
                small
            }
        };
        let ways: [(&str, ReserveAt, bool); 4] = [
            ("plain", reserve_at, false),
            ("heap", reserve_heap_at, known),
            ("flag refused", flag_refused, false),
            ("small pages refused", small_pages_refused, false),
        ];
        for (name, at, want) in ways {
            let addr = reserved_by(at, size);
            // SAFETY: the base of the reservation made just now, which nothing else uses.
            unsafe {
                commit(addr, size).unwrap();
                let units = units_after_touch(addr);
                assert_eq!(units > 0, want, "{name}: {units} of 64 units");
                release(addr, size).unwrap();
            }
        }
        let cage = Cage::reserve(&CageConfig::default()).unwrap();
        cage.heap().commit(0, size).unwrap();
        // SAFETY: committed just now, and nothing else uses the cage.
        let units = unsafe { units_after_touch(cage.heap().base()) };
        assert_eq!(units > 0, known, "cage: {units} of 64 units");
    }

    /// The top slot is not free for the heap either.
    #[test]
    fn heap_range_ending_at_2_47_is_not_free() {
        let g = granularity();
        assert!(!reserve_heap_at(CAGE_LIMIT - g, g).unwrap());
    }
}

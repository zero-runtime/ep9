//! The block arena, reusable [`Workspace`], and secure memory wiping.
//!
//! On Linux, arenas of 2 MiB or larger use a 2 MiB-aligned `MAP_PRIVATE | MAP_ANONYMOUS`
//! mapping with `MADV_HUGEPAGE` so first-touch page faults land in parallel inside
//! `fill_segment` without an up-front single-threaded `memset`. Smaller arenas and other
//! platforms use 64-byte aligned `alloc_zeroed`.
//!
//! Every arena and secret scratch buffer is securely wiped before release via `write_bytes`
//! plus an opaque `asm!` memory barrier (falling back to volatile stores where inline
//! assembly is unavailable).

use core::mem::ManuallyDrop;
use core::ops::{Deref, DerefMut};
use core::ptr::NonNull;
use core::sync::atomic::{Ordering, compiler_fence};
use std::alloc::{Layout, alloc_zeroed, dealloc};
use std::sync::OnceLock;

use super::block::Block;
use super::error::Error;

/// Alignment of the arena, in bytes. 64 keeps AVX-512 loads on a cache line.
pub(super) const ARENA_ALIGN: usize = 64;

/// Arena size, in bytes, above which the release wipe is striped across worker threads.
const WIPE_THREAD_THRESHOLD: usize = 64 * 1024 * 1024;

// ---------------------------------------------------------------------------
// Secure wiping
// ---------------------------------------------------------------------------

/// Whether [`secure_wipe_raw`] can use the `asm!`-barrier form.
const HAVE_ASM_BARRIER: bool = cfg!(all(
    not(miri),
    any(
        target_arch = "x86",
        target_arch = "x86_64",
        target_arch = "arm",
        target_arch = "aarch64",
        target_arch = "riscv32",
        target_arch = "riscv64",
        target_arch = "loongarch64",
        target_arch = "s390x",
    )
));

/// Zero a region in a way the optimizer may not eliminate.
///
/// # Safety
///
/// `ptr` must be valid for writes of `len` bytes, and nothing else may access
/// that region for the duration.
#[inline]
pub(super) unsafe fn secure_wipe_raw(ptr: *mut u8, len: usize) {
    if len == 0 {
        return;
    }

    if HAVE_ASM_BARRIER {
        // SAFETY: the caller guarantees `ptr` is valid for writes of `len`
        // bytes and exclusively owned for the duration.
        unsafe { core::ptr::write_bytes(ptr, 0, len) };
        #[cfg(any(
            target_arch = "x86",
            target_arch = "x86_64",
            target_arch = "arm",
            target_arch = "aarch64",
            target_arch = "riscv32",
            target_arch = "riscv64",
            target_arch = "loongarch64",
            target_arch = "s390x",
        ))]
        // SAFETY: empty instruction sequence with no `nomem`/`readonly` keeps
        // the `write_bytes` above observable to the optimizer without executing
        // any instructions or touching the stack or flags.
        unsafe {
            core::arch::asm!("/* {0} */", in(reg) ptr, options(nostack, preserves_flags));
        }
    } else {
        // SAFETY: as above; every offset is `< len`.
        unsafe {
            for i in 0..len {
                core::ptr::write_volatile(ptr.add(i), 0u8);
            }
        }
    }

    compiler_fence(Ordering::SeqCst);
}

/// Securely zero a byte slice in a way the optimizer may not eliminate.
pub fn secure_wipe(bytes: &mut [u8]) {
    // SAFETY: a `&mut [u8]` is valid for writes of `len()` bytes and uniquely borrowed.
    unsafe { secure_wipe_raw(bytes.as_mut_ptr(), bytes.len()) };
}

/// Securely zero a 64-bit word slice in a way the optimizer may not eliminate.
pub fn secure_wipe_u64(words: &mut [u64]) {
    // SAFETY: `[u64]` has no padding and all-zero is a valid `u64`.
    unsafe { secure_wipe_raw(words.as_mut_ptr().cast::<u8>(), size_of_val(words)) };
}

/// Securely wipe internal byte scratch.
#[inline]
pub fn clear_internal_memory(bytes: &mut [u8]) {
    secure_wipe(bytes);
}

/// Securely wipe internal 64-bit word scratch.
#[inline]
pub fn clear_internal_memory_u64(words: &mut [u64]) {
    secure_wipe_u64(words);
}

// ---------------------------------------------------------------------------
// Linux anonymous mapping with transparent huge pages
// ---------------------------------------------------------------------------

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
mod os {
    use core::ffi::c_void;

    unsafe extern "C" {
        fn mmap(
            addr: *mut c_void,
            len: usize,
            prot: i32,
            flags: i32,
            fd: i32,
            offset: i64,
        ) -> *mut c_void;
        fn munmap(addr: *mut c_void, len: usize) -> i32;
        fn madvise(addr: *mut c_void, len: usize, advice: i32) -> i32;
        fn sysconf(name: i32) -> isize;
    }

    const PROT_READ: i32 = 1;
    const PROT_WRITE: i32 = 2;
    const MAP_PRIVATE: i32 = 0x0002;
    const MAP_ANONYMOUS: i32 = 0x0020;
    const MAP_FAILED: isize = -1;
    const SC_PAGESIZE: i32 = 30;
    const SC_PHYS_PAGES: i32 = 85;
    const MADV_HUGEPAGE: i32 = 14;

    /// 2 MiB transparent huge page size on Linux x86-64 and aarch64.
    pub const HUGE_PAGE: usize = 2 * 1024 * 1024;

    /// Arenas smaller than one huge page stay on the heap allocator.
    pub const MMAP_THRESHOLD: usize = HUGE_PAGE;

    pub fn page_size() -> usize {
        // SAFETY: `sysconf` is a pure query with no pointer arguments.
        let n = unsafe { sysconf(SC_PAGESIZE) };
        if n <= 0 { 4096 } else { n as usize }
    }

    fn cgroup_memory_limit() -> Option<usize> {
        let proc_cgroup = std::fs::read_to_string("/proc/self/cgroup").unwrap_or_default();
        let mountinfo = std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
        super::cgroup::min_limit_with(&proc_cgroup, &mountinfo, |path| {
            std::fs::read_to_string(path).ok()
        })
    }

    pub fn detect_physical_memory() -> Option<usize> {
        // SAFETY: `sysconf` is a pure query with no pointer arguments.
        let pages = unsafe { sysconf(SC_PHYS_PAGES) };
        let host = if pages > 0 {
            usize::try_from(pages).ok()?.checked_mul(page_size())
        } else {
            None
        };
        match (host, cgroup_memory_limit()) {
            (Some(h), Some(c)) => Some(h.min(c)),
            (Some(h), None) => Some(h),
            (None, Some(c)) => Some(c),
            (None, None) => None,
        }
    }

    /// Map `bytes` (rounded up to a page) aligned to `align`, returning `(base, len)`.
    pub fn map_aligned(bytes: usize, align: usize) -> Option<(*mut u8, usize)> {
        let page = page_size();
        let len = bytes.checked_next_multiple_of(page)?;
        let over = len.checked_add(align)?;

        // SAFETY: null `addr` lets the kernel choose; `fd` is ignored for `MAP_ANONYMOUS`.
        let raw = unsafe {
            mmap(
                core::ptr::null_mut(),
                over,
                PROT_READ | PROT_WRITE,
                MAP_PRIVATE | MAP_ANONYMOUS,
                -1,
                0,
            )
        };
        if raw as isize == MAP_FAILED || raw.is_null() {
            return None;
        }
        let raw = raw.cast::<u8>();

        let head = (raw as usize).next_multiple_of(align) - raw as usize;
        let tail = align - head;
        // SAFETY: both slack pieces lie inside the mapping just created and do
        // not overlap `[base, base + len)`.
        unsafe {
            if head != 0 {
                munmap(raw.cast(), head);
            }
            let base = raw.add(head);
            if tail != 0 {
                munmap(base.add(len).cast(), tail);
            }
            Some((base, len))
        }
    }

    /// Ask for transparent huge pages over `[base, base + len)`.
    ///
    /// # Safety
    ///
    /// `[base, base + len)` must be a live mapping owned by this process.
    pub unsafe fn advise_huge(base: *mut u8, len: usize) -> bool {
        // SAFETY: guaranteed by the caller.
        unsafe { madvise(base.cast(), len, MADV_HUGEPAGE) == 0 }
    }

    /// Release a mapping obtained from [`map_aligned`].
    ///
    /// # Safety
    ///
    /// `(base, len)` must be verbatim what [`map_aligned`] returned, and nothing
    /// may reference the region afterwards.
    pub unsafe fn unmap(base: *mut u8, len: usize) {
        // SAFETY: guaranteed by the caller.
        unsafe { munmap(base.cast(), len) };
    }
}

/// Linux cgroup v1/v2 memory limit resolution from `/proc/self/cgroup` and
/// `/proc/self/mountinfo`.
///
/// Walks the process's cgroup and every visible ancestor up to the cgroup mount root so
/// nested containers and slices always apply the tightest finite limit.
#[cfg(all(
    not(target_family = "wasm"),
    any(
        all(
            target_os = "linux",
            any(target_arch = "x86_64", target_arch = "aarch64")
        ),
        test
    )
))]
mod cgroup {
    use std::path::{Path, PathBuf};

    /// Decode `/proc/self/mountinfo` 3-digit octal path escapes (`\040`, `\011`, `\012`, `\134`).
    fn unescape_mountinfo(raw: &str) -> String {
        if !raw.contains('\\') {
            return raw.to_owned();
        }
        let bytes = raw.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0;
        while let Some(&b) = bytes.get(i) {
            if b == b'\\'
                && let (Some(&d1), Some(&d2), Some(&d3)) =
                    (bytes.get(i + 1), bytes.get(i + 2), bytes.get(i + 3))
                && (b'0'..=b'3').contains(&d1)
                && (b'0'..=b'7').contains(&d2)
                && (b'0'..=b'7').contains(&d3)
            {
                let val = ((d1 - b'0') << 6) | ((d2 - b'0') << 3) | (d3 - b'0');
                out.push(val);
                i += 4;
                continue;
            }
            out.push(b);
            i += 1;
        }
        String::from_utf8(out)
            .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
    }

    /// Extract `(v2_path, v1_memory_path)` from `/proc/self/cgroup`.
    fn parse_proc_cgroup(proc_cgroup: &str) -> (Option<String>, Option<String>) {
        let mut v2 = None;
        let mut v1 = None;
        for line in proc_cgroup.lines() {
            let mut parts = line.splitn(3, ':');
            let Some(id) = parts.next() else {
                continue;
            };
            let Some(controllers) = parts.next() else {
                continue;
            };
            let Some(path) = parts.next() else {
                continue;
            };
            let path = path.trim();
            if path.is_empty() {
                continue;
            }
            if id == "0" && controllers.is_empty() {
                if v2.is_none() {
                    v2 = Some(path.to_owned());
                }
            } else if controllers.split(',').any(|c| c == "memory") && v1.is_none() {
                v1 = Some(path.to_owned());
            }
        }
        (v2, v1)
    }

    type MountEntry = (String, String);

    /// Extract `(v2_mounts, v1_memory_mounts)` as `(mount_root, mount_point)` pairs from
    /// `/proc/self/mountinfo`.
    fn parse_mountinfo(mountinfo: &str) -> (Vec<MountEntry>, Vec<MountEntry>) {
        let mut v2 = Vec::new();
        let mut v1 = Vec::new();
        for line in mountinfo.lines() {
            let Some((left, right)) = line.split_once(" - ") else {
                continue;
            };
            let mut left_fields = left.split(' ');
            let _mount_id = left_fields.next();
            let _parent_id = left_fields.next();
            let _major_minor = left_fields.next();
            let Some(root_raw) = left_fields.next() else {
                continue;
            };
            let Some(mount_point_raw) = left_fields.next() else {
                continue;
            };

            let mut right_fields = right.split(' ');
            let Some(fs_type) = right_fields.next() else {
                continue;
            };
            let _source = right_fields.next();
            let super_options = right_fields.next().unwrap_or("");

            if fs_type == "cgroup2" {
                v2.push((
                    unescape_mountinfo(root_raw),
                    unescape_mountinfo(mount_point_raw),
                ));
            } else if fs_type == "cgroup" && super_options.split(',').any(|opt| opt == "memory") {
                v1.push((
                    unescape_mountinfo(root_raw),
                    unescape_mountinfo(mount_point_raw),
                ));
            }
        }
        (v2, v1)
    }

    /// Strip `mount_root` from `cgroup_path` on a path-component boundary.
    fn strip_mount_root<'a>(mount_root: &str, cgroup_path: &'a str) -> Option<&'a str> {
        let root = mount_root.trim_end_matches('/');
        let path = cgroup_path.trim_end_matches('/');
        if root.is_empty() {
            return Some(path.trim_start_matches('/'));
        }
        if path == root {
            return Some("");
        }
        path.strip_prefix(root)?.strip_prefix('/')
    }

    /// Build ancestor directories from `mount_point` down to the process's cgroup directory.
    fn ancestor_dirs(mount_root: &str, mount_point: &str, cgroup_path: &str) -> Vec<PathBuf> {
        let rel = strip_mount_root(mount_root, cgroup_path)
            .unwrap_or_else(|| cgroup_path.trim_start_matches('/'));
        let mut dirs = Vec::new();
        let mut cur = PathBuf::from(mount_point);
        dirs.push(cur.clone());
        for comp in rel.split('/') {
            if comp.is_empty() || comp == "." {
                continue;
            }
            if comp == ".." {
                break;
            }
            cur.push(comp);
            dirs.push(cur.clone());
        }
        dirs
    }

    /// Order mounts so exact `mount_root` matches (longest root first) are preferred.
    fn select_mounts(
        mounts: &[MountEntry],
        cgroup_path: &str,
        fallback_point: &str,
    ) -> Vec<MountEntry> {
        if mounts.is_empty() {
            return vec![("/".to_owned(), fallback_point.to_owned())];
        }
        let mut matched: Vec<MountEntry> = mounts
            .iter()
            .filter(|(root, _)| strip_mount_root(root, cgroup_path).is_some())
            .cloned()
            .collect();
        if !matched.is_empty() {
            matched.sort_by_key(|entry| core::cmp::Reverse(entry.0.len()));
            return matched;
        }
        mounts.to_vec()
    }

    fn parse_limit_bytes(raw: &str) -> Option<usize> {
        let limit = raw.trim().parse::<u64>().ok()?;
        if limit == 0 {
            return None;
        }
        usize::try_from(limit).ok()
    }

    fn parse_v1_hierarchical_limit(memory_stat: &str) -> Option<usize> {
        for line in memory_stat.lines() {
            if let Some(rest) = line.strip_prefix("hierarchical_memory_limit ") {
                return parse_limit_bytes(rest);
            }
        }
        None
    }

    fn fold_min(best: &mut Option<usize>, candidate: Option<usize>) {
        if let Some(val) = candidate {
            *best = Some(best.map_or(val, |cur| cur.min(val)));
        }
    }

    /// Resolve the tightest finite cgroup v2 or v1 memory limit visible to this process.
    pub(super) fn min_limit_with<F>(
        proc_cgroup: &str,
        mountinfo: &str,
        read_file: F,
    ) -> Option<usize>
    where
        F: Fn(&Path) -> Option<String>,
    {
        let (v2_path, v1_path) = parse_proc_cgroup(proc_cgroup);
        let (v2_mounts, v1_mounts) = parse_mountinfo(mountinfo);
        let mut best: Option<usize> = None;

        if let Some(path) = v2_path.as_deref() {
            for (root, point) in select_mounts(&v2_mounts, path, "/sys/fs/cgroup") {
                for dir in ancestor_dirs(&root, &point, path) {
                    if let Some(raw) = read_file(&dir.join("memory.max")) {
                        fold_min(&mut best, parse_limit_bytes(&raw));
                    }
                }
            }
        }

        if let Some(path) = v1_path.as_deref() {
            for (root, point) in select_mounts(&v1_mounts, path, "/sys/fs/cgroup/memory") {
                let dirs = ancestor_dirs(&root, &point, path);
                for dir in &dirs {
                    if let Some(raw) = read_file(&dir.join("memory.limit_in_bytes")) {
                        fold_min(&mut best, parse_limit_bytes(&raw));
                    }
                }
                if let Some(leaf) = dirs.last()
                    && let Some(stat) = read_file(&leaf.join("memory.stat"))
                {
                    fold_min(&mut best, parse_v1_hierarchical_limit(&stat));
                }
            }
        }

        // Fallback when `/proc/self/cgroup` is unavailable or restricted.
        if v2_path.is_none() && v1_path.is_none() {
            for fallback in [
                "/sys/fs/cgroup/memory.max",
                "/sys/fs/cgroup/memory/memory.limit_in_bytes",
            ] {
                if let Some(raw) = read_file(Path::new(fallback)) {
                    fold_min(&mut best, parse_limit_bytes(&raw));
                }
            }
        }

        best
    }
}

/// Detect available physical RAM (and container cgroup limit on Linux), cached per process.
///
/// Used as an upper admission guard so overcommitting allocators (macOS VM overcommit,
/// Linux `overcommit_memory=1`) fail cleanly with [`Error::MemoryAllocationError`] instead
/// of allowing an impossible allocation that triggers SIGKILL on first touch.
#[must_use]
pub fn physical_memory_bytes() -> Option<usize> {
    static PHYS: OnceLock<Option<usize>> = OnceLock::new();
    *PHYS.get_or_init(detect_physical_memory_once)
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
fn detect_physical_memory_once() -> Option<usize> {
    os::detect_physical_memory()
}

#[cfg(target_os = "macos")]
fn detect_physical_memory_once() -> Option<usize> {
    use core::ffi::c_void;

    unsafe extern "C" {
        fn sysctl(
            name: *const i32,
            namelen: u32,
            oldp: *mut c_void,
            oldlenp: *mut usize,
            newp: *const c_void,
            newlen: usize,
        ) -> i32;
    }

    const CTL_HW: i32 = 6;
    const HW_MEMSIZE: i32 = 24;
    let mib = [CTL_HW, HW_MEMSIZE];
    let mut bytes: u64 = 0;
    let mut len = size_of::<u64>();
    // SAFETY: `mib` holds 2 valid MIB integers, `bytes` is writable for `size_of::<u64>()`
    // bytes, and `newp` is null with `newlen == 0`.
    let rc = unsafe {
        sysctl(
            mib.as_ptr(),
            2,
            (&raw mut bytes).cast(),
            &raw mut len,
            core::ptr::null(),
            0,
        )
    };
    if rc == 0 && len == size_of::<u64>() && bytes > 0 {
        usize::try_from(bytes).ok()
    } else {
        None
    }
}

#[cfg(target_os = "windows")]
fn detect_physical_memory_once() -> Option<usize> {
    #[repr(C)]
    struct MemoryStatusEx {
        dw_length: u32,
        dw_memory_load: u32,
        ull_total_phys: u64,
        ull_avail_phys: u64,
        ull_total_page_file: u64,
        ull_avail_page_file: u64,
        ull_total_virtual: u64,
        ull_avail_virtual: u64,
        ull_avail_extended_virtual: u64,
    }

    unsafe extern "system" {
        fn GlobalMemoryStatusEx(lp_buffer: *mut MemoryStatusEx) -> i32;
    }

    let mut status = MemoryStatusEx {
        dw_length: size_of::<MemoryStatusEx>() as u32,
        dw_memory_load: 0,
        ull_total_phys: 0,
        ull_avail_phys: 0,
        ull_total_page_file: 0,
        ull_avail_page_file: 0,
        ull_total_virtual: 0,
        ull_avail_virtual: 0,
        ull_avail_extended_virtual: 0,
    };
    // SAFETY: `status` is valid for writes of `size_of::<MemoryStatusEx>()` bytes and
    // `dw_length` is initialized to its exact byte size per the Win32 contract.
    let ok = unsafe { GlobalMemoryStatusEx(&raw mut status) };
    if ok != 0 && status.ull_total_phys > 0 {
        usize::try_from(status.ull_total_phys).ok()
    } else {
        None
    }
}

#[cfg(not(any(
    all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ),
    target_os = "macos",
    target_os = "windows"
)))]
fn detect_physical_memory_once() -> Option<usize> {
    None
}

// ---------------------------------------------------------------------------
// Arena
// ---------------------------------------------------------------------------

#[cfg(not(target_family = "wasm"))]
#[derive(Clone, Copy)]
struct StripeBase(*mut u8);

#[cfg(not(target_family = "wasm"))]
impl StripeBase {
    /// # Safety
    ///
    /// `off` must be within the region `stripe_over` was given.
    #[inline]
    unsafe fn at(self, off: usize) -> *mut u8 {
        // SAFETY: guaranteed by the caller.
        unsafe { self.0.add(off) }
    }
}

// SAFETY: `stripe_over` is the sole constructor/consumer and hands each worker a disjoint sub-range.
#[cfg(not(target_family = "wasm"))]
unsafe impl Send for StripeBase {}
// SAFETY: workers share the base pointer only to compute disjoint offsets.
#[cfg(not(target_family = "wasm"))]
unsafe impl Sync for StripeBase {}

/// Partition `[base, base + len)` into at most `workers` stripes aligned to `unit`.
#[cfg(not(target_family = "wasm"))]
fn stripe_over<F>(base: *mut u8, len: usize, workers: u32, unit: usize, f: F)
where
    F: Fn(*mut u8, usize) + Sync,
{
    use core::sync::atomic::AtomicUsize;

    if workers <= 1 {
        f(base, len);
        return;
    }
    let max_threads = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .clamp(1, 32);
    let workers = (workers as usize).min(max_threads);
    let per = len.div_ceil(workers).next_multiple_of(unit.max(1));
    if workers <= 1 || per >= len {
        f(base, len);
        return;
    }
    let stripes = len.div_ceil(per);
    let workers = workers.min(stripes);

    let base = StripeBase(base);
    let next = AtomicUsize::new(0);
    let next = &next;
    let f = &f;

    let run = move || {
        loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            if i >= stripes {
                return;
            }
            let off = i * per;
            // SAFETY: `i < stripes = ceil(len / per)`, so `off < len`.
            f(unsafe { base.at(off) }, per.min(len - off));
        }
    };

    std::thread::scope(|scope| {
        for _ in 1..workers {
            let _ = std::thread::Builder::new().spawn_scoped(scope, run);
        }
        run();
    });
}

#[cfg(target_family = "wasm")]
#[inline]
fn stripe_over<F>(base: *mut u8, len: usize, _workers: u32, _unit: usize, f: F)
where
    F: Fn(*mut u8, usize),
{
    f(base, len);
}

enum Backing {
    Heap,
    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    Mapped {
        base: *mut u8,
        len: usize,
        huge: bool,
    },
}

/// A 64-byte-aligned array of initialized [`Block`]s that securely wipes on drop.
pub(super) struct Arena {
    ptr: NonNull<Block>,
    blocks: usize,
    capacity: usize,
    zeroed: bool,
    workers: u32,
    backing: Backing,
}

// SAFETY: `Arena` uniquely owns its allocation with no thread affinity.
unsafe impl Send for Arena {}

impl Arena {
    fn checked_layout(blocks: usize) -> Result<(usize, Layout), Error> {
        if blocks == 0 {
            return Err(Error::MemoryAllocationError);
        }
        let bytes = blocks
            .checked_mul(size_of::<Block>())
            .ok_or(Error::MemoryAllocationError)?;
        if let Some(limit) = physical_memory_bytes()
            && bytes > limit
        {
            return Err(Error::MemoryAllocationError);
        }
        let layout = Layout::from_size_align(bytes, ARENA_ALIGN)
            .map_err(|_| Error::MemoryAllocationError)?;
        Ok((bytes, layout))
    }

    /// Allocate `blocks` zeroed blocks. `capacity() == len() == blocks`.
    pub fn new(blocks: usize) -> Result<Arena, Error> {
        let (_bytes, layout) = Arena::checked_layout(blocks)?;

        #[cfg(all(
            target_os = "linux",
            any(target_arch = "x86_64", target_arch = "aarch64")
        ))]
        if _bytes >= os::MMAP_THRESHOLD
            && let Some((base, len)) = os::map_aligned(_bytes, os::HUGE_PAGE)
        {
            // SAFETY: `(base, len)` is the mapping `map_aligned` just returned.
            let huge = unsafe { os::advise_huge(base, len) };
            debug_assert_eq!(base as usize % ARENA_ALIGN, 0);
            return Ok(Arena {
                // SAFETY: `map_aligned` returns a non-null 2 MiB-aligned pointer.
                ptr: unsafe { NonNull::new_unchecked(base.cast::<Block>()) },
                blocks,
                capacity: blocks,
                zeroed: true,
                workers: 1,
                backing: Backing::Mapped { base, len, huge },
            });
        }

        // SAFETY: `layout` has non-zero size (`blocks >= 1`, `size_of::<Block>() == 1024`).
        let raw = unsafe { alloc_zeroed(layout) };
        let ptr = NonNull::new(raw.cast::<Block>()).ok_or(Error::MemoryAllocationError)?;

        Ok(Arena {
            ptr,
            blocks,
            capacity: blocks,
            zeroed: true,
            workers: 1,
            backing: Backing::Heap,
        })
    }

    /// Threads the release wipe may use.
    #[inline]
    pub fn set_workers(&mut self, workers: u32) {
        self.workers = workers.max(1);
    }

    /// Number of visible blocks.
    #[inline]
    #[must_use]
    pub(super) fn len(&self) -> usize {
        self.blocks
    }

    /// Number of allocated blocks, `>= len()`.
    #[inline]
    #[must_use]
    pub(super) fn capacity(&self) -> usize {
        self.capacity
    }

    /// Pointer to block 0.
    #[allow(dead_code)]
    #[inline]
    #[must_use]
    pub(super) fn as_ptr(&self) -> *const Block {
        self.ptr.as_ptr()
    }

    /// Mutable pointer to block 0. Marks the arena dirty.
    #[inline]
    #[must_use]
    pub(super) fn as_mut_ptr(&mut self) -> *mut Block {
        self.zeroed = false;
        self.ptr.as_ptr()
    }

    /// The visible arena as a slice.
    #[cfg(test)]
    #[inline]
    #[must_use]
    pub(super) fn as_slice(&self) -> &[Block] {
        // SAFETY: `ptr` is valid for `capacity >= blocks` initialized `Block`s.
        unsafe { core::slice::from_raw_parts(self.ptr.as_ptr(), self.blocks) }
    }

    /// The visible arena as a mutable slice. Marks the arena dirty.
    #[inline]
    #[must_use]
    pub(super) fn as_mut_slice(&mut self) -> &mut [Block] {
        self.zeroed = false;
        // SAFETY: as in `as_slice`, with exclusive `&mut self`.
        unsafe { core::slice::from_raw_parts_mut(self.ptr.as_ptr(), self.blocks) }
    }

    /// Securely wipe the visible blocks `[0, len())` and mark the arena zeroed.
    fn wipe_visible(&mut self) {
        let bytes = self.blocks * size_of::<Block>();
        let workers = if bytes >= WIPE_THREAD_THRESHOLD {
            self.workers
        } else {
            1
        };
        stripe_over(
            self.ptr.as_ptr().cast::<u8>(),
            bytes,
            workers,
            ARENA_ALIGN,
            |chunk, chunk_len| {
                // SAFETY: `stripe_over` yields disjoint sub-ranges of `[ptr, ptr + bytes)`
                // which is uniquely borrowed by `&mut self`.
                unsafe { secure_wipe_raw(chunk, chunk_len) }
            },
        );
        self.zeroed = true;
    }

    fn retarget(&mut self, blocks: usize) -> bool {
        if blocks > self.capacity {
            return false;
        }
        self.blocks = blocks;
        true
    }

    /// `"heap"`, `"mapped"`, or `"mapped+huge"`.
    #[inline]
    #[must_use]
    pub fn backing_name(&self) -> &'static str {
        match self.backing {
            Backing::Heap => "heap",
            #[cfg(all(
                target_os = "linux",
                any(target_arch = "x86_64", target_arch = "aarch64")
            ))]
            Backing::Mapped { huge: true, .. } => "mapped+huge",
            #[cfg(all(
                target_os = "linux",
                any(target_arch = "x86_64", target_arch = "aarch64")
            ))]
            Backing::Mapped { huge: false, .. } => "mapped",
        }
    }

    #[inline]
    fn layout(&self) -> Layout {
        match Layout::from_size_align(self.capacity * size_of::<Block>(), ARENA_ALIGN) {
            Ok(layout) => layout,
            Err(_) => Layout::new::<Block>(),
        }
    }
}

impl Drop for Arena {
    fn drop(&mut self) {
        if !self.zeroed {
            #[cfg(not(target_family = "wasm"))]
            if std::thread::panicking() {
                self.workers = 1;
            }
            self.wipe_visible();
        }

        match self.backing {
            Backing::Heap => {
                let layout = self.layout();
                // SAFETY: `ptr` came from `alloc_zeroed` with `layout` and `Drop` runs once.
                unsafe { dealloc(self.ptr.as_ptr().cast::<u8>(), layout) };
            }
            #[cfg(all(
                target_os = "linux",
                any(target_arch = "x86_64", target_arch = "aarch64")
            ))]
            Backing::Mapped { base, len, .. } => {
                // SAFETY: `(base, len)` came from `os::map_aligned` and `Drop` runs once.
                unsafe { os::unmap(base, len) };
            }
        }
    }
}

impl core::fmt::Debug for Arena {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Arena")
            .field("ptr", &self.ptr.as_ptr())
            .field("blocks", &self.blocks)
            .field("capacity", &self.capacity)
            .field("zeroed", &self.zeroed)
            .field("backing", &self.backing_name())
            .finish()
    }
}

// ---------------------------------------------------------------------------
// Workspace
// ---------------------------------------------------------------------------

/// Reusable scratch memory that parks at most one wiped [`Arena`] between hashes.
pub(super) struct Workspace {
    arena: Option<Arena>,
}

impl Workspace {
    /// An empty workspace. Allocates nothing.
    #[must_use]
    pub(super) const fn new() -> Workspace {
        Workspace { arena: None }
    }

    /// Blocks the parked arena can hold, or 0 when nothing is parked.
    #[inline]
    #[must_use]
    pub(super) fn capacity(&self) -> usize {
        self.arena.as_ref().map_or(0, Arena::capacity)
    }

    /// Ensure the parked arena can hold `blocks` blocks, freeing any smaller arena first.
    pub(super) fn reserve(&mut self, blocks: usize) -> Result<(), Error> {
        if blocks == 0 || self.capacity() >= blocks {
            return Ok(());
        }
        Arena::checked_layout(blocks)?;
        self.arena = None;
        self.arena = Some(Arena::new(blocks)?);
        Ok(())
    }

    /// Borrow an arena of `blocks` blocks, wiping and returning it on guard drop.
    pub(super) fn acquire(&mut self, blocks: usize) -> Result<ArenaGuard<'_>, Error> {
        let arena = self.acquire_owned(blocks)?;
        Ok(ArenaGuard {
            arena: ManuallyDrop::new(arena),
            workspace: self,
        })
    }

    /// Acquire an owned [`Arena`] from the workspace.
    pub(super) fn acquire_owned(&mut self, blocks: usize) -> Result<Arena, Error> {
        if blocks == 0 {
            return Err(Error::MemoryAllocationError);
        }
        if self.capacity() < blocks {
            Arena::checked_layout(blocks)?;
        }
        match self.arena.take() {
            Some(mut arena) if arena.capacity() >= blocks => {
                let fits = arena.retarget(blocks);
                debug_assert!(fits);
                Ok(arena)
            }
            Some(arena) => {
                drop(arena);
                Arena::new(blocks)
            }
            None => Arena::new(blocks),
        }
    }

    /// Wipe `arena` and park the larger of it and any already-parked arena.
    pub(super) fn release(&mut self, mut arena: Arena) {
        arena.wipe_visible();
        let keep_parked = self
            .arena
            .as_ref()
            .is_some_and(|parked| parked.capacity() >= arena.capacity());
        if !keep_parked {
            self.arena = Some(arena);
        }
    }

    /// Release any parked arena back to the allocator/OS.
    pub(super) fn clear(&mut self) {
        self.arena = None;
    }
}

impl Default for Workspace {
    fn default() -> Workspace {
        Workspace::new()
    }
}

impl core::fmt::Debug for Workspace {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Workspace")
            .field("arena", &self.arena)
            .finish()
    }
}

// ---------------------------------------------------------------------------
// ArenaGuard
// ---------------------------------------------------------------------------

/// An [`Arena`] on loan from a [`Workspace`], wiped and returned on drop.
pub(super) struct ArenaGuard<'w> {
    arena: ManuallyDrop<Arena>,
    workspace: &'w mut Workspace,
}

impl Deref for ArenaGuard<'_> {
    type Target = Arena;

    #[inline]
    fn deref(&self) -> &Arena {
        &self.arena
    }
}

impl DerefMut for ArenaGuard<'_> {
    #[inline]
    fn deref_mut(&mut self) -> &mut Arena {
        &mut self.arena
    }
}

impl Drop for ArenaGuard<'_> {
    fn drop(&mut self) {
        // SAFETY: `Drop::drop` runs once and `self.arena` is never read again.
        let arena = unsafe { ManuallyDrop::take(&mut self.arena) };
        self.workspace.release(arena);
    }
}

impl core::fmt::Debug for ArenaGuard<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ArenaGuard")
            .field("arena", &*self.arena)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arena_zeroed_aligned_and_overflow_safe() {
        let arena = Arena::new(16).expect("16 blocks");
        assert_eq!(arena.len(), 16);
        assert_eq!(arena.capacity(), 16);
        assert_eq!(arena.as_ptr() as usize % ARENA_ALIGN, 0);
        assert!(arena.as_slice().iter().all(|b| *b == Block::ZERO));

        assert_eq!(Arena::new(0).err(), Some(Error::MemoryAllocationError));
        assert_eq!(
            Arena::new(usize::MAX / 512).err(),
            Some(Error::MemoryAllocationError)
        );
        #[cfg(any(
            all(
                target_os = "linux",
                any(target_arch = "x86_64", target_arch = "aarch64")
            ),
            target_os = "macos",
            target_os = "windows"
        ))]
        {
            let phys = physical_memory_bytes().expect("physical RAM detected");
            assert!(phys >= 64 * 1024 * 1024, "unexpectedly small RAM: {phys}");
            let too_many_blocks = (phys / size_of::<Block>()).saturating_add(1);
            assert_eq!(
                Arena::new(too_many_blocks).err(),
                Some(Error::MemoryAllocationError)
            );
        }
    }

    #[test]
    fn secure_wipe_raw_exact_region() {
        const N: usize = 64;
        for start in 0..16usize {
            for len in 0..=(N - 16) {
                let mut buf = [0xA5u8; N];
                // SAFETY: `start + len <= N` and `&mut buf` is exclusive.
                unsafe { secure_wipe_raw(buf.as_mut_ptr().add(start), len) };
                for (i, byte) in buf.iter().enumerate() {
                    let inside = i >= start && i < start + len;
                    assert_eq!(*byte == 0, inside);
                }
            }
        }
    }

    #[test]
    fn workspace_reuses_and_wipes() {
        let mut ws = Workspace::new();
        let first_ptr = {
            let mut g = ws.acquire(32).expect("32 blocks");
            g.as_mut_slice()[0].fill(0xAA);
            g.as_ptr()
        };
        assert_eq!(ws.capacity(), 32);
        let g = ws.acquire(16).expect("reused");
        assert_eq!(g.as_ptr(), first_ptr);
        assert_eq!(g.len(), 16);
        assert!(g.as_slice().iter().all(|b| *b == Block::ZERO));
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn cgroup_v2_nested_picks_tightest_ancestor_and_leaf() {
        use std::collections::HashMap;
        use std::path::PathBuf;

        let proc_cgroup = "0::/kubepods/burstable/pod123/app\n";
        let mountinfo =
            "29 24 0:25 / /sys/fs/cgroup rw,nosuid,nodev,noexec shared:4 - cgroup2 cgroup2 rw\n";

        let mut files: HashMap<PathBuf, String> = HashMap::new();
        files.insert(PathBuf::from("/sys/fs/cgroup/memory.max"), "max\n".into());
        files.insert(
            PathBuf::from("/sys/fs/cgroup/kubepods/memory.max"),
            "1073741824\n".into(),
        );
        files.insert(
            PathBuf::from("/sys/fs/cgroup/kubepods/burstable/memory.max"),
            "536870912\n".into(),
        );
        files.insert(
            PathBuf::from("/sys/fs/cgroup/kubepods/burstable/pod123/memory.max"),
            "max\n".into(),
        );
        files.insert(
            PathBuf::from("/sys/fs/cgroup/kubepods/burstable/pod123/app/memory.max"),
            "134217728\n".into(),
        );

        let limit = cgroup::min_limit_with(proc_cgroup, mountinfo, |p| files.get(p).cloned());
        assert_eq!(limit, Some(134_217_728));

        // Unlimited leaf must still inherit the tighter ancestor limit.
        files.insert(
            PathBuf::from("/sys/fs/cgroup/kubepods/burstable/pod123/app/memory.max"),
            "max\n".into(),
        );
        let ancestor_limit =
            cgroup::min_limit_with(proc_cgroup, mountinfo, |p| files.get(p).cloned());
        assert_eq!(ancestor_limit, Some(536_870_912));
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn cgroup_v2_subrooted_container_mount_and_escaped_path() {
        use std::collections::HashMap;
        use std::path::PathBuf;

        let proc_cgroup = "0::/kubepods/pod1/worker\n";
        let mountinfo =
            "104 95 0:29 /kubepods/pod1 /sys/fs/cg\\040v2 rw,nosuid - cgroup2 cgroup2 rw\n";

        let mut files: HashMap<PathBuf, String> = HashMap::new();
        files.insert(
            PathBuf::from("/sys/fs/cg v2/memory.max"),
            "268435456\n".into(),
        );
        files.insert(
            PathBuf::from("/sys/fs/cg v2/worker/memory.max"),
            "max\n".into(),
        );

        let limit = cgroup::min_limit_with(proc_cgroup, mountinfo, |p| files.get(p).cloned());
        assert_eq!(limit, Some(268_435_456));
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn cgroup_v1_multi_controller_and_hierarchical_stat() {
        use std::collections::HashMap;
        use std::path::PathBuf;

        let proc_cgroup = "5:cpu,memory:/docker/abc/sub\n";
        let mountinfo =
            "35 28 0:31 /docker/abc /sys/fs/cgroup/memory ro,nosuid - cgroup cgroup rw,memory\n";

        let mut files: HashMap<PathBuf, String> = HashMap::new();
        files.insert(
            PathBuf::from("/sys/fs/cgroup/memory/memory.limit_in_bytes"),
            "9223372036854771712\n".into(),
        );
        files.insert(
            PathBuf::from("/sys/fs/cgroup/memory/sub/memory.limit_in_bytes"),
            "9223372036854771712\n".into(),
        );
        files.insert(
            PathBuf::from("/sys/fs/cgroup/memory/sub/memory.stat"),
            "cache 4096\nhierarchical_memory_limit 67108864\nrss 8192\n".into(),
        );

        let limit = cgroup::min_limit_with(proc_cgroup, mountinfo, |p| files.get(p).cloned());
        assert_eq!(limit, Some(67_108_864));
    }
}

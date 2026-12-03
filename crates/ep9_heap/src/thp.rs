//! The THP probe of car 3 (its design 7.2; the read head only): transparent huge pages for the
//! heap reservation, on Linux.
//!
//! ```text
//!  ep9_vm set_arm_init (once, before the first Heap::new)
//!      └─ set_huge_pages(arm bit THP)          a process flag; every heap reserved after it
//!  Memory::reserve ── Cage::new(cage)          flag on (Linux): madvise(MADV_HUGEPAGE) on the
//!                                              whole heap part (errors ignored), and an entry
//!                                              in the process table HUGE (not a field: the
//!                                              size of Memory does not change)
//!  Memory::commit  ── Cage::commit             the first use of a chunk in a 2 MiB group makes
//!                                              the whole group read-write (8 chunks; clamped to
//!                                              the reservation) and marks its chunks `rw`; a
//!                                              chunk that is `rw` needs no call. The heap
//!                                              counter `committed` counts the asked bytes only
//!  Memory::decommit ── Cage::decommitted       as before (a fresh PROT_NONE mapping), then the
//!                                              chunks of the range are not `rw`, and the range
//!                                              gets the hint again (a new mapping has none)
//!  drop(Memory) ── drop(Cage)                  the entry leaves HUGE
//! ```
//!
//! Why the whole group (G, the design): a 256 KiB commit makes a read-write range smaller than
//! a huge page, so the first touches fault 4 KiB pages, and only the background collapse can
//! make a huge page later; with the whole aligned group read-write, the first touch can fault
//! one 2 MiB page. Costs (D): a touched group can take 2 MiB of resident memory where the
//! heap asked for 256 KiB, and a wrong write into a chunk that the heap did not commit, in a
//! group that is read-write, does not fault. The probe accepts both; a merge form needs the
//! H23 and H09 review (the design 7.2). With the flag off (the default, every other arm, every
//! other target) [`Cage`] is the platform cage and each commit is the call of before.

use std::sync::atomic::{AtomicBool, Ordering};

/// The process flag of the THP probe ([`set_huge_pages`]).
static HUGE_PAGES: AtomicBool = AtomicBool::new(false);

/// Sets the THP mode of every heap reserved after this call (the arm bit `THP` of the car 3
/// read head; `ep9_vm` calls it once per process, before its first heap). It changes no heap
/// that exists. On targets other than Linux the mode does nothing.
pub fn set_huge_pages(on: bool) {
    HUGE_PAGES.store(on, Ordering::Relaxed);
}

/// The THP mode that a new heap takes ([`set_huge_pages`]).
pub fn huge_pages() -> bool {
    HUGE_PAGES.load(Ordering::Relaxed)
}

/// The group that one first use makes read-write: 2 MiB, the transparent huge page of x86-64
/// and of arm64 with 4 KiB pages.
#[cfg_attr(miri, allow(dead_code))]
pub(crate) const GROUP: usize = 2 << 20;

/// The heaps in THP mode, one entry per heap: the base of its heap part and its `rw` bits (one
/// bit per chunk, chunk = offset / `PAGE_SIZE`: the whole chunk is read-write at the OS, a
/// group commit made it so; grows on demand). A process table, not a field of [`Cage`]: a
/// field would make `Memory` larger, and that moves the offsets of the `Runtime` fields after
/// the heap, which the base handlers read (R-C line 1 of car 3 found 62 base handlers per form
/// changed by +32 in one such offset). [`HUGE_HEAPS`] counts the entries, so a process with no
/// heap in THP mode only loads it.
#[cfg(not(miri))]
static HUGE: std::sync::Mutex<Vec<(usize, Vec<u64>)>> = std::sync::Mutex::new(Vec::new());

/// The number of entries of [`HUGE`].
#[cfg(not(miri))]
static HUGE_HEAPS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The heap's platform cage (`Memory::cage`), with its THP state in [`HUGE`]. The same size as
/// the platform cage (no `Runtime` offset moves), and it derefs to it, so every other use reads
/// the cage as before.
#[cfg(not(miri))]
#[repr(transparent)]
pub(crate) struct Cage {
    cage: ep9_platform::Cage,
}

#[cfg(not(miri))]
const _: () = assert!(size_of::<Cage>() == size_of::<ep9_platform::Cage>());

#[cfg(not(miri))]
impl core::ops::Deref for Cage {
    type Target = ep9_platform::Cage;

    fn deref(&self) -> &ep9_platform::Cage {
        &self.cage
    }
}

#[cfg(not(miri))]
impl Drop for Cage {
    fn drop(&mut self) {
        if HUGE_HEAPS.load(Ordering::Relaxed) == 0 {
            return;
        }
        let base = self.cage.heap().base();
        let mut t = HUGE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = t.iter().position(|(b, _)| *b == base) {
            t.swap_remove(i);
            HUGE_HEAPS.fetch_sub(1, Ordering::Relaxed);
        }
    }
}

#[cfg(not(miri))]
impl Cage {
    /// The heap's cage, in THP mode if [`huge_pages`] is set on Linux: then the whole heap part
    /// gets the huge page hint (an error is ignored).
    pub(crate) fn new(cage: ep9_platform::Cage) -> Cage {
        let mut c = Cage { cage };
        if huge_pages() {
            c.set_huge();
        }
        c
    }

    /// Turns THP mode on (Linux; a no-op elsewhere): the hint on the whole heap part, and an
    /// entry in [`HUGE`]. Before any commit (`Cage::new`, and the unit tests of `Memory`).
    pub(crate) fn set_huge(&mut self) {
        #[cfg(target_os = "linux")]
        {
            let heap = self.cage.heap();
            let _ = heap.advise_huge(0, heap.size());
            if self.with_rw(|_| ()).is_none() {
                HUGE.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push((heap.base(), Vec::new()));
                HUGE_HEAPS.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    /// `f` on the `rw` bits of this heap, or `None` if it is not in THP mode.
    fn with_rw<R>(&self, f: impl FnOnce(&mut Vec<u64>) -> R) -> Option<R> {
        if HUGE_HEAPS.load(Ordering::Relaxed) == 0 {
            return None;
        }
        let base = self.cage.heap().base();
        let mut t = HUGE.lock().unwrap_or_else(|e| e.into_inner());
        t.iter_mut().find(|(b, _)| *b == base).map(|(_, rw)| f(rw))
    }

    /// True in THP mode.
    #[inline]
    pub(crate) fn is_huge(&self) -> bool {
        cfg!(target_os = "linux") && self.with_rw(|_| ()).is_some()
    }

    fn is_rw(rw: &[u64], chunk: usize) -> bool {
        rw.get(chunk / 64)
            .is_some_and(|w| w & (1 << (chunk % 64)) != 0)
    }

    fn set_rw(rw: &mut Vec<u64>, chunk: usize, on: bool) {
        let i = chunk / 64;
        if i >= rw.len() {
            if !on {
                return;
            }
            rw.resize(i + 1, 0);
        }
        if on {
            rw[i] |= 1 << (chunk % 64);
        } else {
            rw[i] &= !(1 << (chunk % 64));
        }
    }

    /// THP mode: makes `[offset, offset + len)` of the heap part read-write (page multiples),
    /// with each 2 MiB group it touches, clamped to the heap part, when one of its chunks is not
    /// read-write yet; no call when all are. If the group call fails, the asked range alone.
    pub(crate) fn commit(&mut self, offset: usize, len: usize) -> std::io::Result<()> {
        use crate::layout::PAGE_SIZE;
        debug_assert!(self.is_huge() && len > 0);
        let (first, last) = (offset / PAGE_SIZE, (offset + len - 1) / PAGE_SIZE);
        if self
            .with_rw(|rw| (first..=last).all(|c| Self::is_rw(rw, c)))
            .unwrap_or(false)
        {
            return Ok(());
        }
        let heap = self.cage.heap();
        let (base, size) = (heap.base(), heap.size());
        let start = ((base + offset) & !(GROUP - 1)).max(base) - base;
        let end = ((base + offset + len).next_multiple_of(GROUP) - base).min(size);
        if heap.commit(start, end - start).is_ok() {
            // `base` and `size` are chunk multiples, so the groups hold whole chunks.
            self.with_rw(|rw| {
                for c in start / PAGE_SIZE..end / PAGE_SIZE {
                    Self::set_rw(rw, c, true);
                }
            });
            return Ok(());
        }
        heap.commit(offset, len)
    }

    /// THP mode: `[offset, offset + len)` was decommitted (a fresh inaccessible mapping): its
    /// chunks are not read-write any more (a chunk with any page in the range), and the range
    /// gets the hint again.
    pub(crate) fn decommitted(&mut self, offset: usize, len: usize) {
        use crate::layout::PAGE_SIZE;
        debug_assert!(self.is_huge() && len > 0);
        self.with_rw(|rw| {
            for c in offset / PAGE_SIZE..=(offset + len - 1) / PAGE_SIZE {
                Self::set_rw(rw, c, false);
            }
        });
        #[cfg(target_os = "linux")]
        {
            let _ = self.cage.heap().advise_huge(offset, len);
        }
    }

    /// Tests: whether chunk `chunk` is read-write at the OS by a group commit.
    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn chunk_is_rw(&self, chunk: usize) -> bool {
        self.with_rw(|rw| Self::is_rw(rw, chunk)).unwrap_or(false)
    }
}

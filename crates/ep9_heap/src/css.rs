//! Conservative scan of the native stack (H10, 03-gc §2).
//!
//! ```text
//! Heap::collect --> ep9_platform::with_spilled_registers (callee-saved regs pushed)
//!                     --> scan [sp, stack high) word by word
//!                           word in the used heap range?  (one subtract, one compare)
//!                             find_cell(w)      interior pointers via the VO bitmap / chunk table
//!                             find_cell(w - 1)  end rule: a one-past-end pointer keeps its cell
//!                           --> mark (pinned for this GC: S0-S2 never move cells)
//! ```
//!
//! - NaN-boxed values need no untagging: a cell `Value` is the raw address, and encoded
//!   doubles start at 2^49, above the cage (probe S6).
//! - A stale word can keep a dead cell. That is the price of conservative roots; the stress test
//!   counts such cells as "conservatively retained". `[sp, stack high)` holds no dead frame, but a
//!   live frame has holes (padding, unused spill slots, Win64 home space) that keep what an earlier
//!   frame left there, or a part of it: one byte written over an old pointer names the cell before.
//! - Often that lasts one cycle. But when a program goes through the same frames in each round,
//!   each GC can find the word again. If its cell is a node of a linked structure, each node that
//!   is linked later stays alive too, and the heap grows without a bound (splay on Win64).
//! - So a budget GC does not run inside such frames: it waits for a poll of the owner of the stack,
//!   who clears the dead stack first ([`Heap::gc_asked`](crate::Heap::gc_asked),
//!   `ep9_platform::stack_clear`; `sanitizeStackForVM` is the same idea in JSC). Not cleared: a
//!   hole of a frame that is live at the poll, and a callee-saved register that nobody writes.
//! - Not built under Miri: Miri cannot run the spill trampoline or read raw stack words.

use crate::cell::CellPtr;
use crate::trace::Tracer;

/// Scans `[lo, hi)` and marks every cell a word points into (or one past).
/// Returns the number of words read.
///
/// # Safety
/// `[lo, hi)` is readable memory of the current thread's stack, and `lo` is 8-aligned.
pub(crate) unsafe fn scan_range(
    t: &mut Tracer<'_>,
    lo: usize,
    hi: usize,
    mut log: Option<&mut Vec<CellPtr>>,
) -> usize {
    debug_assert!(lo.is_multiple_of(8) && lo <= hi);
    let mem = t.mem();
    let mut p = lo;
    let mut words = 0;
    while p + 8 <= hi {
        // SAFETY: `p` is 8-aligned and inside the readable range (caller contract).
        // `load_word` is an asm load, so reading uninitialized or borrowed stack slots is
        // not a Rust-level read.
        let w = unsafe { ep9_platform::load_word(p) };
        if mem.in_use_range(w) || mem.in_use_range(w.wrapping_sub(1)) {
            t.mark_conservative(w, log.as_deref_mut());
        }
        p += 8;
        words += 1;
    }
    words
}

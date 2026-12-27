//! Copies of long runs of words that the GC can see (`abi/dense.rs`).
//!
//! Each word is one Relaxed load and one Relaxed store (H11: every access of a heap slot is atomic). LLVM makes no
//! pairs and no vectors of them, so the loops have 8 words in a step.
//!
//! Both are functions of their own: inside a long function the loop has too few registers, and then it reads its
//! addresses from the stack at each step.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// The words per step.
const STEP: usize = 8;

/// The runs above this length are worth the call.
pub(crate) const LONG: usize = 16;

/// Copies the `n` words from `src` on to `dst`, ascending. The runs can share words if `dst` is not above `src`.
///
/// # Safety
/// Both runs are inside live cells and 8-byte aligned, and no word of them needs a barrier. If the runs share a
/// word, `dst` is at most `src`.
#[inline(never)]
pub(crate) unsafe fn up(src: *const AtomicU64, dst: *const AtomicU64, n: usize) {
    let whole = n - n % STEP;
    if whole > 0 {
        // SAFETY: `whole` words, a multiple of `STEP` above 0, are inside both runs (caller contract).
        unsafe { up_steps(src, dst, whole) };
    }
    for i in whole..n {
        // SAFETY: `i` is below `n` (caller contract).
        unsafe { (*dst.add(i)).store((*src.add(i)).load(Relaxed), Relaxed) };
    }
}

/// As [`up`], descending: the runs can share words if `dst` is not below `src`.
///
/// # Safety
/// As [`up`], but if the runs share a word, `dst` is at least `src`.
#[inline(never)]
pub(crate) unsafe fn down(src: *const AtomicU64, dst: *const AtomicU64, n: usize) {
    let whole = n - n % STEP;
    for i in (whole..n).rev() {
        // SAFETY: `i` is below `n` (caller contract).
        unsafe { (*dst.add(i)).store((*src.add(i)).load(Relaxed), Relaxed) };
    }
    if whole > 0 {
        // SAFETY: as in `up`.
        unsafe { down_steps(src, dst, whole) };
    }
}

/// The four words from `i` on: all loads come before the stores.
///
/// # Safety
/// The words `i..i + 4` are inside both runs of [`up`].
#[inline(always)]
unsafe fn four(src: *const AtomicU64, dst: *const AtomicU64, i: usize) {
    // SAFETY: caller contract; each access is a Relaxed atomic of an aligned word of a live cell.
    unsafe {
        let w = [0, 1, 2, 3].map(|k| (*src.add(i + k)).load(Relaxed));
        for (k, w) in w.into_iter().enumerate() {
            (*dst.add(i + k)).store(w, Relaxed);
        }
    }
}

/// # Safety
/// As [`up`]; `n` is a multiple of [`STEP`] above 0.
#[inline(always)]
unsafe fn up_steps(src: *const AtomicU64, dst: *const AtomicU64, n: usize) {
    let mut i = 0;
    while i < n {
        // SAFETY: `i + STEP` is at most `n`, a multiple of `STEP` (caller contract).
        unsafe {
            four(src, dst, i);
            four(src, dst, i + 4);
        }
        i += STEP;
    }
}

/// # Safety
/// As [`down`]; `n` is a multiple of [`STEP`] above 0.
#[inline(always)]
unsafe fn down_steps(src: *const AtomicU64, dst: *const AtomicU64, n: usize) {
    let mut i = n;
    while i > 0 {
        i -= STEP;
        // SAFETY: as in `up_steps`.
        unsafe {
            four(src, dst, i + 4);
            four(src, dst, i);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each length around the steps and each distance up and down, against `copy_within`.
    #[test]
    fn a_copy_is_the_one_through_a_buffer() {
        let sizes: &[usize] = if cfg!(miri) {
            &[0, 7, 17]
        } else {
            &[0, 1, 7, 8, 9, 15, 16, 17, 24, 31, 100, 1001]
        };
        for &n in sizes {
            for by in [0, 1, 2, 3, 4, 5, 7, 8, 9, 16, n, n + 1] {
                for upward in [false, true] {
                    let words: Vec<AtomicU64> = (0..(n + by) as u64)
                        .map(|i| AtomicU64::new(i.wrapping_mul(0x9E37_79B9_7F4A_7C15)))
                        .collect();
                    let mut want: Vec<u64> = words.iter().map(|w| w.load(Relaxed)).collect();
                    let (from, to) = if upward { (0, by) } else { (by, 0) };
                    want.copy_within(from..from + n, to);
                    let p = words.as_ptr();
                    // SAFETY: both runs are inside `words`; `up` moves down or not at all, `down` up.
                    unsafe {
                        if upward {
                            down(p.add(from), p.add(to), n);
                        } else {
                            up(p.add(from), p.add(to), n);
                        }
                    }
                    let got: Vec<u64> = words.iter().map(|w| w.load(Relaxed)).collect();
                    assert!(got == want, "{n} words by {by}, upward {upward}");
                }
            }
        }
    }

    /// Two runs that share no word, in both directions of the loop.
    #[test]
    fn a_copy_of_two_blocks() {
        for n in [1, 8, 23, 64] {
            for f in [up, down] {
                let src: Vec<AtomicU64> = (0..n as u64).map(|i| AtomicU64::new(!i)).collect();
                let dst: Vec<AtomicU64> = (0..=n as u64).map(AtomicU64::new).collect();
                // SAFETY: `n` words are inside both blocks.
                unsafe { f(src.as_ptr(), dst.as_ptr(), n) };
                for (i, w) in dst.iter().enumerate() {
                    let want = if i < n { !(i as u64) } else { n as u64 };
                    assert_eq!(w.load(Relaxed), want, "word {i} of {n}");
                }
            }
        }
    }
}

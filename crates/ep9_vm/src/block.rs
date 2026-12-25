//! Copies of blocks of bytes for the bulk methods of Array and TypedArray (`abi/dense.rs`, `abi/typed_bulk.rs`).
//!
//! ```text
//!  x86-64, 2 KiB to 1 MiB, two blocks apart   a loop of 64 bytes per step (SSE2, which each x86-64 CPU has)
//!  everything else                            the copy of the C library
//! ```
//!
//! glibc takes `rep movsb` from 2 or 4 KiB on. On some AMD cores (Zen 3, Zen 4) that instruction is 10 to 20 times
//! slower if the places of the two blocks in their pages are close, as those of two new cells often are. For two
//! blocks that overlap, and from about 1 MiB on, its copy was never slow there and is faster than this loop.

/// The sizes of the loop.
#[cfg(target_arch = "x86_64")]
const LOOP: core::ops::Range<usize> = 2049..1 << 20;

/// `n` bytes from `src` to `dst`, with the result of a copy through a buffer (the blocks can overlap).
///
/// # Safety
/// As `core::ptr::copy`.
#[inline]
pub(crate) unsafe fn copy(src: *const u8, dst: *mut u8, n: usize) {
    #[cfg(target_arch = "x86_64")]
    if LOOP.contains(&n) && src.addr().abs_diff(dst.addr()) >= n {
        // SAFETY: caller contract, and the blocks are apart.
        return unsafe { apart(src, dst, n) };
    }
    // SAFETY: caller contract.
    unsafe { core::ptr::copy(src, dst, n) };
}

/// [`copy`] of two blocks that share no byte.
///
/// # Safety
/// As `core::ptr::copy_nonoverlapping`.
#[cfg(target_arch = "x86_64")]
#[inline(never)]
unsafe fn apart(src: *const u8, dst: *mut u8, n: usize) {
    use core::arch::x86_64::{__m128i, _mm_loadu_si128, _mm_storeu_si128};
    const STEP: usize = 64;
    let whole = n & !(STEP - 1);
    for at in (0..whole).step_by(STEP) {
        // SAFETY: the 64 bytes from `at` on are inside both blocks.
        unsafe {
            let (from, to) = (src.add(at).cast::<__m128i>(), dst.add(at).cast::<__m128i>());
            let v = [0, 1, 2, 3].map(|i| _mm_loadu_si128(from.add(i)));
            for (i, v) in v.into_iter().enumerate() {
                _mm_storeu_si128(to.add(i), v);
            }
        }
    }
    // SAFETY: the rest of both blocks.
    unsafe { core::ptr::copy_nonoverlapping(src.add(whole), dst.add(whole), n - whole) };
}

#[cfg(test)]
mod tests {
    /// Each distance up and down, around the sizes where the loop starts and ends, against `copy_within`.
    #[test]
    fn a_copy_is_the_one_through_a_buffer() {
        let sizes: &[usize] = if cfg!(miri) {
            &[0, 2049, 2130]
        } else {
            &[
                0,
                1,
                64,
                2048,
                2049,
                2111,
                2112,
                2113,
                5000,
                (1 << 20) - 1,
                1 << 20,
            ]
        };
        for &n in sizes {
            for by in [0usize, 1, 7, 8, 16, 63, 64, 700, 4096, 6000, n, n + 1] {
                for up in [false, true] {
                    let mut a: Vec<u8> = (0..n + by).map(|i| (i * 31 + (i >> 8)) as u8).collect();
                    let mut b = a.clone();
                    let (from, to) = if up { (0, by) } else { (by, 0) };
                    b.copy_within(from..from + n, to);
                    let p = a.as_mut_ptr();
                    // SAFETY: both blocks are inside `a`.
                    unsafe { super::copy(p.add(from), p.add(to), n) };
                    assert!(a == b, "{n} bytes by {by}, up {up}");
                }
            }
        }
    }
}

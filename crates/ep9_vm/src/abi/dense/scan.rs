//! The word scan of the dense-Array loops: the first word of a run of element words that
//! equals one of up to 4 patterns ([`first_of`], [`last_of`]). An equal element of `indexOf`,
//! `lastIndexOf` or `includes` is one of a few bit patterns ([`super::Look`]), and so is a hole.
//!
//! | Target | Bodies | How the body is picked |
//! |---|---|---|
//! | x86-64 | AVX2 (8 words per step), SSE2 (4 words; the x86-64 base), scalar | the SEARCH pick of `ep9_platform::simd` (one CPU detection per process) |
//! | aarch64 with `neon` in the build | NEON (8 words), scalar | the same pick |
//! | wasm32 with `simd128` in the build | simd128 (4 words), scalar | the same pick |
//! | other | scalar | - |
//!
//! Each vector body answers "is a match in this step?" and leaves the step at the first yes; the
//! scalar loop then finds the word in it. So no body depends on the byte order, and all give the
//! result of the scalar one. A short run, and the first words of a long one, take the scalar loop
//! with no pick.
//! `EP9_SIMD=search=<body>` forces a body for a test run.
//!
//! Every body is a leaf: no GC point, no call into the VM.

use ep9_heap::Slot;

use crate::string::search::{Kernel, Path};

/// The words of the longest vector step.
const STEP: usize = 8;
/// The words that a scan of a long run tests first, with the scalar loop: a match there costs less
/// than the pick of a body. On aarch64 with NEON (always on in the build), 4 words keeps short hits
/// fast while leaving 96 words (6 full 16-word NEON steps) for 100-element arrays.
const NEAR: usize = if cfg!(all(target_arch = "aarch64", target_feature = "neon")) {
    4
} else {
    8
};
/// The most words that [`last_of`] tests with one forward scan.
const BACK: usize = 64;

/// The index of the first word of `words` that equals one of `pats`.
#[inline(always)]
pub(super) fn first_of<const N: usize>(words: &[Slot], pats: [u64; N]) -> Option<usize> {
    if words.len() < NEAR + STEP {
        return scalar(words, 0, pats);
    }
    let near = words[..NEAR].iter().position(|w| is_one(w, &pats));
    near.or_else(|| first_of_long(&words[NEAR..], pats).map(|i| NEAR + i))
}

/// The index of the last word of `words` that equals one of `pats`: the last [`NEAR`] words with
/// the scalar loop, then [`last_of_long`].
#[inline(always)]
pub(super) fn last_of<const N: usize>(words: &[Slot], pats: [u64; N]) -> Option<usize> {
    let hi = words.len().saturating_sub(NEAR);
    match words[hi..].iter().rposition(|w| is_one(w, &pats)) {
        Some(i) => Some(hi + i),
        None if hi == 0 => None,
        None => last_of_long(&words[..hi], pats),
    }
}

/// [`last_of`] in blocks from the end, each one tested with the forward scan. A block is twice as
/// long as the one before it (up to [`BACK`] words), so a match near the end costs no scan of
/// words that are far from it.
#[inline(never)]
fn last_of_long<const N: usize>(words: &[Slot], pats: [u64; N]) -> Option<usize> {
    let mut hi = words.len();
    let mut block = NEAR;
    while hi > 0 {
        block = (2 * block).min(BACK);
        let lo = hi.saturating_sub(block);
        if let Some(i) = first_of_long(&words[lo..hi], pats) {
            // A match is in the block, at `lo + i` or after it.
            let last = words[lo + i..hi].iter().rposition(|w| is_one(w, &pats));
            return last.map(|j| lo + i + j);
        }
        hi = lo;
    }
    None
}

#[inline(always)]
fn is_one<const N: usize>(w: &Slot, pats: &[u64; N]) -> bool {
    let w = w.bits();
    pats.iter().fold(false, |hit, &p| hit | (w == p))
}

/// The scalar loop over `words[from..]`: an index into `words`.
#[inline(always)]
fn scalar<const N: usize>(words: &[Slot], from: usize, pats: [u64; N]) -> Option<usize> {
    let i = words[from..].iter().position(|w| is_one(w, &pats))?;
    Some(from + i)
}

/// [`first_of`] with a vector body, for a run of any length. The body gives the start of the step that holds a match, or
/// of the words after the last whole step; the scalar loop goes on from there.
#[inline(never)]
fn first_of_long<const N: usize>(words: &[Slot], pats: [u64; N]) -> Option<usize> {
    let from = match Kernel::detect().path() {
        // SAFETY: the pick gives a body only when the CPU has its features (`Kernel` doc).
        #[cfg(target_arch = "x86_64")]
        Path::Avx2 => unsafe { x86::skip_avx2(words, &pats) },
        // SAFETY: SSE2 is part of the x86-64 base.
        #[cfg(target_arch = "x86_64")]
        Path::Sse2 => unsafe { x86::skip_sse2(words, &pats) },
        // SAFETY: this arm builds only with `neon` on for the whole build.
        #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
        Path::Neon => unsafe { arm::skip_neon(words, &pats) },
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        Path::Simd128 => wasm::skip_simd128(words, &pats),
        _ => 0,
    };
    scalar(words, from, pats)
}

// The bodies read the words with plain vector loads. A word is an atomic (`Slot`) that only the
// mutator thread writes, and that thread is the one that reads here; a GC thread runs only while
// the mutator is stopped. So no write can race with a load.
const _: () = assert!(size_of::<Slot>() == 8 && align_of::<Slot>() == 8);

#[cfg(target_arch = "x86_64")]
mod x86 {
    use core::arch::x86_64::{
        __m128i, __m256i, _mm_and_si128, _mm_cmpeq_epi32, _mm_loadu_si128, _mm_movemask_epi8,
        _mm_or_si128, _mm_set1_epi64x, _mm_setzero_si128, _mm_shuffle_epi32, _mm_storeu_si128,
        _mm256_cmpeq_epi64, _mm256_loadu_si256, _mm256_movemask_epi8, _mm256_or_si256,
        _mm256_permute4x64_epi64, _mm256_set1_epi64x, _mm256_setzero_si256, _mm256_store_si256,
        _mm256_storeu_si256,
    };

    use super::Slot;

    /// SSE2: the start of the first step of 4 words that holds one of `pats`, else of the words
    /// after the last whole step. SSE2 has no 64-bit compare: both halves of a word must match.
    ///
    /// # Safety
    /// The CPU has SSE2 (always true on x86-64).
    #[target_feature(enable = "sse2")]
    pub(super) unsafe fn skip_sse2<const N: usize>(words: &[Slot], pats: &[u64; N]) -> usize {
        let mut v = [_mm_setzero_si128(); N];
        for (x, &p) in v.iter_mut().zip(pats) {
            *x = _mm_set1_epi64x(p as i64);
        }
        let p = words.as_ptr().cast::<__m128i>();
        let mut i = 0;
        while i + 4 <= words.len() {
            // SAFETY: the words i..i + 4 are inside `words`.
            let (a, b) = unsafe {
                (
                    _mm_loadu_si128(p.add(i / 2)),
                    _mm_loadu_si128(p.add(i / 2 + 1)),
                )
            };
            let mut m = _mm_setzero_si128();
            for x in v {
                let (e, f) = (_mm_cmpeq_epi32(a, x), _mm_cmpeq_epi32(b, x));
                let e = _mm_and_si128(e, _mm_shuffle_epi32::<0b10_11_00_01>(e));
                let f = _mm_and_si128(f, _mm_shuffle_epi32::<0b10_11_00_01>(f));
                m = _mm_or_si128(m, _mm_or_si128(e, f));
            }
            if _mm_movemask_epi8(m) != 0 {
                break;
            }
            i += 4;
        }
        i
    }

    /// AVX2: [`skip_sse2`] with steps of 8 words.
    ///
    /// # Safety
    /// The CPU has AVX2 (`is_x86_feature_detected!("avx2")`).
    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn skip_avx2<const N: usize>(words: &[Slot], pats: &[u64; N]) -> usize {
        let mut v = [_mm256_setzero_si256(); N];
        for (x, &p) in v.iter_mut().zip(pats) {
            *x = _mm256_set1_epi64x(p as i64);
        }
        let p = words.as_ptr().cast::<__m256i>();
        let mut i = 0;
        while i + 8 <= words.len() {
            // SAFETY: the words i..i + 8 are inside `words`.
            let (a, b) = unsafe {
                (
                    _mm256_loadu_si256(p.add(i / 4)),
                    _mm256_loadu_si256(p.add(i / 4 + 1)),
                )
            };
            let mut m = _mm256_setzero_si256();
            for x in v {
                let e = _mm256_or_si256(_mm256_cmpeq_epi64(a, x), _mm256_cmpeq_epi64(b, x));
                m = _mm256_or_si256(m, e);
            }
            if _mm256_movemask_epi8(m) != 0 {
                break;
            }
            i += 8;
        }
        i
    }

    /// AVX2: copies `n` 64-bit words ascending from `src` to `dst` (safe when `dst <= src` or
    /// disjoint). Aligns `dst` to 32 bytes before a 256 B/step (8 YMM) loop so every 256-bit store
    /// avoids 64 B cache-line splits on Zen 3/4 and loads stay 256 B ahead of stores.
    ///
    /// # Safety
    /// The CPU has AVX2, both ranges of `n` words are valid and 8-byte aligned, no concurrent
    /// writer/reader accesses `dst`, and if ranges overlap then `dst <= src`.
    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn copy_up_avx2(src: *const u64, dst: *mut u64, n: usize) {
        debug_assert_eq!(dst.addr() & 7, 0);
        let mut i = 0;
        if n >= 20 {
            let lead = (4usize.wrapping_sub((dst.addr() >> 3) & 3)) & 3;
            if lead == 2 {
                // SAFETY: `n >= 20`, so words `0..2` lie in both ranges.
                unsafe {
                    let v = _mm_loadu_si128(src.cast::<__m128i>());
                    _mm_storeu_si128(dst.cast::<__m128i>(), v);
                }
                i = 2;
            } else {
                while i < lead {
                    // SAFETY: `i < lead < 4 <= n`.
                    unsafe { dst.add(i).write(src.add(i).read()) };
                    i += 1;
                }
            }
            // SAFETY: `dst.add(i)` is 32-byte aligned after copying `lead` words.
            debug_assert_eq!(unsafe { dst.add(i) }.addr() & 31, 0);
            while i + 32 <= n {
                // SAFETY: words `i..i + 32` lie in both ranges and `d` is 32-byte aligned.
                unsafe {
                    let s = src.add(i).cast::<__m256i>();
                    let d = dst.add(i).cast::<__m256i>();
                    let v0 = _mm256_loadu_si256(s);
                    let v1 = _mm256_loadu_si256(s.add(1));
                    let v2 = _mm256_loadu_si256(s.add(2));
                    let v3 = _mm256_loadu_si256(s.add(3));
                    let v4 = _mm256_loadu_si256(s.add(4));
                    let v5 = _mm256_loadu_si256(s.add(5));
                    let v6 = _mm256_loadu_si256(s.add(6));
                    let v7 = _mm256_loadu_si256(s.add(7));
                    _mm256_store_si256(d, v0);
                    _mm256_store_si256(d.add(1), v1);
                    _mm256_store_si256(d.add(2), v2);
                    _mm256_store_si256(d.add(3), v3);
                    _mm256_store_si256(d.add(4), v4);
                    _mm256_store_si256(d.add(5), v5);
                    _mm256_store_si256(d.add(6), v6);
                    _mm256_store_si256(d.add(7), v7);
                }
                i += 32;
            }
            if i + 16 <= n {
                // SAFETY: words `i..i + 16` lie in both ranges and `d` is 32-byte aligned.
                unsafe {
                    let s = src.add(i).cast::<__m256i>();
                    let d = dst.add(i).cast::<__m256i>();
                    let v0 = _mm256_loadu_si256(s);
                    let v1 = _mm256_loadu_si256(s.add(1));
                    let v2 = _mm256_loadu_si256(s.add(2));
                    let v3 = _mm256_loadu_si256(s.add(3));
                    _mm256_store_si256(d, v0);
                    _mm256_store_si256(d.add(1), v1);
                    _mm256_store_si256(d.add(2), v2);
                    _mm256_store_si256(d.add(3), v3);
                }
                i += 16;
            }
        }
        while i + 4 <= n {
            // SAFETY: words `i..i + 4` lie in both ranges (caller contract).
            unsafe {
                let v = _mm256_loadu_si256(src.add(i).cast::<__m256i>());
                _mm256_storeu_si256(dst.add(i).cast::<__m256i>(), v);
            }
            i += 4;
        }
        while i < n {
            // SAFETY: word `i` lies in both ranges (caller contract).
            unsafe { dst.add(i).write(src.add(i).read()) };
            i += 1;
        }
    }

    /// AVX2: copies `n` 64-bit words descending from `src` to `dst` (safe when `dst >= src` or
    /// disjoint). Aligns `dst` to 32 bytes before a 256 B/step (8 YMM) loop.
    ///
    /// # Safety
    /// As [`copy_up_avx2`], with `dst >= src` when ranges overlap.
    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn move_down_avx2(src: *const u64, dst: *mut u64, n: usize) {
        debug_assert_eq!(dst.addr() & 7, 0);
        let mut i = n;
        if i >= 20 {
            // SAFETY: `dst.add(i)` is one past the range.
            let trail = (unsafe { dst.add(i) }.addr() >> 3) & 3;
            if trail == 2 {
                i -= 2;
                // SAFETY: words `i..i + 2` lie in both ranges.
                unsafe {
                    let v = _mm_loadu_si128(src.add(i).cast::<__m128i>());
                    _mm_storeu_si128(dst.add(i).cast::<__m128i>(), v);
                }
            } else {
                for _ in 0..trail {
                    i -= 1;
                    // SAFETY: word `i` lies in both ranges.
                    unsafe { dst.add(i).write(src.add(i).read()) };
                }
            }
            // SAFETY: `dst.add(i)` is 32-byte aligned after copying `trail` words.
            debug_assert_eq!(unsafe { dst.add(i) }.addr() & 31, 0);
            while i >= 32 {
                i -= 32;
                // SAFETY: words `i..i + 32` lie in both ranges and `d` is 32-byte aligned.
                unsafe {
                    let s = src.add(i).cast::<__m256i>();
                    let d = dst.add(i).cast::<__m256i>();
                    let v0 = _mm256_loadu_si256(s);
                    let v1 = _mm256_loadu_si256(s.add(1));
                    let v2 = _mm256_loadu_si256(s.add(2));
                    let v3 = _mm256_loadu_si256(s.add(3));
                    let v4 = _mm256_loadu_si256(s.add(4));
                    let v5 = _mm256_loadu_si256(s.add(5));
                    let v6 = _mm256_loadu_si256(s.add(6));
                    let v7 = _mm256_loadu_si256(s.add(7));
                    _mm256_store_si256(d, v0);
                    _mm256_store_si256(d.add(1), v1);
                    _mm256_store_si256(d.add(2), v2);
                    _mm256_store_si256(d.add(3), v3);
                    _mm256_store_si256(d.add(4), v4);
                    _mm256_store_si256(d.add(5), v5);
                    _mm256_store_si256(d.add(6), v6);
                    _mm256_store_si256(d.add(7), v7);
                }
            }
            if i >= 16 {
                i -= 16;
                // SAFETY: words `i..i + 16` lie in both ranges and `d` is 32-byte aligned.
                unsafe {
                    let s = src.add(i).cast::<__m256i>();
                    let d = dst.add(i).cast::<__m256i>();
                    let v0 = _mm256_loadu_si256(s);
                    let v1 = _mm256_loadu_si256(s.add(1));
                    let v2 = _mm256_loadu_si256(s.add(2));
                    let v3 = _mm256_loadu_si256(s.add(3));
                    _mm256_store_si256(d, v0);
                    _mm256_store_si256(d.add(1), v1);
                    _mm256_store_si256(d.add(2), v2);
                    _mm256_store_si256(d.add(3), v3);
                }
            }
        }
        while i >= 4 {
            i -= 4;
            // SAFETY: words `i..i + 4` lie in both ranges (caller contract).
            unsafe {
                let v = _mm256_loadu_si256(src.add(i).cast::<__m256i>());
                _mm256_storeu_si256(dst.add(i).cast::<__m256i>(), v);
            }
        }
        while i > 0 {
            i -= 1;
            // SAFETY: word `i` lies in both ranges (caller contract).
            unsafe { dst.add(i).write(src.add(i).read()) };
        }
    }

    /// AVX2: copies `n` 64-bit words from `src` to `dst` in reverse order (`dst[k] = src[n-1-k]`).
    ///
    /// # Safety
    /// As [`copy_up_avx2`]; the two ranges do not overlap.
    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn copy_rev_avx2(src: *const u64, dst: *mut u64, n: usize) {
        let mut s = n;
        let mut d = 0;
        while s >= 8 {
            s -= 8;
            // SAFETY: `s..s + 8` lies in `src` and `d..d + 8` lies in `dst`.
            unsafe {
                let v0 = _mm256_loadu_si256(src.add(s).cast::<__m256i>());
                let v1 = _mm256_loadu_si256(src.add(s + 4).cast::<__m256i>());
                let r1 = _mm256_permute4x64_epi64::<0b00_01_10_11>(v1);
                let r0 = _mm256_permute4x64_epi64::<0b00_01_10_11>(v0);
                _mm256_storeu_si256(dst.add(d).cast::<__m256i>(), r1);
                _mm256_storeu_si256(dst.add(d + 4).cast::<__m256i>(), r0);
            }
            d += 8;
        }
        while s >= 4 {
            s -= 4;
            // SAFETY: `s..s + 4` lies in `src` and `d..d + 4` lies in `dst`.
            unsafe {
                let v = _mm256_loadu_si256(src.add(s).cast::<__m256i>());
                let r = _mm256_permute4x64_epi64::<0b00_01_10_11>(v);
                _mm256_storeu_si256(dst.add(d).cast::<__m256i>(), r);
            }
            d += 4;
        }
        while s > 0 {
            s -= 1;
            // SAFETY: `s` lies in `src` and `d` lies in `dst`.
            unsafe { dst.add(d).write(src.add(s).read()) };
            d += 1;
        }
    }

    /// SSE2: [`copy_up_avx2`] with 8 words (64 B) per step.
    ///
    /// # Safety
    /// As [`copy_up_avx2`] (SSE2 is part of the x86-64 base).
    #[target_feature(enable = "sse2")]
    pub(super) unsafe fn copy_up_sse2(src: *const u64, dst: *mut u64, n: usize) {
        let mut i = 0;
        while i + 8 <= n {
            // SAFETY: words `i..i + 8` lie in both ranges.
            unsafe {
                let s = src.add(i).cast::<__m128i>();
                let d = dst.add(i).cast::<__m128i>();
                let v0 = _mm_loadu_si128(s);
                let v1 = _mm_loadu_si128(s.add(1));
                let v2 = _mm_loadu_si128(s.add(2));
                let v3 = _mm_loadu_si128(s.add(3));
                _mm_storeu_si128(d, v0);
                _mm_storeu_si128(d.add(1), v1);
                _mm_storeu_si128(d.add(2), v2);
                _mm_storeu_si128(d.add(3), v3);
            }
            i += 8;
        }
        while i + 2 <= n {
            // SAFETY: words `i..i + 2` lie in both ranges.
            unsafe {
                let v = _mm_loadu_si128(src.add(i).cast::<__m128i>());
                _mm_storeu_si128(dst.add(i).cast::<__m128i>(), v);
            }
            i += 2;
        }
        if i < n {
            // SAFETY: word `i` lies in both ranges.
            unsafe { dst.add(i).write(src.add(i).read()) };
        }
    }

    /// SSE2: [`move_down_avx2`] with 8 words (64 B) per step.
    ///
    /// # Safety
    /// As [`move_down_avx2`] (SSE2 is part of the x86-64 base).
    #[target_feature(enable = "sse2")]
    pub(super) unsafe fn move_down_sse2(src: *const u64, dst: *mut u64, n: usize) {
        let mut i = n;
        while i >= 8 {
            i -= 8;
            // SAFETY: words `i..i + 8` lie in both ranges.
            unsafe {
                let s = src.add(i).cast::<__m128i>();
                let d = dst.add(i).cast::<__m128i>();
                let v0 = _mm_loadu_si128(s);
                let v1 = _mm_loadu_si128(s.add(1));
                let v2 = _mm_loadu_si128(s.add(2));
                let v3 = _mm_loadu_si128(s.add(3));
                _mm_storeu_si128(d, v0);
                _mm_storeu_si128(d.add(1), v1);
                _mm_storeu_si128(d.add(2), v2);
                _mm_storeu_si128(d.add(3), v3);
            }
        }
        while i >= 2 {
            i -= 2;
            // SAFETY: words `i..i + 2` lie in both ranges.
            unsafe {
                let v = _mm_loadu_si128(src.add(i).cast::<__m128i>());
                _mm_storeu_si128(dst.add(i).cast::<__m128i>(), v);
            }
        }
        if i > 0 {
            // SAFETY: word 0 lies in both ranges.
            unsafe { dst.write(src.read()) };
        }
    }

    /// SSE2: [`copy_rev_avx2`] with 8 words (64 B) per step.
    ///
    /// # Safety
    /// As [`copy_rev_avx2`] (SSE2 is part of the x86-64 base).
    #[target_feature(enable = "sse2")]
    pub(super) unsafe fn copy_rev_sse2(src: *const u64, dst: *mut u64, n: usize) {
        let mut s = n;
        let mut d = 0;
        while s >= 8 {
            s -= 8;
            // SAFETY: `s..s + 8` lies in `src` and `d..d + 8` lies in `dst`.
            unsafe {
                let sp = src.add(s).cast::<__m128i>();
                let dp = dst.add(d).cast::<__m128i>();
                let v0 = _mm_loadu_si128(sp);
                let v1 = _mm_loadu_si128(sp.add(1));
                let v2 = _mm_loadu_si128(sp.add(2));
                let v3 = _mm_loadu_si128(sp.add(3));
                _mm_storeu_si128(dp, _mm_shuffle_epi32::<0b01_00_11_10>(v3));
                _mm_storeu_si128(dp.add(1), _mm_shuffle_epi32::<0b01_00_11_10>(v2));
                _mm_storeu_si128(dp.add(2), _mm_shuffle_epi32::<0b01_00_11_10>(v1));
                _mm_storeu_si128(dp.add(3), _mm_shuffle_epi32::<0b01_00_11_10>(v0));
            }
            d += 8;
        }
        while s >= 2 {
            s -= 2;
            // SAFETY: `s..s + 2` lies in `src` and `d..d + 2` lies in `dst`.
            unsafe {
                let v = _mm_loadu_si128(src.add(s).cast::<__m128i>());
                _mm_storeu_si128(
                    dst.add(d).cast::<__m128i>(),
                    _mm_shuffle_epi32::<0b01_00_11_10>(v),
                );
            }
            d += 2;
        }
        if s > 0 {
            // SAFETY: word 0 lies in `src` and word `d` lies in `dst`.
            unsafe { dst.add(d).write(src.read()) };
        }
    }
}

#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
mod arm {
    use core::arch::aarch64::{
        uint64x2_t, vceqq_u64, vcombine_u64, vdupq_n_u64, vget_high_u64, vget_lane_u64,
        vget_low_u64, vld1q_u64, vmovn_u64, vorrq_u64, vreinterpret_u64_u32, vst1q_u64,
    };

    use super::Slot;

    /// Non-zero if either 64-bit lane of the compare mask `m` is all-ones (`xtn` + `fmov`, no
    /// cross-lane `umaxv`).
    #[inline(always)]
    unsafe fn any_lane(m: uint64x2_t) -> bool {
        // SAFETY: the module builds only with `neon` enabled for the whole target.
        unsafe { vget_lane_u64::<0>(vreinterpret_u64_u32(vmovn_u64(m))) != 0 }
    }

    /// NEON: the start of the first step of 8 words that holds one of `pats`, else of the words
    /// after the last whole step. Unrolled 2x (16 words / 128 B per check) to halve reduction and
    /// branch latency on Neoverse-N2 and Apple Silicon.
    ///
    /// # Safety
    /// The CPU has NEON (the module builds only with `neon` on for the whole build).
    #[inline(always)]
    pub(super) unsafe fn skip_neon<const N: usize>(words: &[Slot], pats: &[u64; N]) -> usize {
        // SAFETY: NEON is enabled for the whole target (`cfg(target_feature = "neon")`).
        let mut v = [unsafe { vdupq_n_u64(0) }; N];
        for (x, &p) in v.iter_mut().zip(pats) {
            // SAFETY: NEON is enabled for the whole target.
            *x = unsafe { vdupq_n_u64(p) };
        }
        let p = words.as_ptr().cast::<u64>();
        let len = words.len();
        let mut i = 0;
        while i + 16 <= len {
            // SAFETY: the words i..i + 16 are inside `words`, and NEON is enabled for the target.
            unsafe {
                let (a0, b0, c0, d0, a1, b1, c1, d1) = (
                    vld1q_u64(p.add(i)),
                    vld1q_u64(p.add(i + 2)),
                    vld1q_u64(p.add(i + 4)),
                    vld1q_u64(p.add(i + 6)),
                    vld1q_u64(p.add(i + 8)),
                    vld1q_u64(p.add(i + 10)),
                    vld1q_u64(p.add(i + 12)),
                    vld1q_u64(p.add(i + 14)),
                );
                let (mut m0, mut m1) = (vdupq_n_u64(0), vdupq_n_u64(0));
                for x in v {
                    let e0 = vorrq_u64(vceqq_u64(a0, x), vceqq_u64(b0, x));
                    let f0 = vorrq_u64(vceqq_u64(c0, x), vceqq_u64(d0, x));
                    m0 = vorrq_u64(m0, vorrq_u64(e0, f0));
                    let e1 = vorrq_u64(vceqq_u64(a1, x), vceqq_u64(b1, x));
                    let f1 = vorrq_u64(vceqq_u64(c1, x), vceqq_u64(d1, x));
                    m1 = vorrq_u64(m1, vorrq_u64(e1, f1));
                }
                if any_lane(vorrq_u64(m0, m1)) {
                    if !any_lane(m0) {
                        i += 8;
                    }
                    return i;
                }
            }
            i += 16;
        }
        if i + 8 <= len {
            // SAFETY: the words i..i + 8 are inside `words`, and NEON is enabled for the target.
            unsafe {
                let (a, b, c, d) = (
                    vld1q_u64(p.add(i)),
                    vld1q_u64(p.add(i + 2)),
                    vld1q_u64(p.add(i + 4)),
                    vld1q_u64(p.add(i + 6)),
                );
                let mut m = vdupq_n_u64(0);
                for x in v {
                    let e = vorrq_u64(vceqq_u64(a, x), vceqq_u64(b, x));
                    let f = vorrq_u64(vceqq_u64(c, x), vceqq_u64(d, x));
                    m = vorrq_u64(m, vorrq_u64(e, f));
                }
                if any_lane(m) {
                    return i;
                }
            }
            i += 8;
        }
        i
    }

    /// NEON: copies `n` 64-bit words ascending from `src` to `dst` (safe when `dst <= src` or
    /// disjoint). Software-pipelined 64 B/step (preloads 32 B ahead so loads and stores execute
    /// concurrently on Neoverse-N2's dual load/store pipes with zero PLT overhead).
    ///
    /// # Safety
    /// NEON is enabled for the target, both ranges of `n` words are valid and 8-byte aligned, no
    /// concurrent writer/reader accesses `dst`, and if ranges overlap then `dst <= src`.
    #[inline(always)]
    pub(super) unsafe fn copy_up_neon(src: *const u64, dst: *mut u64, n: usize) {
        let mut i = 0;
        if n >= 12 {
            // SAFETY: `n >= 12`, so words `0..4` lie in `src`.
            let (mut p0, mut p1) = unsafe { (vld1q_u64(src), vld1q_u64(src.add(2))) };
            while i + 12 <= n {
                // SAFETY: words `i..i + 12` lie in both ranges; since `dst <= src`, storing
                // `dst[i..i+4]` after loading `src[i+4..i+8]` never clobbers unread source words.
                unsafe {
                    let q0 = vld1q_u64(src.add(i + 4));
                    let q1 = vld1q_u64(src.add(i + 6));
                    vst1q_u64(dst.add(i), p0);
                    vst1q_u64(dst.add(i + 2), p1);
                    p0 = vld1q_u64(src.add(i + 8));
                    p1 = vld1q_u64(src.add(i + 10));
                    vst1q_u64(dst.add(i + 4), q0);
                    vst1q_u64(dst.add(i + 6), q1);
                }
                i += 8;
            }
            // SAFETY: `i + 4 <= n` holds at exit (`n >= 12` and loop advanced by 8 while `i + 12 <= n`).
            unsafe {
                vst1q_u64(dst.add(i), p0);
                vst1q_u64(dst.add(i + 2), p1);
            }
            i += 4;
        }
        while i + 2 <= n {
            // SAFETY: words `i..i + 2` lie in both ranges.
            unsafe {
                let v = vld1q_u64(src.add(i));
                vst1q_u64(dst.add(i), v);
            }
            i += 2;
        }
        if i < n {
            // SAFETY: word `i` lies in both ranges.
            unsafe { dst.add(i).write(src.add(i).read()) };
        }
    }

    /// NEON: copies `n` 64-bit words descending from `src` to `dst` (safe when `dst >= src` or
    /// disjoint). Software-pipelined 64 B/step mirror of [`copy_up_neon`].
    ///
    /// # Safety
    /// As [`copy_up_neon`], with `dst >= src` when ranges overlap.
    #[inline(always)]
    pub(super) unsafe fn move_down_neon(src: *const u64, dst: *mut u64, n: usize) {
        let mut i = n;
        if i >= 12 {
            // SAFETY: `i >= 12`, so words `i - 4..i` lie in `src`.
            let (mut p0, mut p1) =
                unsafe { (vld1q_u64(src.add(i - 4)), vld1q_u64(src.add(i - 2))) };
            while i >= 12 {
                // SAFETY: words `i - 12..i` lie in both ranges; since `dst >= src`, storing
                // `dst[i-4..i]` after loading `src[i-8..i-4]` never clobbers unread source words.
                unsafe {
                    let q0 = vld1q_u64(src.add(i - 8));
                    let q1 = vld1q_u64(src.add(i - 6));
                    vst1q_u64(dst.add(i - 4), p0);
                    vst1q_u64(dst.add(i - 2), p1);
                    p0 = vld1q_u64(src.add(i - 12));
                    p1 = vld1q_u64(src.add(i - 10));
                    vst1q_u64(dst.add(i - 8), q0);
                    vst1q_u64(dst.add(i - 6), q1);
                }
                i -= 8;
            }
            // SAFETY: `i >= 4` holds at exit.
            unsafe {
                vst1q_u64(dst.add(i - 4), p0);
                vst1q_u64(dst.add(i - 2), p1);
            }
            i -= 4;
        }
        while i >= 2 {
            i -= 2;
            // SAFETY: words `i..i + 2` lie in both ranges.
            unsafe {
                let v = vld1q_u64(src.add(i));
                vst1q_u64(dst.add(i), v);
            }
        }
        if i > 0 {
            // SAFETY: word 0 lies in both ranges.
            unsafe { dst.write(src.read()) };
        }
    }

    /// NEON: copies `n` 64-bit words from `src` to `dst` in reverse order (`dst[k] = src[n-1-k]`).
    ///
    /// # Safety
    /// NEON is enabled for the target, both ranges of `n` words are valid and 8-byte aligned, no
    /// concurrent writer/reader accesses `dst`, and the two ranges do not overlap.
    #[inline(always)]
    pub(super) unsafe fn copy_rev_neon(src: *const u64, dst: *mut u64, n: usize) {
        let mut s = n;
        let mut d = 0;
        while s >= 8 {
            s -= 8;
            // SAFETY: `s..s + 8` lies in `src` and `d..d + 8` lies in `dst`.
            unsafe {
                let v0 = vld1q_u64(src.add(s));
                let v1 = vld1q_u64(src.add(s + 2));
                let v2 = vld1q_u64(src.add(s + 4));
                let v3 = vld1q_u64(src.add(s + 6));
                let r3 = vcombine_u64(vget_high_u64(v3), vget_low_u64(v3));
                let r2 = vcombine_u64(vget_high_u64(v2), vget_low_u64(v2));
                let r1 = vcombine_u64(vget_high_u64(v1), vget_low_u64(v1));
                let r0 = vcombine_u64(vget_high_u64(v0), vget_low_u64(v0));
                vst1q_u64(dst.add(d), r3);
                vst1q_u64(dst.add(d + 2), r2);
                vst1q_u64(dst.add(d + 4), r1);
                vst1q_u64(dst.add(d + 6), r0);
            }
            d += 8;
        }
        while s >= 2 {
            s -= 2;
            // SAFETY: `s..s + 2` lies in `src` and `d..d + 2` lies in `dst`.
            unsafe {
                let v = vld1q_u64(src.add(s));
                let r = vcombine_u64(vget_high_u64(v), vget_low_u64(v));
                vst1q_u64(dst.add(d), r);
            }
            d += 2;
        }
        if s > 0 {
            // SAFETY: word 0 lies in `src` and word `d` lies in `dst`.
            unsafe { dst.add(d).write(src.read()) };
        }
    }
}

/// Copies `n` 64-bit words between disjoint ranges using the detected SIMD body (falls back to
/// the atomic word loop under Miri or `EP9_SIMD=search=scalar`). On x86-64 uses aligned 256 B/step
/// AVX2/SSE2 to avoid AMD Zen 3 `rep movsb` 4K-aliasing on freshly allocated disjoint cells
/// (`block.rs`); on aarch64 uses inline software-pipelined NEON (zero PLT call overhead).
///
/// # Safety
/// Both ranges of `n` words are inside distinct live cells and 8-byte aligned, no write barrier is
/// needed, and no concurrent marker is accessing `dst` (`dst` is a brand-new unpublished cell or
/// the GC barrier threshold is below `MARKING`).
#[inline(always)]
pub(super) unsafe fn copy_disjoint(
    src: *const std::sync::atomic::AtomicU64,
    dst: *mut std::sync::atomic::AtomicU64,
    n: usize,
) {
    #[cfg(not(miri))]
    {
        match Kernel::detect().path() {
            // SAFETY: caller contract; CPU has AVX2 (`Kernel::detect`).
            #[cfg(target_arch = "x86_64")]
            Path::Avx2 => return unsafe { x86::copy_up_avx2(src.cast(), dst.cast(), n) },
            // SAFETY: caller contract; SSE2 is part of the x86-64 base.
            #[cfg(target_arch = "x86_64")]
            Path::Sse2 => return unsafe { x86::copy_up_sse2(src.cast(), dst.cast(), n) },
            // SAFETY: caller contract; built with `neon`.
            #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
            Path::Neon => return unsafe { arm::copy_up_neon(src.cast(), dst.cast(), n) },
            _ => {}
        }
    }
    // SAFETY: caller contract.
    unsafe { crate::words::up(src, dst, n) };
}

/// From this many words on a move to higher addresses is `memmove`: its loop from the end is up to 30%
/// faster there than ours on Zen 5 and 10% on Neoverse N2 (glibc). To lower addresses ours is as fast or
/// faster at each size.
#[cfg(all(not(miri), unix))]
const MEMMOVE_UP: usize = 1000;

/// Copies `n` 64-bit words between potentially overlapping ranges in one cell using the detected
/// SIMD body (256 B/step aligned AVX2 on Zen 3 avoids glibc `rep movsb` slowdown on 8 KiB shifts;
/// inline software-pipelined NEON on aarch64 saturates dual load/store pipes with zero PLT call).
/// Falls back to atomic word loops under Miri or `EP9_SIMD=search=scalar`.
///
/// # Safety
/// Both ranges of `n` words are inside the same live cell and 8-byte aligned, no write barrier is
/// needed, and no concurrent marker is accessing the cell (GC barrier threshold below `MARKING`).
#[inline(always)]
pub(super) unsafe fn move_overlap(
    src: *const std::sync::atomic::AtomicU64,
    dst: *mut std::sync::atomic::AtomicU64,
    n: usize,
) {
    let down = (dst as usize) > (src as usize);
    #[cfg(all(not(miri), unix))]
    if down && n >= MEMMOVE_UP {
        // SAFETY: caller contract: the words are plain bytes to this thread, and no other one reads them.
        return unsafe { core::ptr::copy(src.cast::<u64>(), dst.cast::<u64>(), n) };
    }
    #[cfg(not(miri))]
    {
        match Kernel::detect().path() {
            #[cfg(target_arch = "x86_64")]
            Path::Avx2 => {
                return if down {
                    // SAFETY: caller contract; CPU has AVX2 (`Kernel::detect`) and `dst > src`.
                    unsafe { x86::move_down_avx2(src.cast(), dst.cast(), n) }
                } else {
                    // SAFETY: caller contract; CPU has AVX2 (`Kernel::detect`) and `dst <= src`.
                    unsafe { x86::copy_up_avx2(src.cast(), dst.cast(), n) }
                };
            }
            #[cfg(target_arch = "x86_64")]
            Path::Sse2 => {
                return if down {
                    // SAFETY: caller contract; SSE2 is part of x86-64 base and `dst > src`.
                    unsafe { x86::move_down_sse2(src.cast(), dst.cast(), n) }
                } else {
                    // SAFETY: caller contract; SSE2 is part of x86-64 base and `dst <= src`.
                    unsafe { x86::copy_up_sse2(src.cast(), dst.cast(), n) }
                };
            }
            #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
            Path::Neon => {
                return if down {
                    // SAFETY: caller contract; built with `neon` and `dst > src`.
                    unsafe { arm::move_down_neon(src.cast(), dst.cast(), n) }
                } else {
                    // SAFETY: caller contract; built with `neon` and `dst <= src`.
                    unsafe { arm::copy_up_neon(src.cast(), dst.cast(), n) }
                };
            }
            _ => {}
        }
    }
    if !down {
        // SAFETY: caller contract, `dst <= src`.
        unsafe { crate::words::up(src, dst, n) };
    } else {
        // SAFETY: caller contract, `dst > src`.
        unsafe { crate::words::down(src, dst, n) };
    }
}

/// Copies `n` 64-bit words from `src` to `dst` in reverse order (`dst[k] = src[n - 1 - k]`) using
/// the detected SIMD body.
///
/// # Safety
/// As [`copy_disjoint`]; the two ranges do not overlap.
#[inline(always)]
pub(super) unsafe fn copy_rev(
    src: *const std::sync::atomic::AtomicU64,
    dst: *mut std::sync::atomic::AtomicU64,
    n: usize,
) {
    use std::sync::atomic::Ordering::Relaxed;
    #[cfg(not(miri))]
    {
        match Kernel::detect().path() {
            // SAFETY: caller contract; CPU has AVX2 (`Kernel::detect`).
            #[cfg(target_arch = "x86_64")]
            Path::Avx2 => return unsafe { x86::copy_rev_avx2(src.cast(), dst.cast(), n) },
            // SAFETY: caller contract; SSE2 is part of the x86-64 base.
            #[cfg(target_arch = "x86_64")]
            Path::Sse2 => return unsafe { x86::copy_rev_sse2(src.cast(), dst.cast(), n) },
            // SAFETY: caller contract; built with `neon`.
            #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
            Path::Neon => return unsafe { arm::copy_rev_neon(src.cast(), dst.cast(), n) },
            _ => {}
        }
    }
    for i in 0..n {
        // SAFETY: `i` and `n - 1 - i` are inside the `n`-word ranges (caller contract).
        unsafe { (*dst.add(i)).store((*src.add(n - 1 - i)).load(Relaxed), Relaxed) };
    }
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
mod wasm {
    use core::arch::wasm32::{i64x2_eq, i64x2_splat, v128, v128_any_true, v128_load, v128_or};

    use super::Slot;

    /// simd128: the start of the first step of 4 words that holds one of `pats`, else of the
    /// words after the last whole step.
    pub(super) fn skip_simd128<const N: usize>(words: &[Slot], pats: &[u64; N]) -> usize {
        let v = pats.map(|p| i64x2_splat(p as i64));
        let p = words.as_ptr().cast::<v128>();
        let mut i = 0;
        while i + 4 <= words.len() {
            // SAFETY: the words i..i + 4 are inside `words`.
            let (a, b) = unsafe { (v128_load(p.add(i / 2)), v128_load(p.add(i / 2 + 1))) };
            let mut m = i64x2_splat(0);
            for x in v {
                m = v128_or(m, v128_or(i64x2_eq(a, x), i64x2_eq(b, x)));
            }
            if v128_any_true(m) {
                break;
            }
            i += 4;
        }
        i
    }
}

#[cfg(test)]
mod tests {
    use ep9_value::Value;

    use super::*;
    use crate::string::search::with_path;

    /// Words for the scans: valid Values, so a `Slot` may hold them.
    fn word(i: usize) -> u64 {
        Value::int32(i as i32).to_bits()
    }

    fn naive<const N: usize>(words: &[u64], pats: [u64; N]) -> (Option<usize>, Option<usize>) {
        let hit = |w: &u64| pats.contains(w);
        (words.iter().position(hit), words.iter().rposition(hit))
    }

    fn check<const N: usize>(words: &[u64], pats: [u64; N]) {
        // SAFETY: each word is the bits of an int32, a double or an immediate.
        let slots: Vec<Slot> = words
            .iter()
            .map(|&w| Slot::new(unsafe { Value::from_bits_unchecked(w) }))
            .collect();
        for from in 0..slots.len().min(3) {
            let want = naive(&words[from..], pats);
            let got = (
                first_of(&slots[from..], pats),
                last_of(&slots[from..], pats),
            );
            assert_eq!(got, want, "{} words from {from}, {pats:x?}", words.len());
        }
    }

    /// Each body that this CPU has gives the answer of the naive loop: every length around the
    /// steps, a match at each place, 1 to 4 patterns, and words that share one half with a
    /// pattern (the SSE2 body compares halves).
    #[test]
    fn every_body_is_the_naive_loop() {
        let mut bodies = 0;
        for path in Path::ALL {
            let ran = with_path(path, || {
                for len in 0..40usize {
                    let base: Vec<u64> = (0..len).map(|i| word(i + 100)).collect();
                    check(&base, [word(7)]);
                    for at in 0..len {
                        let mut w = base.clone();
                        w[at] = word(7);
                        check(&w, [word(7)]);
                        check(&w, [word(8), word(7)]);
                        check(&w, [word(8), word(9), word(7)]);
                        check(&w, [word(8), word(9), word(10), word(7)]);
                        if at + 3 < len {
                            w[at + 3] = Value::EMPTY.to_bits();
                            check(&w, [word(7), Value::EMPTY.to_bits()]);
                            check(&w, [Value::EMPTY.to_bits()]);
                        }
                    }
                }
                // The high half of int32(1) and the low half of int32(1) in other words.
                let one = word(1);
                let other = [
                    Value::int32(2),
                    Value::double(f64::from_bits(1)),
                    Value::TRUE,
                ];
                for o in other {
                    check(&[o.to_bits(); 17], [one]);
                }
                let long: Vec<u64> = (0..300).map(|i| word(i % 97)).collect();
                check(&long, [word(50), word(3)]);
                check(&long, [word(96)]);
            });
            bodies += usize::from(ran.is_some());
        }
        assert!(bodies >= 2 || cfg!(not(any(target_arch = "aarch64", target_arch = "x86_64"))));
    }

    /// Each SIMD word copy/move/reverse body matches `copy_within` and `.rev()` across all
    /// lengths around step boundaries, all 4 alignment phases mod 32 B, and all overlap distances.
    #[test]
    fn every_copy_body_matches_reference() {
        use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
        let sizes: &[usize] = if cfg!(miri) {
            &[0, 1, 7, 17, 23]
        } else {
            &[
                0, 1, 2, 3, 4, 7, 8, 9, 15, 16, 17, 19, 20, 21, 31, 32, 33, 63, 64, 65, 99, 100,
                999, 1000,
            ]
        };
        for path in Path::ALL {
            with_path(path, || {
                for &n in sizes {
                    for by in [0, 1, 2, 3, 4, 7, 8, 9, 15, 16, 17, n] {
                        for upward in [false, true] {
                            let buf: Vec<AtomicU64> = (0..(n + by) as u64)
                                .map(|i| AtomicU64::new(i.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1))
                                .collect();
                            let mut want: Vec<u64> = buf.iter().map(|w| w.load(Relaxed)).collect();
                            let (from, to) = if upward { (0, by) } else { (by, 0) };
                            want.copy_within(from..from + n, to);
                            let p = buf.as_ptr() as *mut AtomicU64;
                            // SAFETY: both ranges lie in `buf`.
                            unsafe { move_overlap(p.add(from), p.add(to), n) };
                            let got: Vec<u64> = buf.iter().map(|w| w.load(Relaxed)).collect();
                            assert_eq!(got, want, "{path:?} overlap n={n} by={by} up={upward}");
                        }
                    }
                    // Disjoint forward copy across all 4 alignment phases mod 32 B.
                    let src_pad: Vec<AtomicU64> = (0..(n + 4) as u64)
                        .map(|i| AtomicU64::new(i.wrapping_mul(0xD1B5_4A32_D192_ED03) | 1))
                        .collect();
                    for phase in 0..4usize {
                        let dst_pad: Vec<AtomicU64> =
                            (0..(n + 4)).map(|_| AtomicU64::new(0)).collect();
                        // SAFETY: disjoint slices of `n` words inside `src_pad` and `dst_pad`.
                        unsafe {
                            copy_disjoint(
                                src_pad.as_ptr().add(phase),
                                (dst_pad.as_ptr() as *mut AtomicU64).add(phase),
                                n,
                            );
                        }
                        let want: Vec<u64> = src_pad[phase..phase + n]
                            .iter()
                            .map(|w| w.load(Relaxed))
                            .collect();
                        let got: Vec<u64> = dst_pad[phase..phase + n]
                            .iter()
                            .map(|w| w.load(Relaxed))
                            .collect();
                        assert_eq!(got, want, "{path:?} disjoint n={n} phase={phase}");
                    }
                    // Disjoint reverse copy.
                    let src: Vec<AtomicU64> = (0..n as u64)
                        .map(|i| AtomicU64::new(i.wrapping_mul(0xBF58_476D_1CE4_E5B9) ^ 0x55))
                        .collect();
                    let dst: Vec<AtomicU64> = (0..n).map(|_| AtomicU64::new(0)).collect();
                    // SAFETY: disjoint ranges of `n` words.
                    unsafe { copy_rev(src.as_ptr(), dst.as_ptr() as *mut AtomicU64, n) };
                    let want: Vec<u64> = src.iter().rev().map(|w| w.load(Relaxed)).collect();
                    let got: Vec<u64> = dst.iter().map(|w| w.load(Relaxed)).collect();
                    assert_eq!(got, want, "{path:?} rev n={n}");
                }
            });
        }
    }
}

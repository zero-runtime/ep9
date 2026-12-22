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
/// than the pick of a body.
const NEAR: usize = 8;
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
        _mm_or_si128, _mm_set1_epi64x, _mm_setzero_si128, _mm_shuffle_epi32, _mm256_cmpeq_epi64,
        _mm256_loadu_si256, _mm256_movemask_epi8, _mm256_or_si256, _mm256_set1_epi64x,
        _mm256_setzero_si256,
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
}

#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
mod arm {
    use core::arch::aarch64::{
        vceqq_u64, vdupq_n_u64, vld1q_u64, vmaxvq_u32, vorrq_u64, vreinterpretq_u32_u64,
    };

    use super::Slot;

    /// NEON: the start of the first step of 8 words that holds one of `pats`, else of the words
    /// after the last whole step.
    ///
    /// # Safety
    /// The CPU has NEON (the module builds only with `neon` on for the whole build).
    #[target_feature(enable = "neon")]
    pub(super) unsafe fn skip_neon<const N: usize>(words: &[Slot], pats: &[u64; N]) -> usize {
        let mut v = [vdupq_n_u64(0); N];
        for (x, &p) in v.iter_mut().zip(pats) {
            *x = vdupq_n_u64(p);
        }
        let p = words.as_ptr().cast::<u64>();
        let mut i = 0;
        while i + 8 <= words.len() {
            // SAFETY: the words i..i + 8 are inside `words`.
            let (a, b, c, d) = unsafe {
                (
                    vld1q_u64(p.add(i)),
                    vld1q_u64(p.add(i + 2)),
                    vld1q_u64(p.add(i + 4)),
                    vld1q_u64(p.add(i + 6)),
                )
            };
            let mut m = vdupq_n_u64(0);
            for x in v {
                let e = vorrq_u64(vceqq_u64(a, x), vceqq_u64(b, x));
                let f = vorrq_u64(vceqq_u64(c, x), vceqq_u64(d, x));
                m = vorrq_u64(m, vorrq_u64(e, f));
            }
            if vmaxvq_u32(vreinterpretq_u32_u64(m)) != 0 {
                break;
            }
            i += 8;
        }
        i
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
}

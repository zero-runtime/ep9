//! How JSON.parse reads its text (route JSON-SIMD-READ): 8 or 16 code units per step, on the text
//! in place.
//!
//! ```text
//!  text   {"name": "Ann Smith, 24 units long", "score": 1234.56, "note": "a \"b\" c"}
//!                   └── plain_end ───────┘              └ word8           └ copy16
//!  a step  16 units ─> 16 bytes (a unit above 0xFF: 0xFF, which is plain in a string and no part
//!          of a number) ─> one compare per class ─> a mask ─> its lowest set bit
//! ```
//!
//! | Step | What it gives |
//! |---|---|
//! | [`JsonScan::plain_end`] | the end of the plain run of a string: `"`, `\`, a unit below U+0020, or the end of the text |
//! | [`JsonScan::word8`] | 8 units in a u64: the digits of a number |
//! | [`JsonScan::copy16`], [`JsonScan::copy8`] | 16 or 8 units of a string with escapes, written, and the first one that is not plain |
//! | [`JsonScan::stop16`] | the first of 16 units that is not plain |
//!
//! Every step takes an array of the text ([`JsonUnit`] units) or checks its bounds, so no body
//! reads a unit that is not in the text.
//!
//! The read position of the caller waits for the result of a step: load, compare, mask, add. So a
//! step that is full goes on by a constant behind a branch, not by a count that it computes: the
//! branch is predicted, and the next load does not wait.
//!
//! | target | bodies | how the body is picked |
//! |---|---|---|
//! | x86-64 | SSE2 ([`JsonVector`]; the x86-64 base), AVX2 for the rest of a long string, scalar | the JSON-PARSE table of `ep9_platform::simd` |
//! | aarch64 | NEON ([`JsonVector`]), scalar | the same table |
//! | wasm32 | simd128 ([`JsonVector`]), scalar | the same table: `cfg(target_feature = "simd128")` |
//! | other | [`JsonScalar`]: 8 one-byte units in a u64, or one two-byte unit, per step | - |
//!
//! The pick is once per call of JSON.parse ([`json_vector`]), not once per string, and once per long
//! string (AVX2 or not). `EP9_SIMD=json-parse=<body>` forces a body for a test run. Every body is a
//! leaf: no GC point, no call into the VM.
//!
//! Ported for ep9 from simdjson src/generic/stage2/stringparsing.h at
//! e341c8b43861b43de29c48ab65f292d997096953 (v3.10.1; Apache-2.0, `THIRD-PARTY-LICENSE`): the copy of a
//! string that finds its end in the same step. The first stage of simdjson, an index of all tokens, is
//! not here: for the texts of programs it costs more than the white space and the string ends that it
//! finds.
//!
//! The file uses only `core` and `ep9_platform::simd`, so a standalone build of the two proves the
//! wasm32 forms.

use ep9_platform::simd;

/// A code unit of a JSON text: a Latin-1 byte or a UTF-16 code unit.
pub trait JsonUnit: Copy + Eq + Into<u16> + 'static {
    /// True for a UTF-16 unit.
    const WIDE: bool;
    /// The low byte of the unit.
    fn low(self) -> u8;
}

impl JsonUnit for u8 {
    const WIDE: bool = false;
    #[inline(always)]
    fn low(self) -> u8 {
        self
    }
}

impl JsonUnit for u16 {
    const WIDE: bool = true;
    #[inline(always)]
    fn low(self) -> u8 {
        self as u8
    }
}

/// Units per step.
const STEP: usize = 16;

/// A body: how the text is read (module docs). Each method gives the same result in every body.
pub trait JsonScan: Copy + 'static {
    /// The first index at or after `at` (at most the length) whose unit ends the plain run of a
    /// string: `"`, `\` or below U+0020; or the length.
    fn plain_end<U: JsonUnit>(t: &[U], at: usize) -> usize;

    /// The 8 units as bytes, the first one low; a unit above 0xFF is 0xFF.
    fn word8<U: JsonUnit>(t: &[U; 8]) -> u64;

    /// The number of units before the first one that ends a plain run, if one does.
    fn stop16<U: JsonUnit>(t: &[U; 16]) -> Option<usize>;

    /// [`JsonScan::copy16`] of 8 units of a one-byte text, in a u64 in each body: the mask of a word
    /// comes to the integer registers sooner than the one of a vector.
    #[inline(always)]
    fn copy8<U: JsonUnit>(t: &[U; 8], out: &mut [u8; 8]) -> Option<usize> {
        debug_assert!(!U::WIDE);
        let w = JsonScalar::word8(t);
        *out = w.to_le_bytes();
        let m = stops8(w);
        (m != 0).then(|| (m.trailing_zeros() / 8) as usize)
    }

    /// Writes the units to `out` as bytes. The number of units before the first one that ends a
    /// plain run or is above 0xFF, if there is one: so many bytes of `out` are right.
    fn copy16<U: JsonUnit>(t: &[U; 16], out: &mut [u8; 16]) -> Option<usize>;
}

#[inline(always)]
fn ends_run(u: u16) -> bool {
    u < 0x20 || u == 0x22 || u == 0x5C
}

/// The `N` units at `at`, if they are in the text.
#[inline(always)]
fn block<U, const N: usize>(t: &[U], at: usize) -> Option<&[U; N]> {
    t.get(at..)?.first_chunk()
}

const ONES: u64 = 0x0101_0101_0101_0101;
const HIGH: u64 = 0x8080_8080_8080_8080;

/// The marks (the high bit) of the bytes of `x` that end a plain run, right up to the first one: a
/// borrow runs up from a marked byte only. `"` is 0x22 and the units below 0x20 stay below it: with
/// bit 1 the other way round all of them are at most 0x20, and no other one is.
#[inline(always)]
fn stops8(x: u64) -> u64 {
    let low = x ^ (ONES * 2);
    let slash = x ^ (ONES * 0x5C);
    ((low.wrapping_sub(ONES * 0x21) & !low) | (slash.wrapping_sub(ONES) & !slash)) & HIGH
}

/// [`stops8`] of 4 two-byte units: the mark is the high bit of a unit.
#[inline(always)]
fn stops4(t: [u16; 4]) -> u64 {
    const ONES: u64 = 0x0001_0001_0001_0001;
    let [a, b, c, d] = t.map(u64::from);
    let x = a | b << 16 | c << 32 | d << 48;
    let low = x ^ (ONES * 2);
    let slash = x ^ (ONES * 0x5C);
    ((low.wrapping_sub(ONES * 0x21) & !low) | (slash.wrapping_sub(ONES) & !slash)) & (ONES << 15)
}

/// Writes the low bytes of the units of `t` to the first bytes of `out`, which has room for them:
/// true if every unit is at most 0xFF, else `out` has no meaning. Blocks of a fixed size, so the
/// compiler makes vectors of them on each target; the last block overlaps the one before it.
#[inline]
pub(crate) fn narrow(t: &[u16], out: &mut [u8]) -> bool {
    #[inline(always)]
    fn step<const N: usize>(t: &[u16], out: &mut [u8], at: usize) -> u16 {
        let (a, b) = (&t[at..at + N], &mut out[at..at + N]);
        let mut any = 0;
        for (&u, o) in a.iter().zip(b) {
            any |= u;
            *o = u as u8;
        }
        any
    }
    let n = t.len();
    let out = &mut out[..n];
    let mut any = 0;
    if n >= 16 {
        let mut at = 0;
        while at + 16 <= n {
            any |= step::<16>(t, out, at);
            at += 16;
        }
        if at < n {
            any |= step::<16>(t, out, n - 16);
        }
    } else if n >= 8 {
        any = step::<8>(t, out, 0) | step::<8>(t, out, n - 8);
    } else if n >= 4 {
        any = step::<4>(t, out, 0) | step::<4>(t, out, n - 4);
    } else {
        for i in 0..n {
            any |= step::<1>(t, out, i);
        }
    }
    any <= 0xFF
}

/// True if every unit is at most 0xFF: 32 units per step.
pub(crate) fn is_narrow(t: &[u16]) -> bool {
    let (blocks, rest) = t.as_chunks::<32>();
    let any = |b: &[u16]| b.iter().fold(0, |a, &u| a | u) > 0xFF;
    !blocks.iter().any(|b| any(b)) && !any(rest)
}

/// Whether JSON.parse reads its text with [`JsonVector`]: the pick of the JSON-PARSE table.
#[inline]
pub fn json_vector() -> bool {
    simd::json_parse() != simd::JsonParseBody::Scalar
}

/// No vector instruction.
#[derive(Clone, Copy, Debug)]
pub struct JsonScalar;

impl JsonScan for JsonScalar {
    #[inline(always)]
    fn plain_end<U: JsonUnit>(t: &[U], mut at: usize) -> usize {
        if !U::WIDE {
            while let Some(b) = block::<U, 8>(t, at) {
                let m = stops8(Self::word8(b));
                if m != 0 {
                    return at + (m.trailing_zeros() / 8) as usize;
                }
                at += 8;
            }
        }
        while at < t.len() && !ends_run(t[at].into()) {
            at += 1;
        }
        at
    }

    #[inline(always)]
    fn word8<U: JsonUnit>(t: &[U; 8]) -> u64 {
        u64::from_le_bytes(t.map(|u| {
            let v: u16 = u.into();
            if U::WIDE && v > 0xFF { 0xFF } else { u.low() }
        }))
    }

    #[inline(always)]
    fn stop16<U: JsonUnit>(t: &[U; 16]) -> Option<usize> {
        t.iter().position(|&u| ends_run(u.into()))
    }

    #[inline(always)]
    fn copy16<U: JsonUnit>(t: &[U; 16], out: &mut [u8; 16]) -> Option<usize> {
        for (o, &u) in out.iter_mut().zip(t) {
            *o = u.low();
        }
        let ends = |u: u16| ends_run(u) || u > 0xFF;
        t.iter().position(|&u| ends(u.into()))
    }
}

/// A target with no vector body.
#[cfg(not(any(
    target_arch = "x86_64",
    all(
        target_arch = "aarch64",
        target_feature = "neon",
        target_endian = "little"
    ),
    all(target_arch = "wasm32", target_feature = "simd128")
)))]
pub use self::JsonScalar as JsonVector;
/// The vector instructions that every CPU of the target has: SSE2, NEON, or simd128 of the build.
#[cfg(any(
    target_arch = "x86_64",
    all(
        target_arch = "aarch64",
        target_feature = "neon",
        target_endian = "little"
    ),
    all(target_arch = "wasm32", target_feature = "simd128")
))]
pub use vector::JsonVector;

#[cfg(any(
    target_arch = "x86_64",
    all(
        target_arch = "aarch64",
        target_feature = "neon",
        target_endian = "little"
    ),
    all(target_arch = "wasm32", target_feature = "simd128")
))]
pub(crate) mod vector {
    #[cfg(target_arch = "aarch64")]
    use super::arm as arch;
    #[cfg(target_arch = "wasm32")]
    use super::wasm as arch;
    #[cfg(target_arch = "x86_64")]
    use super::x86 as arch;
    #[cfg(target_arch = "x86_64")]
    use ep9_platform::simd;

    use super::{JsonScalar, JsonScan, JsonUnit, STEP, block, stops4, stops8};

    #[derive(Clone, Copy, Debug)]
    pub struct JsonVector;

    /// The place of the first mark of a mask, if it has one.
    #[inline(always)]
    fn first(m: u64) -> Option<usize> {
        (m != 0).then(|| (m.trailing_zeros() >> arch::SHIFT) as usize)
    }

    /// The steps of [`JsonScan::plain_end`] before the call for a long string.
    const NEAR: usize = 8;

    /// Whether [`JsonScan::plain_end`] looks at 2 words of 8 bytes before the first step (8 or 4
    /// units). On aarch64 the mask of a compare comes to the integer registers several cycles later
    /// than a load, and most strings are shorter than two words: names of 2 or 3 two-byte units take
    /// 10% less with the words.
    const WORDS_FIRST: bool = cfg!(target_arch = "aarch64");

    impl JsonScan for JsonVector {
        #[inline(always)]
        fn plain_end<U: JsonUnit>(t: &[U], mut at: usize) -> usize {
            if WORDS_FIRST && !U::WIDE {
                for _ in 0..2 {
                    let Some(b) = block::<U, 8>(t, at) else {
                        return JsonScalar::plain_end(t, at);
                    };
                    let m = stops8(JsonScalar::word8(b));
                    if m != 0 {
                        return at + (m.trailing_zeros() / 8) as usize;
                    }
                    at += 8;
                }
                return next_end(t, at);
            }
            if WORDS_FIRST {
                for _ in 0..2 {
                    let Some(b) = block::<U, 4>(t, at) else {
                        return JsonScalar::plain_end(t, at);
                    };
                    let m = stops4(b.map(Into::into));
                    if m != 0 {
                        return at + (m.trailing_zeros() / 16) as usize;
                    }
                    at += 4;
                }
            }
            near_end(t, at)
        }

        #[inline(always)]
        fn word8<U: JsonUnit>(t: &[U; 8]) -> u64 {
            if U::WIDE {
                arch::word(t)
            } else {
                JsonScalar::word8(t)
            }
        }

        #[inline(always)]
        fn stop16<U: JsonUnit>(t: &[U; 16]) -> Option<usize> {
            first(arch::stops(arch::load(t)))
        }

        #[inline(always)]
        fn copy16<U: JsonUnit>(t: &[U; 16], out: &mut [u8; 16]) -> Option<usize> {
            let v = arch::load(t);
            arch::store(out, v);
            // A byte 0xFF is U+00FF, which is plain, or a unit above it.
            if U::WIDE && arch::has_max(v) {
                return JsonScalar::copy16(t, out);
            }
            first(arch::stops(v))
        }
    }

    /// [`JsonScan::plain_end`] by [`NEAR`] steps, then by the steps for a long string.
    #[inline(always)]
    fn near_end<U: JsonUnit>(t: &[U], mut at: usize) -> usize {
        for _ in 0..NEAR {
            let Some(b) = block::<U, STEP>(t, at) else {
                return JsonScalar::plain_end(t, at);
            };
            if let Some(i) = JsonVector::stop16(b) {
                return at + i;
            }
            at += STEP;
        }
        far_end(t, at)
    }

    /// [`near_end`] out of line, so its vector constants take no register of the caller.
    #[inline(never)]
    fn next_end<U: JsonUnit>(t: &[U], at: usize) -> usize {
        near_end(t, at)
    }

    /// [`JsonScan::plain_end`] of a long string from `at` on: 64 units per step, by the widest body of
    /// the table.
    #[inline(never)]
    fn far_end<U: JsonUnit>(t: &[U], at: usize) -> usize {
        #[cfg(target_arch = "x86_64")]
        if simd::json_parse() == simd::JsonParseBody::Avx2 {
            return far_avx2(t, at);
        }
        far_steps(t, at)
    }

    /// [`far_end`] on a CPU with AVX2.
    #[cfg(target_arch = "x86_64")]
    fn far_avx2<U: JsonUnit>(t: &[U], at: usize) -> usize {
        assert!(simd::has(simd::AVX2));
        // SAFETY: the CPU has AVX2.
        let at = unsafe { arch::skip_avx2(t, at) };
        steps_end(t, at)
    }

    /// [`far_end`] by the vectors of [`JsonVector`].
    fn far_steps<U: JsonUnit>(t: &[U], mut at: usize) -> usize {
        while let Some(b) = block::<U, 64>(t, at) {
            let (steps, _) = b.as_chunks::<STEP>();
            if arch::any4([&steps[0], &steps[1], &steps[2], &steps[3]].map(arch::load)) {
                break;
            }
            at += 64;
        }
        steps_end(t, at)
    }

    /// The steps of 16 from `at` on, then the end of the text.
    fn steps_end<U: JsonUnit>(t: &[U], mut at: usize) -> usize {
        while let Some(b) = block::<U, STEP>(t, at) {
            if let Some(i) = JsonVector::stop16(b) {
                return at + i;
            }
            at += STEP;
        }
        JsonScalar::plain_end(t, at)
    }

    #[cfg(test)]
    pub(crate) type FarEnd<U> = fn(&[U], usize) -> usize;

    /// The bodies for the rest of a long string that this CPU has, by name.
    #[cfg(test)]
    pub(crate) fn far_ends<U: JsonUnit>() -> Vec<(&'static str, FarEnd<U>)> {
        vec![
            ("the pick", far_end),
            ("steps of 64", far_steps),
            #[cfg(target_arch = "x86_64")]
            (
                "avx2",
                if simd::has(simd::AVX2) {
                    far_avx2
                } else {
                    far_end
                },
            ),
        ]
    }
}

#[cfg(target_arch = "x86_64")]
mod x86 {
    use core::arch::x86_64::*;

    use super::{JsonUnit, block};

    /// A mask has one bit per unit.
    pub(super) const SHIFT: u32 = 0;

    // SSE2 is part of the x86-64 base: every call below is safe there.

    #[inline(always)]
    pub(super) fn load<U: JsonUnit>(b: &[U; 16]) -> __m128i {
        let p: *const __m128i = b.as_ptr().cast();
        // SAFETY: 16 units are 1 vector of bytes, or 2 of u16; `loadu` needs no alignment.
        unsafe {
            if U::WIDE {
                _mm_packus_epi16(low(_mm_loadu_si128(p)), low(_mm_loadu_si128(p.add(1))))
            } else {
                _mm_loadu_si128(p)
            }
        }
    }

    /// Each unit, or 0xFF for one above it: `packus` reads its units as signed ones.
    #[inline(always)]
    fn low(v: __m128i) -> __m128i {
        // SAFETY: SSE2.
        unsafe { _mm_sub_epi16(v, _mm_subs_epu16(v, _mm_set1_epi16(0xFF))) }
    }

    #[inline(always)]
    pub(super) fn store(out: &mut [u8; 16], v: __m128i) {
        // SAFETY: 16 bytes.
        unsafe { _mm_storeu_si128(out.as_mut_ptr().cast(), v) }
    }

    #[inline(always)]
    pub(super) fn word<U: JsonUnit>(b: &[U; 8]) -> u64 {
        debug_assert!(U::WIDE);
        // SAFETY: 8 units of 2 bytes.
        unsafe {
            let v = low(_mm_loadu_si128(b.as_ptr().cast()));
            _mm_cvtsi128_si64(_mm_packus_epi16(v, v)) as u64
        }
    }

    #[inline(always)]
    fn eq(v: __m128i, b: u8) -> __m128i {
        // SAFETY: SSE2.
        unsafe { _mm_cmpeq_epi8(v, _mm_set1_epi8(b as i8)) }
    }

    /// The bytes of `v` that are at most `b`.
    #[inline(always)]
    fn at_most(v: __m128i, b: u8) -> __m128i {
        // SAFETY: SSE2.
        unsafe { _mm_cmpeq_epi8(_mm_min_epu8(v, _mm_set1_epi8(b as i8)), v) }
    }

    #[inline(always)]
    fn or(a: __m128i, b: __m128i) -> __m128i {
        // SAFETY: SSE2.
        unsafe { _mm_or_si128(a, b) }
    }

    #[inline(always)]
    fn bits(m: __m128i) -> u64 {
        // SAFETY: SSE2.
        u64::from(unsafe { _mm_movemask_epi8(m) } as u32)
    }

    /// `"` is 0x22 and the units below 0x20 stay below it: with bit 1 the other way round all of them
    /// are at most 0x20, and no other one is.
    #[inline(always)]
    fn ends(v: __m128i) -> __m128i {
        // SAFETY: SSE2.
        let w = unsafe { _mm_xor_si128(v, _mm_set1_epi8(2)) };
        or(at_most(w, 0x20), eq(v, b'\\'))
    }

    #[inline(always)]
    pub(super) fn stops(v: __m128i) -> u64 {
        bits(ends(v))
    }

    #[inline(always)]
    pub(super) fn any4(v: [__m128i; 4]) -> bool {
        let [a, b, c, d] = v.map(ends);
        bits(or(or(a, b), or(c, d))) != 0
    }

    #[inline(always)]
    pub(super) fn has_max(v: __m128i) -> bool {
        bits(eq(v, 0xFF)) != 0
    }

    /// The start of the first 64 units that have a unit that ends a plain run, or of the units
    /// after the last whole 64.
    ///
    /// # Safety
    /// The CPU has AVX2.
    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn skip_avx2<U: JsonUnit>(t: &[U], mut at: usize) -> usize {
        let (two, max, slash) = (
            _mm256_set1_epi8(2),
            _mm256_set1_epi8(0x20),
            _mm256_set1_epi8(b'\\' as i8),
        );
        while let Some(b) = block::<U, 64>(t, at) {
            let p: *const __m256i = b.as_ptr().cast();
            // SAFETY: 64 units are 2 vectors of bytes, or 4 of u16.
            let (x, y) = unsafe {
                if U::WIDE {
                    // The order of the bytes does not matter: only whether one ends the run.
                    let byte = _mm256_set1_epi16(0xFF);
                    let v = |i| _mm256_min_epu16(_mm256_loadu_si256(p.add(i)), byte);
                    (
                        _mm256_packus_epi16(v(0), v(1)),
                        _mm256_packus_epi16(v(2), v(3)),
                    )
                } else {
                    (_mm256_loadu_si256(p), _mm256_loadu_si256(p.add(1)))
                }
            };
            // As `ends`.
            let ends = |v| {
                let w = _mm256_xor_si256(v, two);
                let low = _mm256_cmpeq_epi8(_mm256_min_epu8(w, max), w);
                _mm256_or_si256(low, _mm256_cmpeq_epi8(v, slash))
            };
            if _mm256_movemask_epi8(_mm256_or_si256(ends(x), ends(y))) != 0 {
                break;
            }
            at += 64;
        }
        at
    }
}

#[cfg(all(
    target_arch = "aarch64",
    target_feature = "neon",
    target_endian = "little"
))]
mod arm {
    use core::arch::aarch64::*;

    use super::JsonUnit;

    /// A mask has 4 bits per unit.
    pub(super) const SHIFT: u32 = 2;

    // The module builds only with `neon` on for the whole build: every call below is safe there.

    #[inline(always)]
    pub(super) fn load<U: JsonUnit>(b: &[U; 16]) -> uint8x16_t {
        // SAFETY: 16 units are 1 vector of bytes, or 2 of u16.
        unsafe {
            if U::WIDE {
                let p: *const u16 = b.as_ptr().cast();
                vqmovn_high_u16(vqmovn_u16(vld1q_u16(p)), vld1q_u16(p.add(8)))
            } else {
                vld1q_u8(b.as_ptr().cast())
            }
        }
    }

    #[inline(always)]
    pub(super) fn store(out: &mut [u8; 16], v: uint8x16_t) {
        // SAFETY: 16 bytes.
        unsafe { vst1q_u8(out.as_mut_ptr(), v) }
    }

    #[inline(always)]
    pub(super) fn word<U: JsonUnit>(b: &[U; 8]) -> u64 {
        debug_assert!(U::WIDE);
        // SAFETY: 8 units of 2 bytes.
        unsafe {
            vget_lane_u64::<0>(vreinterpret_u64_u8(vqmovn_u16(vld1q_u16(
                b.as_ptr().cast(),
            ))))
        }
    }

    #[inline(always)]
    fn eq(v: uint8x16_t, b: u8) -> uint8x16_t {
        // SAFETY: NEON.
        unsafe { vceqq_u8(v, vdupq_n_u8(b)) }
    }

    #[inline(always)]
    fn or(a: uint8x16_t, b: uint8x16_t) -> uint8x16_t {
        // SAFETY: NEON.
        unsafe { vorrq_u8(a, b) }
    }

    /// 4 bits per byte of a mask of whole bytes.
    #[inline(always)]
    fn bits(m: uint8x16_t) -> u64 {
        // SAFETY: NEON.
        unsafe {
            vget_lane_u64::<0>(vreinterpret_u64_u8(vshrn_n_u16::<4>(vreinterpretq_u16_u8(
                m,
            ))))
        }
    }

    /// `"` is 0x22 and the units below 0x20 stay below it: with bit 1 the other way round all of them
    /// are at most 0x20, and no other one is.
    #[inline(always)]
    fn ends(v: uint8x16_t) -> uint8x16_t {
        // SAFETY: NEON.
        let low = unsafe { vcleq_u8(veorq_u8(v, vdupq_n_u8(2)), vdupq_n_u8(0x20)) };
        or(low, eq(v, b'\\'))
    }

    #[inline(always)]
    pub(super) fn stops(v: uint8x16_t) -> u64 {
        bits(ends(v))
    }

    #[inline(always)]
    pub(super) fn any4(v: [uint8x16_t; 4]) -> bool {
        let [a, b, c, d] = v.map(ends);
        bits(or(or(a, b), or(c, d))) != 0
    }

    #[inline(always)]
    pub(super) fn has_max(v: uint8x16_t) -> bool {
        bits(eq(v, 0xFF)) != 0
    }
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
mod wasm {
    use core::arch::wasm32::*;

    use super::JsonUnit;

    /// A mask has one bit per unit.
    pub(super) const SHIFT: u32 = 0;

    #[inline(always)]
    pub(super) fn load<U: JsonUnit>(b: &[U; 16]) -> v128 {
        let p: *const v128 = b.as_ptr().cast();
        // SAFETY: 16 units are 1 vector of bytes, or 2 of u16.
        unsafe {
            if U::WIDE {
                u8x16_narrow_i16x8(low(v128_load(p)), low(v128_load(p.add(1))))
            } else {
                v128_load(p)
            }
        }
    }

    /// Each unit, or 0xFF for one above it: the narrowing reads its units as signed ones.
    #[inline(always)]
    fn low(v: v128) -> v128 {
        u16x8_min(v, u16x8_splat(0xFF))
    }

    #[inline(always)]
    pub(super) fn store(out: &mut [u8; 16], v: v128) {
        // SAFETY: 16 bytes.
        unsafe { v128_store(out.as_mut_ptr().cast(), v) }
    }

    #[inline(always)]
    pub(super) fn word<U: JsonUnit>(b: &[U; 8]) -> u64 {
        debug_assert!(U::WIDE);
        // SAFETY: 8 units of 2 bytes.
        let v = low(unsafe { v128_load(b.as_ptr().cast()) });
        u64x2_extract_lane::<0>(u8x16_narrow_i16x8(v, v))
    }

    #[inline(always)]
    fn eq(v: v128, b: u8) -> v128 {
        u8x16_eq(v, u8x16_splat(b))
    }

    #[inline(always)]
    fn bits(m: v128) -> u64 {
        u8x16_bitmask(m).into()
    }

    #[inline(always)]
    fn ends(v: v128) -> v128 {
        let low = u8x16_le(v128_xor(v, u8x16_splat(2)), u8x16_splat(0x20));
        v128_or(low, eq(v, b'\\'))
    }

    #[inline(always)]
    pub(super) fn stops(v: v128) -> u64 {
        bits(ends(v))
    }

    #[inline(always)]
    pub(super) fn any4(v: [v128; 4]) -> bool {
        let [a, b, c, d] = v.map(ends);
        v128_any_true(v128_or(v128_or(a, b), v128_or(c, d)))
    }

    #[inline(always)]
    pub(super) fn has_max(v: v128) -> bool {
        v128_any_true(eq(v, 0xFF))
    }
}

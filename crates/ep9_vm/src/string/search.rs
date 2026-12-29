//! Code-unit search on borrowed string payloads (OXC-PERF wave 2 STR-SEARCH-SIMD): the
//! search of StringIndexOf (§6.1.4.1) and of the String.prototype.lastIndexOf scan
//! (§22.1.3.11), with no copy of either string and no call per code unit.
//!
//! ```text
//! a step (no GC point; the caller takes the views just before it)
//!   scan   the next candidate positions (at most the budget left) for the first unit of the
//!          search string: find_unit (forward) or rfind_unit (backward)
//!   compare the candidate (a one-unit search is found at the scan hit), at most POLL_UNITS
//!          units per pass: forward from unit 1 (the scan proved unit 0 equal), backward
//!          from unit 0 (last_index_of_step says why)
//!   Poll   when POLL_UNITS units of work are done; the caller polls (a GC point), takes the
//!          views again and calls the next step with the same Cursor
//! work: 1 per position whose first unit differs, plus 1 per unit of each candidate that is
//! compared or proved by the scan (the count of the old per-position loop, so a long search
//! still polls)
//! ```
//!
//! The first-unit scan has one body per instruction set. The table of bodies, the one CPU
//! detection and the pick are in `ep9_platform::simd` (rule 116; [`Path`] =
//! `ep9_platform::simd::SearchBody`); [`Kernel::detect`] reads the picked body, once per
//! process (cached in an atomic). Every body gives the result of the scalar one:
//!
//! | target | bodies | how the body is picked |
//! |---|---|---|
//! | x86-64 | AVX2 (32 bytes), SSE2 (16 bytes; the x86-64 base), scalar | the `AVX2` bit of `ep9_platform::simd` |
//! | aarch64 (little-endian, `neon` in the build) | NEON (16 bytes; the aarch64 base), scalar | the `NEON` bit, true at compile time |
//! | aarch64 big-endian, or no `neon` in the build | scalar | - |
//! | wasm32 | simd128 (16 bytes), scalar | at compile time: `cfg(target_feature = "simd128")` |
//! | other | scalar | - |
//!
//! No AVX-512 body: a run-time-detected AVX-512 leaf is allowed (a compile-time `avx512f` build is
//! not), but a 64-byte vector helps no measured row. SSE4.2 (`pcmpestri`) has no gain over SSE2
//! `pcmpeqb` for a one-unit scan, so it has no body. `EP9_SIMD` (`search=<body>` or a bare body
//! name) and the old `EP9_SIMD_SEARCH` (`scalar`, `sse2`, `avx2`, `neon`, `simd128`), read at the
//! first pick, pick another body for a test run; a body that the CPU or the build does not have
//! is never picked (the detected one is used).
//!
//! The NEON bodies build only where `neon` is a feature of the whole build (the aarch64 base)
//! and the target is little-endian: the `shrn #4` mask puts unit `i` at bits `4i..4i+4` only
//! on a little-endian target (the technique note: napi-rs/escape-simd 26e04a0,
//! `crates/escape-simd/src/simd/bits.rs:59-80`, its big-endian fix b07b55b). So the NEON bodies
//! inline into the search step (no call), and aarch64_be takes the scalar body.
//!
//! The file uses only `core`, `std` and `ep9_platform::simd` (itself `core` and `std` only), so a
//! standalone build of the two proves the wasm32 forms: ep9_vm itself does not build for wasm32.

use ep9_platform::simd;

/// The bodies of the first-unit scan: the SEARCH table of `ep9_platform::simd`.
pub(crate) use ep9_platform::simd::SearchBody as Path;

/// Code units of work per poll (M2-P2-POLL; H23 "Interrupt poll").
pub(crate) const POLL_UNITS: usize = 256;

/// Longest needle that uses the first+last unit pair prefilter; longer needles stay on the
/// chunked [`compare`] loop so they poll every [`POLL_UNITS`] units of comparison work.
pub(crate) const PAIR_MAX: usize = 64;

/// Maximum `avail_polls` accepted in one [`index_of_short`] call so `(avail + 1) * POLL_UNITS +
/// PAIR_MAX` never overflows `usize` (even on 32-bit targets such as wasm32).
const MAX_AVAIL_POLLS: usize = usize::MAX / POLL_UNITS - 2;

/// One code unit of a flat payload: a Latin-1 byte or a UTF-16 code unit.
pub(crate) trait Unit: Copy + Eq + 'static {
    /// The code unit as UTF-16.
    fn widen(self) -> u16;
    /// `s` as bytes, if `Self` is `u8`.
    fn bytes(s: &[Self]) -> Option<&[u8]>;
    /// `s` as UTF-16 units, if `Self` is `u16`.
    fn wide(s: &[Self]) -> Option<&[u16]>;
    /// The first `unit` in `hay`, by the body of `k`.
    fn find(k: Kernel, hay: &[Self], unit: u16) -> Option<usize>;
    /// The first `i < cand_len` with `hay[i] == first && hay[i + offset] == last`, by the
    /// body of `k`. Requires `offset >= 1` and `cand_len + offset <= hay.len()`.
    fn find_pair(
        k: Kernel,
        hay: &[Self],
        cand_len: usize,
        first: u16,
        last: u16,
        offset: usize,
    ) -> Option<usize>;
    /// The last `unit` in `hay` (scalar).
    fn rfind(hay: &[Self], unit: u16) -> Option<usize>;
}

impl Unit for u8 {
    #[inline(always)]
    fn widen(self) -> u16 {
        u16::from(self)
    }
    #[inline(always)]
    fn bytes(s: &[u8]) -> Option<&[u8]> {
        Some(s)
    }
    #[inline(always)]
    fn wide(_: &[u8]) -> Option<&[u16]> {
        None
    }
    #[inline(always)]
    fn find(k: Kernel, hay: &[u8], unit: u16) -> Option<usize> {
        k.find_u8(hay, u8::try_from(unit).ok()?)
    }
    #[inline(always)]
    fn find_pair(
        k: Kernel,
        hay: &[u8],
        cand_len: usize,
        first: u16,
        last: u16,
        offset: usize,
    ) -> Option<usize> {
        let f = u8::try_from(first).ok()?;
        let l = u8::try_from(last).ok()?;
        k.find_pair_u8(hay, cand_len, f, l, offset)
    }
    #[inline(always)]
    fn rfind(hay: &[u8], unit: u16) -> Option<usize> {
        let b = u8::try_from(unit).ok()?;
        hay.iter().rposition(|&c| c == b)
    }
}

impl Unit for u16 {
    #[inline(always)]
    fn widen(self) -> u16 {
        self
    }
    #[inline(always)]
    fn bytes(_: &[u16]) -> Option<&[u8]> {
        None
    }
    #[inline(always)]
    fn wide(s: &[u16]) -> Option<&[u16]> {
        Some(s)
    }
    #[inline(always)]
    fn find(k: Kernel, hay: &[u16], unit: u16) -> Option<usize> {
        k.find_u16(hay, unit)
    }
    #[inline(always)]
    fn find_pair(
        k: Kernel,
        hay: &[u16],
        cand_len: usize,
        first: u16,
        last: u16,
        offset: usize,
    ) -> Option<usize> {
        k.find_pair_u16(hay, cand_len, first, last, offset)
    }
    #[inline(always)]
    fn rfind(hay: &[u16], unit: u16) -> Option<usize> {
        hay.iter().rposition(|&c| c == unit)
    }
}

/// Equal byte slices without a call to `bcmp` for up to 16 bytes: two overlapping SWAR loads
/// covering both ends of the slice.
#[inline(always)]
fn eq_u8(x: &[u8], y: &[u8]) -> bool {
    if x.len() != y.len() {
        return false;
    }
    macro_rules! ends {
        ($t:ty, $k:literal) => {
            x.first_chunk::<$k>().map(|p| <$t>::from_ne_bytes(*p))
                == y.first_chunk::<$k>().map(|p| <$t>::from_ne_bytes(*p))
                && x.last_chunk::<$k>().map(|p| <$t>::from_ne_bytes(*p))
                    == y.last_chunk::<$k>().map(|p| <$t>::from_ne_bytes(*p))
        };
    }
    match x.len() {
        0 => true,
        1 => x[0] == y[0],
        2..=3 => ends!(u16, 2),
        4..=7 => ends!(u32, 4),
        8..=16 => ends!(u64, 8),
        _ => x == y,
    }
}

/// Equal UTF-16 code-unit slices without a call to `bcmp` for up to 8 code units (16 bytes):
/// overlapping packed word compares covering both ends of the slice.
#[inline(always)]
fn eq_u16(x: &[u16], y: &[u16]) -> bool {
    #[inline(always)]
    fn pack2(a: &[u16; 2]) -> u32 {
        u32::from(a[0]) | (u32::from(a[1]) << 16)
    }
    #[inline(always)]
    fn pack4(a: &[u16; 4]) -> u64 {
        u64::from(a[0])
            | (u64::from(a[1]) << 16)
            | (u64::from(a[2]) << 32)
            | (u64::from(a[3]) << 48)
    }
    if x.len() != y.len() {
        return false;
    }
    match x.len() {
        0 => true,
        1 => x[0] == y[0],
        2 => x.first_chunk::<2>().map(pack2) == y.first_chunk::<2>().map(pack2),
        3..=4 => {
            x.first_chunk::<2>().map(pack2) == y.first_chunk::<2>().map(pack2)
                && x.last_chunk::<2>().map(pack2) == y.last_chunk::<2>().map(pack2)
        }
        5..=8 => {
            x.first_chunk::<4>().map(pack4) == y.first_chunk::<4>().map(pack4)
                && x.last_chunk::<4>().map(pack4) == y.last_chunk::<4>().map(pack4)
        }
        _ => x == y,
    }
}

/// Whether two runs of code units of equal length hold the same units (either encoding).
/// Short same-encoding runs use inline overlapping SWAR loads on every architecture so short
/// compares avoid a libc `bcmp` call.
#[inline(always)]
pub(crate) fn units_eq<A: Unit, B: Unit>(a: &[A], b: &[B]) -> bool {
    debug_assert_eq!(a.len(), b.len());
    if let (Some(x), Some(y)) = (A::bytes(a), B::bytes(b)) {
        return eq_u8(x, y);
    }
    if let (Some(x), Some(y)) = (A::wide(a), B::wide(b)) {
        return eq_u16(x, y);
    }
    a.iter().zip(b).all(|(x, y)| x.widen() == y.widen())
}

/// A first-unit scan body that this CPU can run. The field is private, so a `Kernel` comes
/// only from [`Kernel::detect`], [`Kernel::scalar`] or [`Kernel::new`], which check the CPU:
/// that check is what makes the `unsafe` calls of the bodies sound.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Kernel(Path);

#[cfg(test)]
thread_local! {
    /// Test builds: the path that [`Kernel::detect`] gives on this thread ([`with_path`]).
    static FORCED: core::cell::Cell<Option<Path>> = const { core::cell::Cell::new(None) };
}

/// Test builds: runs `f` with [`Kernel::detect`] giving `p` on this thread. `None` if this CPU
/// does not have `p`.
#[cfg(test)]
pub(crate) fn with_path<R>(p: Path, f: impl FnOnce() -> R) -> Option<R> {
    if !p.available() {
        return None;
    }
    let old = FORCED.with(|c| c.replace(Some(p)));
    let r = f();
    FORCED.with(|c| c.set(old));
    Some(r)
}

impl Kernel {
    /// The best body for this CPU (or the forced one): the SEARCH pick of `ep9_platform::simd`,
    /// once per process.
    #[inline]
    pub(crate) fn detect() -> Kernel {
        #[cfg(test)]
        if let Some(p) = FORCED.with(core::cell::Cell::get) {
            return Kernel(p);
        }
        Kernel(simd::search())
    }

    /// The scalar body.
    pub(crate) const fn scalar() -> Kernel {
        Kernel(Path::Scalar)
    }

    /// The body of `p`, if this CPU has it.
    #[cfg_attr(not(test), allow(dead_code))] // callers: tests only
    pub(crate) fn new(p: Path) -> Option<Kernel> {
        p.available().then_some(Kernel(p))
    }

    /// The path of this body.
    #[cfg_attr(not(test), allow(dead_code))] // callers: tests only
    pub(crate) fn path(self) -> Path {
        self.0
    }

    /// The index of the first `b` in `hay`.
    #[inline]
    pub(crate) fn find_u8(self, hay: &[u8], b: u8) -> Option<usize> {
        if hay.len() < 16 {
            return scalar_find_u8(hay, b);
        }
        match self.0 {
            #[cfg(target_arch = "x86_64")]
            Path::Avx2 => {
                if hay.len() < 64 {
                    // SAFETY: SSE2 is part of the x86-64 base.
                    unsafe { x86::find_u8_sse2(hay, b) }
                } else {
                    // SAFETY: a Kernel of this path exists only when the CPU has AVX2 (`Kernel` doc).
                    unsafe { x86::find_u8_avx2(hay, b) }
                }
            }
            // SAFETY: SSE2 is part of the x86-64 base.
            #[cfg(target_arch = "x86_64")]
            Path::Sse2 => unsafe { x86::find_u8_sse2(hay, b) },
            #[cfg(all(
                target_arch = "aarch64",
                target_feature = "neon",
                target_endian = "little"
            ))]
            // SAFETY: this arm builds only with `neon` on for the whole build.
            Path::Neon => unsafe { arm::find_u8_neon(hay, b) },
            #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
            Path::Simd128 => wasm::find_u8(hay, b),
            _ => scalar_find_u8(hay, b),
        }
    }

    /// The index of the first `u` in `hay`.
    #[inline]
    pub(crate) fn find_u16(self, hay: &[u16], u: u16) -> Option<usize> {
        if hay.len() < 8 {
            return scalar_find_u16(hay, u);
        }
        match self.0 {
            #[cfg(target_arch = "x86_64")]
            Path::Avx2 => {
                if hay.len() < 32 {
                    // SAFETY: SSE2 is part of the x86-64 base.
                    unsafe { x86::find_u16_sse2(hay, u) }
                } else {
                    // SAFETY: a Kernel of this path exists only when the CPU has AVX2 (`Kernel` doc).
                    unsafe { x86::find_u16_avx2(hay, u) }
                }
            }
            // SAFETY: SSE2 is part of the x86-64 base.
            #[cfg(target_arch = "x86_64")]
            Path::Sse2 => unsafe { x86::find_u16_sse2(hay, u) },
            #[cfg(all(
                target_arch = "aarch64",
                target_feature = "neon",
                target_endian = "little"
            ))]
            // SAFETY: this arm builds only with `neon` on for the whole build.
            Path::Neon => unsafe { arm::find_u16_neon(hay, u) },
            #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
            Path::Simd128 => wasm::find_u16(hay, u),
            _ => scalar_find_u16(hay, u),
        }
    }

    /// The first `i < cand_len` with `hay[i] == first && hay[i + offset] == last`.
    /// Panics unless `offset >= 1` and `cand_len + offset <= hay.len()`.
    #[inline]
    pub(crate) fn find_pair_u8(
        self,
        hay: &[u8],
        cand_len: usize,
        first: u8,
        last: u8,
        offset: usize,
    ) -> Option<usize> {
        assert!(offset >= 1 && offset <= hay.len() && cand_len <= hay.len() - offset);
        if cand_len < 16 {
            return scalar_find_pair_u8(hay, cand_len, first, last, offset);
        }
        match self.0 {
            #[cfg(target_arch = "x86_64")]
            Path::Avx2 => {
                if cand_len < 64 {
                    // SAFETY: SSE2 is part of the x86-64 base; `offset >= 1` and
                    // `cand_len + offset <= hay.len()` (asserted above).
                    unsafe { x86::find_pair_u8_sse2(hay, cand_len, first, last, offset) }
                } else {
                    // SAFETY: a Kernel of this path exists only when the CPU has AVX2 (`Kernel` doc);
                    // `offset >= 1` and `cand_len + offset <= hay.len()` (asserted above).
                    unsafe { x86::find_pair_u8_avx2(hay, cand_len, first, last, offset) }
                }
            }
            // SAFETY: SSE2 is part of the x86-64 base; `offset >= 1` and
            // `cand_len + offset <= hay.len()` (asserted above).
            #[cfg(target_arch = "x86_64")]
            Path::Sse2 => unsafe { x86::find_pair_u8_sse2(hay, cand_len, first, last, offset) },
            #[cfg(all(
                target_arch = "aarch64",
                target_feature = "neon",
                target_endian = "little"
            ))]
            // SAFETY: this arm builds only with `neon` on for the whole build; `offset >= 1` and
            // `cand_len + offset <= hay.len()` (asserted above).
            Path::Neon => unsafe { arm::find_pair_u8_neon(hay, cand_len, first, last, offset) },
            #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
            Path::Simd128 => wasm::find_pair_u8(hay, cand_len, first, last, offset),
            _ => scalar_find_pair_u8(hay, cand_len, first, last, offset),
        }
    }

    /// The first `i < cand_len` with `hay[i] == first && hay[i + offset] == last`.
    /// Panics unless `offset >= 1` and `cand_len + offset <= hay.len()`.
    #[inline]
    pub(crate) fn find_pair_u16(
        self,
        hay: &[u16],
        cand_len: usize,
        first: u16,
        last: u16,
        offset: usize,
    ) -> Option<usize> {
        assert!(offset >= 1 && offset <= hay.len() && cand_len <= hay.len() - offset);
        if cand_len < 8 {
            return scalar_find_pair_u16(hay, cand_len, first, last, offset);
        }
        match self.0 {
            #[cfg(target_arch = "x86_64")]
            Path::Avx2 => {
                if cand_len < 32 {
                    // SAFETY: SSE2 is part of the x86-64 base; `offset >= 1` and
                    // `cand_len + offset <= hay.len()` (asserted above).
                    unsafe { x86::find_pair_u16_sse2(hay, cand_len, first, last, offset) }
                } else {
                    // SAFETY: a Kernel of this path exists only when the CPU has AVX2 (`Kernel` doc);
                    // `offset >= 1` and `cand_len + offset <= hay.len()` (asserted above).
                    unsafe { x86::find_pair_u16_avx2(hay, cand_len, first, last, offset) }
                }
            }
            // SAFETY: SSE2 is part of the x86-64 base; `offset >= 1` and
            // `cand_len + offset <= hay.len()` (asserted above).
            #[cfg(target_arch = "x86_64")]
            Path::Sse2 => unsafe { x86::find_pair_u16_sse2(hay, cand_len, first, last, offset) },
            #[cfg(all(
                target_arch = "aarch64",
                target_feature = "neon",
                target_endian = "little"
            ))]
            // SAFETY: this arm builds only with `neon` on for the whole build; `offset >= 1` and
            // `cand_len + offset <= hay.len()` (asserted above).
            Path::Neon => unsafe { arm::find_pair_u16_neon(hay, cand_len, first, last, offset) },
            #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
            Path::Simd128 => wasm::find_pair_u16(hay, cand_len, first, last, offset),
            _ => scalar_find_pair_u16(hay, cand_len, first, last, offset),
        }
    }
}

/// The path for an `EP9_SIMD_SEARCH` value (with `EP9_SIMD` unset): that path if this CPU and
/// build have it, else the best one that they have.
#[cfg(test)]
pub(crate) fn pick(env: Option<&str>) -> Path {
    simd::pick(None, env)
}

/// The scalar body: the index of the first `b` in `hay`. Uses 8-byte SWAR on little-endian
/// targets for slices of at least 8 bytes (no SIMD instructions).
#[inline]
pub(crate) fn scalar_find_u8(hay: &[u8], b: u8) -> Option<usize> {
    #[cfg(target_endian = "little")]
    if hay.len() >= 8 {
        const LO: u64 = 0x0101_0101_0101_0101;
        const HI: u64 = 0x8080_8080_8080_8080;
        let splat = u64::from(b) * LO;
        let (chunks, tail) = hay.as_chunks::<8>();
        for (idx, chunk) in chunks.iter().enumerate() {
            let x = u64::from_le_bytes(*chunk) ^ splat;
            let m = x.wrapping_sub(LO) & !x & HI;
            if m != 0 {
                return Some(idx * 8 + (m.trailing_zeros() / 8) as usize);
            }
        }
        if !tail.is_empty()
            && let Some(last) = hay.last_chunk::<8>()
        {
            let x = u64::from_le_bytes(*last) ^ splat;
            let m = x.wrapping_sub(LO) & !x & HI;
            if m != 0 {
                return Some(hay.len() - 8 + (m.trailing_zeros() / 8) as usize);
            }
        }
        return None;
    }
    hay.iter().position(|&c| c == b)
}

/// The scalar body: the index of the first `u` in `hay`.
#[inline]
pub(crate) fn scalar_find_u16(hay: &[u16], u: u16) -> Option<usize> {
    hay.iter().position(|&c| c == u)
}

/// The scalar pair body: the first `i < cand_len` with `hay[i] == first && hay[i + offset] == last`.
#[inline]
pub(crate) fn scalar_find_pair_u8(
    hay: &[u8],
    cand_len: usize,
    first: u8,
    last: u8,
    offset: usize,
) -> Option<usize> {
    assert!(offset >= 1 && offset <= hay.len() && cand_len <= hay.len() - offset);
    hay[..cand_len]
        .iter()
        .zip(&hay[offset..offset + cand_len])
        .position(|(&a, &b)| a == first && b == last)
}

/// The scalar pair body: the first `i < cand_len` with `hay[i] == first && hay[i + offset] == last`.
#[inline]
pub(crate) fn scalar_find_pair_u16(
    hay: &[u16],
    cand_len: usize,
    first: u16,
    last: u16,
    offset: usize,
) -> Option<usize> {
    assert!(offset >= 1 && offset <= hay.len() && cand_len <= hay.len() - offset);
    hay[..cand_len]
        .iter()
        .zip(&hay[offset..offset + cand_len])
        .position(|(&a, &b)| a == first && b == last)
}

/// x86-64 bodies. Each loads whole vectors inside the slice only: a slice shorter than one
/// vector goes to a narrower body, and the last step loads the last full vector of the slice,
/// which overlaps units that the step before tested (they held no match, so their mask bits
/// are 0).
#[cfg(target_arch = "x86_64")]
mod x86 {
    use core::arch::x86_64::{
        __m128i, __m256i, _mm_and_si128, _mm_cmpeq_epi8, _mm_cmpeq_epi16, _mm_loadu_si128,
        _mm_movemask_epi8, _mm_or_si128, _mm_set1_epi8, _mm_set1_epi16, _mm256_and_si256,
        _mm256_cmpeq_epi8, _mm256_cmpeq_epi16, _mm256_loadu_si256, _mm256_movemask_epi8,
        _mm256_or_si256, _mm256_set1_epi8, _mm256_set1_epi16,
    };

    /// SSE2: the first `b` in `hay`, 4×16 = 64 bytes per step.
    ///
    /// # Safety
    /// The CPU has SSE2 (always true on x86-64).
    #[target_feature(enable = "sse2")]
    #[inline]
    pub(super) unsafe fn find_u8_sse2(hay: &[u8], b: u8) -> Option<usize> {
        let n = hay.len();
        if n < 16 {
            return super::scalar_find_u8(hay, b);
        }
        let ptr = hay.as_ptr();
        let v = _mm_set1_epi8(b as i8);
        let mut i = 0;
        while i + 64 <= n {
            // SAFETY: `i + 64 <= n`, so all four 16-byte loads are inside `hay`.
            let (x0, x1, x2, x3) = unsafe {
                (
                    _mm_loadu_si128(ptr.add(i).cast::<__m128i>()),
                    _mm_loadu_si128(ptr.add(i + 16).cast::<__m128i>()),
                    _mm_loadu_si128(ptr.add(i + 32).cast::<__m128i>()),
                    _mm_loadu_si128(ptr.add(i + 48).cast::<__m128i>()),
                )
            };
            let e0 = _mm_cmpeq_epi8(x0, v);
            let e1 = _mm_cmpeq_epi8(x1, v);
            let e2 = _mm_cmpeq_epi8(x2, v);
            let e3 = _mm_cmpeq_epi8(x3, v);
            let any = _mm_or_si128(_mm_or_si128(e0, e1), _mm_or_si128(e2, e3));
            if _mm_movemask_epi8(any) != 0 {
                let m0 = _mm_movemask_epi8(e0) as u32;
                if m0 != 0 {
                    return Some(i + m0.trailing_zeros() as usize);
                }
                let m1 = _mm_movemask_epi8(e1) as u32;
                if m1 != 0 {
                    return Some(i + 16 + m1.trailing_zeros() as usize);
                }
                let m2 = _mm_movemask_epi8(e2) as u32;
                if m2 != 0 {
                    return Some(i + 32 + m2.trailing_zeros() as usize);
                }
                let m3 = _mm_movemask_epi8(e3) as u32;
                return Some(i + 48 + m3.trailing_zeros() as usize);
            }
            i += 64;
        }
        while i + 16 <= n {
            // SAFETY: `i + 16 <= n`, so the 16 bytes are inside `hay`.
            let x = unsafe { _mm_loadu_si128(ptr.add(i).cast::<__m128i>()) };
            let m = _mm_movemask_epi8(_mm_cmpeq_epi8(x, v)) as u32;
            if m != 0 {
                return Some(i + m.trailing_zeros() as usize);
            }
            i += 16;
        }
        if i < n {
            let at = n - 16;
            // SAFETY: `n >= 16`, so `at + 16 == n` and the 16 bytes are inside `hay`.
            let x = unsafe { _mm_loadu_si128(ptr.add(at).cast::<__m128i>()) };
            let m = _mm_movemask_epi8(_mm_cmpeq_epi8(x, v)) as u32;
            if m != 0 {
                return Some(at + m.trailing_zeros() as usize);
            }
        }
        None
    }

    /// SSE2: the first `u` in `hay`, 4×8 = 32 units per step (2 mask bits per unit).
    ///
    /// # Safety
    /// The CPU has SSE2 (always true on x86-64).
    #[target_feature(enable = "sse2")]
    #[inline]
    pub(super) unsafe fn find_u16_sse2(hay: &[u16], u: u16) -> Option<usize> {
        let n = hay.len();
        if n < 8 {
            return super::scalar_find_u16(hay, u);
        }
        let ptr = hay.as_ptr();
        let v = _mm_set1_epi16(u as i16);
        let mut i = 0;
        while i + 32 <= n {
            // SAFETY: `i + 32 <= n`, so all four 8-unit loads are inside `hay`.
            let (x0, x1, x2, x3) = unsafe {
                (
                    _mm_loadu_si128(ptr.add(i).cast::<__m128i>()),
                    _mm_loadu_si128(ptr.add(i + 8).cast::<__m128i>()),
                    _mm_loadu_si128(ptr.add(i + 16).cast::<__m128i>()),
                    _mm_loadu_si128(ptr.add(i + 24).cast::<__m128i>()),
                )
            };
            let e0 = _mm_cmpeq_epi16(x0, v);
            let e1 = _mm_cmpeq_epi16(x1, v);
            let e2 = _mm_cmpeq_epi16(x2, v);
            let e3 = _mm_cmpeq_epi16(x3, v);
            let any = _mm_or_si128(_mm_or_si128(e0, e1), _mm_or_si128(e2, e3));
            if _mm_movemask_epi8(any) != 0 {
                let m0 = _mm_movemask_epi8(e0) as u32;
                if m0 != 0 {
                    return Some(i + (m0.trailing_zeros() / 2) as usize);
                }
                let m1 = _mm_movemask_epi8(e1) as u32;
                if m1 != 0 {
                    return Some(i + 8 + (m1.trailing_zeros() / 2) as usize);
                }
                let m2 = _mm_movemask_epi8(e2) as u32;
                if m2 != 0 {
                    return Some(i + 16 + (m2.trailing_zeros() / 2) as usize);
                }
                let m3 = _mm_movemask_epi8(e3) as u32;
                return Some(i + 24 + (m3.trailing_zeros() / 2) as usize);
            }
            i += 32;
        }
        while i + 8 <= n {
            // SAFETY: `i + 8 <= n`, so the 8 units are inside `hay`.
            let x = unsafe { _mm_loadu_si128(ptr.add(i).cast::<__m128i>()) };
            let m = _mm_movemask_epi8(_mm_cmpeq_epi16(x, v)) as u32;
            if m != 0 {
                return Some(i + (m.trailing_zeros() / 2) as usize);
            }
            i += 8;
        }
        if i < n {
            let at = n - 8;
            // SAFETY: `n >= 8`, so `at + 8 == n` and the 8 units are inside `hay`.
            let x = unsafe { _mm_loadu_si128(ptr.add(at).cast::<__m128i>()) };
            let m = _mm_movemask_epi8(_mm_cmpeq_epi16(x, v)) as u32;
            if m != 0 {
                return Some(at + (m.trailing_zeros() / 2) as usize);
            }
        }
        None
    }

    /// AVX2: the first `b` in `hay`, 4×32 = 128 bytes per step.
    ///
    /// # Safety
    /// The CPU has AVX2 (`is_x86_feature_detected!("avx2")`).
    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn find_u8_avx2(hay: &[u8], b: u8) -> Option<usize> {
        let n = hay.len();
        if n < 32 {
            // SAFETY: AVX2 includes SSE2.
            return unsafe { find_u8_sse2(hay, b) };
        }
        let ptr = hay.as_ptr();
        let v = _mm256_set1_epi8(b as i8);
        let mut i = 0;
        while i + 128 <= n {
            // SAFETY: `i + 128 <= n`, so all four 32-byte loads are inside `hay`.
            let (x0, x1, x2, x3) = unsafe {
                (
                    _mm256_loadu_si256(ptr.add(i).cast::<__m256i>()),
                    _mm256_loadu_si256(ptr.add(i + 32).cast::<__m256i>()),
                    _mm256_loadu_si256(ptr.add(i + 64).cast::<__m256i>()),
                    _mm256_loadu_si256(ptr.add(i + 96).cast::<__m256i>()),
                )
            };
            let e0 = _mm256_cmpeq_epi8(x0, v);
            let e1 = _mm256_cmpeq_epi8(x1, v);
            let e2 = _mm256_cmpeq_epi8(x2, v);
            let e3 = _mm256_cmpeq_epi8(x3, v);
            let any = _mm256_or_si256(_mm256_or_si256(e0, e1), _mm256_or_si256(e2, e3));
            if _mm256_movemask_epi8(any) != 0 {
                let m0 = _mm256_movemask_epi8(e0) as u32;
                if m0 != 0 {
                    return Some(i + m0.trailing_zeros() as usize);
                }
                let m1 = _mm256_movemask_epi8(e1) as u32;
                if m1 != 0 {
                    return Some(i + 32 + m1.trailing_zeros() as usize);
                }
                let m2 = _mm256_movemask_epi8(e2) as u32;
                if m2 != 0 {
                    return Some(i + 64 + m2.trailing_zeros() as usize);
                }
                let m3 = _mm256_movemask_epi8(e3) as u32;
                return Some(i + 96 + m3.trailing_zeros() as usize);
            }
            i += 128;
        }
        while i + 32 <= n {
            // SAFETY: `i + 32 <= n`, so the 32 bytes are inside `hay`.
            let x = unsafe { _mm256_loadu_si256(ptr.add(i).cast::<__m256i>()) };
            let m = _mm256_movemask_epi8(_mm256_cmpeq_epi8(x, v)) as u32;
            if m != 0 {
                return Some(i + m.trailing_zeros() as usize);
            }
            i += 32;
        }
        if i < n {
            let at = n - 32;
            // SAFETY: `n >= 32`, so `at + 32 == n` and the 32 bytes are inside `hay`.
            let x = unsafe { _mm256_loadu_si256(ptr.add(at).cast::<__m256i>()) };
            let m = _mm256_movemask_epi8(_mm256_cmpeq_epi8(x, v)) as u32;
            if m != 0 {
                return Some(at + m.trailing_zeros() as usize);
            }
        }
        None
    }

    /// AVX2: the first `u` in `hay`, 4×16 = 64 units per step (2 mask bits per unit).
    ///
    /// # Safety
    /// The CPU has AVX2 (`is_x86_feature_detected!("avx2")`).
    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn find_u16_avx2(hay: &[u16], u: u16) -> Option<usize> {
        let n = hay.len();
        if n < 16 {
            // SAFETY: AVX2 includes SSE2.
            return unsafe { find_u16_sse2(hay, u) };
        }
        let ptr = hay.as_ptr();
        let v = _mm256_set1_epi16(u as i16);
        let mut i = 0;
        while i + 64 <= n {
            // SAFETY: `i + 64 <= n`, so all four 16-unit loads are inside `hay`.
            let (x0, x1, x2, x3) = unsafe {
                (
                    _mm256_loadu_si256(ptr.add(i).cast::<__m256i>()),
                    _mm256_loadu_si256(ptr.add(i + 16).cast::<__m256i>()),
                    _mm256_loadu_si256(ptr.add(i + 32).cast::<__m256i>()),
                    _mm256_loadu_si256(ptr.add(i + 48).cast::<__m256i>()),
                )
            };
            let e0 = _mm256_cmpeq_epi16(x0, v);
            let e1 = _mm256_cmpeq_epi16(x1, v);
            let e2 = _mm256_cmpeq_epi16(x2, v);
            let e3 = _mm256_cmpeq_epi16(x3, v);
            let any = _mm256_or_si256(_mm256_or_si256(e0, e1), _mm256_or_si256(e2, e3));
            if _mm256_movemask_epi8(any) != 0 {
                let m0 = _mm256_movemask_epi8(e0) as u32;
                if m0 != 0 {
                    return Some(i + (m0.trailing_zeros() / 2) as usize);
                }
                let m1 = _mm256_movemask_epi8(e1) as u32;
                if m1 != 0 {
                    return Some(i + 16 + (m1.trailing_zeros() / 2) as usize);
                }
                let m2 = _mm256_movemask_epi8(e2) as u32;
                if m2 != 0 {
                    return Some(i + 32 + (m2.trailing_zeros() / 2) as usize);
                }
                let m3 = _mm256_movemask_epi8(e3) as u32;
                return Some(i + 48 + (m3.trailing_zeros() / 2) as usize);
            }
            i += 64;
        }
        while i + 16 <= n {
            // SAFETY: `i + 16 <= n`, so the 16 units are inside `hay`.
            let x = unsafe { _mm256_loadu_si256(ptr.add(i).cast::<__m256i>()) };
            let m = _mm256_movemask_epi8(_mm256_cmpeq_epi16(x, v)) as u32;
            if m != 0 {
                return Some(i + (m.trailing_zeros() / 2) as usize);
            }
            i += 16;
        }
        if i < n {
            let at = n - 16;
            // SAFETY: `n >= 16`, so `at + 16 == n` and the 16 units are inside `hay`.
            let x = unsafe { _mm256_loadu_si256(ptr.add(at).cast::<__m256i>()) };
            let m = _mm256_movemask_epi8(_mm256_cmpeq_epi16(x, v)) as u32;
            if m != 0 {
                return Some(at + (m.trailing_zeros() / 2) as usize);
            }
        }
        None
    }

    /// SSE2: first `i < cand_len` with `hay[i] == first && hay[i + offset] == last`.
    ///
    /// # Safety
    /// The CPU has SSE2 (always true on x86-64), `offset >= 1`, and
    /// `cand_len + offset <= hay.len()`.
    #[target_feature(enable = "sse2")]
    #[inline]
    pub(super) unsafe fn find_pair_u8_sse2(
        hay: &[u8],
        cand_len: usize,
        first: u8,
        last: u8,
        offset: usize,
    ) -> Option<usize> {
        debug_assert!(offset >= 1 && cand_len <= hay.len().saturating_sub(offset));
        if cand_len < 16 {
            return super::scalar_find_pair_u8(hay, cand_len, first, last, offset);
        }
        let p0 = hay.as_ptr();
        // SAFETY: `offset <= cand_len + offset <= hay.len()` (caller precondition).
        let p1 = unsafe { p0.add(offset) };
        let vf = _mm_set1_epi8(first as i8);
        let vl = _mm_set1_epi8(last as i8);
        let mut i = 0;
        while i + 32 <= cand_len {
            // SAFETY: `i + 32 <= cand_len` and `cand_len + offset <= hay.len()`, so both pairs
            // of 16-byte loads at `p0` and `p1` are inside `hay`.
            let (a0, b0, a1, b1) = unsafe {
                (
                    _mm_loadu_si128(p0.add(i).cast::<__m128i>()),
                    _mm_loadu_si128(p1.add(i).cast::<__m128i>()),
                    _mm_loadu_si128(p0.add(i + 16).cast::<__m128i>()),
                    _mm_loadu_si128(p1.add(i + 16).cast::<__m128i>()),
                )
            };
            let e0 = _mm_and_si128(_mm_cmpeq_epi8(a0, vf), _mm_cmpeq_epi8(b0, vl));
            let e1 = _mm_and_si128(_mm_cmpeq_epi8(a1, vf), _mm_cmpeq_epi8(b1, vl));
            if _mm_movemask_epi8(_mm_or_si128(e0, e1)) != 0 {
                let m0 = _mm_movemask_epi8(e0) as u32;
                if m0 != 0 {
                    return Some(i + m0.trailing_zeros() as usize);
                }
                let m1 = _mm_movemask_epi8(e1) as u32;
                return Some(i + 16 + m1.trailing_zeros() as usize);
            }
            i += 32;
        }
        if i + 16 <= cand_len {
            // SAFETY: `i + 16 <= cand_len` and `cand_len + offset <= hay.len()`.
            let (a, b) = unsafe {
                (
                    _mm_loadu_si128(p0.add(i).cast::<__m128i>()),
                    _mm_loadu_si128(p1.add(i).cast::<__m128i>()),
                )
            };
            let m = _mm_movemask_epi8(_mm_and_si128(_mm_cmpeq_epi8(a, vf), _mm_cmpeq_epi8(b, vl)))
                as u32;
            if m != 0 {
                return Some(i + m.trailing_zeros() as usize);
            }
            i += 16;
        }
        if i < cand_len {
            let at = cand_len - 16;
            // SAFETY: `cand_len >= 16`, so `at + 16 == cand_len` and
            // `at + offset + 16 == cand_len + offset <= hay.len()`.
            let (a, b) = unsafe {
                (
                    _mm_loadu_si128(p0.add(at).cast::<__m128i>()),
                    _mm_loadu_si128(p1.add(at).cast::<__m128i>()),
                )
            };
            let m = _mm_movemask_epi8(_mm_and_si128(_mm_cmpeq_epi8(a, vf), _mm_cmpeq_epi8(b, vl)))
                as u32;
            if m != 0 {
                return Some(at + m.trailing_zeros() as usize);
            }
        }
        None
    }

    /// SSE2: first `i < cand_len` with `hay[i] == first && hay[i + offset] == last`.
    ///
    /// # Safety
    /// The CPU has SSE2 (always true on x86-64), `offset >= 1`, and
    /// `cand_len + offset <= hay.len()`.
    #[target_feature(enable = "sse2")]
    #[inline]
    pub(super) unsafe fn find_pair_u16_sse2(
        hay: &[u16],
        cand_len: usize,
        first: u16,
        last: u16,
        offset: usize,
    ) -> Option<usize> {
        debug_assert!(offset >= 1 && cand_len <= hay.len().saturating_sub(offset));
        if cand_len < 8 {
            return super::scalar_find_pair_u16(hay, cand_len, first, last, offset);
        }
        let p0 = hay.as_ptr();
        // SAFETY: `offset <= cand_len + offset <= hay.len()` (caller precondition).
        let p1 = unsafe { p0.add(offset) };
        let vf = _mm_set1_epi16(first as i16);
        let vl = _mm_set1_epi16(last as i16);
        let mut i = 0;
        while i + 16 <= cand_len {
            // SAFETY: `i + 16 <= cand_len` and `cand_len + offset <= hay.len()`, so both pairs
            // of 8-unit loads at `p0` and `p1` are inside `hay`.
            let (a0, b0, a1, b1) = unsafe {
                (
                    _mm_loadu_si128(p0.add(i).cast::<__m128i>()),
                    _mm_loadu_si128(p1.add(i).cast::<__m128i>()),
                    _mm_loadu_si128(p0.add(i + 8).cast::<__m128i>()),
                    _mm_loadu_si128(p1.add(i + 8).cast::<__m128i>()),
                )
            };
            let e0 = _mm_and_si128(_mm_cmpeq_epi16(a0, vf), _mm_cmpeq_epi16(b0, vl));
            let e1 = _mm_and_si128(_mm_cmpeq_epi16(a1, vf), _mm_cmpeq_epi16(b1, vl));
            if _mm_movemask_epi8(_mm_or_si128(e0, e1)) != 0 {
                let m0 = _mm_movemask_epi8(e0) as u32;
                if m0 != 0 {
                    return Some(i + (m0.trailing_zeros() / 2) as usize);
                }
                let m1 = _mm_movemask_epi8(e1) as u32;
                return Some(i + 8 + (m1.trailing_zeros() / 2) as usize);
            }
            i += 16;
        }
        if i + 8 <= cand_len {
            // SAFETY: `i + 8 <= cand_len` and `cand_len + offset <= hay.len()`.
            let (a, b) = unsafe {
                (
                    _mm_loadu_si128(p0.add(i).cast::<__m128i>()),
                    _mm_loadu_si128(p1.add(i).cast::<__m128i>()),
                )
            };
            let m = _mm_movemask_epi8(_mm_and_si128(
                _mm_cmpeq_epi16(a, vf),
                _mm_cmpeq_epi16(b, vl),
            )) as u32;
            if m != 0 {
                return Some(i + (m.trailing_zeros() / 2) as usize);
            }
            i += 8;
        }
        if i < cand_len {
            let at = cand_len - 8;
            // SAFETY: `cand_len >= 8`, so `at + 8 == cand_len` and
            // `at + offset + 8 == cand_len + offset <= hay.len()`.
            let (a, b) = unsafe {
                (
                    _mm_loadu_si128(p0.add(at).cast::<__m128i>()),
                    _mm_loadu_si128(p1.add(at).cast::<__m128i>()),
                )
            };
            let m = _mm_movemask_epi8(_mm_and_si128(
                _mm_cmpeq_epi16(a, vf),
                _mm_cmpeq_epi16(b, vl),
            )) as u32;
            if m != 0 {
                return Some(at + (m.trailing_zeros() / 2) as usize);
            }
        }
        None
    }

    /// AVX2: first `i < cand_len` with `hay[i] == first && hay[i + offset] == last`.
    ///
    /// # Safety
    /// The CPU has AVX2 (`is_x86_feature_detected!("avx2")`), `offset >= 1`, and
    /// `cand_len + offset <= hay.len()`.
    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn find_pair_u8_avx2(
        hay: &[u8],
        cand_len: usize,
        first: u8,
        last: u8,
        offset: usize,
    ) -> Option<usize> {
        debug_assert!(offset >= 1 && cand_len <= hay.len().saturating_sub(offset));
        if cand_len < 32 {
            // SAFETY: AVX2 includes SSE2; caller preconditions match.
            return unsafe { find_pair_u8_sse2(hay, cand_len, first, last, offset) };
        }
        let p0 = hay.as_ptr();
        // SAFETY: `offset <= cand_len + offset <= hay.len()` (caller precondition).
        let p1 = unsafe { p0.add(offset) };
        let vf = _mm256_set1_epi8(first as i8);
        let vl = _mm256_set1_epi8(last as i8);
        let mut i = 0;
        while i + 64 <= cand_len {
            // SAFETY: `i + 64 <= cand_len` and `cand_len + offset <= hay.len()`, so both pairs
            // of 32-byte loads at `p0` and `p1` are inside `hay`.
            let (a0, b0, a1, b1) = unsafe {
                (
                    _mm256_loadu_si256(p0.add(i).cast::<__m256i>()),
                    _mm256_loadu_si256(p1.add(i).cast::<__m256i>()),
                    _mm256_loadu_si256(p0.add(i + 32).cast::<__m256i>()),
                    _mm256_loadu_si256(p1.add(i + 32).cast::<__m256i>()),
                )
            };
            let e0 = _mm256_and_si256(_mm256_cmpeq_epi8(a0, vf), _mm256_cmpeq_epi8(b0, vl));
            let e1 = _mm256_and_si256(_mm256_cmpeq_epi8(a1, vf), _mm256_cmpeq_epi8(b1, vl));
            if _mm256_movemask_epi8(_mm256_or_si256(e0, e1)) != 0 {
                let m0 = _mm256_movemask_epi8(e0) as u32;
                if m0 != 0 {
                    return Some(i + m0.trailing_zeros() as usize);
                }
                let m1 = _mm256_movemask_epi8(e1) as u32;
                return Some(i + 32 + m1.trailing_zeros() as usize);
            }
            i += 64;
        }
        if i + 32 <= cand_len {
            // SAFETY: `i + 32 <= cand_len` and `cand_len + offset <= hay.len()`.
            let (a, b) = unsafe {
                (
                    _mm256_loadu_si256(p0.add(i).cast::<__m256i>()),
                    _mm256_loadu_si256(p1.add(i).cast::<__m256i>()),
                )
            };
            let m = _mm256_movemask_epi8(_mm256_and_si256(
                _mm256_cmpeq_epi8(a, vf),
                _mm256_cmpeq_epi8(b, vl),
            )) as u32;
            if m != 0 {
                return Some(i + m.trailing_zeros() as usize);
            }
            i += 32;
        }
        if i < cand_len {
            let at = cand_len - 32;
            // SAFETY: `cand_len >= 32`, so `at + 32 == cand_len` and
            // `at + offset + 32 == cand_len + offset <= hay.len()`.
            let (a, b) = unsafe {
                (
                    _mm256_loadu_si256(p0.add(at).cast::<__m256i>()),
                    _mm256_loadu_si256(p1.add(at).cast::<__m256i>()),
                )
            };
            let m = _mm256_movemask_epi8(_mm256_and_si256(
                _mm256_cmpeq_epi8(a, vf),
                _mm256_cmpeq_epi8(b, vl),
            )) as u32;
            if m != 0 {
                return Some(at + m.trailing_zeros() as usize);
            }
        }
        None
    }

    /// AVX2: first `i < cand_len` with `hay[i] == first && hay[i + offset] == last`.
    ///
    /// # Safety
    /// The CPU has AVX2 (`is_x86_feature_detected!("avx2")`), `offset >= 1`, and
    /// `cand_len + offset <= hay.len()`.
    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn find_pair_u16_avx2(
        hay: &[u16],
        cand_len: usize,
        first: u16,
        last: u16,
        offset: usize,
    ) -> Option<usize> {
        debug_assert!(offset >= 1 && cand_len <= hay.len().saturating_sub(offset));
        if cand_len < 16 {
            // SAFETY: AVX2 includes SSE2; caller preconditions match.
            return unsafe { find_pair_u16_sse2(hay, cand_len, first, last, offset) };
        }
        let p0 = hay.as_ptr();
        // SAFETY: `offset <= cand_len + offset <= hay.len()` (caller precondition).
        let p1 = unsafe { p0.add(offset) };
        let vf = _mm256_set1_epi16(first as i16);
        let vl = _mm256_set1_epi16(last as i16);
        let mut i = 0;
        while i + 32 <= cand_len {
            // SAFETY: `i + 32 <= cand_len` and `cand_len + offset <= hay.len()`, so both pairs
            // of 16-unit loads at `p0` and `p1` are inside `hay`.
            let (a0, b0, a1, b1) = unsafe {
                (
                    _mm256_loadu_si256(p0.add(i).cast::<__m256i>()),
                    _mm256_loadu_si256(p1.add(i).cast::<__m256i>()),
                    _mm256_loadu_si256(p0.add(i + 16).cast::<__m256i>()),
                    _mm256_loadu_si256(p1.add(i + 16).cast::<__m256i>()),
                )
            };
            let e0 = _mm256_and_si256(_mm256_cmpeq_epi16(a0, vf), _mm256_cmpeq_epi16(b0, vl));
            let e1 = _mm256_and_si256(_mm256_cmpeq_epi16(a1, vf), _mm256_cmpeq_epi16(b1, vl));
            if _mm256_movemask_epi8(_mm256_or_si256(e0, e1)) != 0 {
                let m0 = _mm256_movemask_epi8(e0) as u32;
                if m0 != 0 {
                    return Some(i + (m0.trailing_zeros() / 2) as usize);
                }
                let m1 = _mm256_movemask_epi8(e1) as u32;
                return Some(i + 16 + (m1.trailing_zeros() / 2) as usize);
            }
            i += 32;
        }
        if i + 16 <= cand_len {
            // SAFETY: `i + 16 <= cand_len` and `cand_len + offset <= hay.len()`.
            let (a, b) = unsafe {
                (
                    _mm256_loadu_si256(p0.add(i).cast::<__m256i>()),
                    _mm256_loadu_si256(p1.add(i).cast::<__m256i>()),
                )
            };
            let m = _mm256_movemask_epi8(_mm256_and_si256(
                _mm256_cmpeq_epi16(a, vf),
                _mm256_cmpeq_epi16(b, vl),
            )) as u32;
            if m != 0 {
                return Some(i + (m.trailing_zeros() / 2) as usize);
            }
            i += 16;
        }
        if i < cand_len {
            let at = cand_len - 16;
            // SAFETY: `cand_len >= 16`, so `at + 16 == cand_len` and
            // `at + offset + 16 == cand_len + offset <= hay.len()`.
            let (a, b) = unsafe {
                (
                    _mm256_loadu_si256(p0.add(at).cast::<__m256i>()),
                    _mm256_loadu_si256(p1.add(at).cast::<__m256i>()),
                )
            };
            let m = _mm256_movemask_epi8(_mm256_and_si256(
                _mm256_cmpeq_epi16(a, vf),
                _mm256_cmpeq_epi16(b, vl),
            )) as u32;
            if m != 0 {
                return Some(at + (m.trailing_zeros() / 2) as usize);
            }
        }
        None
    }
}

/// aarch64 bodies (NEON), in the x86 form. The compare mask narrows to a u64 with `shrn #4`:
/// 4 bits per byte, so 4 bits per Latin-1 unit and 8 bits per UTF-16 unit. Built only when
/// `neon` is on for the whole build and the target is little-endian (the file doc): on a
/// big-endian target the 16 nibbles come out in the reverse order.
#[cfg(all(
    target_arch = "aarch64",
    target_feature = "neon",
    target_endian = "little"
))]
mod arm {
    use core::arch::aarch64::{
        uint8x16_t, vandq_u8, vandq_u16, vceqq_u8, vceqq_u16, vdupq_n_u8, vdupq_n_u16,
        vget_lane_u64, vld1q_u8, vld1q_u16, vorrq_u8, vorrq_u16, vreinterpret_u64_u8,
        vreinterpretq_u8_u16, vreinterpretq_u16_u8, vshrn_n_u16,
    };

    /// The 64-bit mask of a byte compare: 4 bits per byte, byte `i` at bits `4i..4i+4` (the
    /// module is little-endian only). No `target_feature` (a safe fn with one must not be
    /// called where the feature is off): `neon` is on for the whole build.
    #[inline(always)]
    fn mask(eq: uint8x16_t) -> u64 {
        // SAFETY: the module builds only with `neon` on for the whole build, so the CPU has
        // NEON.
        unsafe {
            vget_lane_u64::<0>(vreinterpret_u64_u8(vshrn_n_u16::<4>(vreinterpretq_u16_u8(
                eq,
            ))))
        }
    }

    /// NEON: the first `b` in `hay`, 4×16 = 64 bytes per step.
    ///
    /// # Safety
    /// The CPU has NEON (`is_aarch64_feature_detected!("neon")`).
    #[target_feature(enable = "neon")]
    #[inline]
    pub(super) unsafe fn find_u8_neon(hay: &[u8], b: u8) -> Option<usize> {
        let n = hay.len();
        if n < 16 {
            return super::scalar_find_u8(hay, b);
        }
        let ptr = hay.as_ptr();
        let v = vdupq_n_u8(b);
        let mut i = 0;
        while i + 64 <= n {
            // SAFETY: `i + 64 <= n`, so all four 16-byte loads are inside `hay`.
            let (x0, x1, x2, x3) = unsafe {
                (
                    vld1q_u8(ptr.add(i)),
                    vld1q_u8(ptr.add(i + 16)),
                    vld1q_u8(ptr.add(i + 32)),
                    vld1q_u8(ptr.add(i + 48)),
                )
            };
            let e0 = vceqq_u8(x0, v);
            let e1 = vceqq_u8(x1, v);
            let e2 = vceqq_u8(x2, v);
            let e3 = vceqq_u8(x3, v);
            let any = vorrq_u8(vorrq_u8(e0, e1), vorrq_u8(e2, e3));
            if mask(any) != 0 {
                let m0 = mask(e0);
                if m0 != 0 {
                    return Some(i + (m0.trailing_zeros() / 4) as usize);
                }
                let m1 = mask(e1);
                if m1 != 0 {
                    return Some(i + 16 + (m1.trailing_zeros() / 4) as usize);
                }
                let m2 = mask(e2);
                if m2 != 0 {
                    return Some(i + 32 + (m2.trailing_zeros() / 4) as usize);
                }
                let m3 = mask(e3);
                return Some(i + 48 + (m3.trailing_zeros() / 4) as usize);
            }
            i += 64;
        }
        while i + 16 <= n {
            // SAFETY: `i + 16 <= n`, so the 16 bytes are inside `hay`.
            let x = unsafe { vld1q_u8(ptr.add(i)) };
            let m = mask(vceqq_u8(x, v));
            if m != 0 {
                return Some(i + (m.trailing_zeros() / 4) as usize);
            }
            i += 16;
        }
        if i < n {
            let at = n - 16;
            // SAFETY: `n >= 16`, so `at + 16 == n` and the 16 bytes are inside `hay`.
            let x = unsafe { vld1q_u8(ptr.add(at)) };
            let m = mask(vceqq_u8(x, v));
            if m != 0 {
                return Some(at + (m.trailing_zeros() / 4) as usize);
            }
        }
        None
    }

    /// NEON: the first `u` in `hay`, 4×8 = 32 units per step.
    ///
    /// # Safety
    /// The CPU has NEON (`is_aarch64_feature_detected!("neon")`).
    #[target_feature(enable = "neon")]
    #[inline]
    pub(super) unsafe fn find_u16_neon(hay: &[u16], u: u16) -> Option<usize> {
        let n = hay.len();
        if n < 8 {
            return super::scalar_find_u16(hay, u);
        }
        let ptr = hay.as_ptr();
        let v = vdupq_n_u16(u);
        let mut i = 0;
        while i + 32 <= n {
            // SAFETY: `i + 32 <= n`, so all four 8-unit loads are inside `hay`.
            let (x0, x1, x2, x3) = unsafe {
                (
                    vld1q_u16(ptr.add(i)),
                    vld1q_u16(ptr.add(i + 8)),
                    vld1q_u16(ptr.add(i + 16)),
                    vld1q_u16(ptr.add(i + 24)),
                )
            };
            let e0 = vceqq_u16(x0, v);
            let e1 = vceqq_u16(x1, v);
            let e2 = vceqq_u16(x2, v);
            let e3 = vceqq_u16(x3, v);
            let any = vorrq_u16(vorrq_u16(e0, e1), vorrq_u16(e2, e3));
            if mask(vreinterpretq_u8_u16(any)) != 0 {
                let m0 = mask(vreinterpretq_u8_u16(e0));
                if m0 != 0 {
                    return Some(i + (m0.trailing_zeros() / 8) as usize);
                }
                let m1 = mask(vreinterpretq_u8_u16(e1));
                if m1 != 0 {
                    return Some(i + 8 + (m1.trailing_zeros() / 8) as usize);
                }
                let m2 = mask(vreinterpretq_u8_u16(e2));
                if m2 != 0 {
                    return Some(i + 16 + (m2.trailing_zeros() / 8) as usize);
                }
                let m3 = mask(vreinterpretq_u8_u16(e3));
                return Some(i + 24 + (m3.trailing_zeros() / 8) as usize);
            }
            i += 32;
        }
        while i + 8 <= n {
            // SAFETY: `i + 8 <= n`, so the 8 units are inside `hay`.
            let x = unsafe { vld1q_u16(ptr.add(i)) };
            let m = mask(vreinterpretq_u8_u16(vceqq_u16(x, v)));
            if m != 0 {
                return Some(i + (m.trailing_zeros() / 8) as usize);
            }
            i += 8;
        }
        if i < n {
            let at = n - 8;
            // SAFETY: `n >= 8`, so `at + 8 == n` and the 8 units are inside `hay`.
            let x = unsafe { vld1q_u16(ptr.add(at)) };
            let m = mask(vreinterpretq_u8_u16(vceqq_u16(x, v)));
            if m != 0 {
                return Some(at + (m.trailing_zeros() / 8) as usize);
            }
        }
        None
    }

    /// NEON: first `i < cand_len` with `hay[i] == first && hay[i + offset] == last`.
    ///
    /// # Safety
    /// The CPU has NEON (`is_aarch64_feature_detected!("neon")`), `offset >= 1`, and
    /// `cand_len + offset <= hay.len()`.
    #[target_feature(enable = "neon")]
    #[inline]
    pub(super) unsafe fn find_pair_u8_neon(
        hay: &[u8],
        cand_len: usize,
        first: u8,
        last: u8,
        offset: usize,
    ) -> Option<usize> {
        debug_assert!(offset >= 1 && cand_len <= hay.len().saturating_sub(offset));
        if cand_len < 16 {
            return super::scalar_find_pair_u8(hay, cand_len, first, last, offset);
        }
        let p0 = hay.as_ptr();
        // SAFETY: `offset <= cand_len + offset <= hay.len()` (caller precondition).
        let p1 = unsafe { p0.add(offset) };
        let vf = vdupq_n_u8(first);
        let vl = vdupq_n_u8(last);
        let mut i = 0;
        while i + 32 <= cand_len {
            // SAFETY: `i + 32 <= cand_len` and `cand_len + offset <= hay.len()`, so both pairs
            // of 16-byte loads at `p0` and `p1` are inside `hay`.
            let (a0, b0, a1, b1) = unsafe {
                (
                    vld1q_u8(p0.add(i)),
                    vld1q_u8(p1.add(i)),
                    vld1q_u8(p0.add(i + 16)),
                    vld1q_u8(p1.add(i + 16)),
                )
            };
            let e0 = vandq_u8(vceqq_u8(a0, vf), vceqq_u8(b0, vl));
            let e1 = vandq_u8(vceqq_u8(a1, vf), vceqq_u8(b1, vl));
            if mask(vorrq_u8(e0, e1)) != 0 {
                let m0 = mask(e0);
                if m0 != 0 {
                    return Some(i + (m0.trailing_zeros() / 4) as usize);
                }
                let m1 = mask(e1);
                return Some(i + 16 + (m1.trailing_zeros() / 4) as usize);
            }
            i += 32;
        }
        if i + 16 <= cand_len {
            // SAFETY: `i + 16 <= cand_len` and `cand_len + offset <= hay.len()`.
            let (a, b) = unsafe { (vld1q_u8(p0.add(i)), vld1q_u8(p1.add(i))) };
            let m = mask(vandq_u8(vceqq_u8(a, vf), vceqq_u8(b, vl)));
            if m != 0 {
                return Some(i + (m.trailing_zeros() / 4) as usize);
            }
            i += 16;
        }
        if i < cand_len {
            let at = cand_len - 16;
            // SAFETY: `cand_len >= 16`, so `at + 16 == cand_len` and
            // `at + offset + 16 == cand_len + offset <= hay.len()`.
            let (a, b) = unsafe { (vld1q_u8(p0.add(at)), vld1q_u8(p1.add(at))) };
            let m = mask(vandq_u8(vceqq_u8(a, vf), vceqq_u8(b, vl)));
            if m != 0 {
                return Some(at + (m.trailing_zeros() / 4) as usize);
            }
        }
        None
    }

    /// NEON: first `i < cand_len` with `hay[i] == first && hay[i + offset] == last`.
    ///
    /// # Safety
    /// The CPU has NEON (`is_aarch64_feature_detected!("neon")`), `offset >= 1`, and
    /// `cand_len + offset <= hay.len()`.
    #[target_feature(enable = "neon")]
    #[inline]
    pub(super) unsafe fn find_pair_u16_neon(
        hay: &[u16],
        cand_len: usize,
        first: u16,
        last: u16,
        offset: usize,
    ) -> Option<usize> {
        debug_assert!(offset >= 1 && cand_len <= hay.len().saturating_sub(offset));
        if cand_len < 8 {
            return super::scalar_find_pair_u16(hay, cand_len, first, last, offset);
        }
        let p0 = hay.as_ptr();
        // SAFETY: `offset <= cand_len + offset <= hay.len()` (caller precondition).
        let p1 = unsafe { p0.add(offset) };
        let vf = vdupq_n_u16(first);
        let vl = vdupq_n_u16(last);
        let mut i = 0;
        while i + 16 <= cand_len {
            // SAFETY: `i + 16 <= cand_len` and `cand_len + offset <= hay.len()`, so both pairs
            // of 8-unit loads at `p0` and `p1` are inside `hay`.
            let (a0, b0, a1, b1) = unsafe {
                (
                    vld1q_u16(p0.add(i)),
                    vld1q_u16(p1.add(i)),
                    vld1q_u16(p0.add(i + 8)),
                    vld1q_u16(p1.add(i + 8)),
                )
            };
            let e0 = vandq_u16(vceqq_u16(a0, vf), vceqq_u16(b0, vl));
            let e1 = vandq_u16(vceqq_u16(a1, vf), vceqq_u16(b1, vl));
            if mask(vreinterpretq_u8_u16(vorrq_u16(e0, e1))) != 0 {
                let m0 = mask(vreinterpretq_u8_u16(e0));
                if m0 != 0 {
                    return Some(i + (m0.trailing_zeros() / 8) as usize);
                }
                let m1 = mask(vreinterpretq_u8_u16(e1));
                return Some(i + 8 + (m1.trailing_zeros() / 8) as usize);
            }
            i += 16;
        }
        if i + 8 <= cand_len {
            // SAFETY: `i + 8 <= cand_len` and `cand_len + offset <= hay.len()`.
            let (a, b) = unsafe { (vld1q_u16(p0.add(i)), vld1q_u16(p1.add(i))) };
            let m = mask(vreinterpretq_u8_u16(vandq_u16(
                vceqq_u16(a, vf),
                vceqq_u16(b, vl),
            )));
            if m != 0 {
                return Some(i + (m.trailing_zeros() / 8) as usize);
            }
            i += 8;
        }
        if i < cand_len {
            let at = cand_len - 8;
            // SAFETY: `cand_len >= 8`, so `at + 8 == cand_len` and
            // `at + offset + 8 == cand_len + offset <= hay.len()`.
            let (a, b) = unsafe { (vld1q_u16(p0.add(at)), vld1q_u16(p1.add(at))) };
            let m = mask(vreinterpretq_u8_u16(vandq_u16(
                vceqq_u16(a, vf),
                vceqq_u16(b, vl),
            )));
            if m != 0 {
                return Some(at + (m.trailing_zeros() / 8) as usize);
            }
        }
        None
    }
}

/// wasm32 bodies (simd128, chosen at compile time), in the x86 form.
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
mod wasm {
    use core::arch::wasm32::{
        u8x16_bitmask, u8x16_eq, u8x16_splat, u16x8_bitmask, u16x8_eq, u16x8_splat, v128, v128_and,
        v128_load, v128_or,
    };

    /// simd128: the first `b` in `hay`, 4×16 = 64 bytes per step.
    pub(super) fn find_u8(hay: &[u8], b: u8) -> Option<usize> {
        let n = hay.len();
        if n < 16 {
            return super::scalar_find_u8(hay, b);
        }
        let ptr = hay.as_ptr();
        let v = u8x16_splat(b);
        let mut i = 0;
        while i + 64 <= n {
            // SAFETY: `i + 64 <= n`, so all four 16-byte loads are inside `hay`; v128.load needs
            // no alignment.
            let (x0, x1, x2, x3) = unsafe {
                (
                    v128_load(ptr.add(i).cast::<v128>()),
                    v128_load(ptr.add(i + 16).cast::<v128>()),
                    v128_load(ptr.add(i + 32).cast::<v128>()),
                    v128_load(ptr.add(i + 48).cast::<v128>()),
                )
            };
            let e0 = u8x16_eq(x0, v);
            let e1 = u8x16_eq(x1, v);
            let e2 = u8x16_eq(x2, v);
            let e3 = u8x16_eq(x3, v);
            let any = v128_or(v128_or(e0, e1), v128_or(e2, e3));
            if u8x16_bitmask(any) != 0 {
                let m0 = u32::from(u8x16_bitmask(e0));
                if m0 != 0 {
                    return Some(i + m0.trailing_zeros() as usize);
                }
                let m1 = u32::from(u8x16_bitmask(e1));
                if m1 != 0 {
                    return Some(i + 16 + m1.trailing_zeros() as usize);
                }
                let m2 = u32::from(u8x16_bitmask(e2));
                if m2 != 0 {
                    return Some(i + 32 + m2.trailing_zeros() as usize);
                }
                let m3 = u32::from(u8x16_bitmask(e3));
                return Some(i + 48 + m3.trailing_zeros() as usize);
            }
            i += 64;
        }
        while i + 16 <= n {
            // SAFETY: `i + 16 <= n`, so the 16 bytes are inside `hay`; v128.load needs no
            // alignment.
            let x = unsafe { v128_load(ptr.add(i).cast::<v128>()) };
            let m = u32::from(u8x16_bitmask(u8x16_eq(x, v)));
            if m != 0 {
                return Some(i + m.trailing_zeros() as usize);
            }
            i += 16;
        }
        if i < n {
            let at = n - 16;
            // SAFETY: `n >= 16`, so `at + 16 == n` and the 16 bytes are inside `hay`.
            let x = unsafe { v128_load(ptr.add(at).cast::<v128>()) };
            let m = u32::from(u8x16_bitmask(u8x16_eq(x, v)));
            if m != 0 {
                return Some(at + m.trailing_zeros() as usize);
            }
        }
        None
    }

    /// simd128: the first `u` in `hay`, 4×8 = 32 units per step (1 mask bit per unit).
    pub(super) fn find_u16(hay: &[u16], u: u16) -> Option<usize> {
        let n = hay.len();
        if n < 8 {
            return super::scalar_find_u16(hay, u);
        }
        let ptr = hay.as_ptr();
        let v = u16x8_splat(u);
        let mut i = 0;
        while i + 32 <= n {
            // SAFETY: `i + 32 <= n`, so all four 8-unit loads are inside `hay`; v128.load needs
            // no alignment.
            let (x0, x1, x2, x3) = unsafe {
                (
                    v128_load(ptr.add(i).cast::<v128>()),
                    v128_load(ptr.add(i + 8).cast::<v128>()),
                    v128_load(ptr.add(i + 16).cast::<v128>()),
                    v128_load(ptr.add(i + 24).cast::<v128>()),
                )
            };
            let e0 = u16x8_eq(x0, v);
            let e1 = u16x8_eq(x1, v);
            let e2 = u16x8_eq(x2, v);
            let e3 = u16x8_eq(x3, v);
            let any = v128_or(v128_or(e0, e1), v128_or(e2, e3));
            if u16x8_bitmask(any) != 0 {
                let m0 = u32::from(u16x8_bitmask(e0));
                if m0 != 0 {
                    return Some(i + m0.trailing_zeros() as usize);
                }
                let m1 = u32::from(u16x8_bitmask(e1));
                if m1 != 0 {
                    return Some(i + 8 + m1.trailing_zeros() as usize);
                }
                let m2 = u32::from(u16x8_bitmask(e2));
                if m2 != 0 {
                    return Some(i + 16 + m2.trailing_zeros() as usize);
                }
                let m3 = u32::from(u16x8_bitmask(e3));
                return Some(i + 24 + m3.trailing_zeros() as usize);
            }
            i += 32;
        }
        while i + 8 <= n {
            // SAFETY: `i + 8 <= n`, so the 8 units are inside `hay`; v128.load needs no alignment.
            let x = unsafe { v128_load(ptr.add(i).cast::<v128>()) };
            let m = u32::from(u16x8_bitmask(u16x8_eq(x, v)));
            if m != 0 {
                return Some(i + m.trailing_zeros() as usize);
            }
            i += 8;
        }
        if i < n {
            let at = n - 8;
            // SAFETY: `n >= 8`, so `at + 8 == n` and the 8 units are inside `hay`.
            let x = unsafe { v128_load(ptr.add(at).cast::<v128>()) };
            let m = u32::from(u16x8_bitmask(u16x8_eq(x, v)));
            if m != 0 {
                return Some(at + m.trailing_zeros() as usize);
            }
        }
        None
    }

    /// simd128: first `i < cand_len` with `hay[i] == first && hay[i + offset] == last`.
    pub(super) fn find_pair_u8(
        hay: &[u8],
        cand_len: usize,
        first: u8,
        last: u8,
        offset: usize,
    ) -> Option<usize> {
        assert!(offset >= 1 && cand_len <= hay.len().saturating_sub(offset));
        if cand_len < 16 {
            return super::scalar_find_pair_u8(hay, cand_len, first, last, offset);
        }
        let p0 = hay.as_ptr();
        // SAFETY: `offset <= cand_len + offset <= hay.len()` (asserted above).
        let p1 = unsafe { p0.add(offset) };
        let vf = u8x16_splat(first);
        let vl = u8x16_splat(last);
        let mut i = 0;
        while i + 32 <= cand_len {
            // SAFETY: `i + 32 <= cand_len` and `cand_len + offset <= hay.len()`.
            let (a0, b0, a1, b1) = unsafe {
                (
                    v128_load(p0.add(i).cast::<v128>()),
                    v128_load(p1.add(i).cast::<v128>()),
                    v128_load(p0.add(i + 16).cast::<v128>()),
                    v128_load(p1.add(i + 16).cast::<v128>()),
                )
            };
            let e0 = v128_and(u8x16_eq(a0, vf), u8x16_eq(b0, vl));
            let e1 = v128_and(u8x16_eq(a1, vf), u8x16_eq(b1, vl));
            if u8x16_bitmask(v128_or(e0, e1)) != 0 {
                let m0 = u32::from(u8x16_bitmask(e0));
                if m0 != 0 {
                    return Some(i + m0.trailing_zeros() as usize);
                }
                let m1 = u32::from(u8x16_bitmask(e1));
                return Some(i + 16 + m1.trailing_zeros() as usize);
            }
            i += 32;
        }
        if i + 16 <= cand_len {
            // SAFETY: `i + 16 <= cand_len` and `cand_len + offset <= hay.len()`.
            let (a, b) = unsafe {
                (
                    v128_load(p0.add(i).cast::<v128>()),
                    v128_load(p1.add(i).cast::<v128>()),
                )
            };
            let m = u32::from(u8x16_bitmask(v128_and(u8x16_eq(a, vf), u8x16_eq(b, vl))));
            if m != 0 {
                return Some(i + m.trailing_zeros() as usize);
            }
            i += 16;
        }
        if i < cand_len {
            let at = cand_len - 16;
            // SAFETY: `cand_len >= 16`, so `at + 16 == cand_len` and
            // `at + offset + 16 == cand_len + offset <= hay.len()`.
            let (a, b) = unsafe {
                (
                    v128_load(p0.add(at).cast::<v128>()),
                    v128_load(p1.add(at).cast::<v128>()),
                )
            };
            let m = u32::from(u8x16_bitmask(v128_and(u8x16_eq(a, vf), u8x16_eq(b, vl))));
            if m != 0 {
                return Some(at + m.trailing_zeros() as usize);
            }
        }
        None
    }

    /// simd128: first `i < cand_len` with `hay[i] == first && hay[i + offset] == last`.
    pub(super) fn find_pair_u16(
        hay: &[u16],
        cand_len: usize,
        first: u16,
        last: u16,
        offset: usize,
    ) -> Option<usize> {
        assert!(offset >= 1 && cand_len <= hay.len().saturating_sub(offset));
        if cand_len < 8 {
            return super::scalar_find_pair_u16(hay, cand_len, first, last, offset);
        }
        let p0 = hay.as_ptr();
        // SAFETY: `offset <= cand_len + offset <= hay.len()` (asserted above).
        let p1 = unsafe { p0.add(offset) };
        let vf = u16x8_splat(first);
        let vl = u16x8_splat(last);
        let mut i = 0;
        while i + 16 <= cand_len {
            // SAFETY: `i + 16 <= cand_len` and `cand_len + offset <= hay.len()`.
            let (a0, b0, a1, b1) = unsafe {
                (
                    v128_load(p0.add(i).cast::<v128>()),
                    v128_load(p1.add(i).cast::<v128>()),
                    v128_load(p0.add(i + 8).cast::<v128>()),
                    v128_load(p1.add(i + 8).cast::<v128>()),
                )
            };
            let e0 = v128_and(u16x8_eq(a0, vf), u16x8_eq(b0, vl));
            let e1 = v128_and(u16x8_eq(a1, vf), u16x8_eq(b1, vl));
            if u16x8_bitmask(v128_or(e0, e1)) != 0 {
                let m0 = u32::from(u16x8_bitmask(e0));
                if m0 != 0 {
                    return Some(i + m0.trailing_zeros() as usize);
                }
                let m1 = u32::from(u16x8_bitmask(e1));
                return Some(i + 8 + m1.trailing_zeros() as usize);
            }
            i += 16;
        }
        if i + 8 <= cand_len {
            // SAFETY: `i + 8 <= cand_len` and `cand_len + offset <= hay.len()`.
            let (a, b) = unsafe {
                (
                    v128_load(p0.add(i).cast::<v128>()),
                    v128_load(p1.add(i).cast::<v128>()),
                )
            };
            let m = u32::from(u16x8_bitmask(v128_and(u16x8_eq(a, vf), u16x8_eq(b, vl))));
            if m != 0 {
                return Some(i + m.trailing_zeros() as usize);
            }
            i += 8;
        }
        if i < cand_len {
            let at = cand_len - 8;
            // SAFETY: `cand_len >= 8`, so `at + 8 == cand_len` and
            // `at + offset + 8 == cand_len + offset <= hay.len()`.
            let (a, b) = unsafe {
                (
                    v128_load(p0.add(at).cast::<v128>()),
                    v128_load(p1.add(at).cast::<v128>()),
                )
            };
            let m = u32::from(u16x8_bitmask(v128_and(u16x8_eq(a, vf), u16x8_eq(b, vl))));
            if m != 0 {
                return Some(at + m.trailing_zeros() as usize);
            }
        }
        None
    }
}

// ---- the search steps --------------------------------------------------------------------

/// The state of one search between two polls.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Cursor {
    /// The candidate position.
    pos: usize,
    /// Units of the candidate at `pos` known equal (0: scan for the next candidate).
    matched: usize,
    /// Work since the last poll.
    work: usize,
    /// False first-unit hits seen in adaptive UTF-16 search (switches to pair filter at 2).
    false_hits: u8,
}

impl Cursor {
    /// A search that starts at position `pos`.
    pub(crate) fn new(pos: usize) -> Cursor {
        Cursor {
            pos,
            matched: 0,
            work: 0,
            false_hits: 0,
        }
    }
}

/// The result of one step.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Step {
    /// The search string is at this position.
    Found(usize),
    /// No candidate is left.
    NotFound,
    /// [`POLL_UNITS`] units of work are done: poll, then call the step again.
    Poll,
}

/// Compares the candidate at `c.pos` from `c.matched`: one pass of at most [`POLL_UNITS`]
/// units. `Some(true)`: the candidate is a match; `Some(false)`: it is not (`c.matched` is 0
/// again); `None`: more units are left to compare.
#[inline(always)]
fn compare<H: Unit, N: Unit>(hay: &[H], needle: &[N], c: &mut Cursor) -> Option<bool> {
    let (from, to) = (c.matched, needle.len().min(c.matched + POLL_UNITS));
    c.work += to - from;
    if units_eq(&hay[c.pos + from..c.pos + to], &needle[from..to]) {
        if to == needle.len() {
            return Some(true);
        }
        c.matched = to;
        None
    } else {
        c.matched = 0;
        Some(false)
    }
}

/// Pair-prefilter loop for `2..=PAIR_MAX` needles: scans for `(first, last_u)` separated by
/// `offset` units, checking any inner units with [`units_eq`].
#[inline(always)]
fn index_of_pair_loop<H: Unit, N: Unit>(
    k: Kernel,
    hay: &[H],
    needle: &[N],
    c: &mut Cursor,
    avail: usize,
) -> (Step, usize) {
    let last = hay.len() - needle.len();
    let offset = needle.len() - 1;
    let first = needle[0].widen();
    let last_u = needle[offset].widen();
    let limit_work = (avail + 1) * POLL_UNITS;
    let finish = |work: &mut usize| -> usize {
        if avail == 0 {
            0
        } else {
            let used = work.saturating_sub(1) / POLL_UNITS;
            *work -= used * POLL_UNITS;
            used
        }
    };
    loop {
        if c.work >= limit_work {
            c.work -= limit_work;
            return (Step::Poll, avail);
        }
        let end = (last + 1).min(c.pos.saturating_add(limit_work - c.work));
        let cand_len = end - c.pos;
        match H::find_pair(
            k,
            &hay[c.pos..end + offset],
            cand_len,
            first,
            last_u,
            offset,
        ) {
            None => {
                c.work += cand_len;
                c.pos = end;
                if end > last {
                    let used = finish(&mut c.work);
                    return (Step::NotFound, used);
                }
            }
            Some(d) => {
                c.pos += d;
                c.work += d + 1;
                if offset == 1 || units_eq(&hay[c.pos + 1..c.pos + offset], &needle[1..offset]) {
                    let used = finish(&mut c.work);
                    return (Step::Found(c.pos), used);
                }
                if c.pos == last {
                    let used = finish(&mut c.work);
                    return (Step::NotFound, used);
                }
                c.work += offset;
                c.pos += 1;
            }
        }
    }
}

/// Cold out-of-line pair fallback for UTF-16 haystacks after 2 false first-unit hits, keeping
/// the hot single-unit UTF-16 path of [`index_of_short`] compact so it inlines cleanly.
#[cold]
#[inline(never)]
fn index_of_u16_pair_fallback<H: Unit, N: Unit>(
    k: Kernel,
    hay: &[H],
    needle: &[N],
    c: &mut Cursor,
    avail: usize,
) -> (Step, usize) {
    index_of_pair_loop(k, hay, needle, c, avail)
}

/// Core forward search for needles up to [`PAIR_MAX`] code units: single-unit SIMD scan for
/// 1-unit needles, immediate first+last SIMD pair prefilter for Latin-1 (`u8`) haystacks with
/// `2..=PAIR_MAX` needles, and adaptive single-unit -> pair prefilter for UTF-16 (`u16`)
/// haystacks (avoiding 2× SIMD loads on low-collision UTF-16 text while switching to pair
/// filtering after 2 false first-unit hits).
///
/// Allowed to consume up to `avail_polls` poll units internally before returning [`Step::Poll`],
/// returning `(step, used_polls)`.
#[inline(always)]
fn index_of_short<H: Unit, N: Unit>(
    k: Kernel,
    hay: &[H],
    needle: &[N],
    c: &mut Cursor,
    avail_polls: usize,
) -> (Step, usize) {
    debug_assert!(!needle.is_empty() && needle.len() <= PAIR_MAX && needle.len() <= hay.len());
    let last = hay.len() - needle.len();
    debug_assert!(c.pos <= last);
    debug_assert_eq!(c.matched, 0);
    let first = needle[0].widen();
    let avail = avail_polls.min(MAX_AVAIL_POLLS);
    let limit_work = (avail + 1) * POLL_UNITS;
    let finish = |work: &mut usize| -> usize {
        if avail == 0 {
            0
        } else {
            let used = work.saturating_sub(1) / POLL_UNITS;
            *work -= used * POLL_UNITS;
            used
        }
    };
    if H::bytes(hay).is_some() {
        if first > 0xFF {
            // A Latin-1 string holds no unit above 0xFF.
            return (Step::NotFound, 0);
        }
        if needle.len() == 1 {
            loop {
                if c.work >= limit_work {
                    c.work -= limit_work;
                    return (Step::Poll, avail);
                }
                let end = (last + 1).min(c.pos.saturating_add(limit_work - c.work));
                match H::find(k, &hay[c.pos..end], first) {
                    None => {
                        c.work += end - c.pos;
                        c.pos = end;
                        if end > last {
                            let used = finish(&mut c.work);
                            return (Step::NotFound, used);
                        }
                    }
                    Some(d) => {
                        c.pos += d;
                        c.work += d + 1;
                        let used = finish(&mut c.work);
                        return (Step::Found(c.pos), used);
                    }
                }
            }
        }
        let offset = needle.len() - 1;
        if needle[offset].widen() > 0xFF {
            // A Latin-1 string holds no unit above 0xFF.
            return (Step::NotFound, 0);
        }
        return index_of_pair_loop(k, hay, needle, c, avail);
    }
    // UTF-16 haystack: single unified 4×-unrolled single-unit scan loop for both 1-unit and
    // multi-unit needles, switching to the cold out-of-line pair filter after 2 false first-unit
    // hits (persisted in `c.false_hits` for poll parity).
    let offset = needle.len() - 1;
    while c.false_hits < 2 {
        if c.work >= limit_work {
            c.work -= limit_work;
            return (Step::Poll, avail);
        }
        let end = (last + 1).min(c.pos.saturating_add(limit_work - c.work));
        match H::find(k, &hay[c.pos..end], first) {
            None => {
                c.work += end - c.pos;
                c.pos = end;
                if end > last {
                    let used = finish(&mut c.work);
                    return (Step::NotFound, used);
                }
            }
            Some(d) => {
                c.pos += d;
                c.work += d + 1;
                if offset == 0 || units_eq(&hay[c.pos + 1..c.pos + needle.len()], &needle[1..]) {
                    let used = finish(&mut c.work);
                    return (Step::Found(c.pos), used);
                }
                if c.pos == last {
                    let used = finish(&mut c.work);
                    return (Step::NotFound, used);
                }
                c.work += offset;
                c.pos += 1;
                c.false_hits += 1;
            }
        }
    }
    index_of_u16_pair_fallback(k, hay, needle, c, avail)
}

/// Chunked forward search for needles longer than [`PAIR_MAX`]: compares at most [`POLL_UNITS`]
/// units per pass so long candidates still poll regularly.
#[inline(never)]
fn index_of_long<H: Unit, N: Unit>(k: Kernel, hay: &[H], needle: &[N], c: &mut Cursor) -> Step {
    debug_assert!(needle.len() > PAIR_MAX && needle.len() <= hay.len());
    let last = hay.len() - needle.len();
    debug_assert!(c.pos <= last);
    let first = needle[0].widen();
    if H::bytes(hay).is_some() && first > 0xFF {
        // A Latin-1 string holds no unit above 0xFF.
        return Step::NotFound;
    }
    loop {
        if c.work >= POLL_UNITS {
            c.work -= POLL_UNITS;
            return Step::Poll;
        }
        if c.matched == 0 {
            let end = (last + 1).min(c.pos + (POLL_UNITS - c.work));
            match H::find(k, &hay[c.pos..end], first) {
                None => {
                    c.work += end - c.pos;
                    c.pos = end;
                    if end > last {
                        return Step::NotFound;
                    }
                    continue;
                }
                Some(d) => {
                    // The scan proved unit 0 equal: count it as 1 unit of work (the old
                    // compare did), then compare from unit 1.
                    c.pos += d;
                    c.work += d + 1;
                    c.matched = 1;
                }
            }
        }
        match compare(hay, needle, c) {
            Some(true) => return Step::Found(c.pos),
            Some(false) => {
                if c.pos == last {
                    return Step::NotFound;
                }
                c.pos += 1;
            }
            None => {}
        }
    }
}

/// Out-of-line mixed-encoding `index_of_step` (`(u8, u16)` and `(u16, u8)`) so `steps::find`
/// keeps its hot same-encoding `(u8, u8)` and `(u16, u16)` arms compact.
#[cold]
#[inline(never)]
fn index_of_short_mixed<H: Unit, N: Unit>(
    k: Kernel,
    hay: &[H],
    needle: &[N],
    c: &mut Cursor,
) -> Step {
    index_of_short(k, hay, needle, c, 0).0
}

/// One step of StringIndexOf: the first position `i >= c.pos` with
/// `hay[i..i + needle.len()] == needle`. Needs `1 <= needle.len() <= hay.len()` and
/// `c.pos <= hay.len() - needle.len()`.
#[inline(always)]
pub(crate) fn index_of_step<H: Unit, N: Unit>(
    k: Kernel,
    hay: &[H],
    needle: &[N],
    c: &mut Cursor,
) -> Step {
    if needle.len() <= PAIR_MAX {
        if H::bytes(hay).is_some() != N::bytes(needle).is_some() {
            return index_of_short_mixed(k, hay, needle, c);
        }
        index_of_short(k, hay, needle, c, 0).0
    } else {
        index_of_long(k, hay, needle, c)
    }
}

/// Budgeted StringIndexOf: as [`index_of_step`], but allowed to consume up to `avail_polls`
/// poll units in one call without yielding [`Step::Poll`], returning `(step, used_polls)`.
///
/// The caller subtracts `used_polls` from its interrupt budget; on [`Step::Poll`] it then runs
/// its own poll (consuming one more poll unit) and resumes with the same [`Cursor`]. With
/// `avail_polls == 0` this yields at the exact same points as [`index_of_step`].
#[inline(always)]
pub(crate) fn index_of_budgeted<H: Unit, N: Unit>(
    k: Kernel,
    hay: &[H],
    needle: &[N],
    c: &mut Cursor,
    avail_polls: usize,
) -> (Step, usize) {
    if needle.len() <= PAIR_MAX {
        return index_of_short(k, hay, needle, c, avail_polls);
    }
    let mut used = 0;
    loop {
        match index_of_long(k, hay, needle, c) {
            Step::Poll => {
                if used == avail_polls {
                    return (Step::Poll, used);
                }
                used += 1;
            }
            step => return (step, used),
        }
    }
}

/// One step of the lastIndexOf scan: the last position `i <= c.pos` with
/// `hay[i..i + needle.len()] == needle`. Needs `1 <= needle.len()` and
/// `c.pos + needle.len() <= hay.len()`. The backward scan is scalar.
pub(crate) fn last_index_of_step<H: Unit, N: Unit>(
    hay: &[H],
    needle: &[N],
    c: &mut Cursor,
) -> Step {
    debug_assert!(!needle.is_empty() && c.pos + needle.len() <= hay.len());
    let first = needle[0].widen();
    if H::bytes(hay).is_some() && first > 0xFF {
        return Step::NotFound;
    }
    loop {
        if c.work >= POLL_UNITS {
            c.work -= POLL_UNITS;
            return Step::Poll;
        }
        if c.matched == 0 {
            let lo = (c.pos + 1).saturating_sub(POLL_UNITS - c.work);
            match H::rfind(&hay[lo..=c.pos], first) {
                None => {
                    c.work += c.pos + 1 - lo;
                    if lo == 0 {
                        return Step::NotFound;
                    }
                    c.pos = lo - 1;
                    continue;
                }
                Some(d) => {
                    // A one-unit search is found at the scan hit, as in index_of_step. A
                    // longer one compares from unit 0 here: a compare from unit 1 needs
                    // `lo + d + 1` after the scan, and LLVM then keeps a copy of the counter
                    // and of the pointer in the backward scan loop (x86-64 asm: 2 more
                    // instructions per scanned unit; W3-SIMD x86 fix).
                    c.work += c.pos - (lo + d);
                    c.pos = lo + d;
                    if needle.len() == 1 {
                        return Step::Found(c.pos);
                    }
                }
            }
        }
        match compare(hay, needle, c) {
            Some(true) => return Step::Found(c.pos),
            Some(false) => {
                if c.pos == 0 {
                    return Step::NotFound;
                }
                c.pos -= 1;
            }
            None => {}
        }
    }
}

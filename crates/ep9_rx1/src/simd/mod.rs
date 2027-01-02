//! SIMD `SkipUntil*` scanning for RX1 (`ep9_rx1`): one body table (`rx1`), picked once per
//! process after a run-time test of its CPU feature, with a scalar twin for every leaf scanner.
//!
//! ```text
//!  table   leaf scanners (u8 and u16)                    bodies (+ scalar twin)
//!  rx1     find_char, find_char_and, find_char_or_char,  swar sse2 ssse3 avx2 neon simd128
//!          find_bit_in_table, find_gt_or_not_bit_in_table,
//!          find_pair, find_in_set, find_in_sets
//!
//!  test    x86-64   is_x86_feature_detected!("avx2"), ("ssse3"), ("sse2")
//!          aarch64  is_aarch64_feature_detected!("neon") (little-endian targets)
//!          wasm32   simd128 is a build fact (`cfg(target_feature = "simd128")`, no `unsafe`)
//!          other    swar -> scalar
//!  pick    one AtomicU8 (`key::RX1`), set at the first use: the forced body of `EP9_SIMD` if
//!          its test gives true, else the best available body
//!  force   EP9_SIMD, a comma list:
//!            rx1=<body>   this table takes that body ("rx1=sse2")
//!            <body>       every table with that body takes it ("scalar", "swar", "neon", ...)
//!          the first `rx1=<body>` item decides, else the first bare `<body>` item in `Body::ALL`;
//!          an unavailable or unknown body falls back to the best available body.
//!  report  simd_report(): "SIMD-REPORT-RX1 target=<arch> sse2=yes|no ssse3=yes|no avx2=yes|no
//!          neon=yes|no simd128=yes|no rx1=<body>"
//! ```
//!
//! **The one `unsafe` form (rule U-1).** The crate is `#![deny(unsafe_code)]`; this module alone
//! allows it, for one form: the call of a `#[target_feature]` body (a safe function) from its
//! dispatcher in `scan.rs`, gated by a [`Picked`]. Only the private module [`key`] can construct a
//! [`Picked`] or write the pick slot, and only after the run-time CPU feature test returned true.
//! Vector loads use safe slice chunks (`as_chunks` / `first_chunk` / `last_chunk`) and
//! `u64::from_le_bytes` — zero raw pointers, zero `unsafe fn`, zero `static mut`.
//! `tests/simd_guards.rs` enforces these rules on the crate source.
#![cfg_attr(
    not(any(
        target_arch = "x86_64",
        all(target_arch = "aarch64", target_endian = "little"),
        all(target_arch = "wasm32", target_feature = "simd128")
    )),
    allow(
        dead_code,
        unused_imports,
        reason = "targets without vector bodies run SWAR/scalar; vector load helpers have no caller"
    )
)]

pub(crate) mod scan;

/// The `EP9_SIMD` and report table name.
const TABLE_NAME: &str = "rx1";

/// A scanner body. Values are stored in `key::RX1` (`0` means "not picked yet").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Body {
    /// Plain element-by-element scalar loop (the reference twin).
    Scalar = 1,
    /// Portable 64-bit word-at-a-time SWAR (and register-resident 128-bit bitset).
    Swar = 2,
    /// x86-64 SSE2 (16-byte vectors; bit-table scanners use SWAR).
    Sse2 = 3,
    /// x86-64 SSSE3 (16-byte vectors with `pshufb` bit-table lookup).
    Ssse3 = 4,
    /// x86-64 AVX2 (32-byte vectors with `vpshufb` bit-table lookup).
    Avx2 = 5,
    /// aarch64 little-endian NEON (16-byte vectors with `vqtbl1q_u8` bit-table lookup).
    Neon = 6,
    /// wasm32 `simd128` (16-byte vectors with `u8x16_swizzle`; build-time feature, no `unsafe`).
    Simd128 = 7,
}

impl Body {
    /// Every body, scalar first.
    pub(crate) const ALL: [Body; 7] = [
        Body::Scalar,
        Body::Swar,
        Body::Sse2,
        Body::Ssse3,
        Body::Avx2,
        Body::Neon,
        Body::Simd128,
    ];

    /// Preference order, widest/fastest first; the last entries (`Swar`, `Scalar`) are always
    /// available on every target.
    const BEST_ORDER: [Body; 7] = [
        Body::Avx2,
        Body::Ssse3,
        Body::Sse2,
        Body::Neon,
        Body::Simd128,
        Body::Swar,
        Body::Scalar,
    ];

    /// The `EP9_SIMD` and report name of this body.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Body::Scalar => "scalar",
            Body::Swar => "swar",
            Body::Sse2 => "sse2",
            Body::Ssse3 => "ssse3",
            Body::Avx2 => "avx2",
            Body::Neon => "neon",
            Body::Simd128 => "simd128",
        }
    }

    /// Decodes a slot value back to its [`Body`].
    fn from_slot(v: u8) -> Option<Body> {
        Body::ALL.into_iter().find(|b| *b as u8 == v)
    }

    /// Whether this build and the running CPU can execute this body.
    pub(crate) fn available(self) -> bool {
        match self {
            Body::Scalar | Body::Swar => true,
            Body::Sse2 => test_sse2(),
            Body::Ssse3 => test_ssse3(),
            Body::Avx2 => test_avx2(),
            Body::Neon => test_neon(),
            Body::Simd128 => cfg!(all(target_arch = "wasm32", target_feature = "simd128")),
        }
    }
}

#[cfg(target_arch = "x86_64")]
fn test_sse2() -> bool {
    std::is_x86_feature_detected!("sse2")
}

#[cfg(not(target_arch = "x86_64"))]
fn test_sse2() -> bool {
    false
}

#[cfg(target_arch = "x86_64")]
fn test_ssse3() -> bool {
    std::is_x86_feature_detected!("ssse3")
}

#[cfg(not(target_arch = "x86_64"))]
fn test_ssse3() -> bool {
    false
}

#[cfg(target_arch = "x86_64")]
fn test_avx2() -> bool {
    std::is_x86_feature_detected!("avx2")
}

#[cfg(not(target_arch = "x86_64"))]
fn test_avx2() -> bool {
    false
}

#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
fn test_neon() -> bool {
    std::arch::is_aarch64_feature_detected!("neon")
}

#[cfg(not(all(target_arch = "aarch64", target_endian = "little")))]
fn test_neon() -> bool {
    false
}

use key::{Picked, pick};

/// The key to the SIMD bodies (rule U-1): [`Picked`], whose field only this module can construct,
/// and the pick slot `RX1`, which only this module can store to.
mod key {
    use core::sync::atomic::{AtomicU8, Ordering};

    use super::{Body, choose};

    /// A body whose run-time feature test returned true: the only key to a SIMD body (rule U-1).
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(super) struct Picked(Body);

    impl Picked {
        /// The scalar body (no CPU feature required).
        pub(super) const SCALAR: Picked = Picked(Body::Scalar);

        /// Returns `Some(Picked(body))` iff `body.available()` is true on this CPU and build.
        pub(super) fn new(body: Body) -> Option<Picked> {
            body.available().then_some(Picked(body))
        }

        /// The verified body.
        pub(super) const fn body(self) -> Body {
            self.0
        }
    }

    /// The picked body of the `rx1` table (`Body as u8`), `0` before first pick. Only
    /// [`pick_slow`] writes it, and only with the body of a [`Picked`].
    static RX1: AtomicU8 = AtomicU8::new(0);

    /// Returns the picked body for this process, initializing it on first call.
    #[inline]
    pub(super) fn pick() -> Picked {
        match Body::from_slot(RX1.load(Ordering::Relaxed)) {
            // RX1 holds only the body of a Picked (written by pick_slow).
            Some(body) => Picked(body),
            None => pick_slow(),
        }
    }

    #[cold]
    #[inline(never)]
    fn pick_slow() -> Picked {
        let simd = std::env::var("EP9_SIMD").ok();
        let picked = choose(simd.as_deref());
        RX1.store(picked.0 as u8, Ordering::Relaxed);
        picked
    }
}

/// Chooses the body for `EP9_SIMD` value `simd`: the forced body if available, else the best
/// available body.
fn choose(simd: Option<&str>) -> Picked {
    let best = Body::BEST_ORDER
        .into_iter()
        .find_map(Picked::new)
        .unwrap_or(Picked::SCALAR);
    forced_name(simd)
        .and_then(|name| Body::ALL.into_iter().find(|b| b.name() == name))
        .and_then(Picked::new)
        .unwrap_or(best)
}

/// Parses `EP9_SIMD`: the first `rx1=<body>` item wins, else the first bare `<body>` name in
/// [`Body::ALL`].
fn forced_name(simd: Option<&str>) -> Option<&str> {
    let items = || {
        simd.into_iter()
            .flat_map(|s| s.split(','))
            .map(str::trim)
            .filter(|i| !i.is_empty())
    };
    items()
        .find_map(|i| {
            let (t, b) = i.split_once('=')?;
            (t.trim() == TABLE_NAME).then_some(b.trim())
        })
        .or_else(|| {
            items()
                .filter(|i| !i.contains('='))
                .find(|i| Body::ALL.iter().any(|b| b.name() == *i))
        })
}

/// One-line report of target architecture, detected SIMD features, and active `rx1` body:
/// `SIMD-REPORT-RX1 target=<arch> sse2=yes|no ssse3=yes|no avx2=yes|no neon=yes|no simd128=yes|no rx1=<body>`.
#[must_use]
pub fn simd_report() -> String {
    let mut line = format!("SIMD-REPORT-RX1 target={}", std::env::consts::ARCH);
    for body in [
        Body::Sse2,
        Body::Ssse3,
        Body::Avx2,
        Body::Neon,
        Body::Simd128,
    ] {
        let yes = if body.available() { "yes" } else { "no" };
        line.push_str(&format!(" {}={yes}", body.name()));
    }
    line.push_str(&format!(" {TABLE_NAME}={}", pick().body().name()));
    line
}

// ---- safe array-to-word helpers (zero raw pointers) ----------------------------------------

/// Packs 4 `u16` code units into one little-endian `u64` (lane 0 in bits 0..16).
#[inline(always)]
pub(super) const fn u16x4_word(w: &[u16; 4]) -> u64 {
    let [a0, a1, a2, a3] = *w;
    (a0 as u64) | ((a1 as u64) << 16) | ((a2 as u64) << 32) | ((a3 as u64) << 48)
}

/// Packs 16 bytes into two little-endian `u64` words (bytes 0..8, bytes 8..16).
#[inline(always)]
pub(crate) const fn u8x16_words(w: &[u8; 16]) -> (u64, u64) {
    let [
        a0,
        a1,
        a2,
        a3,
        a4,
        a5,
        a6,
        a7,
        b0,
        b1,
        b2,
        b3,
        b4,
        b5,
        b6,
        b7,
    ] = *w;
    (
        u64::from_le_bytes([a0, a1, a2, a3, a4, a5, a6, a7]),
        u64::from_le_bytes([b0, b1, b2, b3, b4, b5, b6, b7]),
    )
}

/// Packs 32 bytes into four little-endian `u64` words (bytes 0..8, 8..16, 16..24, 24..32).
#[cfg(target_arch = "x86_64")]
#[inline(always)]
pub(super) const fn u8x32_words(w: &[u8; 32]) -> (u64, u64, u64, u64) {
    let [
        a0,
        a1,
        a2,
        a3,
        a4,
        a5,
        a6,
        a7,
        b0,
        b1,
        b2,
        b3,
        b4,
        b5,
        b6,
        b7,
        c0,
        c1,
        c2,
        c3,
        c4,
        c5,
        c6,
        c7,
        d0,
        d1,
        d2,
        d3,
        d4,
        d5,
        d6,
        d7,
    ] = *w;
    (
        u64::from_le_bytes([a0, a1, a2, a3, a4, a5, a6, a7]),
        u64::from_le_bytes([b0, b1, b2, b3, b4, b5, b6, b7]),
        u64::from_le_bytes([c0, c1, c2, c3, c4, c5, c6, c7]),
        u64::from_le_bytes([d0, d1, d2, d3, d4, d5, d6, d7]),
    )
}

/// Packs 8 `u16` code units into two little-endian `u64` words (units 0..4, units 4..8).
#[inline(always)]
pub(super) const fn u16x8_words(w: &[u16; 8]) -> (u64, u64) {
    let [a0, a1, a2, a3, b0, b1, b2, b3] = *w;
    (u16x4_word(&[a0, a1, a2, a3]), u16x4_word(&[b0, b1, b2, b3]))
}

/// Packs 16 `u16` code units into four little-endian `u64` words (units 0..4, 4..8, 8..12, 12..16).
#[cfg(target_arch = "x86_64")]
#[inline(always)]
pub(super) const fn u16x16_words(w: &[u16; 16]) -> (u64, u64, u64, u64) {
    let [
        a0,
        a1,
        a2,
        a3,
        b0,
        b1,
        b2,
        b3,
        c0,
        c1,
        c2,
        c3,
        d0,
        d1,
        d2,
        d3,
    ] = *w;
    (
        u16x4_word(&[a0, a1, a2, a3]),
        u16x4_word(&[b0, b1, b2, b3]),
        u16x4_word(&[c0, c1, c2, c3]),
        u16x4_word(&[d0, d1, d2, d3]),
    )
}

/// Safe x86-64 vector load helpers (SSE2 and AVX2; zero raw pointers).
#[cfg(target_arch = "x86_64")]
mod x86 {
    use core::arch::x86_64::{__m128i, __m256i, _mm_set_epi64x, _mm256_set_epi64x};

    #[target_feature(enable = "sse2")]
    #[inline]
    pub(super) fn load_u8x16(w: &[u8; 16]) -> __m128i {
        let (lo, hi) = super::u8x16_words(w);
        _mm_set_epi64x(hi as i64, lo as i64)
    }

    #[target_feature(enable = "sse2")]
    #[inline]
    pub(super) fn load_u8x8_pair(lo: &[u8; 8], hi: &[u8; 8]) -> __m128i {
        _mm_set_epi64x(
            u64::from_le_bytes(*hi) as i64,
            u64::from_le_bytes(*lo) as i64,
        )
    }

    #[target_feature(enable = "sse2")]
    #[inline]
    pub(super) fn load_u16x8(w: &[u16; 8]) -> __m128i {
        let (lo, hi) = super::u16x8_words(w);
        _mm_set_epi64x(hi as i64, lo as i64)
    }

    #[target_feature(enable = "sse2")]
    #[inline]
    pub(super) fn load_u16x4_pair(lo: &[u16; 4], hi: &[u16; 4]) -> __m128i {
        _mm_set_epi64x(super::u16x4_word(hi) as i64, super::u16x4_word(lo) as i64)
    }

    #[target_feature(enable = "avx2")]
    #[inline]
    pub(super) fn load_u8x32(w: &[u8; 32]) -> __m256i {
        let (w0, w1, w2, w3) = super::u8x32_words(w);
        _mm256_set_epi64x(w3 as i64, w2 as i64, w1 as i64, w0 as i64)
    }

    #[target_feature(enable = "avx2")]
    #[inline]
    pub(super) fn load_u8x16_pair(lo: &[u8; 16], hi: &[u8; 16]) -> __m256i {
        let (w0, w1) = super::u8x16_words(lo);
        let (w2, w3) = super::u8x16_words(hi);
        _mm256_set_epi64x(w3 as i64, w2 as i64, w1 as i64, w0 as i64)
    }

    #[target_feature(enable = "avx2")]
    #[inline]
    pub(super) fn table_256(t: &[u8; 16]) -> __m256i {
        let (lo, hi) = super::u8x16_words(t);
        _mm256_set_epi64x(hi as i64, lo as i64, hi as i64, lo as i64)
    }

    #[target_feature(enable = "avx2")]
    #[inline]
    pub(super) fn load_u16x16(w: &[u16; 16]) -> __m256i {
        let (w0, w1, w2, w3) = super::u16x16_words(w);
        _mm256_set_epi64x(w3 as i64, w2 as i64, w1 as i64, w0 as i64)
    }

    #[target_feature(enable = "avx2")]
    #[inline]
    pub(super) fn load_u16x8_pair(lo: &[u16; 8], hi: &[u16; 8]) -> __m256i {
        let (w0, w1) = super::u16x8_words(lo);
        let (w2, w3) = super::u16x8_words(hi);
        _mm256_set_epi64x(w3 as i64, w2 as i64, w1 as i64, w0 as i64)
    }
}

/// Safe aarch64 little-endian NEON vector load and lane-mask helpers (zero raw pointers).
#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
mod neon {
    use core::arch::aarch64::{
        uint8x16_t, uint16x8_t, vcombine_u64, vcreate_u64, vdupq_n_u64, vget_lane_u64,
        vreinterpret_u64_u8, vreinterpretq_u8_u64, vreinterpretq_u16_u8, vreinterpretq_u16_u64,
        vsetq_lane_u64, vshrn_n_u16,
    };

    #[target_feature(enable = "neon")]
    #[inline]
    pub(super) fn load_u8x16(w: &[u8; 16]) -> uint8x16_t {
        let (lo, hi) = super::u8x16_words(w);
        vreinterpretq_u8_u64(vsetq_lane_u64::<1>(hi, vdupq_n_u64(lo)))
    }

    #[target_feature(enable = "neon")]
    #[inline]
    pub(super) fn load_u8x8_pair(lo: &[u8; 8], hi: &[u8; 8]) -> uint8x16_t {
        vreinterpretq_u8_u64(vcombine_u64(
            vcreate_u64(u64::from_le_bytes(*lo)),
            vcreate_u64(u64::from_le_bytes(*hi)),
        ))
    }

    #[target_feature(enable = "neon")]
    #[inline]
    pub(super) fn load_u16x8(w: &[u16; 8]) -> uint16x8_t {
        let (lo, hi) = super::u16x8_words(w);
        vreinterpretq_u16_u64(vsetq_lane_u64::<1>(hi, vdupq_n_u64(lo)))
    }

    #[target_feature(enable = "neon")]
    #[inline]
    pub(super) fn load_u16x4_pair(lo: &[u16; 4], hi: &[u16; 4]) -> uint16x8_t {
        vreinterpretq_u16_u64(vcombine_u64(
            vcreate_u64(super::u16x4_word(lo)),
            vcreate_u64(super::u16x4_word(hi)),
        ))
    }

    /// Compresses a 16-byte compare result (each byte 0x00 or 0xFF) to 4 bits per lane:
    /// lane `i` occupies bits `4*i .. 4*i + 4`.
    #[target_feature(enable = "neon")]
    #[inline]
    pub(super) fn nibble_bits(matches: uint8x16_t) -> u64 {
        vget_lane_u64::<0>(vreinterpret_u64_u8(vshrn_n_u16::<4>(vreinterpretq_u16_u8(
            matches,
        ))))
    }

    /// Compresses an 8-lane `u16` compare result (each lane 0x0000 or 0xFFFF) to 8 bits per
    /// lane: lane `i` occupies bits `8*i .. 8*i + 8`.
    #[target_feature(enable = "neon")]
    #[inline]
    pub(super) fn u16_lane_bits(matches: uint16x8_t) -> u64 {
        vget_lane_u64::<0>(vreinterpret_u64_u8(vshrn_n_u16::<4>(matches)))
    }
}

/// Safe wasm32 `simd128` vector load helpers (compiled only when `simd128` is enabled).
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
mod wasm {
    use core::arch::wasm32::{u64x2, v128};

    #[inline]
    pub(super) fn load_u8x16(w: &[u8; 16]) -> v128 {
        let (lo, hi) = super::u8x16_words(w);
        u64x2(lo, hi)
    }

    #[inline]
    pub(super) fn load_u8x8_pair(lo: &[u8; 8], hi: &[u8; 8]) -> v128 {
        u64x2(u64::from_le_bytes(*lo), u64::from_le_bytes(*hi))
    }

    #[inline]
    pub(super) fn load_u16x8(w: &[u16; 8]) -> v128 {
        let (lo, hi) = super::u16x8_words(w);
        u64x2(lo, hi)
    }

    #[inline]
    pub(super) fn load_u16x4_pair(lo: &[u16; 4], hi: &[u16; 4]) -> v128 {
        u64x2(super::u16x4_word(lo), super::u16x4_word(hi))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Bodies exercised by the twin tests: every available non-scalar body on this CPU/build, or
    /// when `EP9_SIMD` is set, the exact picked body (including `scalar` if forced).
    fn bodies_under_test() -> Vec<Picked> {
        if std::env::var_os("EP9_SIMD").is_some() {
            return vec![pick()];
        }
        Body::ALL
            .into_iter()
            .filter(|b| *b != Body::Scalar)
            .filter_map(Picked::new)
            .collect()
    }

    /// Small fixed-seed splitmix64 PRNG.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        }

        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
    }

    #[test]
    fn force_grammar() {
        assert_eq!(forced_name(Some("rx1=sse2,neon")), Some("sse2"));
        assert_eq!(forced_name(Some("neon, rx1 = ssse3")), Some("ssse3"));
        assert_eq!(forced_name(Some("url-scan=sse2,swar")), Some("swar"));
        assert_eq!(forced_name(Some("swar,scalar")), Some("swar"));
        assert_eq!(forced_name(Some("rx1=avx2")), Some("avx2"));
        assert_eq!(forced_name(Some("url-scan=neon")), None);
        assert_eq!(forced_name(Some("")), None);
        assert_eq!(forced_name(None), None);

        let best = choose(None);
        assert_eq!(choose(Some("rx1=nope")), best);
        assert_eq!(choose(Some("scalar")), Picked::SCALAR);
        assert_eq!(choose(Some("swar")).body(), Body::Swar);
        for body in Body::ALL {
            let want = Picked::new(body).unwrap_or(best);
            let pair = format!("{TABLE_NAME}={}", body.name());
            assert_eq!(choose(Some(&pair)), want, "{pair}");
            assert_eq!(choose(Some(body.name())), want, "{}", body.name());
        }
    }

    #[test]
    fn report_line() {
        let line = simd_report();
        let words: Vec<&str> = line.split(' ').collect();
        assert_eq!(words.first(), Some(&"SIMD-REPORT-RX1"));
        assert_eq!(
            words.get(1),
            Some(&format!("target={}", std::env::consts::ARCH).as_str())
        );
        let keys: Vec<&str> = words
            .iter()
            .skip(2)
            .map(|w| w.split('=').next().unwrap())
            .collect();
        assert_eq!(keys, ["sse2", "ssse3", "avx2", "neon", "simd128", "rx1"]);
        let want = format!("rx1={}", pick().body().name());
        assert!(words.contains(&want.as_str()), "{line}");
    }

    #[cfg(not(target_feature = "simd128"))]
    #[test]
    fn build_without_simd128_runs_no_simd128_body() {
        let line = simd_report();
        assert!(line.contains(" simd128=no "), "{line}");
        assert!(!line.contains("=simd128"), "{line}");
        assert!(!Body::Simd128.available());
    }

    /// Exhaustive small-length twin test (`0..=80`): single target placed at every position,
    /// edge byte & `u16` values (`0x00, 0x7F, 0x80, 0xFF, 0x7FFF, 0x8000, 0xFFFF`), masks,
    /// bit tables, and `limit` boundaries.
    #[test]
    fn twin_exhaustive_small() {
        println!("twin_exhaustive_small: {}", simd_report());
        let bodies = bodies_under_test();
        assert!(!bodies.is_empty(), "at least one body under test");

        const EDGE_U8: [u8; 9] = [0x00, 0x01, 0x41, 0x61, 0x7E, 0x7F, 0x80, 0xFE, 0xFF];
        const EDGE_U16: [u16; 11] = [
            0x0000, 0x0001, 0x0041, 0x007F, 0x0080, 0x00FF, 0x0100, 0x7FFE, 0x7FFF, 0x8000, 0xFFFF,
        ];
        const TABLES: [[u8; 16]; 5] = [
            [0x00; 16],
            [0xFF; 16],
            [
                0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x80,
            ],
            [
                0x55, 0xAA, 0x33, 0xCC, 0x0F, 0xF0, 0x81, 0x18, 0x01, 0x02, 0x04, 0x08, 0x10, 0x20,
                0x40, 0x80,
            ],
            // ASCII word-like bitset (digits + letters + '_')
            [
                0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xFF, 0x03, 0xFE, 0xFF, 0xFF, 0x87, 0xFE, 0xFF,
                0xFF, 0x07,
            ],
        ];

        for &p in &bodies {
            let bname = p.body().name();
            // --- 1-byte (u8) ---
            for len in 0..=80usize {
                for &filler in &[0x2Eu8, 0x00, 0x7F, 0x80, 0xFF] {
                    let base = vec![filler; len];
                    // Check empty/all-filler first
                    for &needle in &EDGE_U8 {
                        assert_eq!(
                            scan::find_char_u8_with(p, &base, needle),
                            scan::scalar_char_u8(&base, needle),
                            "{bname} char_u8 len={len} filler={filler:#x} needle={needle:#x}"
                        );
                    }
                    for &(ch, mask) in &[(0x41u8, 0xDFu8), (0x00, 0x00), (0x00, 0x80), (0x80, 0x80)]
                    {
                        assert_eq!(
                            scan::find_char_and_u8_with(p, &base, ch, mask),
                            scan::scalar_char_and_u8(&base, ch, mask),
                            "{bname} char_and_u8 len={len}"
                        );
                    }
                    for &(c1, c2) in &[(0x00u8, 0xFFu8), (0x7F, 0x80), (0x41, 0x61)] {
                        assert_eq!(
                            scan::find_char_or_char_u8_with(p, &base, c1, c2),
                            scan::scalar_char_or_u8(&base, c1, c2),
                            "{bname} char_or_u8 len={len}"
                        );
                    }
                    for tbl in &TABLES {
                        assert_eq!(
                            scan::find_bit_in_table_u8_with(p, &base, tbl),
                            scan::scalar_bit_table_u8(&base, tbl),
                            "{bname} bit_table_u8 len={len}"
                        );
                        for &lim in &[0x00u8, 0x7E, 0x7F, 0x80, 0xFE, 0xFF] {
                            assert_eq!(
                                scan::find_gt_or_not_bit_in_table_u8_with(p, &base, lim, tbl),
                                scan::scalar_gt_not_bit_u8(&base, lim, tbl),
                                "{bname} gt_not_bit_u8 len={len} lim={lim:#x}"
                            );
                        }
                    }
                }
                // Place every edge byte at every position of a buffer of length `len`.
                let base = vec![0x61u8; len]; // 'a'
                for pos in 0..len {
                    for &val in &EDGE_U8 {
                        let mut buf = base.clone();
                        buf[pos] = val;
                        assert_eq!(
                            scan::find_char_u8_with(p, &buf, val),
                            scan::scalar_char_u8(&buf, val),
                            "{bname} char_u8 len={len} pos={pos} val={val:#x}"
                        );
                        assert_eq!(
                            scan::find_char_and_u8_with(p, &buf, val & 0xDF, 0xDF),
                            scan::scalar_char_and_u8(&buf, val & 0xDF, 0xDF),
                            "{bname} char_and_u8 len={len} pos={pos} val={val:#x}"
                        );
                        assert_eq!(
                            scan::find_char_or_char_u8_with(p, &buf, 0x1B, val),
                            scan::scalar_char_or_u8(&buf, 0x1B, val),
                            "{bname} char_or_u8 len={len} pos={pos} val={val:#x}"
                        );
                        // Single-bit table targeting `val & 0x7F`
                        let mut single = [0u8; 16];
                        single[((val & 0x7F) >> 3) as usize] = 1 << (val & 7);
                        assert_eq!(
                            scan::find_bit_in_table_u8_with(p, &buf, &single),
                            scan::scalar_bit_table_u8(&buf, &single),
                            "{bname} bit_table_u8 single len={len} pos={pos} val={val:#x}"
                        );
                        // All-1 table except bit for `val & 0x7F`, plus limit checks around `val`
                        let inv = single.map(|b| !b);
                        for lim in [val.saturating_sub(1), val, 0x7F, 0x80, 0xFF] {
                            assert_eq!(
                                scan::find_gt_or_not_bit_in_table_u8_with(p, &buf, lim, &inv),
                                scan::scalar_gt_not_bit_u8(&buf, lim, &inv),
                                "{bname} gt_not_bit_u8 len={len} pos={pos} val={val:#x} lim={lim:#x}"
                            );
                            // Also with all-1s table so ONLY `>` triggers!
                            assert_eq!(
                                scan::find_gt_or_not_bit_in_table_u8_with(
                                    p,
                                    &buf,
                                    lim,
                                    &[0xFF; 16]
                                ),
                                scan::scalar_gt_not_bit_u8(&buf, lim, &[0xFF; 16]),
                                "{bname} gt_only_u8 len={len} pos={pos} val={val:#x} lim={lim:#x}"
                            );
                        }
                    }
                }
            }

            // --- 2-byte (u16) ---
            for len in 0..=80usize {
                for &filler in &[0x0061u16, 0x0000, 0x007F, 0x0080, 0x7FFF, 0x8000, 0xFFFF] {
                    let base = vec![filler; len];
                    for &needle in &EDGE_U16 {
                        assert_eq!(
                            scan::find_char_u16_with(p, &base, needle),
                            scan::scalar_char_u16(&base, needle),
                            "{bname} char_u16 len={len} filler={filler:#x} needle={needle:#x}"
                        );
                    }
                    for &(ch, mask) in &[
                        (0x0041u16, 0xFFDFu16),
                        (0x0000, 0x0000),
                        (0x8000, 0x8000),
                        (0x0080, 0x00FF),
                    ] {
                        assert_eq!(
                            scan::find_char_and_u16_with(p, &base, ch, mask),
                            scan::scalar_char_and_u16(&base, ch, mask),
                            "{bname} char_and_u16 len={len}"
                        );
                    }
                    for &(c1, c2) in &[(0x0000u16, 0xFFFFu16), (0x7FFF, 0x8000), (0x0041, 0x0100)] {
                        assert_eq!(
                            scan::find_char_or_char_u16_with(p, &base, c1, c2),
                            scan::scalar_char_or_u16(&base, c1, c2),
                            "{bname} char_or_u16 len={len}"
                        );
                    }
                    for tbl in &TABLES {
                        assert_eq!(
                            scan::find_bit_in_table_u16_with(p, &base, tbl),
                            scan::scalar_bit_table_u16(&base, tbl),
                            "{bname} bit_table_u16 len={len}"
                        );
                        for &lim in &[0x0000u16, 0x007F, 0x0080, 0x7FFF, 0x8000, 0xFFFE, 0xFFFF] {
                            assert_eq!(
                                scan::find_gt_or_not_bit_in_table_u16_with(p, &base, lim, tbl),
                                scan::scalar_gt_not_bit_u16(&base, lim, tbl),
                                "{bname} gt_not_bit_u16 len={len} lim={lim:#x}"
                            );
                        }
                    }
                }
                let base = vec![0x0061u16; len]; // 'a'
                for pos in 0..len {
                    for &val in &EDGE_U16 {
                        let mut buf = base.clone();
                        buf[pos] = val;
                        assert_eq!(
                            scan::find_char_u16_with(p, &buf, val),
                            scan::scalar_char_u16(&buf, val),
                            "{bname} char_u16 len={len} pos={pos} val={val:#x}"
                        );
                        assert_eq!(
                            scan::find_char_and_u16_with(p, &buf, val & 0xFFDF, 0xFFDF),
                            scan::scalar_char_and_u16(&buf, val & 0xFFDF, 0xFFDF),
                            "{bname} char_and_u16 len={len} pos={pos} val={val:#x}"
                        );
                        assert_eq!(
                            scan::find_char_or_char_u16_with(p, &buf, 0x001B, val),
                            scan::scalar_char_or_u16(&buf, 0x001B, val),
                            "{bname} char_or_u16 len={len} pos={pos} val={val:#x}"
                        );
                        let mut single = [0u8; 16];
                        single[((val & 0x7F) >> 3) as usize] = 1 << (val & 7);
                        assert_eq!(
                            scan::find_bit_in_table_u16_with(p, &buf, &single),
                            scan::scalar_bit_table_u16(&buf, &single),
                            "{bname} bit_table_u16 single len={len} pos={pos} val={val:#x}"
                        );
                        let inv = single.map(|b| !b);
                        for lim in [val.saturating_sub(1), val, 0x007F, 0x7FFF, 0x8000, 0xFFFF] {
                            assert_eq!(
                                scan::find_gt_or_not_bit_in_table_u16_with(p, &buf, lim, &inv),
                                scan::scalar_gt_not_bit_u16(&buf, lim, &inv),
                                "{bname} gt_not_bit_u16 len={len} pos={pos} val={val:#x} lim={lim:#x}"
                            );
                            // All-1s table so ONLY `>` triggers (critical test for signed packs_epi16!)
                            assert_eq!(
                                scan::find_gt_or_not_bit_in_table_u16_with(
                                    p,
                                    &buf,
                                    lim,
                                    &[0xFF; 16]
                                ),
                                scan::scalar_gt_not_bit_u16(&buf, lim, &[0xFF; 16]),
                                "{bname} gt_only_u16 len={len} pos={pos} val={val:#x} lim={lim:#x}"
                            );
                        }
                    }
                }
            }
        }
    }

    /// Every byte value `0..=255` at every lane of a 40-byte buffer (covers 16B & 32B windows and
    /// overlapped tail) for bit-table and gt-or-not-bit-table, plus `u16` high-bit mod-128 aliasing.
    #[test]
    fn twin_all_byte_values_and_u16_aliasing() {
        let bodies = bodies_under_test();
        for &p in &bodies {
            let bname = p.body().name();
            for byte in 0..=255u8 {
                let mut single = [0u8; 16];
                single[((byte & 0x7F) >> 3) as usize] = 1 << (byte & 7);
                let filler = byte.wrapping_add(1);
                let mut buf = vec![filler; 40];
                let pos = (byte as usize) % 40;
                buf[pos] = byte;
                assert_eq!(
                    scan::find_char_u8_with(p, &buf, byte),
                    scan::scalar_char_u8(&buf, byte),
                    "{bname} all-byte char_u8 byte={byte:#x}"
                );
                assert_eq!(
                    scan::find_bit_in_table_u8_with(p, &buf, &single),
                    scan::scalar_bit_table_u8(&buf, &single),
                    "{bname} all-byte bit_table_u8 byte={byte:#x}"
                );
                // u16 aliasing: high bits (0x0080, 0x0100, 0x8000, 0xFF80) must alias modulo 128!
                let mut buf16 = vec![u16::from(filler); 40];
                let high = [0x0000u16, 0x0080, 0x0100, 0x7F80, 0x8000, 0xFF00][pos % 6];
                buf16[pos] = high | u16::from(byte & 0x7F);
                assert_eq!(
                    scan::find_bit_in_table_u16_with(p, &buf16, &single),
                    scan::scalar_bit_table_u16(&buf16, &single),
                    "{bname} u16 alias bit_table byte={byte:#x} high={high:#x}"
                );
                let limit = [0x007Fu16, 0x00FF, 0x7FFF, 0x8000, 0xFF00, 0xFFFF][pos % 6];
                let inv = single.map(|b| !b);
                assert_eq!(
                    scan::find_gt_or_not_bit_in_table_u16_with(p, &buf16, limit, &inv),
                    scan::scalar_gt_not_bit_u16(&buf16, limit, &inv),
                    "{bname} u16 alias gt_not_bit byte={byte:#x} high={high:#x} lim={limit:#x}"
                );
            }
        }
    }

    /// Top-level `u32`-parameter fast exits (out-of-range chars, impossible masks, empty/full
    /// tables, `limit >= 0xFF` / `0xFFFF`).
    #[test]
    fn fast_exits_match_scalar() {
        let b = b"abcdef0123456789abcdef0123456789";
        let u: Vec<u16> = b.iter().map(|&c| u16::from(c)).collect();

        assert_eq!(scan::find_char_u8(b, 0x100), None);
        assert_eq!(scan::find_char_u16(&u, 0x1_0000), None);

        assert_eq!(scan::find_char_and_u8(b, 0x100, 0xFFFF), None);
        assert_eq!(scan::find_char_and_u8(b, 0x61, 0xDF), None); // 0x61 & !0xDF = 0x20 != 0
        assert_eq!(scan::find_char_and_u8(b, 0x00, 0x00), Some(0));
        assert_eq!(scan::find_char_and_u8(&[], 0x00, 0x00), None);
        assert_eq!(scan::find_char_and_u8(b, 0x41, 0xFFFF_FFDF), Some(0));
        assert_eq!(scan::find_char_and_u16(&u, 0x1_0000, 0xFFFF_FFFF), None);
        assert_eq!(scan::find_char_and_u16(&u, 0x61, 0xFFDF), None);
        assert_eq!(scan::find_char_and_u16(&u, 0x00, 0x00), Some(0));
        assert_eq!(scan::find_char_and_u16(&[], 0x00, 0x00), None);

        assert_eq!(scan::find_char_or_char_u8(b, 0x100, 0x200), None);
        assert_eq!(
            scan::find_char_or_char_u8(b, 0x100, u32::from(b'9')),
            Some(15)
        );
        assert_eq!(
            scan::find_char_or_char_u8(b, u32::from(b'9'), 0x200),
            Some(15)
        );
        assert_eq!(scan::find_char_or_char_u16(&u, 0x1_0000, 0x2_0000), None);
        assert_eq!(
            scan::find_char_or_char_u16(&u, 0x1_0000, u32::from(b'9')),
            Some(15)
        );

        assert_eq!(scan::find_bit_in_table_u8(b, &[0; 16]), None);
        assert_eq!(scan::find_bit_in_table_u8(b, &[0xFF; 16]), Some(0));
        assert_eq!(scan::find_bit_in_table_u8(&[], &[0xFF; 16]), None);
        assert_eq!(scan::find_bit_in_table_u16(&u, &[0; 16]), None);
        assert_eq!(scan::find_bit_in_table_u16(&u, &[0xFF; 16]), Some(0));
        assert_eq!(scan::find_bit_in_table_u16(&[], &[0xFF; 16]), None);

        assert_eq!(
            scan::find_gt_or_not_bit_in_table_u8(b, 0xFF, &[0; 16]),
            Some(0)
        );
        assert_eq!(
            scan::find_gt_or_not_bit_in_table_u8(&[], 0xFF, &[0; 16]),
            None
        );
        assert_eq!(
            scan::find_gt_or_not_bit_in_table_u8(b, 0x100, &[0xFF; 16]),
            None
        );
        assert_eq!(
            scan::find_gt_or_not_bit_in_table_u16(&u, 0xFFFF, &[0; 16]),
            Some(0)
        );
        assert_eq!(
            scan::find_gt_or_not_bit_in_table_u16(&[], 0xFFFF, &[0; 16]),
            None
        );
        assert_eq!(
            scan::find_gt_or_not_bit_in_table_u16(&u, 0x1_0000, &[0xFF; 16]),
            None
        );
    }

    /// Seeded random twin test on buffers of length `0..=4096` (covers multi-chunk SIMD loops,
    /// overlapped tails, and sparse/dense hits across all 5 scanners × `{u8, u16}`).
    #[test]
    fn twin_random() {
        println!("twin_random: {}", simd_report());
        let bodies = bodies_under_test();
        let n_cases: usize = if cfg!(miri) { 100 } else { 2_000 };
        let max_len: usize = if cfg!(miri) { 160 } else { 4_096 };
        let mut rng = Rng(0x5EED_0017_00C1_51D0);

        for case in 0..n_cases {
            let len = rng.below(max_len + 1);
            let filler_u8 = (rng.next() & 0xFF) as u8;
            let mut hay8 = vec![filler_u8; len];
            if len > 0 {
                let hits = rng.below(5);
                for _ in 0..hits {
                    let at = rng.below(len);
                    hay8[at] = rng.next() as u8;
                }
            }
            let c1_8 = rng.next() as u8;
            let c2_8 = rng.next() as u8;
            let mask8 = rng.next() as u8;
            let ch_and8 = c1_8 & mask8;
            let mut tbl = [0u8; 16];
            if rng.below(4) == 0 {
                // Sparse table (1-3 bits set) so scans travel deep into the buffer
                for _ in 0..rng.below(4) {
                    let bit = (rng.next() & 0x7F) as usize;
                    tbl[bit >> 3] |= 1 << (bit & 7);
                }
            } else {
                for slot in &mut tbl {
                    *slot = rng.next() as u8;
                }
            }
            let lim8 = rng.next() as u8;
            let mut inv_tbl = [0xFFu8; 16];
            if rng.below(2) == 0 {
                // Keep filler in table so `gt_or_not_bit` travels deep
                inv_tbl[((filler_u8 & 0x7F) >> 3) as usize] |= 1 << (filler_u8 & 7);
                let bit = (rng.next() & 0x7F) as usize;
                inv_tbl[bit >> 3] &= !(1 << (bit & 7));
            } else {
                inv_tbl = tbl;
            }
            let lim8_deep = if rng.below(2) == 0 {
                filler_u8.max(lim8)
            } else {
                lim8
            };

            let filler_u16 = (rng.next() & 0xFFFF) as u16;
            let mut hay16 = vec![filler_u16; len];
            if len > 0 {
                let hits = rng.below(5);
                for _ in 0..hits {
                    let at = rng.below(len);
                    hay16[at] = rng.next() as u16;
                }
            }
            let c1_16 = rng.next() as u16;
            let c2_16 = rng.next() as u16;
            let mask16 = rng.next() as u16;
            let ch_and16 = c1_16 & mask16;
            let lim16 = if rng.below(2) == 0 {
                filler_u16.max(rng.next() as u16)
            } else {
                rng.next() as u16
            };

            let exp_char8 = scan::scalar_char_u8(&hay8, c1_8);
            let exp_and8 = scan::scalar_char_and_u8(&hay8, ch_and8, mask8);
            let exp_or8 = scan::scalar_char_or_u8(&hay8, c1_8, c2_8);
            let exp_bit8 = scan::scalar_bit_table_u8(&hay8, &tbl);
            let exp_gt8 = scan::scalar_gt_not_bit_u8(&hay8, lim8_deep, &inv_tbl);

            let exp_char16 = scan::scalar_char_u16(&hay16, c1_16);
            let exp_and16 = scan::scalar_char_and_u16(&hay16, ch_and16, mask16);
            let exp_or16 = scan::scalar_char_or_u16(&hay16, c1_16, c2_16);
            let exp_bit16 = scan::scalar_bit_table_u16(&hay16, &tbl);
            let exp_gt16 = scan::scalar_gt_not_bit_u16(&hay16, lim16, &inv_tbl);

            for &p in &bodies {
                let bname = p.body().name();
                assert_eq!(
                    scan::find_char_u8_with(p, &hay8, c1_8),
                    exp_char8,
                    "case {case} len={len} {bname} char_u8"
                );
                assert_eq!(
                    scan::find_char_and_u8_with(p, &hay8, ch_and8, mask8),
                    exp_and8,
                    "case {case} len={len} {bname} char_and_u8"
                );
                assert_eq!(
                    scan::find_char_or_char_u8_with(p, &hay8, c1_8, c2_8),
                    exp_or8,
                    "case {case} len={len} {bname} char_or_u8"
                );
                assert_eq!(
                    scan::find_bit_in_table_u8_with(p, &hay8, &tbl),
                    exp_bit8,
                    "case {case} len={len} {bname} bit_table_u8"
                );
                assert_eq!(
                    scan::find_gt_or_not_bit_in_table_u8_with(p, &hay8, lim8_deep, &inv_tbl),
                    exp_gt8,
                    "case {case} len={len} {bname} gt_not_bit_u8"
                );

                assert_eq!(
                    scan::find_char_u16_with(p, &hay16, c1_16),
                    exp_char16,
                    "case {case} len={len} {bname} char_u16"
                );
                assert_eq!(
                    scan::find_char_and_u16_with(p, &hay16, ch_and16, mask16),
                    exp_and16,
                    "case {case} len={len} {bname} char_and_u16"
                );
                assert_eq!(
                    scan::find_char_or_char_u16_with(p, &hay16, c1_16, c2_16),
                    exp_or16,
                    "case {case} len={len} {bname} char_or_u16"
                );
                assert_eq!(
                    scan::find_bit_in_table_u16_with(p, &hay16, &tbl),
                    exp_bit16,
                    "case {case} len={len} {bname} bit_table_u16"
                );
                assert_eq!(
                    scan::find_gt_or_not_bit_in_table_u16_with(p, &hay16, lim16, &inv_tbl),
                    exp_gt16,
                    "case {case} len={len} {bname} gt_not_bit_u16"
                );
            }
        }
    }

    /// `find_in_set` and `find_in_sets` against [`scan::UnitSet::has`]: every body, all lengths
    /// 0..=130, random sets with few, half and most of the units, and the three forms above 256.
    #[test]
    fn twin_sets() {
        let mut r = Rng(0x5E75);
        let set = |r: &mut Rng| {
            let mut low = [0u8; 32];
            let (a, b) = (r.next(), r.below(4));
            for (i, byte) in low.iter_mut().enumerate() {
                let (x, y) = (r.next() as u8, r.next() as u8);
                *byte = match b {
                    0 => u8::from(i == (a % 32) as usize) << (a >> 61),
                    1 => x & y,
                    2 => x,
                    _ => x | y,
                };
            }
            let (above_mask, above) = [(0, 0), (0, 1), (0xFF00, 0x2000)][r.below(3)];
            scan::UnitSet {
                low,
                above_mask,
                above,
            }
        };
        for p in bodies_under_test() {
            let name = p.body().name();
            for n in 0..=if cfg!(miri) { 40 } else { 130usize } {
                for _ in 0..if cfg!(miri) { 2 } else { 24 } {
                    let (a, b) = (set(&mut r), set(&mut r));
                    // Mostly units that are not in the set, so a hit is anywhere.
                    let mut units = |s: &scan::UnitSet, wide: bool| -> Vec<u16> {
                        let rare = r.below(n + 2);
                        (0..n)
                            .map(|_| {
                                let mut c = 0;
                                for _ in 0..=rare.min(20) {
                                    c = match r.below(if wide { 4 } else { 1 }) {
                                        0 => r.below(256),
                                        1 => 0x2000 + r.below(256),
                                        2 => 0x100 + r.below(0x300),
                                        _ => r.below(0x1_0000),
                                    } as u16;
                                    if !s.has(u32::from(c)) {
                                        break;
                                    }
                                }
                                c
                            })
                            .collect()
                    };
                    let has = |s: &scan::UnitSet, c: u16| s.has(u32::from(c));
                    for wide in [false, true] {
                        let (x, y) = (units(&a, wide), units(&b, wide));
                        let one = x.iter().position(|&c| has(&a, c));
                        let two = (0..n).find(|&i| has(&a, x[i]) && has(&b, y[i]));
                        assert_eq!(scan::find_in_set_u16_with(p, &x, &a), one, "{name} {x:?}");
                        assert_eq!(
                            scan::find_in_sets_u16_with(p, &x, &y, &a, &b),
                            two,
                            "{name} {x:?} {y:?}"
                        );
                        if !wide {
                            let bytes = |v: &[u16]| v.iter().map(|&c| c as u8).collect::<Vec<_>>();
                            let (x, y) = (bytes(&x), bytes(&y));
                            assert_eq!(scan::find_in_set_u8_with(p, &x, &a), one, "{name} {x:?}");
                            assert_eq!(
                                scan::find_in_sets_u8_with(p, &x, &y, &a, &b),
                                two,
                                "{name} {x:?} {y:?}"
                            );
                        }
                    }
                }
            }
        }
        // Each unit alone, at each lane of the first vector.
        let s = set(&mut r);
        for p in bodies_under_test() {
            for c in 0..=0x2200u16 {
                let mut v = vec![c; 35];
                let hit = s.has(u32::from(c)).then_some(0);
                assert_eq!(scan::find_in_set_u16_with(p, &v, &s), hit, "{c:#x}");
                if let Ok(c) = u8::try_from(c) {
                    let v = vec![c; 35];
                    assert_eq!(scan::find_in_set_u8_with(p, &v, &s), hit, "{c:#x}");
                }
                v.clear();
            }
        }
    }

    /// `find_pair` against the scalar body: every body, all lengths 0..=130, near misses (one of
    /// the two units) at every place, a hit at every place and none.
    #[test]
    fn twin_pair() {
        for p in bodies_under_test() {
            let name = p.body().name();
            let max = if cfg!(miri) { 40 } else { 130 };
            for n in 0..=max {
                let mut a = vec![0x2Eu8; n];
                let mut b = vec![0x2Eu8; n];
                // Near misses: `a` alone at even places, `b` alone at odd places.
                for i in 0..n {
                    if i % 2 == 0 {
                        a[i] = 0xE9;
                    } else {
                        b[i] = 0x7F;
                    }
                }
                let wide =
                    |v: &[u8]| -> Vec<u16> { v.iter().map(|&x| 0x100 + u16::from(x)).collect() };
                assert_eq!(
                    scan::find_pair_u8_with(p, &a, &b, 0xE9, 0x7F),
                    None,
                    "{name} {n}"
                );
                assert_eq!(
                    scan::find_pair_u16_with(p, &wide(&a), &wide(&b), 0x1E9, 0x17F),
                    None,
                    "{name} {n}"
                );
                for hit in 0..n {
                    let (mut a, mut b) = (a.clone(), b.clone());
                    // A second hit at the end: the first one counts.
                    for at in [hit, n - 1] {
                        (a[at], b[at]) = (0xE9, 0x7F);
                    }
                    assert_eq!(
                        scan::find_pair_u8_with(p, &a, &b, 0xE9, 0x7F),
                        Some(hit),
                        "{name} {n}"
                    );
                    let (a, b) = (wide(&a), wide(&b));
                    assert_eq!(
                        scan::find_pair_u16_with(p, &a, &b, 0x1E9, 0x17F),
                        Some(hit),
                        "{name} {n}"
                    );
                    // Only the low byte matches: no hit.
                    assert_eq!(scan::find_pair_u16_with(p, &a, &b, 0xE9, 0x7F), None);
                }
            }
        }
        // The entry points: the views of one subject.
        let s = b"xaxbxxxxxxxxxxxxxxxxab";
        assert_eq!(scan::find_pair_u8(s, 1, b'a', b'b'), Some(20));
        assert_eq!(scan::find_pair_u8(s, 2, b'a', b'b'), Some(1));
        assert_eq!(scan::find_pair_u8(s, 22, b'x', b'b'), None);
        assert_eq!(scan::find_pair_u8(s, 40, b'x', b'b'), None);
        assert_eq!(scan::find_pair_u8(s, 21, b'x', b'b'), Some(0));
    }
}

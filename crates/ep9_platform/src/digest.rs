//! The block functions of SHA-1 and SHA-512 (FIPS 180-4) for `node:crypto`, in the form of the
//! SHA256 table of [`crate::simd`]: a portable body and the instructions of the processor.
//!
//! ```text
//!  sha1_blocks()    x86-64 SHA extensions | aarch64 FEAT_SHA1     | portable
//!  sha512_blocks()  x86-64 BMI2           | aarch64 FEAT_SHA512   | portable
//! ```
//!
//! No table of their own: SHA-1 has the feature bit of SHA-256 (`SHA_NI`, `SHA2`), so it takes the
//! pick of the table `sha256`, and SHA-512 is the portable body where that pick is `scalar`. So
//! `EP9_SIMD=scalar` turns all of them off. The BMI2 form is the portable body, compiled with
//! the rotations that keep their source (`rorx`). The SHA-512 instructions of x86-64 (2024 and later)
//! have no body: no machine of the tests has them.
//!
//! The order of the rounds and of the message schedule is the one of the RustCrypto crates `sha1`
//! and `sha2`; learned, not copied.

use crate::simd::{self, Sha256Body};

/// A SHA-1 block function: the compression function over each 64-byte block, in order.
pub type Sha1Blocks = fn(&mut [u32; 5], &[[u8; 64]]);

/// A SHA-512 block function (SHA-384 has the same one): over each 128-byte block, in order.
pub type Sha512Blocks = fn(&mut [u64; 8], &[[u8; 128]]);

/// The SHA-1 body of this process.
pub fn sha1_blocks() -> Sha1Blocks {
    match simd::sha256() {
        // SAFETY of the hand-out: `simd::sha256()` gives a body only when the CPU has its features,
        // and these functions need no others.
        #[cfg(target_arch = "x86_64")]
        Sha256Body::ShaNi => sha1_sha_ni,
        #[cfg(target_arch = "aarch64")]
        Sha256Body::ArmSha2 => sha1_armv8,
        _ => sha1_portable,
    }
}

/// The SHA-512 body of this process.
pub fn sha512_blocks() -> Sha512Blocks {
    #[cfg(target_arch = "aarch64")]
    if simd::sha256() != Sha256Body::Scalar && has_sha512() {
        return sha512_armv8;
    }
    #[cfg(target_arch = "x86_64")]
    if simd::sha256() != Sha256Body::Scalar && has_bmi() {
        return sha512_bmi2;
    }
    sha512_portable
}

/// Whether the CPU has BMI1 and BMI2. std keeps the answer.
#[cfg(target_arch = "x86_64")]
fn has_bmi() -> bool {
    std::arch::is_x86_feature_detected!("bmi1") && std::arch::is_x86_feature_detected!("bmi2")
}

/// Whether the CPU has NEON and FEAT_SHA512 (Rust's name for it is `sha3`: FEAT_SHA512 and
/// FEAT_SHA3 together). std keeps the answer.
#[cfg(target_arch = "aarch64")]
fn has_sha512() -> bool {
    std::arch::is_aarch64_feature_detected!("neon")
        && std::arch::is_aarch64_feature_detected!("sha3")
}

// ---- the portable bodies ---------------------------------------------------------------------------

/// SHA-1, portable: 5 rounds in a line, so no word moves from one name to the next.
pub fn sha1_portable(state: &mut [u32; 5], blocks: &[[u8; 64]]) {
    /// The word of round `i`: from the block, or from the 16 words before.
    macro_rules! word {
        ($w:ident, $i:expr) => {{
            if $i >= 16 {
                $w[$i & 15] =
                    ($w[($i + 13) & 15] ^ $w[($i + 8) & 15] ^ $w[($i + 2) & 15] ^ $w[$i & 15])
                        .rotate_left(1);
            }
            $w[$i & 15]
        }};
    }
    macro_rules! round {
        ($a:ident, $b:ident, $c:ident, $d:ident, $e:ident, $f:expr, $k:expr, $w:expr) => {
            $e = $a
                .rotate_left(5)
                .wrapping_add($f)
                .wrapping_add($e)
                .wrapping_add($k)
                .wrapping_add($w);
            $b = $b.rotate_left(30);
        };
    }
    macro_rules! rounds5 {
        ($a:ident, $b:ident, $c:ident, $d:ident, $e:ident, $f:ident, $k:expr, $w:ident, $i:expr) => {
            round!($a, $b, $c, $d, $e, $f($b, $c, $d), $k, word!($w, $i));
            round!($e, $a, $b, $c, $d, $f($a, $b, $c), $k, word!($w, $i + 1));
            round!($d, $e, $a, $b, $c, $f($e, $a, $b), $k, word!($w, $i + 2));
            round!($c, $d, $e, $a, $b, $f($d, $e, $a), $k, word!($w, $i + 3));
            round!($b, $c, $d, $e, $a, $f($c, $d, $e), $k, word!($w, $i + 4));
        };
    }
    #[inline(always)]
    fn choose(b: u32, c: u32, d: u32) -> u32 {
        d ^ (b & (c ^ d))
    }
    #[inline(always)]
    fn parity(b: u32, c: u32, d: u32) -> u32 {
        b ^ c ^ d
    }
    #[inline(always)]
    fn majority(b: u32, c: u32, d: u32) -> u32 {
        (b & c) | (d & (b | c))
    }
    for block in blocks {
        let mut w = [0u32; 16];
        for (to, from) in w.iter_mut().zip(block.as_chunks::<4>().0) {
            *to = u32::from_be_bytes(*from);
        }
        let [mut a, mut b, mut c, mut d, mut e] = *state;
        rounds5!(a, b, c, d, e, choose, SHA1_K[0], w, 0);
        rounds5!(a, b, c, d, e, choose, SHA1_K[0], w, 5);
        rounds5!(a, b, c, d, e, choose, SHA1_K[0], w, 10);
        rounds5!(a, b, c, d, e, choose, SHA1_K[0], w, 15);
        rounds5!(a, b, c, d, e, parity, SHA1_K[1], w, 20);
        rounds5!(a, b, c, d, e, parity, SHA1_K[1], w, 25);
        rounds5!(a, b, c, d, e, parity, SHA1_K[1], w, 30);
        rounds5!(a, b, c, d, e, parity, SHA1_K[1], w, 35);
        rounds5!(a, b, c, d, e, majority, SHA1_K[2], w, 40);
        rounds5!(a, b, c, d, e, majority, SHA1_K[2], w, 45);
        rounds5!(a, b, c, d, e, majority, SHA1_K[2], w, 50);
        rounds5!(a, b, c, d, e, majority, SHA1_K[2], w, 55);
        rounds5!(a, b, c, d, e, parity, SHA1_K[3], w, 60);
        rounds5!(a, b, c, d, e, parity, SHA1_K[3], w, 65);
        rounds5!(a, b, c, d, e, parity, SHA1_K[3], w, 70);
        rounds5!(a, b, c, d, e, parity, SHA1_K[3], w, 75);
        for (s, v) in state.iter_mut().zip([a, b, c, d, e]) {
            *s = s.wrapping_add(v);
        }
    }
}

/// The round constants of SHA-1, one for 20 rounds.
const SHA1_K: [u32; 4] = [0x5a82_7999, 0x6ed9_eba1, 0x8f1b_bcdc, 0xca62_c1d6];

/// The round constants of SHA-512.
static SHA512_K: [u64; 80] = [
    0x428a2f98d728ae22,
    0x7137449123ef65cd,
    0xb5c0fbcfec4d3b2f,
    0xe9b5dba58189dbbc,
    0x3956c25bf348b538,
    0x59f111f1b605d019,
    0x923f82a4af194f9b,
    0xab1c5ed5da6d8118,
    0xd807aa98a3030242,
    0x12835b0145706fbe,
    0x243185be4ee4b28c,
    0x550c7dc3d5ffb4e2,
    0x72be5d74f27b896f,
    0x80deb1fe3b1696b1,
    0x9bdc06a725c71235,
    0xc19bf174cf692694,
    0xe49b69c19ef14ad2,
    0xefbe4786384f25e3,
    0x0fc19dc68b8cd5b5,
    0x240ca1cc77ac9c65,
    0x2de92c6f592b0275,
    0x4a7484aa6ea6e483,
    0x5cb0a9dcbd41fbd4,
    0x76f988da831153b5,
    0x983e5152ee66dfab,
    0xa831c66d2db43210,
    0xb00327c898fb213f,
    0xbf597fc7beef0ee4,
    0xc6e00bf33da88fc2,
    0xd5a79147930aa725,
    0x06ca6351e003826f,
    0x142929670a0e6e70,
    0x27b70a8546d22ffc,
    0x2e1b21385c26c926,
    0x4d2c6dfc5ac42aed,
    0x53380d139d95b3df,
    0x650a73548baf63de,
    0x766a0abb3c77b2a8,
    0x81c2c92e47edaee6,
    0x92722c851482353b,
    0xa2bfe8a14cf10364,
    0xa81a664bbc423001,
    0xc24b8b70d0f89791,
    0xc76c51a30654be30,
    0xd192e819d6ef5218,
    0xd69906245565a910,
    0xf40e35855771202a,
    0x106aa07032bbd1b8,
    0x19a4c116b8d2d0c8,
    0x1e376c085141ab53,
    0x2748774cdf8eeb99,
    0x34b0bcb5e19b48a8,
    0x391c0cb3c5c95a63,
    0x4ed8aa4ae3418acb,
    0x5b9cca4f7763e373,
    0x682e6ff3d6b2b8a3,
    0x748f82ee5defb2fc,
    0x78a5636f43172f60,
    0x84c87814a1f0ab72,
    0x8cc702081a6439ec,
    0x90befffa23631e28,
    0xa4506cebde82bde9,
    0xbef9a3f7b2c67915,
    0xc67178f2e372532b,
    0xca273eceea26619c,
    0xd186b8c721c0c207,
    0xeada7dd6cde0eb1e,
    0xf57d4f7fee6ed178,
    0x06f067aa72176fba,
    0x0a637dc5a2c898a6,
    0x113f9804bef90dae,
    0x1b710b35131c471b,
    0x28db77f523047d84,
    0x32caab7b40c72493,
    0x3c9ebe0a15c9bebc,
    0x431d67c49c100d4c,
    0x4cc5d4becb3e42b6,
    0x597f299cfc657e2a,
    0x5fcb6fab3ad6faec,
    0x6c44198c4a475817,
];

/// SHA-512, portable: 8 rounds in a line, with the 16-word form of the schedule.
pub fn sha512_portable(state: &mut [u64; 8], blocks: &[[u8; 128]]) {
    sha512_body(state, blocks);
}

/// (see [`sha512_portable`]; it goes into each function that calls it, with the features of that one)
#[inline(always)]
fn sha512_body(state: &mut [u64; 8], blocks: &[[u8; 128]]) {
    macro_rules! round {
        ($a:ident, $b:ident, $c:ident, $d:ident, $e:ident, $f:ident, $g:ident, $h:ident, $w:ident, $r:expr, $i:expr) => {
            if $r != 0 {
                let (old, late) = ($w[($i + 1) & 15], $w[($i + 14) & 15]);
                let s0 = old.rotate_right(1) ^ old.rotate_right(8) ^ (old >> 7);
                let s1 = late.rotate_right(19) ^ late.rotate_right(61) ^ (late >> 6);
                $w[$i] = $w[$i]
                    .wrapping_add(s0)
                    .wrapping_add($w[($i + 9) & 15])
                    .wrapping_add(s1);
            }
            let s1 = $e.rotate_right(14) ^ $e.rotate_right(18) ^ $e.rotate_right(41);
            let t = $h
                .wrapping_add(s1)
                .wrapping_add($g ^ ($e & ($f ^ $g)))
                .wrapping_add(SHA512_K[$r + $i])
                .wrapping_add($w[$i]);
            let s0 = $a.rotate_right(28) ^ $a.rotate_right(34) ^ $a.rotate_right(39);
            $d = $d.wrapping_add(t);
            $h = t
                .wrapping_add(s0)
                .wrapping_add(($a & $b) | ($c & ($a | $b)));
        };
    }
    for block in blocks {
        let mut w = [0u64; 16];
        for (to, from) in w.iter_mut().zip(block.as_chunks::<8>().0) {
            *to = u64::from_be_bytes(*from);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
        for r in [0usize, 16, 32, 48, 64] {
            for i in [0usize, 8] {
                round!(a, b, c, d, e, f, g, h, w, r, i);
                round!(h, a, b, c, d, e, f, g, w, r, i + 1);
                round!(g, h, a, b, c, d, e, f, w, r, i + 2);
                round!(f, g, h, a, b, c, d, e, w, r, i + 3);
                round!(e, f, g, h, a, b, c, d, w, r, i + 4);
                round!(d, e, f, g, h, a, b, c, w, r, i + 5);
                round!(c, d, e, f, g, h, a, b, w, r, i + 6);
                round!(b, c, d, e, f, g, h, a, w, r, i + 7);
            }
        }
        for (s, v) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *s = s.wrapping_add(v);
        }
    }
}

// ---- the instructions of the processor --------------------------------------------------------------

/// The SHA-NI body as a safe function. Private: only [`sha1_blocks`] hands it out, after the check.
#[cfg(target_arch = "x86_64")]
fn sha1_sha_ni(state: &mut [u32; 5], blocks: &[[u8; 64]]) {
    // SAFETY: this function is reachable only through `sha1_blocks`, which gives it only where the
    // pick of the table `sha256` is SHA-NI: the CPU has SHA, SSE4.1 and SSSE3.
    unsafe { x86::sha1(state, blocks) }
}

/// The BMI2 form as a safe function. Private: only [`sha512_blocks`] hands it out, after the check.
#[cfg(target_arch = "x86_64")]
fn sha512_bmi2(state: &mut [u64; 8], blocks: &[[u8; 128]]) {
    /// # Safety
    /// The CPU has BMI1 and BMI2.
    #[target_feature(enable = "bmi1,bmi2")]
    unsafe fn body(state: &mut [u64; 8], blocks: &[[u8; 128]]) {
        sha512_body(state, blocks);
    }
    // SAFETY: this function is reachable only through `sha512_blocks`, which gives it only after
    // `has_bmi()`.
    unsafe { body(state, blocks) }
}

/// The ARMv8 body as a safe function. Private: only [`sha1_blocks`] hands it out, after the check.
#[cfg(target_arch = "aarch64")]
fn sha1_armv8(state: &mut [u32; 5], blocks: &[[u8; 64]]) {
    // SAFETY: this function is reachable only through `sha1_blocks`, which gives it only where the
    // pick of the table `sha256` is ARMv8 SHA2: the CPU has NEON, and Rust's feature `sha2` is
    // FEAT_SHA1 and FEAT_SHA256.
    unsafe { arm::sha1(state, blocks) }
}

/// The ARMv8.2 body as a safe function. Private: only [`sha512_blocks`] hands it out.
#[cfg(target_arch = "aarch64")]
fn sha512_armv8(state: &mut [u64; 8], blocks: &[[u8; 128]]) {
    // SAFETY: this function is reachable only through `sha512_blocks`, which gives it only after
    // `has_sha512()`.
    unsafe { arm::sha512(state, blocks) }
}

/// x86-64 SHA-NI. The vector of the state holds A in the high lane, and so do the words of the block.
#[cfg(target_arch = "x86_64")]
mod x86 {
    use core::arch::x86_64::{
        __m128i, _mm_add_epi32, _mm_extract_epi32, _mm_loadu_si128, _mm_set_epi32, _mm_set_epi64x,
        _mm_sha1msg1_epu32, _mm_sha1msg2_epu32, _mm_sha1nexte_epu32, _mm_sha1rnds4_epu32,
        _mm_shuffle_epi8, _mm_shuffle_epi32, _mm_storeu_si128, _mm_xor_si128,
    };

    /// 4 rounds with the function `$f`. E of these rounds comes from A of 4 rounds before (`$old`).
    macro_rules! rounds4 {
        ($abcd:ident, $old:ident, $w:expr, $f:literal) => {{
            let e = _mm_sha1nexte_epu32($old, $w);
            $old = $abcd;
            $abcd = _mm_sha1rnds4_epu32::<$f>($abcd, e);
        }};
    }

    /// The next 4 words from the 16 before (`w0` the oldest), then 4 rounds with them.
    macro_rules! next4 {
        ($abcd:ident, $old:ident, $w0:ident, $w1:ident, $w2:ident, $w3:ident, $f:literal) => {{
            $w0 = _mm_sha1msg2_epu32(_mm_xor_si128(_mm_sha1msg1_epu32($w0, $w1), $w2), $w3);
            rounds4!($abcd, $old, $w0, $f);
        }};
    }

    /// SHA-1 over whole blocks with the SHA extensions.
    ///
    /// # Safety
    /// The CPU has SHA, SSE4.1 and SSSE3 (`simd::has(SHA_NI)`).
    #[target_feature(enable = "sha,sse2,ssse3,sse4.1")]
    pub(super) unsafe fn sha1(state: &mut [u32; 5], blocks: &[[u8; 64]]) {
        // All 16 bytes in the other order: big-endian words, the first one in the high lane.
        let turn = _mm_set_epi64x(0x0001_0203_0405_0607, 0x0809_0a0b_0c0d_0e0f);
        let sp = state.as_mut_ptr().cast::<__m128i>();
        // SAFETY: the state has 5 words, and this reads the first 4; `loadu` needs no alignment.
        let mut abcd = _mm_shuffle_epi32::<0x1B>(unsafe { _mm_loadu_si128(sp) });
        let mut e = _mm_set_epi32(state[4].cast_signed(), 0, 0, 0);
        for block in blocks {
            let (abcd0, e0) = (abcd, e);
            let bp = block.as_ptr().cast::<__m128i>();
            // SAFETY: a block is 64 bytes = 4 vectors; `loadu` needs no alignment.
            let (mut w0, mut w1, mut w2, mut w3) = unsafe {
                (
                    _mm_shuffle_epi8(_mm_loadu_si128(bp), turn),
                    _mm_shuffle_epi8(_mm_loadu_si128(bp.add(1)), turn),
                    _mm_shuffle_epi8(_mm_loadu_si128(bp.add(2)), turn),
                    _mm_shuffle_epi8(_mm_loadu_si128(bp.add(3)), turn),
                )
            };
            // (the first E is the word of the state, with no turn)
            let mut old = abcd;
            abcd = _mm_sha1rnds4_epu32::<0>(abcd, _mm_add_epi32(e, w0));
            rounds4!(abcd, old, w1, 0);
            rounds4!(abcd, old, w2, 0);
            rounds4!(abcd, old, w3, 0);
            next4!(abcd, old, w0, w1, w2, w3, 0);
            next4!(abcd, old, w1, w2, w3, w0, 1);
            next4!(abcd, old, w2, w3, w0, w1, 1);
            next4!(abcd, old, w3, w0, w1, w2, 1);
            next4!(abcd, old, w0, w1, w2, w3, 1);
            next4!(abcd, old, w1, w2, w3, w0, 1);
            next4!(abcd, old, w2, w3, w0, w1, 2);
            next4!(abcd, old, w3, w0, w1, w2, 2);
            next4!(abcd, old, w0, w1, w2, w3, 2);
            next4!(abcd, old, w1, w2, w3, w0, 2);
            next4!(abcd, old, w2, w3, w0, w1, 2);
            next4!(abcd, old, w3, w0, w1, w2, 3);
            next4!(abcd, old, w0, w1, w2, w3, 3);
            next4!(abcd, old, w1, w2, w3, w0, 3);
            next4!(abcd, old, w2, w3, w0, w1, 3);
            next4!(abcd, old, w3, w0, w1, w2, 3);
            e = _mm_sha1nexte_epu32(old, e0);
            abcd = _mm_add_epi32(abcd, abcd0);
        }
        // SAFETY: as for the load.
        unsafe { _mm_storeu_si128(sp, _mm_shuffle_epi32::<0x1B>(abcd)) };
        state[4] = _mm_extract_epi32::<3>(e).cast_unsigned();
    }
}

/// aarch64: FEAT_SHA1 and FEAT_SHA512. Lane 0 of each vector holds the first word.
#[cfg(target_arch = "aarch64")]
mod arm {
    use core::arch::aarch64::{
        vaddq_u32, vaddq_u64, vdupq_n_u32, vextq_u64, vgetq_lane_u32, vld1q_u8, vld1q_u32,
        vld1q_u64, vreinterpretq_u32_u8, vreinterpretq_u64_u8, vrev32q_u8, vrev64q_u8, vsha1cq_u32,
        vsha1h_u32, vsha1mq_u32, vsha1pq_u32, vsha1su0q_u32, vsha1su1q_u32, vsha512h2q_u64,
        vsha512hq_u64, vsha512su0q_u64, vsha512su1q_u64, vst1q_u32, vst1q_u64,
    };

    /// 4 rounds with the instruction `$f`: E of the next 4 is A of now, turned by 30 bits.
    macro_rules! rounds4 {
        ($abcd:ident, $e:ident, $w:expr, $k:ident, $f:ident) => {{
            let next = vsha1h_u32(vgetq_lane_u32::<0>($abcd));
            $abcd = $f($abcd, $e, vaddq_u32($w, $k));
            $e = next;
        }};
    }

    /// The next 4 words from the 16 before (`w0` the oldest), then 4 rounds with them.
    macro_rules! next4 {
        ($abcd:ident, $e:ident, $w0:ident, $w1:ident, $w2:ident, $w3:ident, $k:ident, $f:ident) => {{
            $w0 = vsha1su1q_u32(vsha1su0q_u32($w0, $w1, $w2), $w3);
            rounds4!($abcd, $e, $w0, $k, $f);
        }};
    }

    /// SHA-1 over whole blocks.
    ///
    /// # Safety
    /// The CPU has NEON and FEAT_SHA1 (`simd::has(SHA2)`).
    #[target_feature(enable = "neon,sha2")]
    pub(super) unsafe fn sha1(state: &mut [u32; 5], blocks: &[[u8; 64]]) {
        let [k0, k1, k2, k3] = super::SHA1_K.map(|k| vdupq_n_u32(k));
        // SAFETY: the state has 5 words, and this reads the first 4.
        let mut abcd = unsafe { vld1q_u32(state.as_ptr()) };
        let mut e = state[4];
        for block in blocks {
            let (abcd0, e0) = (abcd, e);
            let bp = block.as_ptr();
            // SAFETY: a block is 64 bytes = 4 vectors of 16.
            let (mut w0, mut w1, mut w2, mut w3) = unsafe {
                (
                    vreinterpretq_u32_u8(vrev32q_u8(vld1q_u8(bp))),
                    vreinterpretq_u32_u8(vrev32q_u8(vld1q_u8(bp.add(16)))),
                    vreinterpretq_u32_u8(vrev32q_u8(vld1q_u8(bp.add(32)))),
                    vreinterpretq_u32_u8(vrev32q_u8(vld1q_u8(bp.add(48)))),
                )
            };
            rounds4!(abcd, e, w0, k0, vsha1cq_u32);
            rounds4!(abcd, e, w1, k0, vsha1cq_u32);
            rounds4!(abcd, e, w2, k0, vsha1cq_u32);
            rounds4!(abcd, e, w3, k0, vsha1cq_u32);
            next4!(abcd, e, w0, w1, w2, w3, k0, vsha1cq_u32);
            next4!(abcd, e, w1, w2, w3, w0, k1, vsha1pq_u32);
            next4!(abcd, e, w2, w3, w0, w1, k1, vsha1pq_u32);
            next4!(abcd, e, w3, w0, w1, w2, k1, vsha1pq_u32);
            next4!(abcd, e, w0, w1, w2, w3, k1, vsha1pq_u32);
            next4!(abcd, e, w1, w2, w3, w0, k1, vsha1pq_u32);
            next4!(abcd, e, w2, w3, w0, w1, k2, vsha1mq_u32);
            next4!(abcd, e, w3, w0, w1, w2, k2, vsha1mq_u32);
            next4!(abcd, e, w0, w1, w2, w3, k2, vsha1mq_u32);
            next4!(abcd, e, w1, w2, w3, w0, k2, vsha1mq_u32);
            next4!(abcd, e, w2, w3, w0, w1, k2, vsha1mq_u32);
            next4!(abcd, e, w3, w0, w1, w2, k3, vsha1pq_u32);
            next4!(abcd, e, w0, w1, w2, w3, k3, vsha1pq_u32);
            next4!(abcd, e, w1, w2, w3, w0, k3, vsha1pq_u32);
            next4!(abcd, e, w2, w3, w0, w1, k3, vsha1pq_u32);
            next4!(abcd, e, w3, w0, w1, w2, k3, vsha1pq_u32);
            abcd = vaddq_u32(abcd, abcd0);
            e = e.wrapping_add(e0);
        }
        // SAFETY: as for the load.
        unsafe { vst1q_u32(state.as_mut_ptr(), abcd) };
        state[4] = e;
    }

    /// 2 rounds of SHA-512 with the words `$w`; after them `$gh` holds the new A and B, and `$cd` the
    /// new E and F.
    macro_rules! rounds2 {
        ($ab:ident, $cd:ident, $ef:ident, $gh:ident, $w:expr, $r:expr) => {{
            // SAFETY: $r < 40, so K[2r..2r + 2] is inside the table of 80 words.
            let wk = vaddq_u64($w, unsafe {
                vld1q_u64(super::SHA512_K.as_ptr().add(2 * $r))
            });
            let sum = vaddq_u64(vextq_u64::<1>(wk, wk), $gh);
            let part = vsha512hq_u64(sum, vextq_u64::<1>($ef, $gh), vextq_u64::<1>($cd, $ef));
            $gh = vsha512h2q_u64(part, $cd, $ab);
            $cd = vaddq_u64($cd, part);
        }};
    }

    /// SHA-512 over whole blocks.
    ///
    /// # Safety
    /// The CPU has NEON and FEAT_SHA512 (`has_sha512`).
    #[target_feature(enable = "neon,sha3")]
    pub(super) unsafe fn sha512(state: &mut [u64; 8], blocks: &[[u8; 128]]) {
        let sp = state.as_mut_ptr();
        // SAFETY: the state is 8 words = 4 vectors of 2.
        let (mut ab, mut cd, mut ef, mut gh) = unsafe {
            (
                vld1q_u64(sp),
                vld1q_u64(sp.add(2)),
                vld1q_u64(sp.add(4)),
                vld1q_u64(sp.add(6)),
            )
        };
        for block in blocks {
            let old = (ab, cd, ef, gh);
            // SAFETY: a block is 128 bytes = 8 vectors of 16 (`i` is below 8).
            let load = |i: usize| unsafe {
                vreinterpretq_u64_u8(vrev64q_u8(vld1q_u8(block.as_ptr().add(16 * i))))
            };
            let mut w = [
                load(0),
                load(1),
                load(2),
                load(3),
                load(4),
                load(5),
                load(6),
                load(7),
            ];
            for r in [0usize, 8, 16, 24, 32] {
                if r != 0 {
                    for i in 0..8 {
                        let late = vextq_u64::<1>(w[(i + 4) & 7], w[(i + 5) & 7]);
                        let part = vsha512su0q_u64(w[i], w[(i + 1) & 7]);
                        w[i] = vsha512su1q_u64(part, w[(i + 7) & 7], late);
                    }
                }
                rounds2!(ab, cd, ef, gh, w[0], r);
                rounds2!(gh, ab, cd, ef, w[1], r + 1);
                rounds2!(ef, gh, ab, cd, w[2], r + 2);
                rounds2!(cd, ef, gh, ab, w[3], r + 3);
                rounds2!(ab, cd, ef, gh, w[4], r + 4);
                rounds2!(gh, ab, cd, ef, w[5], r + 5);
                rounds2!(ef, gh, ab, cd, w[6], r + 6);
                rounds2!(cd, ef, gh, ab, w[7], r + 7);
            }
            ab = vaddq_u64(ab, old.0);
            cd = vaddq_u64(cd, old.1);
            ef = vaddq_u64(ef, old.2);
            gh = vaddq_u64(gh, old.3);
        }
        // SAFETY: as for the loads.
        unsafe {
            vst1q_u64(sp, ab);
            vst1q_u64(sp.add(2), cd);
            vst1q_u64(sp.add(4), ef);
            vst1q_u64(sp.add(6), gh);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA1_START: [u32; 5] = [
        0x6745_2301,
        0xefcd_ab89,
        0x98ba_dcfe,
        0x1032_5476,
        0xc3d2_e1f0,
    ];
    const SHA512_START: [u64; 8] = [
        0x6a09e667f3bcc908,
        0xbb67ae8584caa73b,
        0x3c6ef372fe94f82b,
        0xa54ff53a5f1d36f1,
        0x510e527fade682d1,
        0x9b05688c2b3e6c1f,
        0x1f83d9abfb41bd6b,
        0x5be0cd19137e2179,
    ];

    /// "abc" of FIPS 180-4 as one block: the padding is by hand.
    #[test]
    fn the_block_of_abc() {
        let mut small = [0u8; 64];
        small[..4].copy_from_slice(b"abc\x80");
        small[63] = 24;
        let mut large = [0u8; 128];
        large[..4].copy_from_slice(b"abc\x80");
        large[127] = 24;
        for f in [sha1_portable as Sha1Blocks, sha1_blocks()] {
            let mut s = SHA1_START;
            f(&mut s, &[small]);
            assert_eq!(
                s,
                [
                    0xa999_3e36,
                    0x4706_816a,
                    0xba3e_2571,
                    0x7850_c26c,
                    0x9cd0_d89d
                ]
            );
        }
        for f in [sha512_portable as Sha512Blocks, sha512_blocks()] {
            let mut s = SHA512_START;
            f(&mut s, &[large]);
            assert_eq!(s[0], 0xddaf35a193617aba);
            assert_eq!(s[7], 0x2a9ac94fa54ca49f);
        }
    }

    /// The body of this processor gives the state of the portable body: 0 to 9 blocks of mixed bytes,
    /// from states that are not the first one.
    #[test]
    fn the_bodies_agree() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for n in 0..10usize {
            let bytes: Vec<u8> = (0..128 * n).map(|_| next().to_le_bytes()[3]).collect();
            let start = [0u32; 5].map(|_| next() as u32);
            let (mut a, mut b) = (start, start);
            sha1_portable(&mut a, bytes.as_chunks::<64>().0);
            sha1_blocks()(&mut b, bytes.as_chunks::<64>().0);
            assert_eq!(a, b, "sha1, {n} times 2 blocks");
            let start = [0u64; 8].map(|_| next());
            let (mut a, mut b) = (start, start);
            sha512_portable(&mut a, bytes.as_chunks::<128>().0);
            sha512_blocks()(&mut b, bytes.as_chunks::<128>().0);
            assert_eq!(a, b, "sha512, {n} blocks");
        }
    }

    /// `cargo test --release -p ep9_platform -- --ignored --nocapture digest_speed`
    #[test]
    #[ignore = "timing only"]
    fn digest_speed() {
        let data = vec![[7u8; 128]; 1 << 17];
        let flat = data.as_flattened().as_chunks::<64>().0;
        let time = |name: &str, f: &mut dyn FnMut()| {
            let best = (0..5)
                .map(|_| {
                    let t = std::time::Instant::now();
                    f();
                    t.elapsed().as_secs_f64()
                })
                .fold(f64::MAX, f64::min);
            println!("{name}: {:.0} MB/s", (data.len() * 128) as f64 / best / 1e6);
        };
        let (mut s, mut l) = (SHA1_START, SHA512_START);
        time("sha1 portable", &mut || sha1_portable(&mut s, flat));
        time("sha1 picked", &mut || sha1_blocks()(&mut s, flat));
        time("sha512 portable", &mut || sha512_portable(&mut l, &data));
        time("sha512 picked", &mut || sha512_blocks()(&mut l, &data));
        std::hint::black_box((s, l));
    }
}

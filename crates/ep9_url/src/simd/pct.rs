// Ported for ep9 from ada-url src/unicode_percent_encode.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! Table url-pct (R38 section 5.2): ada's `percent_encode_suffix`, the rest of a
//! percent-encode from its first byte to encode (`unicode_percent_encode.cpp`; the callers are
//! the 2 `percent_encode` forms of `unicode.rs` that ada sends to it, `unicode.cpp:621-623,
//! 702-704`), and the append form of the href (`unicode::percent_encode_append`: the query,
//! the fragment and the path segments), from byte 0 with no worst-case reserve. Both from 16
//! bytes; ada sends only the 2 temporary forms, from 48 bytes (lever UP-21, DL URL-SPEED-F).
//!
//! ```text
//!  body      ada                                   form
//!  scalar    :80-90 percent_encode_to_scalar       the bitmap loop (bit_at): the twin
//!  ssse3     :92-173                               the 32-byte set as 2 pshufb tables by
//!                                                  bits 3-6 of each byte, the half by bit 7,
//!                                                  the bit by a pshufb of 1 << (b & 7)
//!  neon      :175-240                              vqtbl2q_u8 of the set by b >> 3, vshlq_u8
//!                                                  for the bit; vmaxvq_u32 for "clean"
//!  simd128   new (ada has no wasm body)            the SSSE3 form with u8x16_swizzle (NEON's
//!                                                  32-byte lookup has no one wasm instruction)
//!
//!  each vector body: pairs of 16-byte windows while 32 bytes are left, one more window when
//!  16 are left, then the last 16 bytes once more with the lanes already written cut from the
//!  mask (W2; ada: the scalar loop for the last 1-15 bytes; an input under 16 bytes takes the
//!  scalar loop); clean windows join a run that goes out in one copy (Run: ada copies each
//!  clean pair); in a window with bytes to encode, encode_mask_window copies each clean run
//!  and writes %XX for each marked byte
//! ```
//!
//! ada's x86-64 SSSE3 body runs after a run-time test (`__builtin_cpu_supports("ssse3")`);
//! with no SSSE3 the scalar loop runs (there is no SSE2 body). Here every body is a pick of
//! the table (`simd::pick`), as for the other 3 tables.

use super::{Body, Picked, Table, pick};
use crate::character_sets::{self, bit_at};
use crate::href::Sink;
use crate::{tables, unicode};

/// The length from which a percent-encode runs the body of table url-pct. ada
/// `kPercentEncodeSimdMin` is 48 (`unicode_percent_encode.cpp:276`: its form reserves `3 * n`
/// first, and under 48 bytes the scalar loop costs less than that and the table set-up). Here
/// 16 (lever UP-21): one window; the append form has no `3 * n` reserve, and the scalar loop
/// it replaces is a `bit_at` test per byte.
pub(crate) const PERCENT_ENCODE_SIMD_MIN: usize = 16;

/// Appends `p` to `out` with each byte of `character_set` as `%XX`: ada
/// `percent_encode_suffix` (`unicode_percent_encode.cpp:296-311`), with the body of table
/// url-pct for this process.
pub(crate) fn percent_encode_suffix(p: &[u8], character_set: &[u8; 32], out: &mut Vec<u8>) {
    percent_encode_suffix_with(pick(Table::Pct), p, character_set, out);
}

/// [`percent_encode_suffix`] with body `b`.
pub(crate) fn percent_encode_suffix_with(
    b: Picked,
    p: &[u8],
    character_set: &[u8; 32],
    out: &mut Vec<u8>,
) {
    if b.body() != Body::Scalar && p.len() >= PERCENT_ENCODE_SIMD_MIN {
        percent_encode_to_wide(b, p, character_set, out);
        return;
    }
    percent_encode_to_scalar(p, character_set, out);
}

/// Appends `p` (16 bytes or more: the caller's test) to `out` with each byte of
/// `character_set` as `%XX`, with no `3 * n` reserve: `unicode::percent_encode_append` from 16
/// bytes, with the body of table url-pct for this process (lever UP-21).
pub(crate) fn percent_encode_append<S: Sink>(p: &[u8], character_set: &[u8; 32], out: &mut S) {
    percent_encode_append_with(pick(Table::Pct), p, character_set, out);
}

/// [`percent_encode_append`] with body `b`, at any length: the body from byte 0 when it is not
/// the scalar twin and `p` has [`PERCENT_ENCODE_SIMD_MIN`] bytes or more, else
/// `unicode::percent_encode_append_scalar` (the first byte to encode, then the loop). No `3 * n`
/// reserve: the href's writers size it (the fast not-simple hit, lever UP-19) or let it grow,
/// and that reserve would undo it. Like the scalar form, a body appends a clean run in one copy
/// and reserves the rest of the input (`n` bytes, not `3 * n`) at its first byte to encode
/// ([`Run`]), so the href does not grow once per window.
pub(crate) fn percent_encode_append_with<S: Sink>(
    b: Picked,
    p: &[u8],
    character_set: &[u8; 32],
    out: &mut S,
) {
    if b.body() != Body::Scalar && p.len() >= PERCENT_ENCODE_SIMD_MIN {
        encode_wide(b, p, character_set, out);
    } else {
        unicode::percent_encode_append_scalar(p, character_set, out);
    }
}

/// The scalar twin: ada `percent_encode_to_scalar` (`unicode_percent_encode.cpp:80-90`).
pub(crate) fn percent_encode_to_scalar<S: Sink>(p: &[u8], character_set: &[u8; 32], out: &mut S) {
    for &c in p {
        if bit_at(character_set, c) {
            out.extend_from_slice(&tables::at(&character_sets::HEX, c));
        } else {
            out.push(c);
        }
    }
}

/// ada `percent_encode_to_wide` (`unicode_percent_encode.cpp:278-291`): room for the worst
/// case (every byte `%XX`, [`reserve_worst`]), then body `b` ([`encode_wide`]). Any length
/// (the 16-byte rule is the caller's).
fn percent_encode_to_wide(b: Picked, p: &[u8], character_set: &[u8; 32], out: &mut Vec<u8>) {
    reserve_worst(out, p.len());
    encode_wide(b, p, character_set, out);
}

/// Body `b` on `p`, appended to `out` with no `3 * n` reserve (the match of ada's
/// `percent_encode_to_wide`, `unicode_percent_encode.cpp:282-290`). Any length.
fn encode_wide<S: Sink>(b: Picked, p: &[u8], character_set: &[u8; 32], out: &mut S) {
    match b.body() {
        // SAFETY: a Picked of Ssse3 exists only after is_x86_feature_detected!("ssse3") gave
        // true (Picked::new); the body has #[target_feature(enable = "ssse3")].
        #[cfg(target_arch = "x86_64")]
        Body::Ssse3 => unsafe { x86::percent_encode_to_ssse3(p, character_set, out) },
        // SAFETY: a Picked of Neon exists only after is_aarch64_feature_detected!("neon") gave
        // true (Picked::new); the body has #[target_feature(enable = "neon")].
        #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
        Body::Neon => unsafe { neon::percent_encode_to_neon(p, character_set, out) },
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        Body::Simd128 => wasm::percent_encode_to(p, character_set, out),
        _ => percent_encode_to_scalar(p, character_set, out),
    }
}

/// Room in `out` for `n` more bytes all encoded (`3 * n`), when the target can give it; else no
/// change. ada reserves it (`unicode_percent_encode.cpp:281`); here it is a hint that changes
/// no result, as `url.rs` `reserve_hint`. On wasm32 a `Vec` holds at most `isize::MAX` bytes
/// (2 GiB - 1), so `3 * n` passes it for a rest of about 683 MiB, where the result itself
/// (about `n` bytes when few bytes are encoded) fits, and `Vec::reserve` would panic (an abort
/// in a release build). `try_reserve` skips such a size; `out` then grows as the body appends.
fn reserve_worst(out: &mut Vec<u8>, n: usize) {
    let _ = out.try_reserve(n.saturating_mul(3));
}

/// Appends one window `p` whose set bits in `mask` mark the bytes to encode: ada
/// `encode_mask_window` (`unicode_percent_encode.cpp:59-77`).
fn encode_mask_window<S: Sink>(p: &[u8], mask: u32, out: &mut S) {
    let mut bits = u64::from(mask);
    let mut off = 0usize;
    while bits != 0 {
        let zero_run = (bits as u32).trailing_zeros() as usize;
        out.extend_from_slice(p.get(off..off + zero_run).unwrap_or_default());
        off += zero_run;
        if let Some(&c) = p.get(off) {
            out.extend_from_slice(&tables::at(&character_sets::HEX, c));
        }
        off += 1;
        bits >>= zero_run + 1;
    }
    if off < p.len() {
        out.extend_from_slice(p.get(off..).unwrap_or_default());
    }
}

/// The clean bytes a vector body has read and not written yet (the F review, finding C2): a
/// clean window joins the run, and the run goes out in one append when a window with bytes to
/// encode comes, or at the end. So a clean input is one append, as in the scalar form
/// (`unicode::percent_encode_append_scalar`), not one per window: an href that spills does so
/// once, into the size it needs, and does not grow again at each window. At the first window
/// with bytes to encode, before the run is written, room for the whole input (`Sink::reserve`,
/// a hint that changes no byte): the end the scalar form reserves at its first byte to encode
/// (its prefix, then the rest, `unicode::encode_rest`). The body writes at least those bytes,
/// so a size a `Vec` cannot hold would fail the appends as well (an `Href` takes it by
/// `try_reserve`). The bytes and their order are the same as with one copy per clean window:
/// nothing else is written while the run grows.
struct Run {
    /// The first byte of the input not written yet.
    from: usize,
    /// Whether the rest of the input has its room.
    reserved: bool,
}

impl Run {
    /// No byte read yet.
    #[inline]
    const fn new() -> Run {
        Run {
            from: 0,
            reserved: false,
        }
    }

    /// The first time, room for `p[from..]` (the run and the rest); then the run `p[from..at]`
    /// in one append. The room comes first: the first heap call of the body then makes the size
    /// of the whole input (an href that spilled with the run first would grow again for the
    /// rest).
    #[inline]
    fn flush<S: Sink>(&mut self, p: &[u8], at: usize, out: &mut S) {
        if !self.reserved {
            self.reserved = true;
            out.reserve(p.get(self.from..).map_or(0, <[u8]>::len));
        }
        if self.from < at {
            out.extend_from_slice(p.get(self.from..at).unwrap_or_default());
        }
    }

    /// The 16-byte window of `p` at `at` whose set bits in `mask` mark the bytes to encode:
    /// nothing when `mask` is 0 (its bytes join the run); else the run, then the window by
    /// `encode_mask_window`, and the run starts after it.
    #[inline]
    fn window<S: Sink>(&mut self, p: &[u8], at: usize, mask: u32, out: &mut S) {
        if mask != 0 {
            self.flush(p, at, out);
            encode_mask_window(p.get(at..at + 16).unwrap_or_default(), mask, out);
            self.from = at + 16;
        }
    }

    /// The last bytes of `p` from `at` (1-15 of them, `p` of 16 bytes or more) by the mask
    /// `last_mask` of the last 16-byte window of `p` (W2, lever UP-21): lane `k` of that window
    /// is byte `n - 16 + k`, so the lanes below `at - (n - 16)` were read by the windows before
    /// and are cut by a shift; the mask that is left marks the bytes of `p[at..]` in order.
    /// Clean: the run and these bytes in one append; else the run, then `encode_mask_window`.
    #[inline]
    fn tail<S: Sink>(&mut self, p: &[u8], at: usize, last_mask: u32, out: &mut S) {
        let rest = p.get(at..).unwrap_or_default();
        let done = 16usize.saturating_sub(rest.len());
        let mask = last_mask.checked_shr(done as u32).unwrap_or(0);
        if mask == 0 {
            out.extend_from_slice(p.get(self.from..).unwrap_or_default());
        } else {
            self.flush(p, at, out);
            encode_mask_window(rest, mask, out);
        }
    }

    /// The end with no W2 window (`p` read up to `at`, the end; or `p` under 16 bytes): the
    /// run, then the scalar loop on `p[at..]`.
    #[inline]
    fn finish<S: Sink>(&mut self, p: &[u8], at: usize, character_set: &[u8; 32], out: &mut S) {
        if self.from < at {
            out.extend_from_slice(p.get(self.from..at).unwrap_or_default());
        }
        percent_encode_to_scalar(p.get(at..).unwrap_or_default(), character_set, out);
    }
}

/// The encode sets of `character_sets.rs`, for the twin compare: the 6 of the parser and the
/// setters, and in the tests the form-urlencoded set too (it has no caller outside the tests,
/// R38 D-2; a fuzz build leaves it out, so the dead-code expectation of `character_sets` holds).
#[cfg(any(test, fuzzing))]
fn sets() -> Vec<&'static [u8; 32]> {
    #[cfg_attr(not(test), allow(unused_mut, reason = "the 7th set is test-only"))]
    let mut sets: Vec<&'static [u8; 32]> = vec![
        &character_sets::C0_CONTROL_PERCENT_ENCODE,
        &character_sets::SPECIAL_QUERY_PERCENT_ENCODE,
        &character_sets::QUERY_PERCENT_ENCODE,
        &character_sets::FRAGMENT_PERCENT_ENCODE,
        &character_sets::USERINFO_PERCENT_ENCODE,
        &character_sets::PATH_PERCENT_ENCODE,
    ];
    #[cfg(test)]
    sets.push(&character_sets::WWW_FORM_URLENCODED_PERCENT_ENCODE);
    sets
}

/// The twin compare of body `b` on `input[start..]` (`simd::twin`): for each set of [`sets`],
/// the wide body at any length, `percent_encode_suffix` (from 16 bytes) and the append form
/// (any length) against the scalar loop, each appended to a buffer that already holds bytes.
#[cfg(any(test, fuzzing))]
pub(crate) fn twin(b: Picked, input: &[u8], start: usize) -> Result<(), &'static str> {
    let s = input.get(start..).unwrap_or_default();
    let mut want = b"x%".to_vec();
    let mut have = Vec::new();
    for set in sets() {
        want.truncate(2);
        percent_encode_to_scalar(s, set, &mut want);
        have.clear();
        have.extend_from_slice(b"x%");
        percent_encode_to_wide(b, s, set, &mut have);
        if have != want {
            return Err("percent_encode_to_wide");
        }
        // Under 16 bytes the suffix is the scalar loop itself.
        if s.len() >= PERCENT_ENCODE_SIMD_MIN {
            have.truncate(2);
            percent_encode_suffix_with(b, s, set, &mut have);
            if have != want {
                return Err("percent_encode_suffix");
            }
        }
        have.truncate(2);
        percent_encode_append_with(b, s, set, &mut have);
        if have != want {
            return Err("percent_encode_append");
        }
    }
    Ok(())
}

/// The x86-64 body.
#[cfg(target_arch = "x86_64")]
mod x86 {
    use core::arch::x86_64::{
        __m128i, _mm_and_si128, _mm_andnot_si128, _mm_cmpeq_epi8, _mm_cmpgt_epi8,
        _mm_movemask_epi8, _mm_or_si128, _mm_set1_epi8, _mm_setr_epi8, _mm_setzero_si128,
        _mm_shuffle_epi8, _mm_srli_epi16,
    };

    use super::super::x86::{load, load_window};
    use super::{Run, Sink, percent_encode_to_scalar};

    /// ada `ssse3_percent_tables` (`unicode_percent_encode.cpp:96-118`).
    #[derive(Clone, Copy)]
    struct Tables {
        cs_lo: __m128i,
        cs_hi: __m128i,
        pow2: __m128i,
        mask_0f: __m128i,
        mask_07: __m128i,
        zero: __m128i,
    }

    /// The mask of the bytes of `word` in the set: ada `ssse3_percent_mask`
    /// (`unicode_percent_encode.cpp:120-133`). `bit_at(cs, b)` is `cs[b >> 3] & (1 << (b &
    /// 7))`: pshufb by bits 3-6 reads a byte of each 16-byte half of the set, bit 7 (a
    /// negative byte) picks the half, a pshufb of the powers of 2 by `b & 7` gives the bit.
    #[target_feature(enable = "ssse3")]
    #[inline]
    fn mask(word: __m128i, t: Tables) -> u32 {
        let idx = _mm_and_si128(_mm_srli_epi16::<3>(word), t.mask_0f);
        let lo = _mm_shuffle_epi8(t.cs_lo, idx);
        let hi = _mm_shuffle_epi8(t.cs_hi, idx);
        let high_byte = _mm_cmpgt_epi8(t.zero, word);
        let cs_byte = _mm_or_si128(
            _mm_and_si128(hi, high_byte),
            _mm_andnot_si128(high_byte, lo),
        );
        let bits = _mm_shuffle_epi8(t.pow2, _mm_and_si128(word, t.mask_07));
        let hits = _mm_and_si128(cs_byte, bits);
        (_mm_movemask_epi8(_mm_cmpeq_epi8(hits, t.zero)) as u32 ^ 0xFFFF) & 0xFFFF
    }

    /// SSSE3: ada `percent_encode_to_ssse3` (`unicode_percent_encode.cpp:135-172`).
    #[target_feature(enable = "ssse3")]
    pub(super) fn percent_encode_to_ssse3<S: Sink>(
        p: &[u8],
        character_set: &[u8; 32],
        out: &mut S,
    ) {
        let (Some(cs_lo), Some(cs_hi)) = (load(character_set, 0), load(character_set, 16)) else {
            return percent_encode_to_scalar(p, character_set, out);
        };
        let t = Tables {
            cs_lo,
            cs_hi,
            // 1 << (0..7), twice, so a pshufb by b & 7 works in every lane.
            pow2: _mm_setr_epi8(1, 2, 4, 8, 16, 32, 64, -128, 1, 2, 4, 8, 16, 32, 64, -128),
            mask_0f: _mm_set1_epi8(0x0f),
            mask_07: _mm_set1_epi8(0x07),
            zero: _mm_setzero_si128(),
        };
        let n = p.len();
        let mut at = 0;
        let mut run = Run::new();
        while at + 32 <= n {
            let (Some(word0), Some(word1)) = (load(p, at), load(p, at + 16)) else {
                break;
            };
            let mask0 = mask(word0, t);
            let mask1 = mask(word1, t);
            // A clean pair joins the run.
            if mask0 | mask1 != 0 {
                run.window(p, at, mask0, out);
                run.window(p, at + 16, mask1, out);
            }
            at += 32;
        }
        if at + 16 <= n
            && let Some(word) = load(p, at)
        {
            run.window(p, at, mask(word, t), out);
            at += 16;
        }
        // W2: the last 16 bytes once more, the lanes already read cut from the mask.
        match p.last_chunk::<16>() {
            Some(last) if at < n => run.tail(p, at, mask(load_window(last), t), out),
            _ => run.finish(p, at, character_set, out),
        }
    }
}

/// The aarch64 body.
#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
mod neon {
    use core::arch::aarch64::{
        uint8x16_t, uint8x16x2_t, vaddv_u8, vandq_u8, vcgtq_u8, vdupq_n_u8, vget_high_u8,
        vget_low_u8, vmaxvq_u32, vqtbl2q_u8, vreinterpretq_s8_u8, vreinterpretq_u32_u8, vshlq_u8,
        vshrq_n_u8,
    };

    use super::super::neon::{load, load_window, table};
    use super::{Run, Sink, percent_encode_to_scalar};

    /// ada `neon_percent_hits` (`unicode_percent_encode.cpp:184-190`): the set byte of each
    /// input byte (`vqtbl2q_u8` of the 32-byte set by `b >> 3`) ANDed with `1 << (b & 7)`.
    #[target_feature(enable = "neon")]
    #[inline]
    fn hits(word: uint8x16_t, set: uint8x16x2_t) -> uint8x16_t {
        let cs_bytes = vqtbl2q_u8(set, vshrq_n_u8::<3>(word));
        let bit_mask = vshlq_u8(
            vdupq_n_u8(1),
            vreinterpretq_s8_u8(vandq_u8(word, vdupq_n_u8(7))),
        );
        vandq_u8(cs_bytes, bit_mask)
    }

    /// Whether no lane of `hits` is set (ada: `vmaxvq_u32(...) == 0`).
    #[target_feature(enable = "neon")]
    #[inline]
    fn clean(hits: uint8x16_t) -> bool {
        vmaxvq_u32(vreinterpretq_u32_u8(hits)) == 0
    }

    /// The 16-bit lane mask of `hits`: ada `neon_percent_mask`
    /// (`unicode_percent_encode.cpp:192-199`).
    #[target_feature(enable = "neon")]
    #[inline]
    fn mask(hits: uint8x16_t) -> u32 {
        let cmp = vcgtq_u8(hits, vdupq_n_u8(0));
        let bit = table(&[1, 2, 4, 8, 16, 32, 64, 128, 1, 2, 4, 8, 16, 32, 64, 128]);
        let masked = vandq_u8(cmp, bit);
        u32::from(vaddv_u8(vget_low_u8(masked))) | (u32::from(vaddv_u8(vget_high_u8(masked))) << 8)
    }

    /// NEON: ada `percent_encode_to_neon` (`unicode_percent_encode.cpp:201-239`).
    #[target_feature(enable = "neon")]
    pub(super) fn percent_encode_to_neon<S: Sink>(p: &[u8], character_set: &[u8; 32], out: &mut S) {
        let (Some(lo), Some(hi)) = (load(character_set, 0), load(character_set, 16)) else {
            return percent_encode_to_scalar(p, character_set, out);
        };
        let set = uint8x16x2_t(lo, hi);
        let n = p.len();
        let mut at = 0;
        let mut run = Run::new();
        while at + 32 <= n {
            let (Some(word0), Some(word1)) = (load(p, at), load(p, at + 16)) else {
                break;
            };
            let hits0 = hits(word0, set);
            let hits1 = hits(word1, set);
            let clean0 = clean(hits0);
            let clean1 = clean(hits1);
            // A clean pair joins the run; the mask only of a window with hits.
            if !(clean0 && clean1) {
                if !clean0 {
                    run.window(p, at, mask(hits0), out);
                }
                if !clean1 {
                    run.window(p, at + 16, mask(hits1), out);
                }
            }
            at += 32;
        }
        if at + 16 <= n
            && let Some(word) = load(p, at)
        {
            let h = hits(word, set);
            if !clean(h) {
                run.window(p, at, mask(h), out);
            }
            at += 16;
        }
        // W2: the last 16 bytes once more, the lanes already read cut from the mask.
        match p.last_chunk::<16>() {
            Some(last) if at < n => {
                let h = hits(load_window(last), set);
                run.tail(p, at, if clean(h) { 0 } else { mask(h) }, out);
            }
            _ => run.finish(p, at, character_set, out),
        }
    }
}

/// The wasm32 simd128 body (new ep9 code; declared only in a build with simd128 on).
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
mod wasm {
    use core::arch::wasm32::{
        i8x16_lt, u8x16_bitmask, u8x16_ne, u8x16_shr, u8x16_splat, u8x16_swizzle, v128, v128_and,
        v128_bitselect,
    };

    use super::super::wasm::{load, load_window, table};
    use super::{Run, Sink, percent_encode_to_scalar};

    /// The mask of the bytes of `word` in the set (the form of ada's `ssse3_percent_mask`):
    /// a swizzle of each half of the set by bits 3-6, the half by the sign of the byte, the
    /// bit by a swizzle of the powers of 2 by `b & 7`.
    #[inline]
    fn mask(word: v128, cs_lo: v128, cs_hi: v128, pow2: v128) -> u32 {
        let idx = v128_and(u8x16_shr(word, 3), u8x16_splat(0x0f));
        let lo = u8x16_swizzle(cs_lo, idx);
        let hi = u8x16_swizzle(cs_hi, idx);
        let zero = u8x16_splat(0);
        let cs_byte = v128_bitselect(hi, lo, i8x16_lt(word, zero));
        let bits = u8x16_swizzle(pow2, v128_and(word, u8x16_splat(7)));
        u32::from(u8x16_bitmask(u8x16_ne(v128_and(cs_byte, bits), zero)))
    }

    /// simd128: the SSSE3 form of ada's `percent_encode_to_ssse3`.
    pub(super) fn percent_encode_to<S: Sink>(p: &[u8], character_set: &[u8; 32], out: &mut S) {
        let (Some(cs_lo), Some(cs_hi)) = (load(character_set, 0), load(character_set, 16)) else {
            return percent_encode_to_scalar(p, character_set, out);
        };
        let pow2 = table(&[1, 2, 4, 8, 16, 32, 64, 128, 1, 2, 4, 8, 16, 32, 64, 128]);
        let n = p.len();
        let mut at = 0;
        let mut run = Run::new();
        while at + 32 <= n {
            let (Some(word0), Some(word1)) = (load(p, at), load(p, at + 16)) else {
                break;
            };
            let mask0 = mask(word0, cs_lo, cs_hi, pow2);
            let mask1 = mask(word1, cs_lo, cs_hi, pow2);
            // A clean pair joins the run.
            if mask0 | mask1 != 0 {
                run.window(p, at, mask0, out);
                run.window(p, at + 16, mask1, out);
            }
            at += 32;
        }
        if at + 16 <= n
            && let Some(word) = load(p, at)
        {
            run.window(p, at, mask(word, cs_lo, cs_hi, pow2), out);
            at += 16;
        }
        // W2: the last 16 bytes once more, the lanes already read cut from the mask.
        match p.last_chunk::<16>() {
            Some(last) if at < n => {
                run.tail(p, at, mask(load_window(last), cs_lo, cs_hi, pow2), out);
            }
            _ => run.finish(p, at, character_set, out),
        }
    }
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, reason = "test code: a failed check panics")]
mod tests {
    use super::super::Table;
    use super::super::tests::{Rng, bodies_under_test};
    use super::{percent_encode_append_with, percent_encode_to_scalar, reserve_worst, sets};
    use crate::character_sets;
    use crate::href::{Href, Sink};
    use crate::unicode;

    /// Lever UP-21: the append form of every body under test (from byte 0 from 16 bytes, with
    /// the W2 tail) writes the scalar loop's bytes. For each set: lengths 0-80 of a clean filler
    /// and of a filler that every set encodes (0x80), at each position a clean byte, a byte to
    /// encode in every set, `%` and every byte value (every value at every position of the
    /// 0x80 filler at the lengths of [`ALL_VALUE_LENS`]; the clean filler at every value is
    /// twin part 1); `out` empty and with a 5-byte prefix. Under Miri (an interpreter: each
    /// body reads the same windows at a length whatever the bytes are): lengths 15, 16, 17, 31,
    /// 32, 33, 48; the positions at both sides of each window bound (0, 15, 16, 31, 32, 47) and
    /// the first and last lane of the W2 window; at each of them one of the 6 bytes, turned with
    /// each set, filler and prefix, so a position meets all 6. No body under test (Miri on
    /// aarch64, an x86-64 build without SSSE3): nothing to compare.
    #[test]
    fn append_equals_scalar() {
        const ALL_VALUE_LENS: [usize; 7] = [16, 17, 31, 32, 33, 47, 48];
        const VALUES: [u8; 6] = [b'a', 0x80, 0x00, b' ', b'%', 0xFF];
        let lens: Vec<usize> = if cfg!(miri) {
            vec![15, 16, 17, 31, 32, 33, 48]
        } else {
            (0..=80).collect()
        };
        let bodies = bodies_under_test(Table::Pct);
        if bodies.is_empty() {
            println!("append_equals_scalar: no body under test");
            return;
        }
        let mut want = Vec::new();
        let mut have = Vec::new();
        let mut cases = 0usize;
        let mut turn = 0usize;
        for set in sets() {
            let mut check = |buf: &[u8], prefix: &[u8]| {
                want.clear();
                want.extend_from_slice(prefix);
                percent_encode_to_scalar(buf, set, &mut want);
                for &b in &bodies {
                    have.clear();
                    have.extend_from_slice(prefix);
                    percent_encode_append_with(b, buf, set, &mut have);
                    assert_eq!(
                        have,
                        want,
                        "{} length {} prefix {}",
                        b.body().name(),
                        buf.len(),
                        prefix.len()
                    );
                }
                cases += 1;
            };
            for &len in &lens {
                let positions: Vec<usize> = if cfg!(miri) {
                    let edges = [
                        0,
                        15,
                        16,
                        31,
                        32,
                        47,
                        len.saturating_sub(16),
                        len.saturating_sub(1),
                    ];
                    (0..len).filter(|p| edges.contains(p)).collect()
                } else {
                    (0..len).collect()
                };
                for filler in [b'a', 0x80] {
                    let base = vec![filler; len];
                    for prefix in [&b""[..], b"pre:x"] {
                        check(&base, prefix);
                        for &pos in &positions {
                            let values = if cfg!(miri) {
                                let k = (pos + turn) % VALUES.len();
                                &VALUES[k..=k]
                            } else {
                                &VALUES[..]
                            };
                            for &v in values {
                                let mut buf = base.clone();
                                buf[pos] = v;
                                check(&buf, prefix);
                            }
                        }
                        turn += 1;
                    }
                    // Every byte value at every position of the 0x80 filler at the window
                    // edges (one window and a tail, 2 windows, a pair and a tail).
                    if filler == 0x80 && ALL_VALUE_LENS.contains(&len) && !cfg!(miri) {
                        for pos in 0..len {
                            let prefix = if pos % 2 == 0 { &b""[..] } else { b"pre:x" };
                            for v in 0..=255u8 {
                                let mut buf = base.clone();
                                buf[pos] = v;
                                check(&buf, prefix);
                            }
                        }
                    }
                }
            }
        }
        println!("append_equals_scalar: {cases} buffers");
    }

    /// The room of a sink: an `Href` (inline or not, its capacity) or a `Vec` (its capacity).
    trait Room {
        fn room(&self) -> (bool, usize);
    }

    impl Room for Href {
        fn room(&self) -> (bool, usize) {
            (self.is_heap(), self.capacity())
        }
    }

    impl Room for Vec<u8> {
        fn room(&self) -> (bool, usize) {
            (true, self.capacity())
        }
    }

    /// A sink that counts its heap calls: each change of the room of the sink it wraps is one
    /// (a spill, a first block or a grow).
    struct Counted<T> {
        inner: T,
        calls: usize,
    }

    impl<T: Sink + Room> Counted<T> {
        fn note(&mut self, before: (bool, usize)) {
            if self.inner.room() != before {
                self.calls += 1;
            }
        }
    }

    impl<T: Sink + Room> Sink for Counted<T> {
        fn push(&mut self, byte: u8) {
            let before = self.inner.room();
            self.inner.push(byte);
            self.note(before);
        }

        fn extend_from_slice(&mut self, bytes: &[u8]) {
            let before = self.inner.room();
            self.inner.extend_from_slice(bytes);
            self.note(before);
        }

        fn reserve(&mut self, more: usize) {
            let before = self.inner.room();
            self.inner.reserve(more);
            self.note(before);
        }
    }

    /// The F review, finding C2: a vector body appends a clean run in one copy and, at its
    /// first window with bytes to encode, reserves room for the whole input, so it makes no more
    /// heap calls than the scalar form (`unicode::percent_encode_append_scalar`: one copy of a
    /// clean input; the prefix, then the rest reserved, at its first byte to encode). The review's input: 4,096 clean bytes after the 10-byte
    /// inline href `http://h/?` spill once into exactly 4,106 bytes in every body (before the
    /// fix the 32-byte copies grew the spilled href 5 times). Then 2,000 seeded inputs (20
    /// under Miri) of 16-700 bytes, clean or with bytes to encode at a random density, into an
    /// inline href with a 0-126 byte prefix, a heap href and a `Vec`: the same bytes as the
    /// scalar form, and at most its heap calls.
    #[test]
    fn a_body_makes_no_more_heap_calls_than_the_scalar_form() {
        let t0 = std::time::Instant::now();
        let set = &character_sets::SPECIAL_QUERY_PERCENT_ENCODE;
        let clean = vec![b'a'; 4096];
        let mut mixed = Vec::new();
        while mixed.len() < 4096 {
            mixed.extend_from_slice(&[b'a'; 99]);
            mixed.push(b' ');
        }
        let bodies = bodies_under_test(Table::Pct);
        for &b in &bodies {
            let mut out = Counted {
                inner: Href::from_slice(b"http://h/?"),
                calls: 0,
            };
            percent_encode_append_with(b, &clean, set, &mut out);
            assert_eq!(out.inner.len(), 4106);
            let got = (out.calls, out.inner.capacity());
            assert_eq!(got, (1, 4106), "{}: clean", b.body().name());
            // A space every 100 bytes: room for the input (one spill of 4,106), then one grow
            // for the 41 escapes; the scalar form makes the same 2.
            let mut out = Counted {
                inner: Href::from_slice(b"http://h/?"),
                calls: 0,
            };
            percent_encode_append_with(b, &mixed, set, &mut out);
            assert_eq!(out.calls, 2, "{}: mixed", b.body().name());
        }
        let mut rng = Rng(0xc2c2_5eed);
        let cases = if cfg!(miri) { 20 } else { 2000 };
        for case in 0..cases {
            let n = 16 + rng.below(685);
            let density = [0, 1, 10, 100, 1000][rng.below(5)];
            let input: Vec<u8> = (0..n)
                .map(|_| {
                    if rng.below(1000) < density {
                        [b' ', b'"', 0x80, 0xFF, b'<'][rng.below(5)]
                    } else {
                        b'a'
                    }
                })
                .collect();
            let prefix = vec![b'p'; rng.below(127)];
            let sink = rng.below(3);
            let scalar_href = |input: &[u8]| {
                let mut out = Counted {
                    inner: start_href(sink, &prefix),
                    calls: 0,
                };
                unicode::percent_encode_append_scalar(input, set, &mut out);
                out
            };
            let want = scalar_href(&input);
            for &b in &bodies {
                let mut out = Counted {
                    inner: start_href(sink, &prefix),
                    calls: 0,
                };
                percent_encode_append_with(b, &input, set, &mut out);
                assert_eq!(out.inner.as_slice(), want.inner.as_slice(), "case {case}");
                assert!(
                    out.calls <= want.calls,
                    "case {case} {}: {} heap calls, the scalar form {} (n {n}, density {density}, sink {sink}, prefix {})",
                    b.body().name(),
                    out.calls,
                    want.calls,
                    prefix.len()
                );
                let mut v = Counted {
                    inner: prefix.clone(),
                    calls: 0,
                };
                let mut w = Counted {
                    inner: prefix.clone(),
                    calls: 0,
                };
                unicode::percent_encode_append_scalar(&input, set, &mut w);
                percent_encode_append_with(b, &input, set, &mut v);
                assert_eq!(v.inner, w.inner, "case {case}");
                assert!(v.calls <= w.calls, "case {case} {}: Vec", b.body().name());
            }
        }
        assert!(t0.elapsed().as_secs() < 60, "{:?}", t0.elapsed());
    }

    /// The href a case of [`a_body_makes_no_more_heap_calls_than_the_scalar_form`] starts
    /// from: `prefix` inline (`sink` 0), on the heap with room for 64 more bytes (1), or on the
    /// heap with exactly its bytes (2).
    fn start_href(sink: usize, prefix: &[u8]) -> Href {
        match sink {
            0 => Href::from_slice(prefix),
            1 => {
                let mut v = Vec::with_capacity(prefix.len() + 64);
                v.extend_from_slice(prefix);
                Href::Heap(v)
            }
            _ => Href::Heap(prefix.to_vec()),
        }
    }

    /// The worst-case room is a hint: a size past what a `Vec` can hold (`isize::MAX` bytes; on
    /// wasm32 `3 * n` for a rest of about 683 MiB or more) leaves `out` as it was, with no
    /// panic. The sizes past `isize::MAX` stand for the wasm32 case on any target, and
    /// `try_reserve` refuses them before it allocates (`Vec::reserve` panics on them).
    #[test]
    fn reserve_worst_past_the_target_limit() {
        let mut out = b"x%".to_vec();
        let capacity = out.capacity();
        for n in [
            isize::MAX.unsigned_abs() / 3 + 1,
            usize::MAX / 3 + 1,
            usize::MAX,
        ] {
            reserve_worst(&mut out, n);
            assert_eq!(out, b"x%", "{n}");
            assert_eq!(out.capacity(), capacity, "{n}");
        }
        reserve_worst(&mut out, 100);
        assert!(out.capacity() >= 2 + 300);
        assert_eq!(out, b"x%");
    }
}

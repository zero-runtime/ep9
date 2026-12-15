// Ported for ep9 from ada-url src/helpers.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! Table url-delim (R38 section 5.2): the bodies of ada's `find_next_host_delimiter_special`
//! (`: / \ ? [`) and `find_next_host_delimiter` (`: / ? [`), `helpers.cpp:238-767`, and of
//! `find_authority_delimiter_special` (`@ / \ ?`) and `find_authority_delimiter` (`@ / ?`),
//! `helpers.cpp:1053-1084` (ada: table loops; here the same nibble test, lever UP-25).
//!
//! ```text
//!  body      ada                                form
//!  scalar    helpers.cpp:498-519, 747-767       the 256-entry table loop of helpers.rs: the twin
//!  sse2      helpers.cpp:358-405, 619-662       one compare per delimiter, ORed; movemask
//!  ssse3     helpers.cpp:241-297, 523-575       2 pshufb nibble lookups ANDed (low_mask,
//!                                               high_mask); movemask
//!  neon      helpers.cpp:298-357, 576-618       the same with vqtbl1q_u8 and vtstq_u8; the
//!                                               4-bit mask, the integer "any" test
//!  simd128   new (ada has no wasm body)         the SSSE3 form with u8x16_swizzle
//! ```
//!
//! Each vector body: 16-byte windows from `location` (`as_chunks::<16>`: no length test per
//! window), then the last 16 bytes of the view once more (they start at or after `location`,
//! and the bytes the earlier windows held have no match). Under 16 bytes from `location` ada
//! runs its byte loop; here (lever UP-25, DL URL-SPEED-F):
//!
//! ```text
//!  view of 16 bytes or more   W2: the last 16 bytes of the view, the lanes of the bytes before
//!                             `location` cut from the mask (lane k is byte n - 16 + k)
//!  view of 8-15 bytes         W3: one window of its first 8 and its last 8 bytes (they
//!                             overlap): lane k < 8 is byte k, lane k >= 8 is byte n - 16 + k;
//!                             the lanes of the bytes before `location` are cut. A byte in both
//!                             halves sets both its lanes, the low one first, so the first set
//!                             lane is the match with the smallest index
//!  view under 8 bytes         the table loop (the scalar twin)
//! ```
//!
//! A `location` past the end gives the view length, as the table loop does. The dispatcher
//! holds no body: the scalar arm calls a function that is never inline (lever UP-25).
//!
//! The nibble tables (`helpers.cpp:257-262, 539-544`): a byte matches when
//! `low[b & 15] & high[b >> 4]` is not 0. `:` 0x3A and `?` 0x3F have bit 0 (`high[3]`), `/`
//! 0x2F bit 1 (`high[2]`), `[` 0x5B and `\` 0x5C bit 2 (`high[5]`); `low[15] = 3` serves `/` and `?`.
//! The authority finders add bit 3 for `@` 0x40 (`high[4]`, `low[0]`); the host finders' `low`
//! tables hold only bits 0-2, so that bit changes none of their matches.

use super::{Body, Picked, Table, pick};
use crate::helpers;

/// ada's `low_mask` of `find_next_host_delimiter_special` (`helpers.cpp:257-259`).
const LOW_SPECIAL: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x01, 0x04, 0x04, 0, 0, 0x03];

/// ada's `low_mask` of `find_next_host_delimiter` (`helpers.cpp:539-541`): no `\`.
const LOW: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x01, 0x04, 0x00, 0, 0, 0x03];

/// The `low_mask` of `find_authority_delimiter_special`: `@` (bit 3), `/ ?` (bits 0-1), `\`
/// (bit 2).
const LOW_AUTH_SPECIAL: [u8; 16] = [0x08, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x04, 0, 0, 0x03];

/// The `low_mask` of `find_authority_delimiter`: no `\`.
const LOW_AUTH: [u8; 16] = [0x08, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x03];

/// ada's `high_mask` of the 2 host finders (`helpers.cpp:260-262, 542-544`), and bit 3 at
/// `high[4]` for the `@` of the authority finders.
const HIGH: [u8; 16] = [0, 0, 0x02, 0x01, 0x08, 0x04, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];

/// One of the 2 finders: its nibble tables, its delimiters (the SSE2 compares) and its
/// scalar twin.
#[derive(Clone, Copy)]
struct Finder {
    low: &'static [u8; 16],
    #[cfg_attr(
        not(any(test, target_arch = "x86_64")),
        expect(dead_code, reason = "the SSE2 body reads it (x86-64 only)")
    )]
    delimiters: &'static [u8],
    scalar: fn(&[u8], usize) -> usize,
}

/// `find_next_host_delimiter_special`.
const SPECIAL: Finder = Finder {
    low: &LOW_SPECIAL,
    delimiters: b":/\\?[",
    scalar: helpers::find_next_host_delimiter_special_scalar,
};

/// `find_next_host_delimiter`.
const NOT_SPECIAL: Finder = Finder {
    low: &LOW,
    delimiters: b":/?[",
    scalar: helpers::find_next_host_delimiter_scalar,
};

/// `find_authority_delimiter_special`.
const AUTH_SPECIAL: Finder = Finder {
    low: &LOW_AUTH_SPECIAL,
    delimiters: b"@/\\?",
    scalar: helpers::find_authority_delimiter_special_scalar,
};

/// `find_authority_delimiter`.
const AUTH: Finder = Finder {
    low: &LOW_AUTH,
    delimiters: b"@/?",
    scalar: helpers::find_authority_delimiter_scalar,
};

/// The next `: / \ ? [` at or after `location`, or `view.len()`: the body of table url-delim
/// for this process.
pub(crate) fn find_next_host_delimiter_special(view: &[u8], location: usize) -> usize {
    find_with(pick(Table::Delim), SPECIAL, view, location)
}

/// The next `: / ? [` at or after `location`, or `view.len()`: the body of table url-delim
/// for this process.
pub(crate) fn find_next_host_delimiter(view: &[u8], location: usize) -> usize {
    find_with(pick(Table::Delim), NOT_SPECIAL, view, location)
}

/// The first `@ / \ ? ` of `view`, or `view.len()`: the body of table url-delim for this
/// process.
pub(crate) fn find_authority_delimiter_special(view: &[u8]) -> usize {
    find_with(pick(Table::Delim), AUTH_SPECIAL, view, 0)
}

/// The first `@ / ?` of `view`, or `view.len()`: the body of table url-delim for this process.
pub(crate) fn find_authority_delimiter(view: &[u8]) -> usize {
    find_with(pick(Table::Delim), AUTH, view, 0)
}

/// The finder `f` with body `p`. Each body takes any `location` (the short forms of the module
/// docs), so this is the pick and a jump.
#[inline]
fn find_with(p: Picked, f: Finder, view: &[u8], location: usize) -> usize {
    match p.body() {
        // SAFETY: a Picked of Sse2 exists only after is_x86_feature_detected!("sse2") gave
        // true (Picked::new); the body has #[target_feature(enable = "sse2")].
        #[cfg(target_arch = "x86_64")]
        Body::Sse2 => unsafe { x86::find_sse2(f, view, location) },
        // SAFETY: a Picked of Ssse3 exists only after is_x86_feature_detected!("ssse3") gave
        // true (Picked::new); the body has #[target_feature(enable = "ssse3")].
        #[cfg(target_arch = "x86_64")]
        Body::Ssse3 => unsafe { x86::find_ssse3(f, view, location) },
        // SAFETY: a Picked of Neon exists only after is_aarch64_feature_detected!("neon") gave
        // true (Picked::new); the body has #[target_feature(enable = "neon")].
        #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
        Body::Neon => unsafe { neon::find(f, view, location) },
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        Body::Simd128 => wasm::find(f, view, location),
        _ => scalar(f, view, location),
    }
}

/// The scalar twin of `f` (the table loop). Never inline, so the dispatcher holds no loop.
#[inline(never)]
fn scalar(f: Finder, view: &[u8], location: usize) -> usize {
    (f.scalar)(view, location)
}

/// The lanes from `from` on (none for `from` of 16 or more), in a mask of `1 << shift` bits a
/// lane: `shift` 0 (16 bits: SSE2, SSSE3, simd128) or 2 (64 bits: NEON).
#[inline(always)]
fn lanes_from(from: usize, shift: u32) -> u64 {
    let all = if shift == 0 { 0xFFFF } else { u64::MAX };
    let at = u32::try_from(from)
        .unwrap_or(u32::MAX)
        .saturating_mul(1 << shift);
    all.checked_shl(at).unwrap_or(0) & all
}

/// The lanes of a W2 window (the last 16 bytes of a view of `n` bytes, `n >= 16`) whose bytes
/// are at or after `location` (module docs): lane `k` is byte `n - 16 + k`.
#[inline(always)]
fn last_keep(n: usize, location: usize, shift: u32) -> u64 {
    lanes_from(location.saturating_sub(n - 16), shift)
}

/// The lanes of a W3 window (a view of `n` bytes, `8 <= n < 16`) whose bytes are at or after
/// `location` (module docs): lanes `k < 8` are byte `k`, lanes `k >= 8` byte `n - 16 + k`.
#[inline(always)]
fn pair_keep(n: usize, location: usize, shift: u32) -> u64 {
    let low = lanes_from(location.min(8), shift) & !lanes_from(8, shift);
    let high = lanes_from(location.saturating_add(16).saturating_sub(n).max(8), shift);
    low | high
}

/// The byte of lane `lane` of a W3 window of a view of `n` bytes (module docs).
#[inline(always)]
fn pair_byte(n: usize, lane: usize) -> usize {
    if lane < 8 { lane } else { n + lane - 16 }
}

/// [`find_next_host_delimiter_special`] with body `p`.
#[cfg(any(test, fuzzing))]
pub(crate) fn find_next_host_delimiter_special_with(
    p: Picked,
    view: &[u8],
    location: usize,
) -> usize {
    find_with(p, SPECIAL, view, location)
}

/// [`find_next_host_delimiter`] with body `p`.
#[cfg(any(test, fuzzing))]
pub(crate) fn find_next_host_delimiter_with(p: Picked, view: &[u8], location: usize) -> usize {
    find_with(p, NOT_SPECIAL, view, location)
}

/// The twin compare of body `p` on `input` from `start` (`simd::twin`): the 2 host finders
/// from `start`, and the 2 authority finders on `input[start..]`.
#[cfg(any(test, fuzzing))]
pub(crate) fn twin(p: Picked, input: &[u8], start: usize) -> Result<(), &'static str> {
    let view = input.get(start..).unwrap_or_default();
    if find_with(p, AUTH_SPECIAL, view, 0)
        != helpers::find_authority_delimiter_special_scalar(view, 0)
    {
        return Err("find_authority_delimiter_special");
    }
    if find_with(p, AUTH, view, 0) != helpers::find_authority_delimiter_scalar(view, 0) {
        return Err("find_authority_delimiter");
    }
    if find_next_host_delimiter_special_with(p, input, start)
        != helpers::find_next_host_delimiter_special_scalar(input, start)
    {
        return Err("find_next_host_delimiter_special");
    }
    if find_next_host_delimiter_with(p, input, start)
        != helpers::find_next_host_delimiter_scalar(input, start)
    {
        return Err("find_next_host_delimiter");
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, reason = "test code")]
mod tests {
    use super::*;

    /// The SSE2 delimiter lists, the nibble tables and the scalar tables match the same bytes,
    /// for the 4 finders (all 256 bytes).
    #[test]
    fn the_3_forms_match_the_same_bytes() {
        for f in [SPECIAL, NOT_SPECIAL, AUTH_SPECIAL, AUTH] {
            for b in 0..=255u8 {
                let nibble = f.low[usize::from(b & 15)] & HIGH[usize::from(b >> 4)] != 0;
                let listed = f.delimiters.contains(&b);
                let table = (f.scalar)(&[b], 0) == 0;
                assert_eq!(nibble, listed, "{b:#04x}");
                assert_eq!(table, listed, "{b:#04x}");
            }
        }
    }

    /// Lever UP-25: the W2 window (a view of 16 bytes or more with under 16 left), the W3
    /// window (8-15 bytes) and the table loop under 8. Lengths 0-80; `location` in the last 17
    /// bytes (every `location` for lengths 8-15); each delimiter of the 4 finders and a
    /// non-delimiter at every position. Every body under test against the scalar twins
    /// (`check_tables`). Under Miri (an interpreter): lengths 8, 15, 16, 17 and every `location`
    /// as above; the positions at both sides of each window bound (0, 7, 8, 15, 16), at both
    /// sides of `location` and the last; at each of them one of the 7 bytes, turned with the
    /// `location`, so each fixed position meets all 7.
    #[test]
    fn short_windows_and_late_starts() {
        use super::super::tests::check_tables;
        const MARKS: [u8; 7] = *b":/\\?[@x";
        let lens: Vec<usize> = if cfg!(miri) {
            vec![8, 15, 16, 17]
        } else {
            (0..=80).collect()
        };
        let mut case = 0;
        for &len in &lens {
            let base: Vec<u8> = (0..len).map(|k| b"ab.c-d9e"[k % 8]).collect();
            let starts: Vec<usize> = if (8..16).contains(&len) {
                (0..=len + 1).collect()
            } else {
                (len.saturating_sub(17)..=len + 1).collect()
            };
            for &start in &starts {
                check_tables(&[Table::Delim], "short windows", case, &base, start);
                case += 1;
                for pos in 0..len {
                    let marks = if cfg!(miri) {
                        let edges = [0, 7, 8, 15, 16, start.saturating_sub(1), start, len - 1];
                        if !edges.contains(&pos) {
                            continue;
                        }
                        let k = (pos + start) % MARKS.len();
                        &MARKS[k..=k]
                    } else {
                        &MARKS[..]
                    };
                    for &c in marks {
                        let mut buf = base.clone();
                        buf[pos] = c;
                        check_tables(&[Table::Delim], "short windows", case, &buf, start);
                        case += 1;
                    }
                }
            }
        }
    }

    /// Lever UP-25: the 2 authority finders of every body under test against the table loops
    /// (`find_in_table` with ada's 2 tables): every byte value at every position of 0-40 byte
    /// inputs (Miri: 8, 15, 16, 17 bytes, the delimiters and 4 others).
    #[test]
    fn authority_finders_equal_the_table_loops() {
        use super::super::tests::bodies_under_test;
        let lens: Vec<usize> = if cfg!(miri) {
            vec![8, 15, 16, 17]
        } else {
            (0..=40).collect()
        };
        let values: Vec<u8> = if cfg!(miri) {
            b"@/\\?a:\x80".to_vec()
        } else {
            (0..=255).collect()
        };
        for p in bodies_under_test(Table::Delim) {
            for &len in &lens {
                let base: Vec<u8> = (0..len).map(|k| b"ab.c-d9e"[k % 8]).collect();
                for pos in 0..len {
                    for &v in &values {
                        let mut buf = base.clone();
                        buf[pos] = v;
                        assert_eq!(
                            find_with(p, AUTH_SPECIAL, &buf, 0),
                            helpers::find_authority_delimiter_special_scalar(&buf, 0),
                            "{} {buf:?}",
                            p.body().name()
                        );
                        assert_eq!(
                            find_with(p, AUTH, &buf, 0),
                            helpers::find_authority_delimiter_scalar(&buf, 0),
                            "{} {buf:?}",
                            p.body().name()
                        );
                    }
                }
            }
        }
    }
}

/// The x86-64 bodies.
#[cfg(target_arch = "x86_64")]
mod x86 {
    use core::arch::x86_64::{
        __m128i, _mm_and_si128, _mm_cmpeq_epi8, _mm_movemask_epi8, _mm_or_si128, _mm_set1_epi8,
        _mm_setzero_si128, _mm_shuffle_epi8, _mm_srli_epi16,
    };

    use super::super::x86::{load_pair, load_window, table};
    use super::{Finder, last_keep, pair_byte, pair_keep};

    /// The windows of `view` from `location` with the match mask of each (16 bits, lane `k` at
    /// bit `k`) by `matches`: the chunk loop, the last 16 bytes once more, and the short forms
    /// (module docs).
    #[inline(always)]
    fn drive(
        f: Finder,
        view: &[u8],
        location: usize,
        matches: impl Fn(__m128i) -> u64,
        load_pair: impl Fn(&[u8; 8], &[u8; 8]) -> __m128i,
        load_window: impl Fn(&[u8; 16]) -> __m128i,
    ) -> usize {
        let n = view.len();
        let Some(rest) = view.get(location..) else {
            return n;
        };
        let (windows, tail) = rest.as_chunks::<16>();
        if windows.is_empty() {
            if let Some(last) = view.last_chunk::<16>() {
                let m = matches(load_window(last)) & last_keep(n, location, 0);
                return if m == 0 {
                    n
                } else {
                    n - 16 + m.trailing_zeros() as usize
                };
            }
            if let (Some(lo), Some(hi)) = (view.first_chunk::<8>(), view.last_chunk::<8>()) {
                let m = matches(load_pair(lo, hi)) & pair_keep(n, location, 0);
                return if m == 0 {
                    n
                } else {
                    pair_byte(n, m.trailing_zeros() as usize)
                };
            }
            return super::scalar(f, view, location);
        }
        let mut at = location;
        for w in windows {
            let m = matches(load_window(w));
            if m != 0 {
                return at + m.trailing_zeros() as usize;
            }
            at += 16;
        }
        if !tail.is_empty()
            && let Some(last) = view.last_chunk::<16>()
        {
            let m = matches(load_window(last));
            if m != 0 {
                return n - 16 + m.trailing_zeros() as usize;
            }
        }
        n
    }

    /// SSE2: ada's `ADA_SSE2` bodies (`helpers.cpp:358-405`, `:619-662`): a compare per
    /// delimiter of the finder.
    #[target_feature(enable = "sse2")]
    pub(super) fn find_sse2(f: Finder, view: &[u8], location: usize) -> usize {
        let matches = |word: __m128i| {
            let mut m = _mm_setzero_si128();
            for &d in f.delimiters {
                m = _mm_or_si128(m, _mm_cmpeq_epi8(word, _mm_set1_epi8(d as i8)));
            }
            u64::from(_mm_movemask_epi8(m) as u32 & 0xFFFF)
        };
        drive(
            f,
            view,
            location,
            matches,
            |lo, hi| load_pair(lo, hi),
            |w| load_window(w),
        )
    }

    /// SSSE3: ada's `ADA_SSSE3` bodies (`helpers.cpp:241-297`, `:523-575`) with the low
    /// nibble table of the finder (the high one is shared).
    #[target_feature(enable = "ssse3")]
    pub(super) fn find_ssse3(f: Finder, view: &[u8], location: usize) -> usize {
        let low_mask = table(f.low);
        let high_mask = table(&super::HIGH);
        let fmask = _mm_set1_epi8(0x0f);
        let zero = _mm_setzero_si128();
        let matches = |word: __m128i| {
            let lowpart = _mm_shuffle_epi8(low_mask, _mm_and_si128(word, fmask));
            let highpart =
                _mm_shuffle_epi8(high_mask, _mm_and_si128(_mm_srli_epi16::<4>(word), fmask));
            let classify = _mm_and_si128(lowpart, highpart);
            // ada: `~movemask(is_zero) & 0xFFFF`.
            u64::from(!(_mm_movemask_epi8(_mm_cmpeq_epi8(classify, zero)) as u32) & 0xFFFF)
        };
        drive(
            f,
            view,
            location,
            matches,
            |lo, hi| load_pair(lo, hi),
            |w| load_window(w),
        )
    }
}

/// The aarch64 body.
#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
mod neon {
    use core::arch::aarch64::{uint8x16_t, vandq_u8, vdupq_n_u8, vqtbl1q_u8, vshrq_n_u8, vtstq_u8};

    use super::super::neon::{load_pair, load_window, nibble_bits, table};
    use super::{Finder, last_keep, pair_byte, pair_keep};

    /// NEON: ada's `ADA_NEON` bodies (`helpers.cpp:312-357`, `:576-618`) with the low
    /// nibble table of the finder. A lane is 4 bits of the mask (`nibble_bits`; ada `any_set`
    /// and `first_set`, `helpers.cpp:223-235`).
    #[target_feature(enable = "neon")]
    pub(super) fn find(f: Finder, view: &[u8], location: usize) -> usize {
        let low_mask = table(f.low);
        let high_mask = table(&super::HIGH);
        let fmask = vdupq_n_u8(0x0f);
        let matches = |word: uint8x16_t| {
            let lowpart = vqtbl1q_u8(low_mask, vandq_u8(word, fmask));
            let highpart = vqtbl1q_u8(high_mask, vshrq_n_u8::<4>(word));
            // vtstq_u8: 0xFF where lowpart & highpart is not 0 (a compare mask).
            nibble_bits(vtstq_u8(lowpart, highpart))
        };
        let lane = |m: u64| (m.trailing_zeros() >> 2) as usize;
        let n = view.len();
        let Some(rest) = view.get(location..) else {
            return n;
        };
        let (windows, tail) = rest.as_chunks::<16>();
        if windows.is_empty() {
            if let Some(last) = view.last_chunk::<16>() {
                let m = matches(load_window(last)) & last_keep(n, location, 2);
                return if m == 0 { n } else { n - 16 + lane(m) };
            }
            if let (Some(lo), Some(hi)) = (view.first_chunk::<8>(), view.last_chunk::<8>()) {
                let m = matches(load_pair(lo, hi)) & pair_keep(n, location, 2);
                return if m == 0 { n } else { pair_byte(n, lane(m)) };
            }
            return super::scalar(f, view, location);
        }
        let mut at = location;
        for w in windows {
            let m = matches(load_window(w));
            if m != 0 {
                return at + lane(m);
            }
            at += 16;
        }
        if !tail.is_empty()
            && let Some(last) = view.last_chunk::<16>()
        {
            let m = matches(load_window(last));
            if m != 0 {
                return n - 16 + lane(m);
            }
        }
        n
    }
}

/// The wasm32 simd128 body (new ep9 code; declared only in a build with simd128 on).
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
mod wasm {
    use core::arch::wasm32::{
        u8x16_bitmask, u8x16_ne, u8x16_shr, u8x16_splat, u8x16_swizzle, v128, v128_and,
    };

    use super::super::wasm::{load_pair, load_window, table};
    use super::{Finder, last_keep, pair_byte, pair_keep};

    /// simd128: the SSSE3 form of ada's finders with the low nibble table of the finder.
    pub(super) fn find(f: Finder, view: &[u8], location: usize) -> usize {
        let low_mask = table(f.low);
        let high_mask = table(&super::HIGH);
        let fmask = u8x16_splat(0x0f);
        let zero = u8x16_splat(0);
        let matches = |word: v128| {
            let lowpart = u8x16_swizzle(low_mask, v128_and(word, fmask));
            let highpart = u8x16_swizzle(high_mask, u8x16_shr(word, 4));
            u64::from(u8x16_bitmask(u8x16_ne(v128_and(lowpart, highpart), zero)))
        };
        let n = view.len();
        let Some(rest) = view.get(location..) else {
            return n;
        };
        let (windows, tail) = rest.as_chunks::<16>();
        if windows.is_empty() {
            if let Some(last) = view.last_chunk::<16>() {
                let m = matches(load_window(last)) & last_keep(n, location, 0);
                return if m == 0 {
                    n
                } else {
                    n - 16 + m.trailing_zeros() as usize
                };
            }
            if let (Some(lo), Some(hi)) = (view.first_chunk::<8>(), view.last_chunk::<8>()) {
                let m = matches(load_pair(lo, hi)) & pair_keep(n, location, 0);
                return if m == 0 {
                    n
                } else {
                    pair_byte(n, m.trailing_zeros() as usize)
                };
            }
            return super::scalar(f, view, location);
        }
        let mut at = location;
        for w in windows {
            let m = matches(load_window(w));
            if m != 0 {
                return at + m.trailing_zeros() as usize;
            }
            at += 16;
        }
        if !tail.is_empty()
            && let Some(last) = view.last_chunk::<16>()
        {
            let m = matches(load_window(last));
            if m != 0 {
                return n - 16 + m.trailing_zeros() as usize;
            }
        }
        n
    }
}

// Ported for ep9 from ada-url src/helpers.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! Table url-delim (R38 section 5.2): the bodies of ada's `find_next_host_delimiter_special`
//! (`: / \ ? [`) and `find_next_host_delimiter` (`: / ? [`), `helpers.cpp:238-767`.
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
//! Each vector body: under 16 bytes from `location`, ada's byte loop (it gives the answer of
//! the table loop); else 16-byte windows from `location`, then the last 16 bytes of the view
//! once more (they start at or after `location`, and the bytes the earlier windows held have
//! no match). A `location` past the end gives the view length, as the table loop does.
//!
//! The nibble tables (`helpers.cpp:257-262, 539-544`): a byte matches when
//! `low[b & 15] & high[b >> 4]` is not 0. `:` 0x3A and `?` 0x3F have bit 0 (`high[3]`), `/`
//! 0x2F bit 1 (`high[2]`), `[` 0x5B and `\` 0x5C bit 2 (`high[5]`); `low[15] = 3` serves `/` and `?`.

use super::{Body, Picked, Table, pick};
use crate::helpers;

/// ada's `low_mask` of `find_next_host_delimiter_special` (`helpers.cpp:257-259`).
const LOW_SPECIAL: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x01, 0x04, 0x04, 0, 0, 0x03];

/// ada's `low_mask` of `find_next_host_delimiter` (`helpers.cpp:539-541`): no `\`.
const LOW: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x01, 0x04, 0x00, 0, 0, 0x03];

/// ada's `high_mask` of both (`helpers.cpp:260-262, 542-544`).
const HIGH: [u8; 16] = [0, 0, 0x02, 0x01, 0, 0x04, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];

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

/// The finder `f` with body `p`.
fn find_with(p: Picked, f: Finder, view: &[u8], location: usize) -> usize {
    // ada: `view.size() - location < 16` takes the byte loop; a location past the end gives
    // the view length (the table loop does the same).
    match view.len().checked_sub(location) {
        None => return view.len(),
        Some(left) if left < 16 => return (f.scalar)(view, location),
        Some(_) => {}
    }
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
        _ => (f.scalar)(view, location),
    }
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

/// The twin compare of body `p` on `input` from `start` (`simd::twin`).
#[cfg(any(test, fuzzing))]
pub(crate) fn twin(p: Picked, input: &[u8], start: usize) -> Result<(), &'static str> {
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

    /// The SSE2 delimiter lists, the nibble tables and the scalar tables match the same bytes.
    #[test]
    fn the_3_forms_match_the_same_bytes() {
        for f in [SPECIAL, NOT_SPECIAL] {
            for b in 0..=255u8 {
                let nibble = f.low[usize::from(b & 15)] & HIGH[usize::from(b >> 4)] != 0;
                let listed = f.delimiters.contains(&b);
                let table = (f.scalar)(&[b], 0) == 0;
                assert_eq!(nibble, listed, "{b:#04x}");
                assert_eq!(table, listed, "{b:#04x}");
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

    use super::super::x86::{load, table};
    use super::Finder;

    /// The first match of a window at `at` whose 16-bit match mask is `mask`.
    fn first(at: usize, mask: i32) -> Option<usize> {
        let mask = (mask as u32) & 0xFFFF;
        (mask != 0).then(|| at + mask.trailing_zeros() as usize)
    }

    /// SSE2: ada's `ADA_SSE2` bodies (`helpers.cpp:358-405`, `:619-662`): a compare per
    /// delimiter of the finder. The caller sends 16 or more bytes from `location`.
    #[target_feature(enable = "sse2")]
    pub(super) fn find_sse2(f: Finder, view: &[u8], location: usize) -> usize {
        let n = view.len();
        let matches = |word: __m128i| {
            let mut m = _mm_setzero_si128();
            for &d in f.delimiters {
                m = _mm_or_si128(m, _mm_cmpeq_epi8(word, _mm_set1_epi8(d as i8)));
            }
            _mm_movemask_epi8(m)
        };
        let mut i = location;
        while i + 15 < n {
            let Some(word) = load(view, i) else {
                return (f.scalar)(view, i);
            };
            if let Some(hit) = first(i, matches(word)) {
                return hit;
            }
            i += 16;
        }
        if i < n {
            let Some(word) = load(view, n - 16) else {
                return (f.scalar)(view, i);
            };
            if let Some(hit) = first(n - 16, matches(word)) {
                return hit;
            }
        }
        n
    }

    /// SSSE3: ada's `ADA_SSSE3` bodies (`helpers.cpp:241-297`, `:523-575`) with the low
    /// nibble table of the finder (the high one is shared). The caller sends 16 or more bytes
    /// from `location`.
    #[target_feature(enable = "ssse3")]
    pub(super) fn find_ssse3(f: Finder, view: &[u8], location: usize) -> usize {
        let n = view.len();
        let low_mask = table(f.low);
        let high_mask = table(&super::HIGH);
        let fmask = _mm_set1_epi8(0x0f);
        let zero = _mm_setzero_si128();
        let matches = |word: __m128i| {
            let lowpart = _mm_shuffle_epi8(low_mask, _mm_and_si128(word, fmask));
            let highpart =
                _mm_shuffle_epi8(high_mask, _mm_and_si128(_mm_srli_epi16::<4>(word), fmask));
            let classify = _mm_and_si128(lowpart, highpart);
            // ada: `~movemask(is_zero) & 0xFFFF` (first() masks to 16 bits).
            !_mm_movemask_epi8(_mm_cmpeq_epi8(classify, zero))
        };
        let mut i = location;
        while i + 15 < n {
            let Some(word) = load(view, i) else {
                return (f.scalar)(view, i);
            };
            if let Some(hit) = first(i, matches(word)) {
                return hit;
            }
            i += 16;
        }
        if i < n {
            let Some(word) = load(view, n - 16) else {
                return (f.scalar)(view, i);
            };
            if let Some(hit) = first(n - 16, matches(word)) {
                return hit;
            }
        }
        n
    }
}

/// The aarch64 body.
#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
mod neon {
    use core::arch::aarch64::{uint8x16_t, vandq_u8, vdupq_n_u8, vqtbl1q_u8, vshrq_n_u8, vtstq_u8};

    use super::super::neon::{load, nibble_bits, table};
    use super::Finder;

    /// The first match of a window at `at` whose 4-bit-per-lane mask is `bits`: ada
    /// `any_set` (the integer form) and `first_set` (`helpers.cpp:223-235`).
    fn first(at: usize, bits: u64) -> Option<usize> {
        (bits != 0).then(|| at + (bits.trailing_zeros() >> 2) as usize)
    }

    /// NEON: ada's `ADA_NEON` bodies (`helpers.cpp:312-357`, `:576-618`) with the low
    /// nibble table of the finder. The caller sends 16 or more bytes from `location`.
    #[target_feature(enable = "neon")]
    pub(super) fn find(f: Finder, view: &[u8], location: usize) -> usize {
        let n = view.len();
        let low_mask = table(f.low);
        let high_mask = table(&super::HIGH);
        let fmask = vdupq_n_u8(0x0f);
        let matches = |word: uint8x16_t| {
            let lowpart = vqtbl1q_u8(low_mask, vandq_u8(word, fmask));
            let highpart = vqtbl1q_u8(high_mask, vshrq_n_u8::<4>(word));
            // vtstq_u8: 0xFF where lowpart & highpart is not 0 (a compare mask).
            nibble_bits(vtstq_u8(lowpart, highpart))
        };
        let mut i = location;
        while i + 15 < n {
            let Some(word) = load(view, i) else {
                return (f.scalar)(view, i);
            };
            if let Some(hit) = first(i, matches(word)) {
                return hit;
            }
            i += 16;
        }
        if i < n {
            let Some(word) = load(view, n - 16) else {
                return (f.scalar)(view, i);
            };
            if let Some(hit) = first(n - 16, matches(word)) {
                return hit;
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

    use super::super::wasm::{load, table};
    use super::Finder;

    /// simd128: the SSSE3 form of ada's 2 finders with the low nibble table of the finder.
    /// The caller sends 16 or more bytes from `location`.
    pub(super) fn find(f: Finder, view: &[u8], location: usize) -> usize {
        let n = view.len();
        let low_mask = table(f.low);
        let high_mask = table(&super::HIGH);
        let fmask = u8x16_splat(0x0f);
        let zero = u8x16_splat(0);
        let matches = |word: v128| {
            let lowpart = u8x16_swizzle(low_mask, v128_and(word, fmask));
            let highpart = u8x16_swizzle(high_mask, u8x16_shr(word, 4));
            u32::from(u8x16_bitmask(u8x16_ne(v128_and(lowpart, highpart), zero)))
        };
        let first = |at: usize, mask: u32| (mask != 0).then(|| at + mask.trailing_zeros() as usize);
        let mut i = location;
        while i + 15 < n {
            let Some(word) = load(view, i) else {
                return (f.scalar)(view, i);
            };
            if let Some(hit) = first(i, matches(word)) {
                return hit;
            }
            i += 16;
        }
        if i < n {
            let Some(word) = load(view, n - 16) else {
                return (f.scalar)(view, i);
            };
            if let Some(hit) = first(n - 16, matches(word)) {
                return hit;
            }
        }
        n
    }
}

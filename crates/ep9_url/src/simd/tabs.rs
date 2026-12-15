// Ported for ep9 from ada-url src/unicode.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! Table url-tabs (R38 section 5.2): the bodies of ada's `has_tabs_or_newline`
//! (`unicode.cpp:70-227`, declared at `unicode.h:78`).
//!
//! ```text
//!  body      ada                        form
//!  scalar    unicode.cpp:75-77          the byte loop (any_of is_tabs_or_newline): the twin
//!  swar      unicode.cpp:229-256        unicode::has_tabs_or_newline_swar, 8 bytes a step
//!  sse2      unicode.cpp:149-180        3 compares a window, ORed into a running vector
//!  ssse3     unicode.cpp:70-103         pshufb of the table "9 at 9, 10 at 10, 13 at 13, 1 at
//!                                       0" by the input bytes, compared with the input
//!  neon      unicode.cpp:104-148        the same with vqtbl1q_u8; the integer "any" test
//!  simd128   new (ada has no wasm body) the NEON form with u8x16_swizzle (R38 section 5.2:
//!                                       swizzle gives 0 for an index of 16 or more, as tbl
//!                                       does; pshufb would read the low 4 bits)
//! ```
//!
//! Every vector body reads the input in 16-byte windows (`as_chunks::<16>`: no length test per
//! window), then the last 16 bytes once more (ada's tail form). Under 16 bytes ada runs the
//! byte loop; here (lever UP-20, DL URL-SPEED-F) an input of 8-15 bytes is one window made of
//! its first and its last 8 bytes (they overlap: a byte tested twice gives the same "any"), and
//! an input under 8 bytes is one word test ([`has_tabs_or_newline_short`]). The table
//! works because the 3 bytes are below 16 and differ from their table entries at every other
//! index (index 0 holds 1, so a NUL byte does not match).
//!
//! The dispatcher holds no body: the scalar twin and the SWAR body are never inline, so on
//! x86-64 it loads the pick and jumps to the picked body (lever UP-20).

use super::{Body, Picked, Table, pick};
use crate::unicode;

/// The table of the SSSE3, NEON and simd128 bodies: entries 9, 10 and 13 hold their index,
/// entry 0 holds 1, the others 0 (`unicode.cpp:84-85, 122-123`).
const RNT: [u8; 16] = [1, 0, 0, 0, 0, 0, 0, 0, 0, 9, 10, 0, 0, 13, 0, 0];

/// Whether `user_input` holds a tab, LF or CR: the body of table url-tabs for this process.
pub(crate) fn has_tabs_or_newline(user_input: &[u8]) -> bool {
    has_tabs_or_newline_with(pick(Table::Tabs), user_input)
}

/// [`has_tabs_or_newline`] with body `p`.
pub(crate) fn has_tabs_or_newline_with(p: Picked, user_input: &[u8]) -> bool {
    match p.body() {
        Body::Swar => unicode::has_tabs_or_newline_swar(user_input),
        // SAFETY: a Picked of Sse2 exists only after is_x86_feature_detected!("sse2") gave
        // true (Picked::new); the body has #[target_feature(enable = "sse2")].
        #[cfg(target_arch = "x86_64")]
        Body::Sse2 => unsafe { x86::has_tabs_or_newline_sse2(user_input) },
        // SAFETY: a Picked of Ssse3 exists only after is_x86_feature_detected!("ssse3") gave
        // true (Picked::new); the body has #[target_feature(enable = "ssse3")].
        #[cfg(target_arch = "x86_64")]
        Body::Ssse3 => unsafe { x86::has_tabs_or_newline_ssse3(user_input) },
        // SAFETY: a Picked of Neon exists only after is_aarch64_feature_detected!("neon") gave
        // true (Picked::new); the body has #[target_feature(enable = "neon")].
        #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
        Body::Neon => unsafe { neon::has_tabs_or_newline(user_input) },
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        Body::Simd128 => wasm::has_tabs_or_newline(user_input),
        _ => has_tabs_or_newline_scalar(user_input),
    }
}

/// The scalar twin: ada's byte loop for a short input, `std::ranges::any_of(user_input,
/// is_tabs_or_newline)` (`unicode.cpp:75-77`). Never inline: it is not the picked body on
/// x86-64 and aarch64, so the dispatcher holds no copy of it.
#[inline(never)]
pub(crate) fn has_tabs_or_newline_scalar(user_input: &[u8]) -> bool {
    user_input
        .iter()
        .any(|&c| unicode::is_ascii_tab_or_newline(c))
}

/// Whether `user_input`, under 8 bytes, holds a tab, LF or CR: one word test and no loop (the
/// vector bodies for an input under 8 bytes, lever UP-20). The word holds every byte of the
/// input and zeros: 4-7 bytes, the first 4 and the last 4 (they overlap); 1-3 bytes, the first,
/// the middle and the last. A zero byte matches none of the 3 (`unicode.cpp:229-256`, the SWAR
/// test), and a byte that is in the word twice gives the same answer.
#[inline]
fn has_tabs_or_newline_short(user_input: &[u8]) -> bool {
    debug_assert!(user_input.len() < 8);
    let word = match (user_input.first_chunk::<4>(), user_input.last_chunk::<4>()) {
        (Some(lo), Some(hi)) => {
            u64::from(u32::from_le_bytes(*lo)) | (u64::from(u32::from_le_bytes(*hi)) << 32)
        }
        _ => {
            let at = |k: usize| u64::from(user_input.get(k).copied().unwrap_or(0));
            let n = user_input.len();
            at(0) | (at(n / 2) << 8) | (at(n.saturating_sub(1)) << 16)
        }
    };
    unicode::word_has_tabs_or_newline(word)
}

/// The twin compare of body `p` on `input[start..]` (`simd::twin`).
#[cfg(any(test, fuzzing))]
pub(crate) fn twin(p: Picked, input: &[u8], start: usize) -> Result<(), &'static str> {
    let s = input.get(start..).unwrap_or_default();
    if has_tabs_or_newline_with(p, s) != has_tabs_or_newline_scalar(s) {
        return Err("has_tabs_or_newline");
    }
    Ok(())
}

/// The x86-64 bodies.
#[cfg(target_arch = "x86_64")]
mod x86 {
    use core::arch::x86_64::{
        __m128i, _mm_cmpeq_epi8, _mm_movemask_epi8, _mm_or_si128, _mm_set1_epi8, _mm_setzero_si128,
        _mm_shuffle_epi8,
    };

    use super::super::x86::{load_pair, load_window, table};

    /// SSE2: ada `has_tabs_or_newline`, the `ADA_SSE2` body (`unicode.cpp:149-180`).
    #[target_feature(enable = "sse2")]
    pub(super) fn has_tabs_or_newline_sse2(user_input: &[u8]) -> bool {
        let mask1 = _mm_set1_epi8(b'\r' as i8);
        let mask2 = _mm_set1_epi8(b'\n' as i8);
        let mask3 = _mm_set1_epi8(b'\t' as i8);
        let test = |word: __m128i| {
            _mm_or_si128(
                _mm_or_si128(_mm_cmpeq_epi8(word, mask1), _mm_cmpeq_epi8(word, mask2)),
                _mm_cmpeq_epi8(word, mask3),
            )
        };
        let Some(last) = user_input.last_chunk::<16>() else {
            return match (user_input.first_chunk::<8>(), user_input.last_chunk::<8>()) {
                (Some(lo), Some(hi)) => _mm_movemask_epi8(test(load_pair(lo, hi))) != 0,
                _ => super::has_tabs_or_newline_short(user_input),
            };
        };
        let (windows, rest) = user_input.as_chunks::<16>();
        let mut running = _mm_setzero_si128();
        for w in windows {
            running = _mm_or_si128(running, test(load_window(w)));
        }
        if !rest.is_empty() {
            running = _mm_or_si128(running, test(load_window(last)));
        }
        _mm_movemask_epi8(running) != 0
    }

    /// SSSE3: ada `has_tabs_or_newline`, the `ADA_SSSE3` body (`unicode.cpp:70-103`).
    #[target_feature(enable = "ssse3")]
    pub(super) fn has_tabs_or_newline_ssse3(user_input: &[u8]) -> bool {
        let rnt = table(&super::RNT);
        let test = |word: __m128i| _mm_cmpeq_epi8(_mm_shuffle_epi8(rnt, word), word);
        let Some(last) = user_input.last_chunk::<16>() else {
            return match (user_input.first_chunk::<8>(), user_input.last_chunk::<8>()) {
                (Some(lo), Some(hi)) => _mm_movemask_epi8(test(load_pair(lo, hi))) != 0,
                _ => super::has_tabs_or_newline_short(user_input),
            };
        };
        let (windows, rest) = user_input.as_chunks::<16>();
        let mut running = _mm_setzero_si128();
        for w in windows {
            running = _mm_or_si128(running, test(load_window(w)));
        }
        if !rest.is_empty() {
            running = _mm_or_si128(running, test(load_window(last)));
        }
        _mm_movemask_epi8(running) != 0
    }
}

/// The aarch64 body.
#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
mod neon {
    use core::arch::aarch64::{uint8x16_t, vceqq_u8, vdupq_n_u8, vorrq_u8, vqtbl1q_u8};

    use super::super::neon::{load_pair, load_window, nibble_bits, table};

    /// NEON: ada `has_tabs_or_newline`, the `ADA_NEON` body (`unicode.cpp:104-148`), with
    /// the integer "any" test (`ADA_NEON_SAFE_ZERO_CHECK`).
    #[target_feature(enable = "neon")]
    pub(super) fn has_tabs_or_newline(user_input: &[u8]) -> bool {
        let rnt = table(&super::RNT);
        let test = |word: uint8x16_t| vceqq_u8(vqtbl1q_u8(rnt, word), word);
        let Some(last) = user_input.last_chunk::<16>() else {
            return match (user_input.first_chunk::<8>(), user_input.last_chunk::<8>()) {
                (Some(lo), Some(hi)) => nibble_bits(test(load_pair(lo, hi))) != 0,
                _ => super::has_tabs_or_newline_short(user_input),
            };
        };
        let (windows, rest) = user_input.as_chunks::<16>();
        let mut running = vdupq_n_u8(0);
        for w in windows {
            running = vorrq_u8(running, test(load_window(w)));
        }
        if !rest.is_empty() {
            running = vorrq_u8(running, test(load_window(last)));
        }
        nibble_bits(running) != 0
    }
}

/// The wasm32 simd128 body (new ep9 code; declared only in a build with simd128 on).
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
mod wasm {
    use core::arch::wasm32::{u8x16_eq, u8x16_splat, u8x16_swizzle, v128, v128_any_true, v128_or};

    use super::super::wasm::{load_pair, load_window, table};

    /// simd128: the NEON form of ada's `has_tabs_or_newline` (R38 section 5.2).
    pub(super) fn has_tabs_or_newline(user_input: &[u8]) -> bool {
        let rnt = table(&super::RNT);
        let test = |word: v128| u8x16_eq(u8x16_swizzle(rnt, word), word);
        let Some(last) = user_input.last_chunk::<16>() else {
            return match (user_input.first_chunk::<8>(), user_input.last_chunk::<8>()) {
                (Some(lo), Some(hi)) => v128_any_true(test(load_pair(lo, hi))),
                _ => super::has_tabs_or_newline_short(user_input),
            };
        };
        let (windows, rest) = user_input.as_chunks::<16>();
        let mut running = u8x16_splat(0);
        for w in windows {
            running = v128_or(running, test(load_window(w)));
        }
        if !rest.is_empty() {
            running = v128_or(running, test(load_window(last)));
        }
        v128_any_true(running)
    }
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, reason = "test code: a failed check panics")]
mod tests {
    use super::super::Table;
    use super::super::tests::check_tables;

    /// Lever UP-20: the short window of 8-15 bytes, the word test under 8 bytes and the last
    /// window of the chunk loop. Lengths 0-40: inputs of one filler byte only, and at each
    /// position one tab, LF or CR in them; the fillers are 0 (the table's index 0 holds 1) and
    /// bytes whose low nibble or bits are near 9, 10 and 13 (with the high bit too). Every body
    /// under test against the scalar twin (`check_tables`). Under Miri (an interpreter: a body
    /// reads the same windows at a length whatever the bytes are): lengths 0, 7, 8, 15, 16, 17
    /// and every filler; the positions at both sides of each window bound (0, 7, 8, 15, 16) and
    /// the last; at each of them one of the 3 bytes, turned with the filler, so each position
    /// meets all 3.
    #[test]
    fn short_and_tail_windows() {
        const FILLERS: [u8; 12] = [
            0x00, 0x01, 0x08, 0x0B, 0x0C, 0x0E, 0x19, 0x1A, 0x1D, 0x89, 0x8A, 0x8D,
        ];
        const CONTROLS: [u8; 3] = *b"\t\n\r";
        let lens: Vec<usize> = if cfg!(miri) {
            vec![0, 7, 8, 15, 16, 17]
        } else {
            (0..=40).collect()
        };
        let mut case = 0;
        for &len in &lens {
            for (f, filler) in FILLERS.into_iter().enumerate() {
                let base = vec![filler; len];
                check_tables(&[Table::Tabs], "short_and_tail_windows", case, &base, 0);
                case += 1;
                for pos in 0..len {
                    let controls = if cfg!(miri) {
                        if ![0, 7, 8, 15, 16, len - 1].contains(&pos) {
                            continue;
                        }
                        let k = (pos + f) % CONTROLS.len();
                        &CONTROLS[k..=k]
                    } else {
                        &CONTROLS[..]
                    };
                    for &c in controls {
                        let mut buf = base.clone();
                        buf[pos] = c;
                        check_tables(&[Table::Tabs], "short_and_tail_windows", case, &buf, 0);
                        case += 1;
                    }
                }
            }
        }
    }
}

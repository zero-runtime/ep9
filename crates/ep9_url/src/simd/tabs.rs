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
//! Every vector body reads the input in 16-byte windows, then the last 16 bytes once more
//! (ada's tail form); an input under 16 bytes takes the byte loop, as in ada. The table works
//! because the 3 bytes are below 16 and differ from their table entries at every other index
//! (index 0 holds 1, so a NUL byte does not match).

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
/// is_tabs_or_newline)` (`unicode.cpp:75-77`).
pub(crate) fn has_tabs_or_newline_scalar(user_input: &[u8]) -> bool {
    user_input
        .iter()
        .any(|&c| unicode::is_ascii_tab_or_newline(c))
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

    use super::super::x86::{load, table};

    /// SSE2: ada `has_tabs_or_newline`, the `ADA_SSE2` body (`unicode.cpp:149-180`).
    #[target_feature(enable = "sse2")]
    pub(super) fn has_tabs_or_newline_sse2(user_input: &[u8]) -> bool {
        let n = user_input.len();
        if n < 16 {
            return super::has_tabs_or_newline_scalar(user_input);
        }
        let mask1 = _mm_set1_epi8(b'\r' as i8);
        let mask2 = _mm_set1_epi8(b'\n' as i8);
        let mask3 = _mm_set1_epi8(b'\t' as i8);
        let step = |running: __m128i, word: __m128i| {
            _mm_or_si128(
                _mm_or_si128(
                    running,
                    _mm_or_si128(_mm_cmpeq_epi8(word, mask1), _mm_cmpeq_epi8(word, mask2)),
                ),
                _mm_cmpeq_epi8(word, mask3),
            )
        };
        let mut running = _mm_setzero_si128();
        let mut i = 0;
        while i + 15 < n {
            let Some(word) = load(user_input, i) else {
                return super::has_tabs_or_newline_scalar(user_input);
            };
            running = step(running, word);
            i += 16;
        }
        if i < n {
            let Some(word) = load(user_input, n - 16) else {
                return super::has_tabs_or_newline_scalar(user_input);
            };
            running = step(running, word);
        }
        _mm_movemask_epi8(running) != 0
    }

    /// SSSE3: ada `has_tabs_or_newline`, the `ADA_SSSE3` body (`unicode.cpp:70-103`).
    #[target_feature(enable = "ssse3")]
    pub(super) fn has_tabs_or_newline_ssse3(user_input: &[u8]) -> bool {
        let n = user_input.len();
        if n < 16 {
            return super::has_tabs_or_newline_scalar(user_input);
        }
        let rnt = table(&super::RNT);
        let step = |running: __m128i, word: __m128i| {
            _mm_or_si128(running, _mm_cmpeq_epi8(_mm_shuffle_epi8(rnt, word), word))
        };
        let mut running = _mm_setzero_si128();
        let mut i = 0;
        while i + 15 < n {
            let Some(word) = load(user_input, i) else {
                return super::has_tabs_or_newline_scalar(user_input);
            };
            running = step(running, word);
            i += 16;
        }
        if i < n {
            let Some(word) = load(user_input, n - 16) else {
                return super::has_tabs_or_newline_scalar(user_input);
            };
            running = step(running, word);
        }
        _mm_movemask_epi8(running) != 0
    }
}

/// The aarch64 body.
#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
mod neon {
    use core::arch::aarch64::{uint8x16_t, vceqq_u8, vdupq_n_u8, vorrq_u8, vqtbl1q_u8};

    use super::super::neon::{load, nibble_bits, table};

    /// NEON: ada `has_tabs_or_newline`, the `ADA_NEON` body (`unicode.cpp:104-148`), with
    /// the integer "any" test (`ADA_NEON_SAFE_ZERO_CHECK`).
    #[target_feature(enable = "neon")]
    pub(super) fn has_tabs_or_newline(user_input: &[u8]) -> bool {
        let n = user_input.len();
        if n < 16 {
            return super::has_tabs_or_newline_scalar(user_input);
        }
        let rnt = table(&super::RNT);
        let step = |running: uint8x16_t, word: uint8x16_t| {
            vorrq_u8(running, vceqq_u8(vqtbl1q_u8(rnt, word), word))
        };
        let mut running = vdupq_n_u8(0);
        let mut i = 0;
        while i + 15 < n {
            let Some(word) = load(user_input, i) else {
                return super::has_tabs_or_newline_scalar(user_input);
            };
            running = step(running, word);
            i += 16;
        }
        if i < n {
            let Some(word) = load(user_input, n - 16) else {
                return super::has_tabs_or_newline_scalar(user_input);
            };
            running = step(running, word);
        }
        nibble_bits(running) != 0
    }
}

/// The wasm32 simd128 body (new ep9 code; declared only in a build with simd128 on).
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
mod wasm {
    use core::arch::wasm32::{u8x16_eq, u8x16_splat, u8x16_swizzle, v128, v128_any_true, v128_or};

    use super::super::wasm::{load, table};

    /// simd128: the NEON form of ada's `has_tabs_or_newline` (R38 section 5.2).
    pub(super) fn has_tabs_or_newline(user_input: &[u8]) -> bool {
        let n = user_input.len();
        if n < 16 {
            return super::has_tabs_or_newline_scalar(user_input);
        }
        let rnt = table(&super::RNT);
        let step =
            |running: v128, word: v128| v128_or(running, u8x16_eq(u8x16_swizzle(rnt, word), word));
        let mut running = u8x16_splat(0);
        let mut i = 0;
        while i + 15 < n {
            let Some(word) = load(user_input, i) else {
                return super::has_tabs_or_newline_scalar(user_input);
            };
            running = step(running, word);
            i += 16;
        }
        if i < n {
            let Some(word) = load(user_input, n - 16) else {
                return super::has_tabs_or_newline_scalar(user_input);
            };
            running = step(running, word);
        }
        v128_any_true(running)
    }
}

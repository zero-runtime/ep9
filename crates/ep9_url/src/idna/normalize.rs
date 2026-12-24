// Ported for ep9 from ada-url src/ada_idna.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! The normalize step of UTS 46: Unicode Normalization Form C
//! (<https://www.unicode.org/reports/tr46/#ProcessingStepNormalize>). ada's
//! `normalization.cpp`, a part of the amalgamated `src/ada_idna.cpp` (`:5298-5762`, declared
//! at `:5299-5320`).
//!
//! ```text
//!  normalize(s)        is_already_nfc(s)? -> keep s                              :5744-5759
//!                      else decompose_nfc(s), then compose(s)
//!  is_already_nfc(s)   0. every character is of the NFC quick table: yes (step S6, not in ada)
//!                      1. no character whose canonical decomposition does not   :5623-5655
//!                         compose back to it (singletons, exclusions,
//!                         non-starter decompositions, a decomposition whose first
//!                         code point composes with the character before)
//!                      2. the marks in canonical order (the trailing class of a
//!                         composite counts)
//!                      3. no pair that would compose (Hangul L+V, LV+T too)
//!  decompose_nfc(s)    the full canonical decomposition (Hangul by formula), then  :5477-5488
//!                      the marks sorted by combining class (stable)
//!  compose(s)          the canonical composition, in place                       :5657-5742
//! ```
//!
//! The tables (`tables.rs`, ada's 3-stage layout, R38 section 6):
//!
//! ```text
//!  DECOMPOSITION_INDEX[c >> 8] -> a row of DECOMPOSITION_BLOCK; row[c & 255] and row[c & 255 + 1]
//!    = (start << 2 | flags, end << 2 | ...) in DECOMPOSITION_DATA; flag 1 = compatibility only
//!  CCC_INDEX[c >> 8] -> a row of CCC_BLOCK; row[c & 255] = the combining class
//!  COMPOSITION_INDEX[c >> 8] -> a row of COMPOSITION_BLOCK; row[c & 255], row[c & 255 + 1]
//!    = [start, end) in COMPOSITION_DATA: sorted pairs (second code point, composite)
//!  NFC_QUICK_INDEX[c >> 8] -> a row of NFC_QUICK_BLOCK: 1 bit a code point
//! ```
//!
//! ada clamps a block index past the rows to row 0, an empty row (`table_store.hpp`,
//! `ada_idna.cpp:5072-5094`); here a lookup that misses gives the values of an empty row.
//! The const asserts of `tables.rs` prove every index is in bounds, so neither happens. ada's
//! `normalize` and `is_already_nfc` return false when its table init fails; the tables here
//! are statics, so `normalize` returns nothing and `is_already_nfc` has no such arm.
//!
//! In place, as ada: `decompose` fills from the back of the grown string, `compose` writes
//! behind its read index. Each read and write goes through [`at`] and [`put`], which use
//! `.get()` (R38 section 4.3); the indexes are in bounds by the same arguments as ada's.

use super::tables::{
    CCC_BLOCK, CCC_INDEX, COMPOSITION_BLOCK, COMPOSITION_DATA, COMPOSITION_INDEX,
    DECOMPOSITION_BLOCK, DECOMPOSITION_DATA, DECOMPOSITION_INDEX, NFC_QUICK_BLOCK, NFC_QUICK_INDEX,
};
use crate::tables;

// The Hangul constants of ada (`ada_idna.cpp:5344-5353`, after uni-algo's `impl_norm.h`).
const HANGUL_SBASE: u32 = 0xAC00;
const HANGUL_TBASE: u32 = 0x11A7;
const HANGUL_VBASE: u32 = 0x1161;
const HANGUL_LBASE: u32 = 0x1100;
const HANGUL_LCOUNT: u32 = 19;
const HANGUL_VCOUNT: u32 = 21;
const HANGUL_TCOUNT: u32 = 28;
const HANGUL_NCOUNT: u32 = HANGUL_VCOUNT * HANGUL_TCOUNT;
const HANGUL_SCOUNT: u32 = HANGUL_LCOUNT * HANGUL_VCOUNT * HANGUL_TCOUNT;

/// The end of the code point range: the tables cover the code points below it.
const CODE_POINT_END: u32 = 0x11_0000;

/// `s[i]`; 0 past the end (no caller reads there).
fn at(s: &[u32], i: usize) -> u32 {
    debug_assert!(i < s.len());
    s.get(i).copied().unwrap_or(0)
}

/// `s[i] = v`; nothing past the end (no caller writes there).
fn put(s: &mut [u32], i: usize, v: u32) {
    debug_assert!(i < s.len());
    if let Some(slot) = s.get_mut(i) {
        *slot = v;
    }
}

/// A Hangul syllable (U+AC00..U+D7A3).
fn is_hangul_syllable(c: u32) -> bool {
    (HANGUL_SBASE..HANGUL_SBASE + HANGUL_SCOUNT).contains(&c)
}

/// A Hangul leading consonant (L jamo, U+1100..U+1112).
fn is_hangul_l(c: u32) -> bool {
    (HANGUL_LBASE..HANGUL_LBASE + HANGUL_LCOUNT).contains(&c)
}

/// A Hangul vowel (V jamo, U+1161..U+1175).
fn is_hangul_v(c: u32) -> bool {
    (HANGUL_VBASE..HANGUL_VBASE + HANGUL_VCOUNT).contains(&c)
}

/// A Hangul trailing consonant (T jamo, U+11A8..U+11C2; ada's `> tbase`, `< tbase + tcount`).
fn is_hangul_t(c: u32) -> bool {
    (HANGUL_TBASE + 1..HANGUL_TBASE + HANGUL_TCOUNT).contains(&c)
}

/// ada's `decomposition_block_row(decomposition_index[c >> 8]) + (c % 256)`: the 2 entries
/// `[0]` and `[1]` of `c` (`ada_idna.cpp:5075-5080`). The caller checks `c < 0x110000`.
fn decomposition_entries(c: u32) -> (u16, u16) {
    let row = DECOMPOSITION_INDEX
        .get((c >> 8) as usize)
        .and_then(|&bi| DECOMPOSITION_BLOCK.get(usize::from(bi)));
    let i = (c & 255) as usize;
    match row {
        Some(row) => (
            row.get(i).copied().unwrap_or(0),
            row.get(i + 1).copied().unwrap_or(0),
        ),
        None => (0, 0),
    }
}

/// The length of the decomposition of the entries `(e0, e1)`: `(e1 >> 2) - (e0 >> 2)`, 0 for a
/// compatibility-only one (flag 1). ada computes this inline at each use.
fn canonical_length(e0: u16, e1: u16) -> usize {
    let length = usize::from(e1 >> 2).saturating_sub(usize::from(e0 >> 2));
    if length > 0 && e0 & 1 != 0 {
        0 // compatibility only: not used for NFC
    } else {
        length
    }
}

/// The decomposition data at `i` (0 past the end; the callers check the bound first, as ada).
fn decomposition_data(i: usize) -> u32 {
    DECOMPOSITION_DATA.get(i).copied().unwrap_or(0)
}

/// The length of the canonical decomposition of `c`: 0 for none, a compatibility-only one or
/// a Hangul syllable (a syllable is NFC); 1 for a singleton; 2 or more for a composite. ada
/// `canonical_decomp_length` (`ada_idna.cpp:5359-5377`).
fn canonical_decomp_length(current_character: u32) -> usize {
    if is_hangul_syllable(current_character) {
        return 0; // Hangul syllables are NFC.
    }
    if current_character >= CODE_POINT_END {
        return 0;
    }
    let (e0, e1) = decomposition_entries(current_character);
    canonical_length(e0, e1)
}

/// Whether `input` needs a decomposition, and how many code points the decomposition adds.
/// A Hangul syllable counts 2 or 3 code points (its full decomposition). ada
/// `compute_decomposition_length` (`ada_idna.cpp:5379-5408`).
fn compute_decomposition_length(input: &[u32]) -> (bool, usize) {
    let mut decomposition_needed = false;
    let mut additional_elements = 0usize;
    for &current_character in input {
        let decomposition_length = if is_hangul_syllable(current_character) {
            if !(current_character - HANGUL_SBASE).is_multiple_of(HANGUL_TCOUNT) {
                3
            } else {
                2
            }
        } else if current_character < CODE_POINT_END {
            let (e0, e1) = decomposition_entries(current_character);
            canonical_length(e0, e1)
        } else {
            0
        };
        if decomposition_length != 0 {
            decomposition_needed = true;
            additional_elements += decomposition_length - 1;
        }
    }
    (decomposition_needed, additional_elements)
}

/// Replaces each code point of `input` by its canonical decomposition, in place:
/// `additional_elements` (from [`compute_decomposition_length`]) code points longer, filled
/// from the back. ada `decompose` (`ada_idna.cpp:5410-5452`).
fn decompose(input: &mut Vec<u32>, additional_elements: usize) {
    let input_len = input.len();
    input.resize(input_len + additional_elements, 0);
    let mut descending_idx = input.len();
    for input_count in (0..input_len).rev() {
        let c = at(input, input_count);
        if is_hangul_syllable(c) {
            // The Hangul decomposition.
            let s_index = c - HANGUL_SBASE;
            if !s_index.is_multiple_of(HANGUL_TCOUNT) {
                descending_idx -= 1;
                put(
                    input,
                    descending_idx,
                    HANGUL_TBASE + s_index % HANGUL_TCOUNT,
                );
            }
            descending_idx -= 1;
            put(
                input,
                descending_idx,
                HANGUL_VBASE + (s_index % HANGUL_NCOUNT) / HANGUL_TCOUNT,
            );
            descending_idx -= 1;
            put(
                input,
                descending_idx,
                HANGUL_LBASE + s_index / HANGUL_NCOUNT,
            );
        } else if c < CODE_POINT_END {
            let (e0, e1) = decomposition_entries(c);
            let mut decomposition_length = canonical_length(e0, e1);
            if decomposition_length > 0 {
                let base = usize::from(e0 >> 2);
                if base + decomposition_length > DECOMPOSITION_DATA.len() {
                    descending_idx -= 1;
                    put(input, descending_idx, c);
                } else {
                    while decomposition_length > 0 {
                        decomposition_length -= 1;
                        descending_idx -= 1;
                        put(
                            input,
                            descending_idx,
                            decomposition_data(base + decomposition_length),
                        );
                    }
                }
            } else {
                descending_idx -= 1;
                put(input, descending_idx, c);
            }
        } else {
            descending_idx -= 1;
            put(input, descending_idx, c);
        }
    }
}

/// The canonical combining class of `c` (0 at or above U+110000). ada `get_ccc`
/// (`ada_idna.cpp:5454-5459`).
pub(crate) fn get_ccc(c: u32) -> u8 {
    if c >= CODE_POINT_END {
        return 0;
    }
    CCC_INDEX
        .get((c >> 8) as usize)
        .and_then(|&bi| CCC_BLOCK.get(usize::from(bi)))
        .map_or(0, |row| tables::at(row, (c & 255) as u8))
}

/// Sorts the combining marks of `input` by combining class, in place and stable (a mark
/// moves back past the marks of a higher class; a class 0 code point does not move). ada
/// `sort_marks` (`ada_idna.cpp:5461-5475`).
fn sort_marks(input: &mut [u32]) {
    for idx in 1..input.len() {
        let ccc = get_ccc(at(input, idx));
        if ccc == 0 {
            continue;
        }
        let current_character = at(input, idx);
        let mut back_idx = idx;
        while back_idx != 0 && get_ccc(at(input, back_idx - 1)) > ccc {
            put(input, back_idx, at(input, back_idx - 1));
            back_idx -= 1;
        }
        put(input, back_idx, current_character);
    }
}

/// The canonical decomposition of `input` with its marks in canonical order
/// (<https://www.unicode.org/reports/tr46/#ProcessingStepDecompose>). ada `decompose_nfc`
/// (`ada_idna.cpp:5477-5488`).
fn decompose_nfc(input: &mut Vec<u32>) {
    let (decomposition_needed, additional_elements) = compute_decomposition_length(input);
    if decomposition_needed {
        decompose(input, additional_elements);
    }
    sort_marks(input);
}

/// ada's `composition_block_row(composition_index[c >> 8]) + (c % 256)`: the 2 entries `[0]`
/// and `[1]` of `c`, the range of its pairs in `COMPOSITION_DATA` (`ada_idna.cpp:5089-5094`).
/// The caller checks `c < 0x110000`.
fn composition_entries(c: u32) -> (usize, usize) {
    let row = COMPOSITION_INDEX
        .get((c >> 8) as usize)
        .and_then(|&bi| COMPOSITION_BLOCK.get(usize::from(bi)));
    let i = (c & 255) as usize;
    match row {
        Some(row) => (
            usize::from(row.get(i).copied().unwrap_or(0)),
            usize::from(row.get(i + 1).copied().unwrap_or(0)),
        ),
        None => (0, 0),
    }
}

/// The composition data at `i` (0 past the end; the callers check the bound first, as ada).
fn composition_data(i: usize) -> u32 {
    COMPOSITION_DATA.get(i).copied().unwrap_or(0)
}

/// ada's binary search of the pairs `[left, right)` of a starter for the second code point
/// `second` (`while (left + 2 < right)`, at `ada_idna.cpp:5499-5507` and `:5707-5716`): the
/// index of the last pair whose second code point is at most `second`, or of the pair that
/// equals it.
fn search_pairs(mut left: usize, mut right: usize, second: u32) -> usize {
    while left + 2 < right {
        let middle = left + (((right - left) >> 1) & !1);
        let m = composition_data(middle);
        if m <= second {
            left = middle;
        }
        if m >= second {
            right = middle;
        }
    }
    left
}

/// Whether the composition row entries `composition` of a starter hold a pair with `second`.
/// ada `has_composition` (`ada_idna.cpp:5491-5510`).
fn has_composition(composition: (usize, usize), second: u32) -> bool {
    let (left, right) = composition;
    if right <= left || right > COMPOSITION_DATA.len() {
        return false;
    }
    let left = search_pairs(left, right, second);
    left + 1 < COMPOSITION_DATA.len() && composition_data(left) == second
}

/// Whether a composition step would change `input`. ada `would_compose`
/// (`ada_idna.cpp:5513-5558`).
fn would_compose(input: &[u32]) -> bool {
    let mut input_count = 0usize;
    while input_count < input.len() {
        let current = at(input, input_count);
        if is_hangul_l(current) {
            if input_count + 1 < input.len() && is_hangul_v(at(input, input_count + 1)) {
                return true;
            }
            input_count += 1;
            continue;
        }
        if is_hangul_syllable(current) {
            if (current - HANGUL_SBASE).is_multiple_of(HANGUL_TCOUNT)
                && input_count + 1 < input.len()
                && is_hangul_t(at(input, input_count + 1))
            {
                return true;
            }
            input_count += 1;
            continue;
        }
        if current < CODE_POINT_END {
            let composition = composition_entries(current);
            let mut previous_ccc: i32 = -1;
            let mut j = input_count;
            while j + 1 < input.len() {
                let next = at(input, j + 1);
                let ccc = get_ccc(next);
                if composition.1 != composition.0
                    && previous_ccc < i32::from(ccc)
                    && has_composition(composition, next)
                {
                    return true;
                }
                if ccc == 0 {
                    break;
                }
                previous_ccc = i32::from(ccc);
                j += 1;
            }
            input_count = j + 1;
            continue;
        }
        input_count += 1;
    }
    false
}

/// The trailing canonical combining class of `c`: the class of the last code point of its
/// canonical decomposition, or its own class when it has none (U+00E1 = a + U+0301 has class
/// 0 and trailing class 230). ada `trailing_ccc` (`ada_idna.cpp:5565-5574`).
fn trailing_ccc(c: u32) -> u8 {
    let length = canonical_decomp_length(c);
    if length == 0 {
        return get_ccc(c);
    }
    let (e0, _) = decomposition_entries(c);
    let base = usize::from(e0 >> 2);
    get_ccc(decomposition_data(base + length - 1))
}

/// Whether `c` (after `previous`; U+110000 for none) is not in NFC because of its canonical
/// decomposition: a singleton (U+212B), a decomposition that does not compose back to `c`
/// (the exclusion U+0958, the non-starter decomposition U+0344), or one whose first code point
/// composes with `previous` (U+1611E U+16121, since Unicode 16). ada
/// `decomposition_is_not_nfc` (`ada_idna.cpp:5588-5621`).
fn decomposition_is_not_nfc(previous: u32, c: u32) -> bool {
    if is_hangul_syllable(c) {
        return false;
    }
    if c >= CODE_POINT_END {
        return false;
    }
    let (e0, e1) = decomposition_entries(c);
    let length = usize::from(e1 >> 2).saturating_sub(usize::from(e0 >> 2));
    if length == 0 || e0 & 1 != 0 {
        return false; // no canonical decomposition (or a compatibility one only)
    }
    if length == 1 {
        return true; // a singleton
    }
    let base = usize::from(e0 >> 2);
    let Some(decomposition) = DECOMPOSITION_DATA.get(base..base + length) else {
        return false;
    };
    // Compose the canonical decomposition again: when it does not give back `c`, then `c` is
    // an exclusion or a non-starter decomposition, and not NFC.
    let mut decomposed = decomposition.to_vec();
    compose(&mut decomposed);
    if decomposed != [c] {
        return true;
    }
    previous < CODE_POINT_END
        && has_composition(composition_entries(previous), decomposition_data(base))
}

/// Whether `c` has NFC_Quick_Check Yes and combining class 0 (step S6, not in ada): it is not
/// changed by a normalization, and it does not compose with a character before it. Every code
/// point below U+0300 is one.
fn is_nfc_quick(c: u32) -> bool {
    c < 0x300
        || NFC_QUICK_INDEX
            .get((c >> 8) as usize)
            .and_then(|&bi| NFC_QUICK_BLOCK.get(usize::from(bi)))
            .and_then(|row| row.get((c >> 5 & 7) as usize))
            .is_some_and(|&word| word >> (c & 31) & 1 == 1)
}

/// Whether `input` is already in Normalization Form C (the 3 tests of the module docs). ada
/// `is_already_nfc` (`ada_idna.cpp:5623-5655`).
pub(crate) fn is_already_nfc(input: &[u32]) -> bool {
    // 0) Only characters of the quick table (also: no character). Then each test below passes:
    //    the test `quick_code_points_pass_the_3_tests` proves it per code point.
    if input.iter().all(|&c| is_nfc_quick(c)) {
        return true;
    }
    // 1) A character whose canonical decomposition does not compose back to it.
    let mut previous = CODE_POINT_END; // none
    for &c in input {
        if decomposition_is_not_nfc(previous, c) {
            return false;
        }
        previous = c;
    }
    // 2) The combining marks in canonical order; prev_ccc is the trailing class of the
    //    character before, so a composite starter then a mark of a lower class is caught.
    let mut prev_ccc = 0u8;
    for &c in input {
        let ccc = get_ccc(c);
        if ccc != 0 && prev_ccc > ccc {
            return false;
        }
        prev_ccc = trailing_ccc(c);
    }
    // 3) No pair would compose (Hangul L+V and LV+T too).
    !would_compose(input)
}

/// The canonical composition of `input`, in place
/// (<https://www.unicode.org/reports/tr46/#ProcessingStepCompose>). ada `compose`
/// (`ada_idna.cpp:5657-5742`). A starter takes each following code point that composes with
/// it and is not blocked (a code point between them of class 0 or of a class at least its
/// own); the others move up behind it.
fn compose(input: &mut Vec<u32>) {
    let mut input_count = 0usize;
    let mut composition_count = 0usize;
    // ada: for (; input_count < size; input_count++, composition_count++).
    while input_count < input.len() {
        let c = at(input, input_count);
        put(input, composition_count, c);
        if is_hangul_l(c) {
            if input_count + 1 < input.len() && is_hangul_v(at(input, input_count + 1)) {
                let v = at(input, input_count + 1);
                put(
                    input,
                    composition_count,
                    HANGUL_SBASE
                        + ((c - HANGUL_LBASE) * HANGUL_VCOUNT + v - HANGUL_VBASE) * HANGUL_TCOUNT,
                );
                input_count += 1;
                if input_count + 1 < input.len() && is_hangul_t(at(input, input_count + 1)) {
                    input_count += 1;
                    let t = at(input, input_count);
                    let lv = at(input, composition_count);
                    put(input, composition_count, lv + t - HANGUL_TBASE);
                }
            }
        } else if is_hangul_syllable(c) {
            if (c - HANGUL_SBASE).is_multiple_of(HANGUL_TCOUNT)
                && input_count + 1 < input.len()
                && is_hangul_t(at(input, input_count + 1))
            {
                input_count += 1;
                let t = at(input, input_count);
                put(input, composition_count, c + t - HANGUL_TBASE);
            }
        } else if c < CODE_POINT_END {
            let mut composition = composition_entries(c);
            let initial_composition_count = composition_count;
            let mut previous_ccc: i32 = -1;
            // ada: for (previous_ccc = -1; input_count + 1 < size; input_count++), where a
            // `continue` runs the increment.
            while input_count + 1 < input.len() {
                let next = at(input, input_count + 1);
                let ccc = get_ccc(next);
                if composition.1 != composition.0 && previous_ccc < i32::from(ccc) {
                    let (left, right) = composition;
                    if right < left || right > COMPOSITION_DATA.len() {
                        break;
                    }
                    let left = search_pairs(left, right, next);
                    if left + 1 < COMPOSITION_DATA.len() && composition_data(left) == next {
                        let composed = composition_data(left + 1);
                        put(input, initial_composition_count, composed);
                        composition = composition_entries(composed);
                        input_count += 1;
                        continue;
                    }
                }
                if ccc == 0 {
                    break;
                }
                previous_ccc = i32::from(ccc);
                composition_count += 1;
                put(input, composition_count, next);
                input_count += 1;
            }
        }
        input_count += 1;
        composition_count += 1;
    }
    if composition_count < input_count {
        input.truncate(composition_count);
    }
}

/// Normalizes `input` to NFC in place; an input that is already NFC is kept. ada `normalize`
/// (`ada_idna.cpp:5744-5759`); ada returns false when its table init fails, which cannot
/// happen here (module docs).
pub(crate) fn normalize(input: &mut Vec<u32>) {
    if is_already_nfc(input) {
        return;
    }
    decompose_nfc(input);
    compose(input);
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::unwrap_used, reason = "test code")]
mod tests {
    use super::*;

    fn cps(s: &str) -> Vec<u32> {
        s.chars().map(u32::from).collect()
    }

    /// NFC by the full path (decompose, sort, compose), without the quick check.
    fn nfc_full(s: &[u32]) -> Vec<u32> {
        let mut v = s.to_vec();
        decompose_nfc(&mut v);
        compose(&mut v);
        v
    }

    fn nfc(s: &str) -> Vec<u32> {
        let mut v = cps(s);
        normalize(&mut v);
        v
    }

    #[test]
    fn table_lookups() {
        assert_eq!(decomposition_entries(0xC5).0 & 3, 0);
        assert_eq!(canonical_decomp_length(0xC5), 2); // A + RING
        // The tables hold the full decomposition: ANGSTROM SIGN (a singleton to U+00C5) has
        // 2 code points, U+1E08 (U+00C7 U+0301) has 3; U+2000 (to U+2002) has 1.
        assert_eq!(canonical_decomp_length(0x212B), 2);
        assert_eq!(canonical_decomp_length(0x1E08), 3);
        assert_eq!(canonical_decomp_length(0x2000), 1);
        assert_eq!(canonical_decomp_length(0xFB01), 0); // compatibility only
        assert_eq!(canonical_decomp_length(0xAC00), 0); // Hangul: by formula
        assert_eq!(canonical_decomp_length(0x41), 0);
        assert_eq!(canonical_decomp_length(0x11_0000), 0);
        assert_eq!(get_ccc(0x301), 230);
        assert_eq!(get_ccc(0x94D), 9); // DEVANAGARI SIGN VIRAMA
        assert_eq!(get_ccc(0x41), 0);
        assert_eq!(get_ccc(0x11_0000), 0);
        assert_eq!(trailing_ccc(0xE1), 230); // a + ACUTE
        assert_eq!(trailing_ccc(0x301), 230);
        assert!(has_composition(composition_entries(0x41), 0x30A));
        assert!(has_composition(composition_entries(0x1611E), 0x1611E)); // Unicode 16
        assert!(!has_composition(composition_entries(0x915), 0x93C)); // U+0958 is excluded
        assert!(!has_composition(composition_entries(0x41), 0x41));
        assert_eq!(composition_entries(0x41).0, composition_entries(0x41).0);
    }

    #[test]
    fn nfc_cases() {
        // ada's comments name these.
        assert_eq!(nfc("A\u{30A}"), cps("\u{C5}"));
        assert_eq!(nfc("\u{212B}"), cps("\u{C5}")); // singleton
        assert_eq!(nfc("\u{958}"), cps("\u{915}\u{93C}")); // exclusion: stays decomposed
        assert_eq!(nfc("\u{1F71}"), cps("\u{3AC}")); // exclusion to another composite
        assert_eq!(nfc("\u{344}"), cps("\u{308}\u{301}")); // non-starter decomposition
        assert_eq!(nfc("\u{1611E}\u{16121}"), cps("\u{16121}\u{1611E}")); // Unicode 16
        assert_eq!(nfc("\u{1611E}\u{1611E}"), cps("\u{16121}"));
        // U+00E1 then U+0323 (class 220 < 230): NFC is U+1EA1 then U+0301 (ada's test
        // host_nfc_reorders_precomposed_starter, tests/basic_tests.cpp:310-323).
        assert_eq!(nfc("\u{E1}\u{323}"), cps("\u{1EA1}\u{301}"));
        // Marks out of order are sorted, then composed where not blocked.
        assert_eq!(nfc("a\u{301}\u{323}"), cps("\u{1EA1}\u{301}"));
        assert_eq!(nfc("a\u{323}\u{301}"), cps("\u{1EA1}\u{301}"));
        // A blocked mark: the second ACUTE has the class of the first, which does not
        // compose with a + ACUTE.
        assert_eq!(nfc("a\u{301}\u{301}"), cps("\u{E1}\u{301}"));
        // Hangul: L+V, L+V+T, LV+T, and a syllable that decomposes is kept.
        assert_eq!(nfc("\u{1100}\u{1161}"), cps("\u{AC00}"));
        assert_eq!(nfc("\u{1100}\u{1161}\u{11A8}"), cps("\u{AC01}"));
        assert_eq!(nfc("\u{AC00}\u{11A8}"), cps("\u{AC01}"));
        assert_eq!(nfc("\u{AC01}"), cps("\u{AC01}"));
        assert_eq!(nfc("\u{1100}\u{11A7}"), cps("\u{1100}\u{11A7}")); // U+11A7 is not a T
        assert_eq!(nfc(""), cps(""));
        assert_eq!(nfc("abc"), cps("abc"));
    }

    /// Step S6: what makes any string of quick code points pass the 3 tests of `is_already_nfc`,
    /// for every code point: test 1, no decomposition that is not NFC, and one whose first code
    /// point composes with nothing before it; test 2, class 0; test 3, it is the second code point
    /// of no pair and no Hangul vowel or trailing consonant.
    #[test]
    fn quick_code_points_pass_the_3_tests() {
        let seconds: std::collections::BTreeSet<u32> = COMPOSITION_DATA[1..]
            .chunks(2)
            .map(|pair| pair[0])
            .collect();
        let never_second = |c: u32| !seconds.contains(&c) && !is_hangul_v(c) && !is_hangul_t(c);
        let mut quick = 0;
        for c in (0..CODE_POINT_END + 0x200).step_by(if cfg!(miri) { 251 } else { 1 }) {
            if !is_nfc_quick(c) {
                continue;
            }
            quick += 1;
            assert_eq!(get_ccc(c), 0, "{c:#x}");
            assert!(!decomposition_is_not_nfc(CODE_POINT_END, c), "{c:#x}");
            assert!(never_second(c), "{c:#x}");
            let (e0, e1) = decomposition_entries(c);
            if !is_hangul_syllable(c) && canonical_length(e0, e1) > 0 {
                let first = decomposition_data(usize::from(e0 >> 2));
                assert!(never_second(first), "{c:#x}");
            }
        }
        // The rest of the 1,114,112: 125 lines of NFC_QC and the marks.
        assert!(
            cfg!(miri) || (1_110_000..1_114_112).contains(&quick),
            "{quick}"
        );
        assert!(!is_nfc_quick(0x300) && !is_nfc_quick(0x1161) && !is_nfc_quick(0x958));
        assert!(is_nfc_quick(0xE9) && is_nfc_quick(0x4E00) && is_nfc_quick(0xAC01));
        assert!(!is_nfc_quick(CODE_POINT_END) && !is_nfc_quick(u32::MAX));
    }

    #[test]
    fn already_nfc_cases() {
        for s in [
            "",
            "abc",
            "\u{C5}",
            "\u{AC01}",
            "\u{1EA1}\u{301}",
            "\u{915}\u{93C}",
            "q\u{301}",
        ] {
            assert!(is_already_nfc(&cps(s)), "{s:?}");
        }
        for s in [
            "\u{212B}",
            "\u{2000}",
            "a\u{323}", // composes to U+1EA1
            "\u{958}",
            "\u{344}",
            "\u{1611E}\u{16121}",
            "\u{E1}\u{323}",
            "a\u{301}\u{323}",
            "A\u{30A}",
            "\u{1100}\u{1161}",
            "\u{AC00}\u{11A8}",
        ] {
            assert!(!is_already_nfc(&cps(s)), "{s:?}");
        }
    }

    #[test]
    fn decompose_fills_from_the_back() {
        // Mixed growth: a 3-part Hangul syllable, a 2-part one, a 3-part decomposition, a
        // singleton, code points that stay.
        let mut v = cps("x\u{AC01}\u{AC00}\u{1E08}\u{212B}y");
        let (needed, extra) = compute_decomposition_length(&v);
        assert!(needed);
        assert_eq!(extra, 2 + 1 + 2 + 1);
        decompose(&mut v, extra);
        assert_eq!(
            v,
            cps("x\u{1100}\u{1161}\u{11A8}\u{1100}\u{1161}C\u{327}\u{301}A\u{30A}y")
        );
    }

    #[test]
    fn sort_marks_is_stable() {
        let mut v = cps("a\u{301}\u{323}\u{300}\u{316}b\u{301}");
        sort_marks(&mut v);
        // 230 230 and 220 220 keep their order; the starter b does not move.
        assert_eq!(v, cps("a\u{323}\u{316}\u{301}\u{300}b\u{301}"));
    }

    #[test]
    fn quick_check_agrees_with_the_full_path_on_seeded_strings() {
        // The twin test of normalize: on strings drawn from the code points that matter
        // (starters that compose, marks of several classes, singletons, exclusions, Hangul
        // jamo and syllables, composites), is_already_nfc(s) implies that the full path keeps
        // s, and normalize is the full path and is idempotent. The quick check may say false
        // for a string that is NFC (ada's check 2 is stricter than NFC: U+1E08 U+0327, whose
        // decomposition C U+0327 U+0301 U+0327 composes back to it, fails on the trailing
        // class 230 before 202); normalize then takes the full path, with the same result.
        const POOL: [u32; 40] = [
            0x41, 0x61, 0x43, 0x45, 0x55, 0x3B1, 0x3C9, 0x915, 0x1611E, 0x16121, // starters
            0x300, 0x301, 0x302, 0x308, 0x30A, 0x323, 0x327, 0x316, 0x345, 0x93C, // marks
            0x94D, 0x5B0, 0x3099, 0x309A, // virama, Hebrew point, kana voicing
            0x212B, 0x958, 0x1F71, 0x344, 0x340, // singletons, exclusions, non-starters
            0x1100, 0x1161, 0x11A8, 0x11A7, 0xAC00, 0xAC01, // Hangul
            0xC5, 0xE1, 0x1EA1, 0x304B, 0x1E08, // composites, kana KA
        ];
        let mut state = 0x2545_F491_4F6C_DD1Du64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let (mut nfc_inputs, mut stricter) = (0, 0);
        for _ in 0..100_000 {
            let len = 1 + (next() % 7) as usize;
            let s: Vec<u32> = (0..len)
                .map(|_| POOL[(next() % POOL.len() as u64) as usize])
                .collect();
            let full = nfc_full(&s);
            let quick_says_nfc = is_already_nfc(&s);
            assert!(!quick_says_nfc || full == s, "{s:X?} -> {full:X?}");
            let mut quick = s.clone();
            normalize(&mut quick);
            assert_eq!(quick, full, "{s:X?}");
            assert_eq!(nfc_full(&full), full, "{s:X?}");
            nfc_inputs += usize::from(quick_says_nfc);
            stricter += usize::from(!quick_says_nfc && full == s);
        }
        assert!(nfc_inputs > 1_000, "{nfc_inputs}");
        // Most NFC strings pass the quick check.
        assert!(stricter < nfc_inputs, "{stricter} of {nfc_inputs}");
    }
}

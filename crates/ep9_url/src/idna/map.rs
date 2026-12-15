// Ported for ep9 from ada-url src/ada_idna.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! The map step of UTS 46 (<https://www.unicode.org/reports/tr46/#ProcessingStepMap>): ada's
//! `mapping.cpp`, a part of the amalgamated `src/ada_idna.cpp` (`:207-5297`: the logic at
//! `:5146-5294`, declared at `:208-229`; ada's table store, `:236-5097`, is not ported).
//!
//! ```text
//!  idna_lookup(cp)          cp < IDNA_LOW_RANGE_END: stage1[cp >> 6]
//!                             bit 15 set   -> a bit of IDNA_BOOL_BLOCKS: VALID or DISALLOWED
//!                             bit 15 clear -> IDNA_STAGE2[entry + (cp & 63)]
//!                           E0100..E01EF -> IGNORED;  any other cp -> DISALLOWED
//!  result                   VALID: keep cp;  DISALLOWED: the map fails;
//!                           else the offset of a NUL-ended UTF-8 string in IDNA_UTF8_MAPPINGS
//!                           (IGNORED = offset 0 = the empty string)
//!  map(input, &mut out)     pass 1: check every cp and count the output; pass 2: write it
//! ```
//!
//! The tables are the generated statics of `tables.rs` (R38 section 6), so ada's
//! `ensure_tables()` (its lazy inflate of the table blob) has no counterpart: the tables are
//! always there. Every table index goes through `.get()` (R38 section 4.3); the const asserts
//! of `tables.rs` prove the indexes are in bounds, so the `None` arms only keep the code free
//! of a panic.
//!
//! Not ported: the one-argument `map` that returns the mapped string (`:5288-5294`), a wrapper
//! with no caller in ada's IDNA code.

use super::tables::{
    IDNA_BLOCK_BITS, IDNA_BLOCK_MASK, IDNA_BLOCK_SIZE, IDNA_BOOL_BLOCKS, IDNA_BOOL_FLAG,
    IDNA_DISALLOWED, IDNA_HIGH_IGNORED_END, IDNA_HIGH_IGNORED_START, IDNA_IGNORED,
    IDNA_LOW_RANGE_END, IDNA_STAGE1, IDNA_STAGE2, IDNA_UTF8_MAPPINGS, IDNA_VALID,
};
use crate::unicode;

/// The status of `cp` in the IDNA mapping table: [`IDNA_VALID`], [`IDNA_DISALLOWED`],
/// [`IDNA_IGNORED`], or the byte offset of its NUL-ended mapping in [`IDNA_UTF8_MAPPINGS`].
/// ada `idna_lookup` (`ada_idna.cpp:5158-5176`).
pub(crate) fn idna_lookup(cp: u32) -> u16 {
    if cp < IDNA_LOW_RANGE_END {
        let Some(&entry) = IDNA_STAGE1.get((cp >> IDNA_BLOCK_BITS) as usize) else {
            return IDNA_DISALLOWED;
        };
        if entry & IDNA_BOOL_FLAG != 0 {
            let bit_idx =
                u32::from(entry & !IDNA_BOOL_FLAG) * IDNA_BLOCK_SIZE + (cp & IDNA_BLOCK_MASK);
            let Some(&word) = IDNA_BOOL_BLOCKS.get((bit_idx >> 6) as usize) else {
                return IDNA_DISALLOWED;
            };
            let is_valid = (word >> (bit_idx & 63)) & 1 == 1;
            return if is_valid {
                IDNA_VALID
            } else {
                IDNA_DISALLOWED
            };
        }
        return IDNA_STAGE2
            .get(usize::from(entry) + (cp & IDNA_BLOCK_MASK) as usize)
            .copied()
            .unwrap_or(IDNA_DISALLOWED);
    }
    if (IDNA_HIGH_IGNORED_START..IDNA_HIGH_IGNORED_END).contains(&cp) {
        return IDNA_IGNORED;
    }
    IDNA_DISALLOWED
}

/// The byte of the mapping table at `pos` (0, the string end, past the table).
fn table_byte(pos: usize) -> u8 {
    IDNA_UTF8_MAPPINGS.get(pos).copied().unwrap_or(0)
}

/// The code point of the UTF-8 sequence of the mapping table at `*pos`; moves `*pos` past it.
/// The table holds UTF-8 that the generator wrote, so the sequence is not checked. ada
/// `utf8_next` (`ada_idna.cpp:5179-5198`).
fn utf8_next(pos: &mut usize) -> u32 {
    let mut take = || {
        let b = u32::from(table_byte(*pos));
        *pos += 1;
        b
    };
    let b0 = take();
    if b0 < 0x80 {
        return b0;
    }
    if b0 < 0xE0 {
        let cp = (b0 & 0x1F) << 6;
        return cp | (take() & 0x3F);
    }
    if b0 < 0xF0 {
        let cp = (b0 & 0x0F) << 12;
        let cp = cp | ((take() & 0x3F) << 6);
        return cp | (take() & 0x3F);
    }
    let cp = (b0 & 0x07) << 18;
    let cp = cp | ((take() & 0x3F) << 12);
    let cp = cp | ((take() & 0x3F) << 6);
    cp | (take() & 0x3F)
}

/// The count of code points of the NUL-ended mapping string at `pos`. ada
/// `utf8_count_codepoints` (`ada_idna.cpp:5201-5216`).
fn utf8_count_codepoints(mut pos: usize) -> usize {
    let mut n = 0;
    loop {
        let b = table_byte(pos);
        if b == 0 {
            return n;
        }
        n += 1;
        pos += match b {
            0x00..=0x7F => 1,
            0x80..=0xDF => 2,
            0xE0..=0xEF => 3,
            _ => 4,
        };
    }
}

/// Lowers the ASCII letters of an ASCII input in place: ada `ascii_map`
/// (`ada_idna.cpp:5219-5242`). ada's 8-byte step and its 3 constants are those of
/// `unicode::to_lower_ascii` (`unicode.cpp:45-69`), so that function is called (the U1b
/// form of `host.rs`); the callers pass ASCII only, where the 2 agree byte for byte.
pub(crate) fn ascii_map(input: &mut [u8]) {
    unicode::to_lower_ascii(input);
}

/// Maps `input` by the IDNA mapping table into `out` (cleared first): a valid code point
/// stays, an ignored one goes, a mapped one becomes its mapping. Returns false when a code
/// point is disallowed (`out` then holds no useful value). ada `map(std::u32string_view,
/// std::u32string&)` (`ada_idna.cpp:5246-5286`): a first pass checks and counts, so the
/// second writes into one allocation.
pub(crate) fn map(input: &[u32], out: &mut Vec<u32>) -> bool {
    out.clear();
    // Pass 1: check every code point and count the output.
    let mut out_size = 0usize;
    for &x in input {
        let status = idna_lookup(x);
        if status == IDNA_DISALLOWED {
            return false;
        }
        if status == IDNA_VALID {
            out_size += 1;
            continue;
        }
        if usize::from(status) >= IDNA_UTF8_MAPPINGS.len() {
            return false;
        }
        out_size += utf8_count_codepoints(usize::from(status));
    }
    // Pass 2: write into one allocation.
    out.reserve(out_size);
    for &x in input {
        let status = idna_lookup(x);
        if status == IDNA_VALID {
            out.push(x);
            continue;
        }
        // Ignored or mapped (the status was checked in pass 1).
        let mut pos = usize::from(status);
        while table_byte(pos) != 0 {
            out.push(utf8_next(&mut pos));
        }
    }
    debug_assert_eq!(out.len(), out_size);
    true
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::unwrap_used, reason = "test code")]
mod tests {
    use super::*;

    /// `map` of a string, or None when it fails.
    fn mapped(s: &str) -> Option<String> {
        let input: Vec<u32> = s.chars().map(u32::from).collect();
        let mut out = vec![0x41]; // map clears it first
        map(&input, &mut out).then(|| out.iter().map(|&c| char::from_u32(c).unwrap()).collect())
    }

    #[test]
    fn lookup_low_range_end_cases() {
        // R38 section 6.2: U+3347F is the last code point of stage 1 at Unicode 17, U+33480
        // the first one above it (ada v4.1.1's hand constant 0x3FC40 would read stage 1 past
        // its end for U+33480..U+3FC3F). U+33479 is the last one that is not disallowed.
        assert_eq!(IDNA_LOW_RANGE_END, 0x33480);
        assert_eq!(idna_lookup(0x33479), IDNA_VALID);
        assert_eq!(idna_lookup(0x3347F), IDNA_DISALLOWED);
        assert_eq!(idna_lookup(0x33480), IDNA_DISALLOWED);
        assert_eq!(idna_lookup(0x3FC3F), IDNA_DISALLOWED);
        // The high ignored run and its edges, and values past the code point range.
        assert_eq!(idna_lookup(0xE00FF), IDNA_DISALLOWED);
        assert_eq!(idna_lookup(0xE0100), IDNA_IGNORED);
        assert_eq!(idna_lookup(0xE01EF), IDNA_IGNORED);
        assert_eq!(idna_lookup(0xE01F0), IDNA_DISALLOWED);
        assert_eq!(idna_lookup(0x10_FFFF), IDNA_DISALLOWED);
        assert_eq!(idna_lookup(0x11_0000), IDNA_DISALLOWED);
        assert_eq!(idna_lookup(u32::MAX), IDNA_DISALLOWED);
    }

    #[test]
    fn map_spot_checks() {
        assert_eq!(mapped("abc-09").as_deref(), Some("abc-09"));
        assert_eq!(mapped("ABC").as_deref(), Some("abc"));
        // Deviations are valid (Transitional_Processing = false).
        assert_eq!(
            mapped("faß.ς\u{200C}\u{200D}").as_deref(),
            Some("faß.ς\u{200C}\u{200D}")
        );
        // Ignored: SOFT HYPHEN, a variation selector of the high run.
        assert_eq!(mapped("a\u{AD}b\u{E0100}").as_deref(), Some("ab"));
        assert_eq!(mapped("\u{AD}").as_deref(), Some(""));
        // One to many: ROMAN NUMERAL FOUR, SQUARE CORPORATION; FULLWIDTH A; IDEOGRAPHIC
        // FULL STOP becomes the label dot.
        assert_eq!(mapped("\u{2163}").as_deref(), Some("iv"));
        assert_eq!(mapped("\u{337F}").as_deref(), Some("株式会社"));
        assert_eq!(mapped("\u{FF21}\u{3002}b").as_deref(), Some("a.b"));
        // A mapping of 4 UTF-8 bytes (CJK COMPATIBILITY IDEOGRAPH-FA6C -> U+242EE), and one
        // from a supplementary code point (CJK COMPATIBILITY IDEOGRAPH-2F80F -> U+5154).
        assert_eq!(mapped("\u{FA6C}").as_deref(), Some("\u{242EE}"));
        assert_eq!(mapped("\u{2F80F}").as_deref(), Some("\u{5154}"));
        // Disallowed: U+FFFD, an unassigned code point, a noncharacter.
        assert_eq!(mapped("a\u{FFFD}"), None);
        assert_eq!(mapped("\u{378}"), None);
        assert_eq!(mapped("\u{FDD0}"), None);
        // Values that are not scalar values (Punycode can decode them) are disallowed.
        let mut out = Vec::new();
        assert!(!map(&[0xD800], &mut out));
        assert!(!map(&[0x61, 0x11_0000], &mut out));
        assert!(map(&[], &mut out) && out.is_empty());
    }

    #[test]
    fn every_mapping_string_decodes_as_utf8() {
        // The 2 table walkers on every string of the table: utf8_next gives the chars of the
        // UTF-8 text, utf8_count_codepoints their count.
        let mut pos = 0;
        let mut strings = 0;
        while pos < IDNA_UTF8_MAPPINGS.len() {
            let end = pos
                + IDNA_UTF8_MAPPINGS[pos..]
                    .iter()
                    .position(|&b| b == 0)
                    .unwrap();
            let text = std::str::from_utf8(&IDNA_UTF8_MAPPINGS[pos..end]).unwrap();
            let want: Vec<u32> = text.chars().map(u32::from).collect();
            assert_eq!(utf8_count_codepoints(pos), want.len());
            let mut p = pos;
            let got: Vec<u32> =
                std::iter::from_fn(|| (p < end).then(|| utf8_next(&mut p))).collect();
            assert_eq!(got, want);
            assert_eq!(p, end);
            pos = end + 1;
            strings += 1;
        }
        assert!(strings > 1000, "{strings}");
    }

    #[test]
    fn ascii_map_lowers_ascii() {
        let mut s = b"Ab-Z_09.XN--".to_vec();
        ascii_map(&mut s);
        assert_eq!(s, b"ab-z_09.xn--");
        let mut long = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ@[`{".to_vec();
        ascii_map(&mut long);
        assert_eq!(long, b"abcdefghijklmnopqrstuvwxyz@[`{");
    }
}

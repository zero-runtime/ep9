// Ported for ep9 from ada-url include/ada/ada_idna.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url src/ada_idna.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! IDNA: the step of the host parser that maps a non-ASCII domain to ASCII (UTS 46 with the
//! flags of the URL Standard), the port of ada's `ada_idna` (R38 sections 3 and 6, phase U2).
//! ada's IDNA code is the amalgamation of the ada-url/idna project in 2 files: the header
//! `include/ada/ada_idna.h` (the functions, this module's public API) and `src/ada_idna.cpp`
//! (the code, one module per file of the amalgamation).
//!
//! ```text
//!  module               ada source (v4.1.1, src/ada_idna.cpp)    what
//!  unicode_transcoding  unicode_transcoding.cpp  :3-206           UTF-8 <-> code points
//!  map                  mapping.cpp              :207-5297        the UTS 46 map step
//!  normalize            normalization.cpp        :5298-5762       NFC, with is_already_nfc
//!  punycode             punycode.cpp             :5763-6030       Punycode both ways
//!  validity             validity.cpp             :6031-6355       check_label: combining mark,
//!                                                                 ContextJ, CheckBidi
//!  to_ascii             to_ascii.cpp             :6356-6703       to_ascii (+ the 16,384 bound)
//!  to_unicode           to_unicode.cpp           :6704-6934       to_unicode
//!  identifier           identifier.cpp           :6935-7011       URLPattern name code points
//!  tables               the table blob and the constants of     generated from Unicode
//!                       mapping_tables.cpp, as Rust statics      17.0.0 (data/gen-idna-
//!                                                                 tables.py); not ada's data
//! ```
//!
//! ```text
//!  to_ascii(domain bytes)                 to_unicode(domain)
//!   ASCII? -> lowercase                    per label: "xn--" + ASCII -> punycode_to_utf32,
//!   utf8_to_utf32 -> map -> normalize        map, normalize, check_label; else as it is
//!   per label: check_label, utf32_to_punycode
//! ```
//!
//! A code point is a `u32`, as ada's `char32_t` (R38 section 4.5): a Punycode decode can give
//! a surrogate or a value above U+10FFFF, and the map step rejects it.
//!
//! The tables have ada's layout, so the lookup code ports line for line, but their data comes
//! from the pinned Unicode files: rule R-UCD (R38 section 6.3) sets the version
//! ([`UNICODE_VERSION`]) to the one of `IdnaTestV2.json` at the WPT pin, not the engine's.
//! `data/check-against-ada.py` compared them with ada's table blobs once
//! (`docs/research/artifacts/ada-port/u2-table-check.txt`); the CI step "ep9_url IDNA tables
//! check" (the dependency-guards job) runs the generator with `--check` on every change. The
//! tables are statics, so ada's lazy table init (`ensure_tables`, the inflater, the CRC check)
//! is not ported, and none of the functions has a "tables missing" failure.
//!
//! The host parser calls this step for a host that its fast paths do not take: `host.rs`
//! `to_ascii` (ada's `unicode::to_ascii`) percent-decodes the host, calls the body of
//! [`to_ascii()`], and refuses an empty result or a forbidden domain code point.
//!
//! The data tests (R38 section 9.2: `IdnaTestV2.json` and `IdnaTestV2-removed.json` in 2 forms,
//! ada's direct call and the WPT form `new URL("https://" + input + "/x")`; `toascii.json`;
//! the `IdnaTestV2.txt` run) are in `tests/idna/`, built into the unit tests of this module.

// rustfmt keeps out of the generated file: the generator writes its own layout, and
// `gen-idna-tables.py --check` compares the file byte for byte.
#[rustfmt::skip]
mod tables;

#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "U2: the caller, the URLPattern tokenizer (U6a), has its own callers in U6b"
    )
)]
mod identifier;
mod map;
mod normalize;
mod punycode;
mod to_ascii;
mod to_unicode;
mod unicode_transcoding;
mod validity;

use core::fmt;

pub(crate) use identifier::valid_name_code_point;
pub use tables::UNICODE_VERSION;
pub use to_ascii::to_ascii;
pub(crate) use to_ascii::to_ascii_into;
pub use to_unicode::to_unicode;

/// A domain that [`to_ascii()`] rejects. ada's `to_ascii` returns an empty string (or `false`)
/// instead (`include/ada/ada_idna.h`, `to_ascii`); R38 section 4.3 makes it a `Result` with one
/// unit value, the form of [`ParseError`](crate::ParseError).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum IdnaError {
    /// The domain is not valid by UTS 46 with the flags of the URL Standard, or it is not
    /// UTF-8, or it is a non-ASCII domain longer than 16,384 bytes.
    Invalid,
}

impl fmt::Display for IdnaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IdnaError::Invalid => f.write_str("Invalid domain"),
        }
    }
}

impl std::error::Error for IdnaError {}

/// The L1 data tests of the IDNA step (R38 section 9.2), in `tests/idna/`: crate unit tests,
/// so the direct form can call the crate's percent-decode and forbidden-code-point check (the
/// steps around the IDNA step in ada's `unicode::to_ascii`).
#[cfg(test)]
#[path = "../../tests/idna/mod.rs"]
#[allow(
    clippy::indexing_slicing,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a failed check panics"
)]
mod data;

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::unwrap_used)]
mod tests {
    //! Spot checks of each table section through ada's lookup rules (test copies of the
    //! lookups, written apart from the ported ones in map.rs, normalize.rs and validity.rs).
    //! The full proof of the data is the check against ada's blobs; these cases guard the
    //! layout facts the lookups rely on.
    use super::tables::*;

    /// ada's `idna_lookup` (`src/ada_idna.cpp:5158-5176`).
    fn idna_lookup(cp: u32) -> u16 {
        if cp < IDNA_LOW_RANGE_END {
            let entry = IDNA_STAGE1[(cp >> IDNA_BLOCK_BITS) as usize];
            let offset = cp & IDNA_BLOCK_MASK;
            if entry & IDNA_BOOL_FLAG != 0 {
                let bit = u32::from(entry & !IDNA_BOOL_FLAG) * IDNA_BLOCK_SIZE + offset;
                let valid = (IDNA_BOOL_BLOCKS[(bit >> 6) as usize] >> (bit & 63)) & 1 == 1;
                return if valid { IDNA_VALID } else { IDNA_DISALLOWED };
            }
            return IDNA_STAGE2[usize::from(entry) + offset as usize];
        }
        if (IDNA_HIGH_IGNORED_START..IDNA_HIGH_IGNORED_END).contains(&cp) {
            return IDNA_IGNORED;
        }
        IDNA_DISALLOWED
    }

    /// The NUL-ended mapping string at a stage2 offset.
    fn mapping(offset: u16) -> &'static str {
        let tail = &IDNA_UTF8_MAPPINGS[usize::from(offset)..];
        let end = tail.iter().position(|&b| b == 0).unwrap();
        std::str::from_utf8(&tail[..end]).unwrap()
    }

    /// The flags and the data of a decomposition row entry (ada's `decompose`).
    fn decomposition(cp: u32) -> (u16, Vec<u32>) {
        let row = &DECOMPOSITION_BLOCK[usize::from(DECOMPOSITION_INDEX[(cp >> 8) as usize])];
        let (e0, e1) = (row[(cp & 255) as usize], row[(cp & 255) as usize + 1]);
        let data = &DECOMPOSITION_DATA[usize::from(e0 >> 2)..usize::from(e1 >> 2)];
        (e0 & 3, data.to_vec())
    }

    /// ada's `get_ccc`.
    fn ccc(cp: u32) -> u8 {
        CCC_BLOCK[usize::from(CCC_INDEX[(cp >> 8) as usize])][(cp & 255) as usize]
    }

    /// The composite of a pair (ada's `compose`, without the binary search).
    fn compose(first: u32, second: u32) -> Option<u32> {
        let row = &COMPOSITION_BLOCK[usize::from(COMPOSITION_INDEX[(first >> 8) as usize])];
        let (a, b) = (row[(first & 255) as usize], row[(first & 255) as usize + 1]);
        let (pairs, rest) = COMPOSITION_DATA[usize::from(a)..usize::from(b)].as_chunks::<2>();
        assert!(rest.is_empty());
        pairs.iter().find(|p| p[0] == second).map(|p| p[1])
    }

    /// Whether a [first, last] range table holds `cp` (ada's `lower_bound` on the last).
    fn in_ranges(ranges: &[[u32; 2]], cp: u32) -> bool {
        let i = ranges.partition_point(|r| r[1] < cp);
        ranges.get(i).is_some_and(|r| cp >= r[0])
    }

    /// ada's `find_range`: the index of the range that holds `cp`.
    fn find_range(start: &[u32], fin: &[u32], cp: u32) -> Option<usize> {
        let i = fin.partition_point(|&f| f < cp);
        (i < start.len() && cp >= start[i]).then_some(i)
    }

    fn direction(cp: u32) -> Direction {
        find_range(DIR_START, DIR_FINAL, cp).map_or(Direction::None, |i| DIR_VALUE[i])
    }

    fn joining_type(cp: u32) -> JoiningType {
        find_range(JOINING_START, JOINING_FINAL, cp).map_or(JoiningType::U, |i| JOINING_VALUE[i])
    }

    #[test]
    fn idna_error() {
        assert!(size_of::<super::IdnaError>() <= 1);
        assert_eq!(super::IdnaError::Invalid.to_string(), "Invalid domain");
        let e: &dyn std::error::Error = &super::IdnaError::Invalid;
        assert!(e.source().is_none());
    }

    #[test]
    fn unicode_version_is_17() {
        // Rule R-UCD: the version of IdnaTestV2.json at the WPT pin (node v24.22.1).
        assert_eq!(super::UNICODE_VERSION, (17, 0, 0));
    }

    #[test]
    fn mapping_low_range_end_cases() {
        // R38 section 6.2: U+3347F is the last code point of the stage1 table at Unicode 17,
        // U+33480 the first one above it (ada v4.1.1's hand constant 0x3FC40 would read stage1
        // past its end for U+33480..U+3FC3F).
        assert_eq!(IDNA_LOW_RANGE_END, 0x33480);
        assert_eq!(IDNA_STAGE1.len(), (0x3347F >> IDNA_BLOCK_BITS) as usize + 1);
        assert!(
            IDNA_STAGE1
                .get((0x33480 >> IDNA_BLOCK_BITS) as usize)
                .is_none()
        );
        // U+33479 is the last code point that is not disallowed (CJK Extension J ends there);
        // U+3347A..U+3347F are disallowed inside the table, U+33480 above it.
        assert_eq!(idna_lookup(0x33479), IDNA_VALID);
        assert_eq!(idna_lookup(0x3347F), IDNA_DISALLOWED);
        assert_eq!(idna_lookup(0x33480), IDNA_DISALLOWED);
        assert_eq!(idna_lookup(0x3FC3F), IDNA_DISALLOWED);
    }

    #[test]
    fn mapping_spot_checks() {
        assert_eq!(idna_lookup(u32::from('a')), IDNA_VALID);
        assert_eq!(mapping(idna_lookup(u32::from('A'))), "a");
        // Deviations are valid (Transitional_Processing=false).
        for cp in [0xDF, 0x3C2, 0x200C, 0x200D] {
            assert_eq!(idna_lookup(cp), IDNA_VALID, "U+{cp:04X}");
        }
        assert_eq!(idna_lookup(0xAD), IDNA_IGNORED); // SOFT HYPHEN
        assert_eq!(mapping(IDNA_IGNORED), "");
        assert_eq!(mapping(idna_lookup(0x2163)), "iv"); // ROMAN NUMERAL FOUR
        assert_eq!(mapping(idna_lookup(0xFF21)), "a"); // FULLWIDTH A
        assert_eq!(mapping(idna_lookup(0x3002)), "."); // IDEOGRAPHIC FULL STOP
        assert_eq!(idna_lookup(0xFFFD), IDNA_DISALLOWED);
        assert_eq!(idna_lookup(0xE0100), IDNA_IGNORED);
        assert_eq!(idna_lookup(0xE01EF), IDNA_IGNORED);
        assert_eq!(idna_lookup(0xE01F0), IDNA_DISALLOWED);
        assert_eq!(idna_lookup(0x10FFFF), IDNA_DISALLOWED);
    }

    #[test]
    fn normalization_spot_checks() {
        assert_eq!(decomposition(0xC5), (0, vec![0x41, 0x30A]));
        assert_eq!(decomposition(0x212B), (0, vec![0x41, 0x30A])); // ANGSTROM SIGN, singleton
        assert_eq!(decomposition(0x1E08), (0, vec![0x43, 0x327, 0x301])); // full decomposition
        assert_eq!(decomposition(0xFB01), (1, vec![0x66, 0x69])); // compatibility
        assert_eq!(decomposition(0x2000), (2, vec![0x2002])); // its NFKD is U+0020
        assert_eq!(decomposition(0xAC00), (0, vec![])); // Hangul: no table entry
        assert_eq!(decomposition(0x41), (0, vec![]));
        assert_eq!(ccc(0x301), 230);
        assert_eq!(ccc(0x94D), 9); // DEVANAGARI SIGN VIRAMA (ContextJ)
        assert_eq!(ccc(0x41), 0);
        assert_eq!(compose(0x41, 0x30A), Some(0xC5));
        assert_eq!(compose(0x3C, 0x338), Some(0x226E));
        assert_eq!(compose(0x1611E, 0x1611E), Some(0x16121)); // a Unicode 16 composition
        assert_eq!(compose(0x915, 0x93C), None); // U+0958 is a composition exclusion
        assert_eq!(compose(0x41, 0x41), None);
    }

    /// The pairs of each starter are in strictly increasing order of the second code point:
    /// `normalize.rs` binary-searches them (`search_pairs`, ada's search in `compose` and
    /// `has_composition`). A test here, not a const assert in `tables.rs`: that file is the
    /// generator's output, and `--check` passes a file that a broken generator wrote.
    #[test]
    fn composition_pairs_ascend() {
        let mut starters = 0;
        for (r, row) in COMPOSITION_BLOCK.iter().enumerate() {
            for (c, w) in row.windows(2).enumerate() {
                let data = &COMPOSITION_DATA[usize::from(w[0])..usize::from(w[1])];
                let (pairs, rest) = data.as_chunks::<2>();
                assert!(rest.is_empty(), "row {r} column {c}: half a pair");
                starters += usize::from(!pairs.is_empty());
                assert!(
                    pairs.windows(2).all(|p| p[0][0] < p[1][0]),
                    "row {r} column {c}: the second code points do not strictly increase: \
                     {pairs:X?}"
                );
            }
        }
        assert!(starters > 0);
    }

    #[test]
    fn identifier_and_validity_spot_checks() {
        assert!(in_ranges(ID_START, u32::from('A')));
        assert!(!in_ranges(ID_START, u32::from('0')));
        assert!(in_ranges(ID_CONTINUE, u32::from('0')));
        assert!(in_ranges(ID_CONTINUE, 0x200C)); // ZWNJ is ID_Continue since Unicode 15.1
        assert!(in_ranges(COMBINING_RANGES, 0x300));
        assert!(!in_ranges(COMBINING_RANGES, u32::from('a')));
        assert_eq!(direction(u32::from('a')), Direction::L);
        assert_eq!(direction(0x5D0), Direction::R);
        assert_eq!(direction(0x627), Direction::Al);
        assert_eq!(direction(0x660), Direction::An);
        assert_eq!(direction(u32::from('1')), Direction::En);
        assert_eq!(direction(0x300), Direction::Nsm);
        assert_eq!(direction(0x378), Direction::None); // unassigned
        assert_eq!(direction(0x590), Direction::None); // unassigned (no derived default)
        assert_eq!(joining_type(0x628), JoiningType::D);
        assert_eq!(joining_type(0x627), JoiningType::R);
        assert_eq!(joining_type(0x200D), JoiningType::C);
        assert_eq!(joining_type(0x300), JoiningType::T);
        assert_eq!(joining_type(u32::from('a')), JoiningType::U);
    }
}

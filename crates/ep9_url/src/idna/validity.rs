// Ported for ep9 from ada-url src/ada_idna.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! The validity criteria of a label (<https://www.unicode.org/reports/tr46/#Validity_Criteria>)
//! with the flags of the URL Standard: ada's `validity.cpp`, a part of the amalgamated
//! `src/ada_idna.cpp` (`:6031-6355`, declared at `:6431`).
//!
//! ```text
//!  check_label(label, bidi_domain)                                         :6189-6348
//!    ""                                    -> valid
//!    a combining mark first (General_Category M)              -> invalid
//!    CheckJoiners: ContextJ of RFC 5892 appendix A (U+200C, U+200D)  -> is_contextj_valid
//!    only NSM characters                   -> invalid
//!    CheckBidi, when bidi_domain or the label has an R, AL or AN character:
//!      first L    -> the LTR rules 5, 6 of RFC 5893 section 2
//!      first R/AL -> the RTL rules 2, 3, 4;  any other first -> invalid (rule 1)
//!  not checked here: NFC (the caller normalized), the hyphen rules (CheckHyphens = false in
//!  the URL Standard), '.' (the caller split on it), the code point status (the map step)
//! ```
//!
//! **The Bidi domain (the v4.1.1 fix, R38 K1).** RFC 5893 applies to every label of a Bidi
//! domain name (one with at least one RTL label), also to an all-LTR or all-ASCII label. So
//! the caller first finds whether the domain is a Bidi domain (`to_ascii.rs`
//! `mapped_domain_is_bidi`, `to_unicode.rs` `utf8_domain_is_bidi`) and passes it as
//! `bidi_domain`. ada v4.0.0 checked each label on its own (node issue ada-url/ada#1277).
//!
//! The Bidi_Class and Joining_Type tables are sorted range arrays (`tables.rs`, R38 section 6);
//! a code point in no range has no Bidi_Class (`Direction::None`: unassigned in UCD 17) and
//! Joining_Type U. ada's `ensure_tables()` checks (`:6178-6180`, `:6193-6198`) have no
//! counterpart: the tables are statics.

use super::normalize::get_ccc;
use super::tables::{
    COMBINING_RANGES, DIR_FINAL, DIR_START, DIR_VALUE, Direction, JOINING_FINAL, JOINING_START,
    JOINING_VALUE, JoiningType,
};

/// The index of the range `[start[i], last[i]]` that holds `code_point`, or None. `last` is
/// sorted. ada `find_range` (`ada_idna.cpp:6083-6095`): its binary search for the first `last`
/// at or above the code point is `partition_point` (the same index).
fn find_range(start: &[u32], last: &[u32], code_point: u32) -> Option<usize> {
    let lo = last.partition_point(|&l| l < code_point);
    start
        .get(lo)
        .is_some_and(|&s| code_point >= s)
        .then_some(lo)
}

/// Whether `code_point` is in one of the sorted `[first, last]` ranges: ada's
/// `std::ranges::lower_bound` on the last of each range, then a test of its first
/// (`ada_idna.cpp:6221-6225`, and in `valid_name_code_point`, `:7004-7008`).
pub(crate) fn in_ranges(ranges: &[[u32; 2]], code_point: u32) -> bool {
    let i = ranges.partition_point(|&[_, last]| last < code_point);
    ranges.get(i).is_some_and(|&[first, _]| code_point >= first)
}

/// The Bidi_Class of `code_point`. ada `find_direction` (`ada_idna.cpp:6098-6102`).
pub(crate) fn find_direction(code_point: u32) -> Direction {
    find_range(DIR_START, DIR_FINAL, code_point)
        .and_then(|i| DIR_VALUE.get(i).copied())
        .unwrap_or(Direction::None)
}

/// The Joining_Type of `code_point`. ada `find_joining_type` (`ada_idna.cpp:6105-6110`).
fn find_joining_type(code_point: u32) -> JoiningType {
    find_range(JOINING_START, JOINING_FINAL, code_point)
        .and_then(|i| JOINING_VALUE.get(i).copied())
        .unwrap_or(JoiningType::U)
}

/// The ContextJ rules of RFC 5892 appendix A for U+200C ZERO WIDTH NON-JOINER and U+200D ZERO
/// WIDTH JOINER. ada `is_contextj_valid` (`ada_idna.cpp:6113-6150`).
///
/// ```text
///  U+200C or U+200D after a virama (combining class 9)     -> valid
///  U+200D otherwise                                          -> invalid
///  U+200C: (Joining_Type L or D) T* U+200C T* (R or D)     -> valid, else invalid
/// ```
fn is_contextj_valid(label: &[u32]) -> bool {
    const VIRAMA_CCC: u8 = 9;
    for (i, &c) in label.iter().enumerate() {
        if c != 0x200C && c != 0x200D {
            continue;
        }
        // If Canonical_Combining_Class(Before(cp)) .eq. Virama Then True;
        if i > 0 && label.get(i - 1).is_some_and(|&b| get_ccc(b) == VIRAMA_CCC) {
            continue;
        }
        if c == 0x200D {
            return false;
        }
        // If RegExpMatch((Joining_Type:{L,D})(Joining_Type:T)*\u200C
        //    (Joining_Type:T)*(Joining_Type:{R,D})) Then True;
        let mut before = JoiningType::U;
        let mut j = i;
        while j > 0 {
            j -= 1;
            before = label
                .get(j)
                .map_or(JoiningType::U, |&b| find_joining_type(b));
            if before != JoiningType::T {
                break;
            }
        }
        if before != JoiningType::L && before != JoiningType::D {
            return false;
        }
        let mut after = JoiningType::U;
        for &a in label.get(i + 1..).unwrap_or_default() {
            after = find_joining_type(a);
            if after != JoiningType::T {
                break;
            }
        }
        if after != JoiningType::R && after != JoiningType::D {
            return false;
        }
    }
    true
}

/// The first code point that can be a combining mark or NSM (step S6): below it no range is read.
const FIRST_MARK: u32 = 0x300;

/// Whether `code_point` is R, AL or AN (step S6): the class is read only in the 5 spans that hold
/// all of them, so a label of any other script reads no range.
fn is_rtl(code_point: u32) -> bool {
    matches!(
        code_point,
        0x590..=0x8FF | 0x200F | 0xFB1D..=0xFEFC | 0x1_0800..=0x1_0FFF | 0x1_E800..=0x1_EFFF
    ) && matches!(
        find_direction(code_point),
        Direction::R | Direction::Al | Direction::An
    )
}

/// The index of the last code point of `label` whose Bidi_Class is not NSM, or None. ada
/// `find_last_not_of_nsm` (`ada_idna.cpp:6152-6158`).
fn find_last_not_of_nsm(label: &[u32]) -> Option<usize> {
    label
        .iter()
        .rposition(|&c| c < FIRST_MARK || find_direction(c) != Direction::Nsm)
}

/// Whether `label` is an RTL label: one with a character of Bidi_Class R, AL or AN (RFC 5893
/// section 2). ada `is_rtl_label` (`ada_idna.cpp:6164-6173`; ada ORs a bit per class over the
/// whole label, the result is the same).
fn is_rtl_label(label: &[u32]) -> bool {
    label.iter().any(|&c| is_rtl(c))
}

/// [`is_rtl_label`], false for an empty label. ada `label_contains_rtl`
/// (`ada_idna.cpp:6177-6183`), which also loads the tables first.
pub(crate) fn label_contains_rtl(label: &[u32]) -> bool {
    !label.is_empty() && is_rtl_label(label)
}

/// Whether `label` meets the validity criteria (module docs). `bidi_domain`: the domain holds
/// an RTL label, so CheckBidi applies to this label even when it has no R, AL or AN character
/// (RFC 5893). ada `check_label` (`ada_idna.cpp:6189-6348`).
pub(crate) fn check_label(label: &[u32], bidi_domain: bool) -> bool {
    let Some(&first) = label.first() else {
        return true;
    };
    // The label must not begin with a combining mark.
    if first >= FIRST_MARK && in_ranges(COMBINING_RANGES, first) {
        return false;
    }
    // CheckJoiners: the ContextJ rules of RFC 5892 appendix A.
    if !is_contextj_valid(label) {
        return false;
    }
    // CheckBidi. A label of NSM characters only fails here, in a Bidi domain or not.
    let Some(last_non_nsm_char) = find_last_not_of_nsm(label) else {
        return false;
    };
    let head = label.get(..=last_non_nsm_char).unwrap_or_default();
    if bidi_domain || is_rtl_label(label) {
        // Rule 1: the first character is L (an LTR label), or R or AL (an RTL label).
        let first_dir = find_direction(first);
        if first_dir == Direction::L {
            // Rule 5: in an LTR label only L, EN, ES, CS, ET, ON, BN or NSM.
            let allowed = head.iter().all(|&c| {
                matches!(
                    find_direction(c),
                    Direction::L
                        | Direction::En
                        | Direction::Es
                        | Direction::Cs
                        | Direction::Et
                        | Direction::On
                        | Direction::Bn
                        | Direction::Nsm
                )
            });
            if !allowed {
                return false;
            }
            // Rule 6: the label ends with L or EN, then zero or more NSM.
            let last_dir = head.last().map_or(Direction::None, |&c| find_direction(c));
            return last_dir == Direction::L || last_dir == Direction::En;
        }
        // The RTL rules. Rule 1: the first character is R or AL (a leading AN, or any other
        // class, does not start a valid RTL label).
        if first_dir != Direction::R && first_dir != Direction::Al {
            return false;
        }
        let mut has_an = false;
        let mut has_en = false;
        for (i, &c) in head.iter().enumerate() {
            let d = find_direction(c);
            // Rule 4: an EN and an AN in one RTL label fail.
            if d == Direction::En {
                has_en = true;
                if has_an {
                    return false;
                }
            }
            if d == Direction::An {
                has_an = true;
                if has_en {
                    return false;
                }
            }
            // Rule 2: only R, AL, AN, EN, ES, CS, ET, ON, BN or NSM.
            if !matches!(
                d,
                Direction::R
                    | Direction::Al
                    | Direction::An
                    | Direction::En
                    | Direction::Es
                    | Direction::Cs
                    | Direction::Et
                    | Direction::On
                    | Direction::Bn
                    | Direction::Nsm
            ) {
                return false;
            }
            // Rule 3: the label ends with R, AL, EN or AN, then zero or more NSM.
            if i == last_non_nsm_char
                && !matches!(
                    d,
                    Direction::R | Direction::Al | Direction::An | Direction::En
                )
            {
                return false;
            }
        }
        return true;
    }
    true
}

/// [`check_label`] of a label on its own (not known to be in a Bidi domain). ada
/// `is_label_valid` (`ada_idna.cpp:6350-6352`, declared at `:6431`); ada's own code calls
/// `check_label`.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "no caller: ada_idna.h declares it; ada's to_ascii and to_unicode call check_label"
    )
)]
pub(crate) fn is_label_valid(label: &[u32]) -> bool {
    check_label(label, false)
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::unwrap_used, reason = "test code")]
mod tests {
    use super::*;

    fn cps(s: &str) -> Vec<u32> {
        s.chars().map(u32::from).collect()
    }

    fn valid(s: &str, bidi_domain: bool) -> bool {
        check_label(&cps(s), bidi_domain)
    }

    /// Step S6: the tests that read no range give the answer of the ranges, for every code point.
    #[test]
    fn shortcuts_equal_the_ranges() {
        for c in (0..0x11_0200u32).step_by(if cfg!(miri) { 251 } else { 1 }) {
            let class = find_direction(c);
            let rtl = matches!(class, Direction::R | Direction::Al | Direction::An);
            assert_eq!(is_rtl(c), rtl, "{c:#x}");
            if c < FIRST_MARK {
                assert!(
                    class != Direction::Nsm && !in_ranges(COMBINING_RANGES, c),
                    "{c:#x}"
                );
            }
        }
    }

    #[test]
    fn lookups() {
        assert_eq!(find_direction(u32::from('a')), Direction::L);
        assert_eq!(find_direction(0x5D0), Direction::R);
        assert_eq!(find_direction(0x627), Direction::Al);
        assert_eq!(find_direction(0x660), Direction::An);
        assert_eq!(find_direction(u32::from('1')), Direction::En);
        assert_eq!(find_direction(0x300), Direction::Nsm);
        assert_eq!(find_direction(0x378), Direction::None); // unassigned
        // The First/Last ranges of UnicodeData.txt are assigned: CJK, Hangul, private use.
        assert_eq!(find_direction(0x4E00), Direction::L);
        assert_eq!(find_direction(0xAC00), Direction::L);
        assert_eq!(find_direction(0xF0000), Direction::L);
        assert_eq!(find_direction(0x11_0000), Direction::None);
        assert_eq!(find_joining_type(0x628), JoiningType::D);
        assert_eq!(find_joining_type(0x627), JoiningType::R);
        assert_eq!(find_joining_type(0x200D), JoiningType::C);
        assert_eq!(find_joining_type(0x300), JoiningType::T);
        assert_eq!(find_joining_type(u32::from('a')), JoiningType::U);
        assert!(in_ranges(COMBINING_RANGES, 0x300));
        assert!(!in_ranges(COMBINING_RANGES, u32::from('a')));
        assert!(!in_ranges(&[], 1));
        assert_eq!(find_range(&[], &[], 5), None);
        assert_eq!(find_range(&[1, 10], &[3, 12], 11), Some(1));
        assert_eq!(find_range(&[1, 10], &[3, 12], 5), None);
        assert_eq!(find_range(&[1, 10], &[3, 12], 13), None);
    }

    #[test]
    fn leading_combining_mark() {
        assert!(!valid("\u{300}a", false));
        assert!(!valid("\u{903}a", false)); // Mc
        assert!(!valid("\u{20DD}a", false)); // Me
        assert!(valid("a\u{300}", false));
        assert!(valid("", false));
        assert!(valid("", true));
    }

    #[test]
    fn contextj() {
        // ZWJ and ZWNJ after a virama (U+094D, class 9).
        assert!(valid("\u{915}\u{94D}\u{200D}", false));
        assert!(valid("\u{915}\u{94D}\u{200C}", false));
        // ZWJ elsewhere fails; ZWNJ needs a joining context.
        assert!(!valid("a\u{200D}b", false));
        assert!(!valid("a\u{200C}b", false));
        assert!(!valid("\u{200C}", false));
        // BEH (D) ZWNJ BEH (D); with transparent marks between; ALEF (R) after.
        assert!(valid("\u{628}\u{200C}\u{628}", true));
        assert!(valid("\u{628}\u{64B}\u{200C}\u{64B}\u{628}", true));
        assert!(valid("\u{628}\u{200C}\u{627}", true));
        // ALEF (R) before fails: L or D is needed; nothing after fails.
        assert!(!valid("\u{627}\u{200C}\u{628}", true));
        assert!(!valid("\u{628}\u{200C}", true));
        // Only T before: ada keeps T, which is not L or D.
        assert!(!valid("\u{64B}\u{200C}\u{628}", false));
    }

    #[test]
    fn bidi_rtl_labels() {
        // Rule 1: a leading AN or EN does not start an RTL label.
        assert!(!valid("\u{660}\u{5D0}", false));
        assert!(!valid("1\u{5D0}", false));
        // Rule 2: an L character in an RTL label.
        assert!(!valid("\u{5D0}a", false));
        // Rule 3: the end, after the NSM marks, is R, AL, EN or AN.
        assert!(valid("\u{5D0}\u{5D1}", false));
        assert!(valid("\u{5D0}1", false));
        assert!(valid("\u{5D0}\u{660}", false));
        assert!(valid("\u{5D0}\u{308}", false));
        assert!(!valid("\u{5D0}-", false));
        // Rule 4: EN and AN in one label.
        assert!(!valid("\u{5D0}1\u{660}", false));
        assert!(!valid("\u{5D0}\u{660}1", false));
    }

    #[test]
    fn bidi_domain_ltr_labels() {
        // Outside a Bidi domain an LTR label is not checked by the Bidi rules.
        assert!(valid("1a", false));
        assert!(valid("a-", false));
        // In a Bidi domain (ada's test idna_bidi_domain_rejects_ascii_labels_that_break_rfc5893,
        // tests/basic_tests.cpp:1851-1867): rule 1 (a digit first), rule 6 (the end).
        assert!(!valid("1", true));
        assert!(!valid("1a", true));
        assert!(!valid("a-", true));
        assert!(valid("example", true));
        assert!(valid("a1", true));
        // Rule 5: an R character in an LTR label.
        assert!(!valid("a\u{5D0}", true) && !valid("a\u{5D0}", false));
    }

    #[test]
    fn nsm_only_label() {
        // A label of NSM characters fails (find_last_not_of_nsm finds none), but it starts
        // with a combining mark, which fails first.
        assert!(!valid("\u{300}", false));
        assert!(!is_label_valid(&cps("\u{300}\u{301}")));
        assert!(is_label_valid(&cps("abc")));
    }
}

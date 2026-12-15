// Ported for ep9 from ada-url src/ada_idna.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! The valid name code points of URLPattern
//! (<https://urlpattern.spec.whatwg.org/#is-a-valid-name-code-point>): ada's `identifier.cpp`,
//! a part of the amalgamated `src/ada_idna.cpp` (`:6935-7011`, declared at `:6753`). Its
//! callers are the URLPattern tokenizer (phase U6a) and the pattern string generator of the
//! component compile (phase U6b).
//!
//! ```text
//!  valid_name_code_point(cp, first)
//!    first:  '$', '_', A-Z, a-z -> true;  else cp in ID_Start      (IdentifierStart of ECMA-262,
//!    else:   '$', A-Z, a-z, 0-9 -> true;  else cp in ID_Continue    without the escapes)
//!    a surrogate or a value above U+10FFFF -> false
//! ```
//!
//! ID_Start and ID_Continue are range tables of the same generator run as the IDNA tables
//! (Unicode 17.0.0, R38 section 6.3). As in ada, `_` takes the table path when it is not the
//! first code point (it is ID_Continue); U+200C and U+200D are ID_Continue since Unicode 15.1.

use super::tables::{ID_CONTINUE, ID_START};
use super::validity::in_ranges;

/// `A-Z` or `a-z`. ada `is_ascii_letter` (`ada_idna.cpp:6963-6965`).
fn is_ascii_letter(c: u32) -> bool {
    (u32::from(b'A')..=u32::from(b'Z')).contains(&c)
        || (u32::from(b'a')..=u32::from(b'z')).contains(&c)
}

/// `A-Z`, `a-z` or `0-9`. ada `is_ascii_letter_or_digit` (`ada_idna.cpp:6967-6970`).
fn is_ascii_letter_or_digit(c: u32) -> bool {
    is_ascii_letter(c) || (u32::from(b'0')..=u32::from(b'9')).contains(&c)
}

/// Whether `code_point` is a valid name code point: with `first`, an IdentifierStart code
/// point; else an IdentifierPart code point (module docs). ada `valid_name_code_point`
/// (`ada_idna.cpp:6972-7009`).
pub(crate) fn valid_name_code_point(code_point: u32, first: bool) -> bool {
    // The quick cases (no table).
    if first
        && (code_point == u32::from(b'$')
            || code_point == u32::from(b'_')
            || is_ascii_letter(code_point))
    {
        return true;
    }
    if !first && (code_point == u32::from(b'$') || is_ascii_letter_or_digit(code_point)) {
        return true;
    }
    // The few checks of a code point that is not one.
    if code_point > 0x10_FFFF {
        return false;
    }
    if (0xD800..=0xDFFF).contains(&code_point) {
        return false;
    }
    // A binary search of the [low, high] ranges of the table.
    in_ranges(if first { ID_START } else { ID_CONTINUE }, code_point)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_code_points() {
        for c in ['$', '_', 'a', 'Z'] {
            assert!(valid_name_code_point(u32::from(c), true), "{c:?}");
        }
        for c in ['$', '_', 'a', 'Z', '0', '9'] {
            assert!(valid_name_code_point(u32::from(c), false), "{c:?}");
        }
        assert!(!valid_name_code_point(u32::from('0'), true));
        assert!(!valid_name_code_point(u32::from('-'), true));
        assert!(!valid_name_code_point(u32::from('-'), false));
        // The tables: Greek alpha starts; COMBINING GRAVE continues only; ZWNJ and ZWJ
        // continue (Unicode 15.1); MIDDLE DOT continues.
        assert!(valid_name_code_point(0x3B1, true));
        assert!(!valid_name_code_point(0x300, true));
        assert!(valid_name_code_point(0x300, false));
        assert!(valid_name_code_point(0x200C, false));
        assert!(valid_name_code_point(0x200D, false));
        assert!(!valid_name_code_point(0x200C, true));
        assert!(valid_name_code_point(0xB7, false));
        // CJK Extension J (new in Unicode 17, U+323B0..U+33479) starts; U+3347A after it
        // does not.
        assert!(valid_name_code_point(0x323B0, true));
        assert!(valid_name_code_point(0x33479, true));
        assert!(!valid_name_code_point(0x3347A, true));
        // Not code points of a name.
        assert!(!valid_name_code_point(0xD800, false));
        assert!(!valid_name_code_point(0xDFFF, true));
        assert!(!valid_name_code_point(0x11_0000, false));
        assert!(!valid_name_code_point(u32::MAX, true));
        assert!(!valid_name_code_point(0x10_FFFF, false));
    }
}

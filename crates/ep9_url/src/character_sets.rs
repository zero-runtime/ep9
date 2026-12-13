// Ported for ep9 from ada-url include/ada/character_sets.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url include/ada/character_sets-inl.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! The percent-encode sets of the URL Standard as 256-bit maps, and the `%XX` table
//! (`character_sets-inl.h`).
//!
//! ```text
//!  set (bit c set = byte c is percent-encoded)     the URL Standard
//!  C0_CONTROL_PERCENT_ENCODE                       C0 controls, 0x7F .. 0xFF
//!  FRAGMENT_PERCENT_ENCODE                         C0 + space " < > `
//!  QUERY_PERCENT_ENCODE                            C0 + space " # < >
//!  SPECIAL_QUERY_PERCENT_ENCODE                    query + '
//!  PATH_PERCENT_ENCODE                             query + ? ^ ` { }
//!  USERINFO_PERCENT_ENCODE                         path + / : ; = @ [ \ ] |
//!  WWW_FORM_URLENCODED_PERCENT_ENCODE              userinfo + $ % & + , ! ' ( ) ~, minus space
//!
//!  byte c -> map[c >> 3] bit (c & 7)               (bit_at, character_sets-inl.h:517)
//! ```
//!
//! The 32 bytes of each map are ada's, one for one: ada writes each byte as an OR of 8 bit
//! masks on one line under a comment that names the 8 code points, and the arrays here hold
//! those ORs in the same order (the row comment names the first and last code point of the
//! byte). A test compares each map with the definition of the URL Standard, and a test that
//! reads the ada checkout compares each map with ada's header at the pin.
//!
//! One map differs from the URL Standard's set, as in ada: the
//! `application/x-www-form-urlencoded` map does not hold space (0x20), because its one user in
//! ada, `url_search_params` (which the port leaves out), writes a space as `+` before it
//! encodes.

use crate::tables;

/// The `%XX` form of every byte, upper-case hex: ada `hex` (`character_sets-inl.h:21-53`).
///
/// ada keeps 4 chars per byte (`"%00\0%01\0..."`) and copies 3 from `hex + c * 4`; here each
/// entry is the 3 bytes.
pub(crate) const HEX: [[u8; 3]; 256] = tables::build!([u8; 3], [0; 3], |c| [
    b'%',
    upper_hex_digit(c >> 4),
    upper_hex_digit(c & 0xF)
]);

/// The upper-case hex digit of `n` (below 16).
const fn upper_hex_digit(n: u8) -> u8 {
    if n < 10 { b'0' + n } else { b'A' + n - 10 }
}

/// The C0 control percent-encode set (`character_sets-inl.h:55-119`).
pub(crate) const C0_CONTROL_PERCENT_ENCODE: [u8; 32] = [
    0xFF, 0xFF, 0xFF, 0xFF, // 00-07 08-0F 10-17 18-1F
    0x00, 0x00, 0x00, 0x00, // 20-27 28-2F 30-37 38-3F
    0x00, 0x00, 0x00, 0x00, // 40-47 48-4F 50-57 58-5F
    0x00, 0x00, 0x00, 0x80, // 60-67 68-6F 70-77 78-7F
    0xFF, 0xFF, 0xFF, 0xFF, // 80-87 88-8F 90-97 98-9F
    0xFF, 0xFF, 0xFF, 0xFF, // A0-A7 A8-AF B0-B7 B8-BF
    0xFF, 0xFF, 0xFF, 0xFF, // C0-C7 C8-CF D0-D7 D8-DF
    0xFF, 0xFF, 0xFF, 0xFF, // E0-E7 E8-EF F0-F7 F8-FF
];

/// The special-query percent-encode set (`character_sets-inl.h:121-185`).
pub(crate) const SPECIAL_QUERY_PERCENT_ENCODE: [u8; 32] = [
    0xFF, 0xFF, 0xFF, 0xFF, // 00-07 08-0F 10-17 18-1F
    0x8D, 0x00, 0x00, 0x50, // 20-27 28-2F 30-37 38-3F
    0x00, 0x00, 0x00, 0x00, // 40-47 48-4F 50-57 58-5F
    0x00, 0x00, 0x00, 0x80, // 60-67 68-6F 70-77 78-7F
    0xFF, 0xFF, 0xFF, 0xFF, // 80-87 88-8F 90-97 98-9F
    0xFF, 0xFF, 0xFF, 0xFF, // A0-A7 A8-AF B0-B7 B8-BF
    0xFF, 0xFF, 0xFF, 0xFF, // C0-C7 C8-CF D0-D7 D8-DF
    0xFF, 0xFF, 0xFF, 0xFF, // E0-E7 E8-EF F0-F7 F8-FF
];

/// The query percent-encode set (`character_sets-inl.h:187-251`).
pub(crate) const QUERY_PERCENT_ENCODE: [u8; 32] = [
    0xFF, 0xFF, 0xFF, 0xFF, // 00-07 08-0F 10-17 18-1F
    0x0D, 0x00, 0x00, 0x50, // 20-27 28-2F 30-37 38-3F
    0x00, 0x00, 0x00, 0x00, // 40-47 48-4F 50-57 58-5F
    0x00, 0x00, 0x00, 0x80, // 60-67 68-6F 70-77 78-7F
    0xFF, 0xFF, 0xFF, 0xFF, // 80-87 88-8F 90-97 98-9F
    0xFF, 0xFF, 0xFF, 0xFF, // A0-A7 A8-AF B0-B7 B8-BF
    0xFF, 0xFF, 0xFF, 0xFF, // C0-C7 C8-CF D0-D7 D8-DF
    0xFF, 0xFF, 0xFF, 0xFF, // E0-E7 E8-EF F0-F7 F8-FF
];

/// The fragment percent-encode set (`character_sets-inl.h:253-317`).
pub(crate) const FRAGMENT_PERCENT_ENCODE: [u8; 32] = [
    0xFF, 0xFF, 0xFF, 0xFF, // 00-07 08-0F 10-17 18-1F
    0x05, 0x00, 0x00, 0x50, // 20-27 28-2F 30-37 38-3F
    0x00, 0x00, 0x00, 0x00, // 40-47 48-4F 50-57 58-5F
    0x01, 0x00, 0x00, 0x80, // 60-67 68-6F 70-77 78-7F
    0xFF, 0xFF, 0xFF, 0xFF, // 80-87 88-8F 90-97 98-9F
    0xFF, 0xFF, 0xFF, 0xFF, // A0-A7 A8-AF B0-B7 B8-BF
    0xFF, 0xFF, 0xFF, 0xFF, // C0-C7 C8-CF D0-D7 D8-DF
    0xFF, 0xFF, 0xFF, 0xFF, // E0-E7 E8-EF F0-F7 F8-FF
];

/// The userinfo percent-encode set (`character_sets-inl.h:319-383`).
pub(crate) const USERINFO_PERCENT_ENCODE: [u8; 32] = [
    0xFF, 0xFF, 0xFF, 0xFF, // 00-07 08-0F 10-17 18-1F
    0x0D, 0x80, 0x00, 0xFC, // 20-27 28-2F 30-37 38-3F
    0x01, 0x00, 0x00, 0x78, // 40-47 48-4F 50-57 58-5F
    0x01, 0x00, 0x00, 0xB8, // 60-67 68-6F 70-77 78-7F
    0xFF, 0xFF, 0xFF, 0xFF, // 80-87 88-8F 90-97 98-9F
    0xFF, 0xFF, 0xFF, 0xFF, // A0-A7 A8-AF B0-B7 B8-BF
    0xFF, 0xFF, 0xFF, 0xFF, // C0-C7 C8-CF D0-D7 D8-DF
    0xFF, 0xFF, 0xFF, 0xFF, // E0-E7 E8-EF F0-F7 F8-FF
];

/// The path percent-encode set (`character_sets-inl.h:385-449`).
pub(crate) const PATH_PERCENT_ENCODE: [u8; 32] = [
    0xFF, 0xFF, 0xFF, 0xFF, // 00-07 08-0F 10-17 18-1F
    0x0D, 0x00, 0x00, 0xD0, // 20-27 28-2F 30-37 38-3F
    0x00, 0x00, 0x00, 0x40, // 40-47 48-4F 50-57 58-5F
    0x01, 0x00, 0x00, 0xA8, // 60-67 68-6F 70-77 78-7F
    0xFF, 0xFF, 0xFF, 0xFF, // 80-87 88-8F 90-97 98-9F
    0xFF, 0xFF, 0xFF, 0xFF, // A0-A7 A8-AF B0-B7 B8-BF
    0xFF, 0xFF, 0xFF, 0xFF, // C0-C7 C8-CF D0-D7 D8-DF
    0xFF, 0xFF, 0xFF, 0xFF, // E0-E7 E8-EF F0-F7 F8-FF
];

/// The `application/x-www-form-urlencoded` percent-encode set without space
/// (`character_sets-inl.h:451-515`; row 0x20-0x27 is `0x00 | 0x02 | ...`).
pub(crate) const WWW_FORM_URLENCODED_PERCENT_ENCODE: [u8; 32] = [
    0xFF, 0xFF, 0xFF, 0xFF, // 00-07 08-0F 10-17 18-1F
    0xFE, 0x9B, 0x00, 0xFC, // 20-27 28-2F 30-37 38-3F
    0x01, 0x00, 0x00, 0x78, // 40-47 48-4F 50-57 58-5F
    0x01, 0x00, 0x00, 0xF8, // 60-67 68-6F 70-77 78-7F
    0xFF, 0xFF, 0xFF, 0xFF, // 80-87 88-8F 90-97 98-9F
    0xFF, 0xFF, 0xFF, 0xFF, // A0-A7 A8-AF B0-B7 B8-BF
    0xFF, 0xFF, 0xFF, 0xFF, // C0-C7 C8-CF D0-D7 D8-DF
    0xFF, 0xFF, 0xFF, 0xFF, // E0-E7 E8-EF F0-F7 F8-FF
];

/// Whether byte `i` is in the set `a`: ada `bit_at` (`character_sets-inl.h:517-519`,
/// declared at `character_sets.h:21`).
#[inline]
pub(crate) fn bit_at(a: &[u8; 32], i: u8) -> bool {
    // `i >> 3` is below 32, so the `get` never misses.
    let byte = a.get(usize::from(i >> 3)).copied().unwrap_or(0);
    byte & (1 << (i & 7)) != 0
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    /// The 7 maps by ada's names, in ada's order.
    const SETS: [(&str, &[u8; 32]); 7] = [
        ("C0_CONTROL_PERCENT_ENCODE", &C0_CONTROL_PERCENT_ENCODE),
        (
            "SPECIAL_QUERY_PERCENT_ENCODE",
            &SPECIAL_QUERY_PERCENT_ENCODE,
        ),
        ("QUERY_PERCENT_ENCODE", &QUERY_PERCENT_ENCODE),
        ("FRAGMENT_PERCENT_ENCODE", &FRAGMENT_PERCENT_ENCODE),
        ("USERINFO_PERCENT_ENCODE", &USERINFO_PERCENT_ENCODE),
        ("PATH_PERCENT_ENCODE", &PATH_PERCENT_ENCODE),
        (
            "WWW_FORM_URLENCODED_PERCENT_ENCODE",
            &WWW_FORM_URLENCODED_PERCENT_ENCODE,
        ),
    ];

    /// The set of the URL Standard (section 1.3 "Percent-encoded bytes"), byte by byte.
    fn standard(name: &str, c: u8) -> bool {
        let c0 = c <= 0x1F || c > 0x7E;
        let fragment = c0 || b" \"<>`".contains(&c);
        let query = c0 || b" \"#<>".contains(&c);
        let special_query = query || c == b'\'';
        let path = query || b"?^`{}".contains(&c);
        let userinfo = path || b"/:;=@[\\]|".contains(&c);
        let component = userinfo || b"$%&+,".contains(&c);
        // ada leaves space out of this map (see the module text).
        let form = (component || b"!'()~".contains(&c)) && c != b' ';
        match name {
            "C0_CONTROL_PERCENT_ENCODE" => c0,
            "SPECIAL_QUERY_PERCENT_ENCODE" => special_query,
            "QUERY_PERCENT_ENCODE" => query,
            "FRAGMENT_PERCENT_ENCODE" => fragment,
            "USERINFO_PERCENT_ENCODE" => userinfo,
            "PATH_PERCENT_ENCODE" => path,
            "WWW_FORM_URLENCODED_PERCENT_ENCODE" => form,
            _ => panic!("unknown set {name}"),
        }
    }

    #[test]
    fn maps_equal_the_url_standard() {
        for (name, set) in SETS {
            for c in 0..=255u8 {
                assert_eq!(bit_at(set, c), standard(name, c), "{name} byte {c:#04x}");
            }
        }
    }

    #[test]
    fn bit_at_reads_byte_and_bit() {
        let mut map = [0u8; 32];
        map[31] = 0x80; // byte 0xFF
        map[0] = 0x01; // byte 0x00
        map[5] = 0x04; // byte 0x2A
        for c in 0..=255u8 {
            assert_eq!(bit_at(&map, c), matches!(c, 0x00 | 0x2A | 0xFF), "{c:#04x}");
        }
    }

    #[test]
    fn hex_is_percent_and_two_upper_case_digits() {
        for c in 0..=255u8 {
            assert_eq!(
                HEX[usize::from(c)],
                *format!("%{c:02X}").as_bytes(),
                "{c:#04x}"
            );
        }
    }

    /// The 7 maps against ada's header at the pin, when the checkout is there (the rule of
    /// `tests/port_map.rs`: CI sets `EP9_URL_REQUIRE_ADA=1`, a local run without the checkout
    /// prints a skip line). ada writes each byte as `0x01 | 0x02 | ...` on its own line.
    #[test]
    fn maps_equal_ada_at_the_pin() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../third_party/ada-url/include/ada/character_sets-inl.h"
        );
        let Ok(text) = std::fs::read_to_string(path) else {
            let required = std::env::var("EP9_URL_REQUIRE_ADA").is_ok_and(|v| v == "1");
            assert!(
                !required,
                "EP9_URL_REQUIRE_ADA=1 and no checkout: run scripts/sync-ada-url.sh"
            );
            eprintln!("maps_equal_ada_at_the_pin: skipped (no third_party/ada-url)");
            return;
        };
        for (name, set) in SETS {
            let head = format!("constexpr uint8_t {name}[32] = {{");
            let start = text.find(&head).unwrap_or_else(|| panic!("{name} in ada")) + head.len();
            let body = &text[start..start + text[start..].find("};").unwrap()];
            let bytes: Vec<u8> = body
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty() && !l.starts_with("//"))
                .map(|l| {
                    l.trim_end_matches(',')
                        .split('|')
                        .map(|m| u8::from_str_radix(m.trim().trim_start_matches("0x"), 16).unwrap())
                        .fold(0, |a, m| a | m)
                })
                .collect();
            assert_eq!(bytes.as_slice(), set.as_slice(), "{name}");
        }
    }
}

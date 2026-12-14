// Ported for ep9 from ada-url include/ada/url_ip-inl.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! The number scanners of the IPv4 and IPv6 host parsers (`url_ip-inl.h`, ada namespace
//! `detail`). The parsers themselves (`url_aggregator::parse_ipv4`, `parse_ipv6`) are phase U1b
//! (`host.rs`).
//!
//! ```text
//!  IPv4 part   "0x1F" -> hex      "017" -> octal      "17" -> decimal (is_pure_decimal)
//!              parse_ipv4_number(input, &mut p): stops at '.' or the end, at most 0xFFFF_FFFF
//!  IPv6 piece  parse_hex_piece(input, &mut p): up to 4 hex digits -> (digit count, value)
//! ```
//!
//! ada walks a `const char*&` to the end pointer; here `p` is an index into `input`, and the
//! end is `input.len()`.
//!
//! Not ported: the AVX-512 IPv6 kernel and its gather helper (`url_ip-inl.h:161-290`): ada
//! builds them only with the AVX-512 build flags, and R38 section 2.2 leaves them out.

use crate::tables;

/// The value of each hex digit, 0xFF for every other byte: ada `make_hex_nibble_table` and
/// `hex_nibble` (`url_ip-inl.h:30-45`).
const HEX_NIBBLE: [u8; 256] = tables::build!(u8, 0xFF, |c| match c {
    b'0'..=b'9' => c - b'0',
    b'a'..=b'f' => c - b'a' + 10,
    b'A'..=b'F' => c - b'A' + 10,
    _ => 0xFF,
});

/// One number of an IPv4 address from `input[*p..]`, up to the next `.` or the end: `0x`/`0X`
/// then hex (`0x` alone is 0), `0` then a digit: octal, else decimal. Returns the value and
/// whether it was decimal (ada `is_pure_decimal`), or `None` for a bad digit or a value above
/// 0xFFFF_FFFF. `*p` ends at the `.` or the end. ada `detail::parse_ipv4_number`
/// (`url_ip-inl.h:47-118`); its callers return at once on failure, so `None` carries no flag.
pub(crate) fn parse_ipv4_number(input: &[u8], p: &mut usize) -> Option<(u64, bool)> {
    let end = input.len();
    let at = |i: usize| input.get(i).copied();
    if *p >= end {
        return None;
    }
    if end - *p >= 2 && at(*p) == Some(b'0') && at(*p + 1).map(|c| c | 0x20) == Some(b'x') {
        *p += 2;
        if *p == end || at(*p) == Some(b'.') {
            return Some((0, false));
        }
        let mut v = 0u64;
        let mut digits = 0u32;
        while let Some(c) = at(*p)
            && c != b'.'
        {
            let nib = tables::at(&HEX_NIBBLE, c);
            if nib == 0xff {
                return None;
            }
            if v > (0xFFFF_FFFF >> 4) {
                return None;
            }
            v = (v << 4) | u64::from(nib);
            *p += 1;
            digits += 1;
        }
        if digits == 0 {
            return None;
        }
        return Some((v, false));
    }
    if end - *p >= 2 && at(*p) == Some(b'0') && at(*p + 1).is_some_and(|c| c.is_ascii_digit()) {
        *p += 1;
        let mut v = 0u64;
        while let Some(c) = at(*p)
            && c != b'.'
        {
            if !(b'0'..=b'7').contains(&c) {
                return None;
            }
            if v > (0xFFFF_FFFF >> 3) {
                return None;
            }
            v = (v << 3) | u64::from(c - b'0');
            *p += 1;
        }
        return Some((v, false));
    }
    let first = at(*p).filter(u8::is_ascii_digit)?;
    let mut v = u64::from(first - b'0');
    *p += 1;
    while let Some(c) = at(*p)
        && c != b'.'
    {
        if !c.is_ascii_digit() {
            return None;
        }
        if v > 429_496_729 {
            return None;
        }
        v = v * 10 + u64::from(c - b'0');
        if v > 0xFFFF_FFFF {
            return None;
        }
        *p += 1;
    }
    Some((v, true))
}

/// Up to 4 hex digits from `input[*pointer..]`: returns the digit count (0 when the first byte
/// is not a hex digit, and then `*pointer` does not move) and the value. ada
/// `detail::parse_hex_piece` (`url_ip-inl.h:120-159`); ada leaves its `value` argument as it is
/// on a count of 0, and every caller starts it at 0, which is the value given here.
pub(crate) fn parse_hex_piece(input: &[u8], pointer: &mut usize) -> (usize, u16) {
    let mut v = 0u32;
    let mut length = 0usize;
    while length < 4 {
        let Some(&c) = input.get(*pointer) else {
            break;
        };
        let nib = tables::at(&HEX_NIBBLE, c);
        if nib == 0xff {
            break;
        }
        v = (v << 4) | u32::from(nib);
        *pointer += 1;
        length += 1;
    }
    // At most 4 hex digits: the value fits in 16 bits.
    (length, v as u16)
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::unwrap_used)]
mod tests {
    use super::*;

    fn number(s: &str) -> (Option<(u64, bool)>, usize) {
        let mut p = 0;
        let r = parse_ipv4_number(s.as_bytes(), &mut p);
        (r, p)
    }

    #[test]
    fn hex_nibble_table() {
        for c in 0..=255u8 {
            let want = (c as char).to_digit(16).map_or(0xFF, |d| d as u8);
            assert_eq!(tables::at(&HEX_NIBBLE, c), want, "{c:#04x}");
        }
    }

    #[test]
    fn ipv4_number_forms() {
        assert_eq!(number("0x1F"), (Some((0x1F, false)), 4));
        assert_eq!(number("0X1f.2"), (Some((0x1F, false)), 4));
        assert_eq!(number("0x"), (Some((0, false)), 2));
        assert_eq!(number("0x.1"), (Some((0, false)), 2));
        assert_eq!(number("0xffffffff"), (Some((0xFFFF_FFFF, false)), 10));
        assert_eq!(number("0x100000000").0, None);
        assert_eq!(number("0x0000000000ff"), (Some((0xFF, false)), 14));
        assert_eq!(number("0xg").0, None);
        assert_eq!(number("017"), (Some((0o17, false)), 3));
        assert_eq!(number("00"), (Some((0, false)), 2));
        assert_eq!(number("08").0, None);
        assert_eq!(number("037777777777"), (Some((0xFFFF_FFFF, false)), 12));
        assert_eq!(number("040000000000").0, None);
        assert_eq!(number("0"), (Some((0, true)), 1));
        assert_eq!(number("0.1"), (Some((0, true)), 1));
        assert_eq!(number("4294967295"), (Some((0xFFFF_FFFF, true)), 10));
        assert_eq!(number("4294967296").0, None);
        assert_eq!(number("42949672950").0, None);
        assert_eq!(number("12a").0, None);
        assert_eq!(number("a").0, None);
        assert_eq!(number("").0, None);
        assert_eq!(number(".").0, None);
        // From the middle of an input.
        let mut p = 2;
        assert_eq!(parse_ipv4_number(b"1.22.3", &mut p), Some((22, true)));
        assert_eq!(p, 4);
        let mut p = 9;
        assert_eq!(parse_ipv4_number(b"1", &mut p), None);
    }

    /// Every number form against Rust's own radix parse.
    #[test]
    fn ipv4_numbers_equal_a_radix_parse() {
        let check = |text: String, value: u64, decimal: bool| {
            let fits = value <= 0xFFFF_FFFF;
            let (r, p) = number(&text);
            if fits {
                assert_eq!(r, Some((value, decimal)), "{text}");
                assert_eq!(p, text.len(), "{text}");
            } else {
                assert_eq!(r, None, "{text}");
            }
        };
        let mut values: Vec<u64> = (0..=300).collect();
        for k in 0..=36 {
            let p = 1u64 << k;
            values.extend([p - 1, p, p + 1]);
        }
        for v in values {
            if v > 0 {
                check(format!("{v}"), v, true);
                check(format!("0{v:o}"), v, false);
            } else {
                check("0".to_string(), 0, true);
            }
            check(format!("0x{v:x}"), v, false);
            check(format!("0X{v:X}"), v, false);
        }
    }

    #[test]
    fn hex_pieces() {
        for (input, len, value, end) in [
            ("", 0, 0, 0),
            ("g", 0, 0, 0),
            ("1", 1, 0x1, 1),
            ("ab", 2, 0xab, 2),
            ("ABC", 3, 0xabc, 3),
            ("ffff", 4, 0xffff, 4),
            ("12345", 4, 0x1234, 4),
            ("1:2", 1, 0x1, 1),
            ("0db8:", 4, 0x0db8, 4),
            ("12.3", 2, 0x12, 2),
        ] {
            let mut p = 0;
            assert_eq!(
                parse_hex_piece(input.as_bytes(), &mut p),
                (len, value),
                "{input:?}"
            );
            assert_eq!(p, end, "{input:?}");
        }
        let mut p = 5;
        assert_eq!(parse_hex_piece(b"::", &mut p), (0, 0));
        assert_eq!(p, 5);
    }
}

// Ported for ep9 from ada-url include/ada/checkers.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url include/ada/checkers-inl.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url src/checkers.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! Byte and string checks of the URL parser (`checkers.h`, `checkers-inl.h`, `checkers.cpp`).
//!
//! ```text
//!  host checks      last_label_may_be_a_number (cheap) -> is_ipv4 (exact, lower-case input)
//!                   try_parse_ipv4_fast: "a.b.c.d" decimal -> the address, else IPV4_FAST_FAIL
//!                   verify_dns_length: 1 ..= 253 bytes (254 with a final dot), labels 1 ..= 63
//!  path checks      path_signature: bit 1 encode, 2 '\', 4 '.', 8 '%'
//!                   is_windows_drive_letter, is_normalized_windows_drive_letter
//!  bytes            is_digit, is_alpha, to_lower
//! ```
//!
//! Not ported: ada's AVX-512 body of `try_parse_ipv4_fast` (`checkers-inl.h:135-228`): ada builds
//! it only with the AVX-512 build flags, and R38 section 2.2 leaves it out. The scalar body is
//! the one ada builds on every other target.

use crate::tables;
use crate::unicode;

/// Whether `x` is an ASCII digit: ada `is_digit` (`checkers-inl.h:21`).
#[inline]
pub(crate) const fn is_digit(x: u8) -> bool {
    x.is_ascii_digit()
}

/// True for a byte that can be in an IPv4 number: a hex digit or `x`/`X` (ada
/// `is_ipv4_number_char`, `checkers-inl.h:23-27`, as a table: one load for its 5 compares).
const IPV4_NUMBER_CHAR: [bool; 256] = tables::build!(bool, false, |c| c.is_ascii_hexdigit()
    || c == b'x'
    || c == b'X');

/// Whether `x` can be in an IPv4 number: a hex digit or `x`/`X`. ada `is_ipv4_number_char`
/// (`checkers-inl.h:23-27`), by the table [`IPV4_NUMBER_CHAR`].
#[inline(always)]
const fn is_ipv4_number_char(x: u8) -> bool {
    tables::at(&IPV4_NUMBER_CHAR, x)
}

/// A cheap test for the "ends in a number" step of the host parser: false means the host
/// cannot be IPv4 (the last label is empty, does not start with a digit, or has a byte that is
/// not a hex digit or `x`/`X`). Safe on mixed case. ada `last_label_may_be_a_number`
/// (`checkers-inl.h:29-52`), a `constexpr` function of a header that inlines into its callers.
/// The port inlines the head (lever UP-16): cut one final `.`, then the test of the last byte,
/// which ends the test for most hosts (a name that ends in a letter past `f`); the label walk
/// is [`last_label_walk`], out of line.
#[inline(always)]
pub(crate) fn last_label_may_be_a_number(view: &[u8]) -> bool {
    let head = match view.split_last() {
        None => return false,
        Some((&b'.', head)) => head,
        Some(_) => view,
    };
    match head.last() {
        Some(&c) if is_ipv4_number_char(c) => last_label_walk(head),
        _ => false,
    }
}

/// The rest of [`last_label_may_be_a_number`] once the last byte of `head` (the host with no
/// final `.`) can be in an IPv4 number: the label walk of ada (`checkers-inl.h:44-51`). ada
/// walks 2 pointers; here `end` and `label` are indices into `head`. Out of line: few hosts get
/// here.
#[inline(never)]
fn last_label_walk(head: &[u8]) -> bool {
    let end = head.len();
    let digits = head
        .iter()
        .rev()
        .take_while(|&&c| is_ipv4_number_char(c))
        .count();
    let label = end - digits;
    if label != 0 && head.get(label - 1) != Some(&b'.') {
        return false;
    }
    label != end && head.get(label).is_some_and(|&c| is_digit(c))
}

/// `x | 0x20`: the lower case of an ASCII letter. ada `to_lower` (`checkers-inl.h:54`).
#[inline]
pub(crate) const fn to_lower(x: u8) -> u8 {
    x | 0x20
}

/// Whether `x` is an ASCII letter: ada `is_alpha` (`checkers-inl.h:56-58`).
#[inline]
pub(crate) const fn is_alpha(x: u8) -> bool {
    let l = to_lower(x);
    l >= b'a' && l <= b'z'
}

/// Whether `input` starts with a Windows drive letter: 2 or more bytes, a letter, then `:` or
/// `|`, then the end or one of `/ \ ? #`. ada `is_windows_drive_letter` (`checkers-inl.h:60-65`).
pub(crate) fn is_windows_drive_letter(input: &[u8]) -> bool {
    match input {
        [letter, b':' | b'|', rest @ ..] => {
            is_alpha(*letter) && matches!(rest.first(), None | Some(b'/' | b'\\' | b'?' | b'#'))
        }
        _ => false,
    }
}

/// Whether `input` is exactly a letter and `:`: ada `is_normalized_windows_drive_letter`
/// (`checkers-inl.h:67-70`).
pub(crate) fn is_normalized_windows_drive_letter(input: &[u8]) -> bool {
    matches!(input, [letter, b':'] if is_alpha(*letter))
}

/// The value of [`try_parse_ipv4_fast`] when the fast path does not apply: any value above
/// `0xFFFF_FFFF`. ada `ipv4_fast_fail` (`checkers.h:128`).
pub(crate) const IPV4_FAST_FAIL: u64 = 1 << 32;

/// The unrolled pure-decimal IPv4 parse: 4 numbers of 1 to 3 digits, no leading zero, each at
/// most 255, 3 dots, and at most one final dot. ada `detail::parse_ipv4_decimal_scalar`
/// (`checkers-inl.h:75-125`); ada walks a pointer, here `p` is an index.
fn parse_ipv4_decimal_scalar(input: &[u8]) -> u64 {
    let pend = input.len();
    let digit = |i: usize| input.get(i).copied().filter(u8::is_ascii_digit);
    let mut p = 0usize;
    let mut ipv4: u32 = 0;
    for i in 0..4 {
        let Some(c) = digit(p) else {
            // ada: `p == pend`, or a byte that is not a digit.
            return IPV4_FAST_FAIL;
        };
        let mut val = u32::from(c - b'0');
        p += 1;
        if let Some(c) = digit(p) {
            if val == 0 {
                return IPV4_FAST_FAIL;
            }
            val = val * 10 + u32::from(c - b'0');
            p += 1;
            if let Some(c) = digit(p) {
                val = val * 10 + u32::from(c - b'0');
                p += 1;
                if val > 255 {
                    return IPV4_FAST_FAIL;
                }
            }
        }
        ipv4 = (ipv4 << 8) | val;
        if i < 3 {
            if input.get(p) != Some(&b'.') {
                return IPV4_FAST_FAIL;
            }
            p += 1;
        }
    }
    if p != pend {
        if p + 1 == pend && input.get(p) == Some(&b'.') {
            return u64::from(ipv4);
        }
        return IPV4_FAST_FAIL;
    }
    u64::from(ipv4)
}

/// The fast pure-decimal IPv4 parse: the address, or [`IPV4_FAST_FAIL`] when the input is not 7
/// to 16 bytes of the form above (the general parser then runs). ada `try_parse_ipv4_fast`
/// (`checkers-inl.h:234-248`, declared at `checkers.h:124`), its scalar body.
pub(crate) fn try_parse_ipv4_fast(input: &[u8]) -> u64 {
    // ada: shortest pure decimal "0.0.0.0" (7); longest with a final dot 16.
    if input.len() < 7 || input.len() > 16 {
        return IPV4_FAST_FAIL;
    }
    parse_ipv4_decimal_scalar(input)
}

/// Whether a non-empty, lower-case host ends in a number (an IPv4 host): ada `is_ipv4`
/// (`checkers.cpp:14-51`).
pub(crate) fn is_ipv4(view: &[u8]) -> bool {
    if !last_label_may_be_a_number(view) {
        return false;
    }
    // ada: if the address ends with a dot, prune it.
    let view = view.strip_suffix(b".").unwrap_or(view);
    // From the last byte, find the last dot.
    let last = match view.iter().rposition(|&c| c == b'.') {
        Some(dot) => view.get(dot + 1..).unwrap_or_default(),
        None => view,
    };
    if last.iter().all(|&c| is_digit(c)) {
        return true;
    }
    // It could be hex (0x), but not with a single byte.
    if last.len() == 1 {
        return false;
    }
    let Some(hex) = last.strip_prefix(b"0x") else {
        return false;
    };
    // ada allows "0x" alone.
    hex.iter().all(|&c| unicode::is_lowercase_hex(c))
}

/// The class of each byte for [`path_signature`]: 1 needs percent-encoding (the path set), 2 is
/// `\`, 4 is `.`, 8 is `%`. ada `path_signature_table` (`checkers.cpp:55-74`).
const PATH_SIGNATURE_TABLE: [u8; 256] = tables::build!(u8, 0, |c| path_class(c));

/// The class of byte `i` in [`PATH_SIGNATURE_TABLE`], as ada's consteval lambda gives it.
const fn path_class(i: u8) -> u8 {
    if i <= 0x20
        || i == 0x22
        || i == 0x23
        || i == 0x3c
        || i == 0x3e
        || i == 0x3f
        || i == 0x5e
        || i == 0x60
        || i == 0x7b
        || i == 0x7d
        || i > 0x7e
    {
        1
    } else if i == 0x25 {
        8
    } else if i == 0x2e {
        4
    } else if i == 0x5c {
        2
    } else {
        0
    }
}

/// The OR of the classes of the bytes of `input`: bit 1 a byte needs percent-encoding, 2 a `\`,
/// 4 a `.`, 8 a `%`. ada `path_signature` (`checkers.cpp:76-99`; ada unrolls by 8, the result is
/// the same).
pub(crate) fn path_signature(input: &[u8]) -> u8 {
    input
        .iter()
        .fold(0, |acc, &c| acc | tables::at(&PATH_SIGNATURE_TABLE, c))
}

/// Whether the domain and its labels have DNS lengths: 1 to 253 bytes (254 with a final dot),
/// each label 1 to 63 bytes. ada `verify_dns_length` (`checkers.cpp:101-122`).
pub(crate) fn verify_dns_length(input: &[u8]) -> bool {
    let Some(&last) = input.last() else {
        return false;
    };
    if last == b'.' {
        if input.len() > 254 {
            return false;
        }
    } else if input.len() > 253 {
        return false;
    }
    let mut start = 0usize;
    while start < input.len() {
        let rest = input.get(start..).unwrap_or_default();
        // If there is no dot, the label runs to the end.
        let label_size = rest.iter().position(|&c| c == b'.').unwrap_or(rest.len());
        if label_size > 63 || label_size == 0 {
            return false;
        }
        start += label_size + 1;
    }
    true
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::unwrap_used)]
mod tests {
    use super::*;

    /// A deterministic generator (xorshift64*), so every run tests the same inputs.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
    }

    // ada tests/basic_tests.cpp:1169-1184, TEST(ipv4_fast_path, packed_decimal_and_rejects).
    #[test]
    fn ada_ipv4_fast_path_packed_decimal_and_rejects() {
        assert_eq!(try_parse_ipv4_fast(b"192.168.1.1"), 0xC0A8_0101);
        assert_eq!(try_parse_ipv4_fast(b"0.0.0.0"), 0);
        assert_eq!(try_parse_ipv4_fast(b"255.255.255.255"), 0xFFFF_FFFF);
        assert_eq!(try_parse_ipv4_fast(b"1.2.3.4."), 0x0102_0304);
        assert_eq!(try_parse_ipv4_fast(b"255.255.255.255."), 0xFFFF_FFFF);
        // Double final dot, overflow, leading zeros, short form: not this path.
        assert_eq!(try_parse_ipv4_fast(b"1.2.3.4.."), IPV4_FAST_FAIL);
        assert_eq!(try_parse_ipv4_fast(b"256.0.0.1"), IPV4_FAST_FAIL);
        assert_eq!(try_parse_ipv4_fast(b"01.2.3.4"), IPV4_FAST_FAIL);
        assert_eq!(try_parse_ipv4_fast(b"127.1"), IPV4_FAST_FAIL);
        assert_eq!(try_parse_ipv4_fast(b"1.2.3.4.5"), IPV4_FAST_FAIL);
    }

    // ada tests/basic_tests.cpp:2366-2387, TEST(basic_tests, last_label_may_be_a_number_cases).
    #[test]
    fn ada_last_label_may_be_a_number_cases() {
        for (input, expected) in [
            ("", false),
            (".", false),
            ("example.com", false),
            ("example.com.", false),
            ("abc.", false),
            ("foo.123", true),
            ("foo.123.", true),
            ("0x10", true),
            ("0xffffffff", true),
            ("foo.0xA", true),
            ("192.168.1.1", true),
            ("0x", true),
            ("123abc.com", false),
            ("abc", false),
            ("foo.x10", false),
            ("foo.bar.baz", false),
            ("19%2E68.1.10.", true),
            ("19.68.1.10.", true),
            ("0xffffffff.", true),
        ] {
            assert_eq!(
                last_label_may_be_a_number(input.as_bytes()),
                expected,
                "{input:?}"
            );
        }
    }

    /// A reference of the fast path: split on '.', 4 parts (after one optional final dot), each
    /// 1 to 3 digits, no leading zero, at most 255.
    fn fast_reference(input: &[u8]) -> u64 {
        if input.len() < 7 || input.len() > 16 {
            return IPV4_FAST_FAIL;
        }
        let body = input.strip_suffix(b".").unwrap_or(input);
        let parts: Vec<&[u8]> = body.split(|&c| c == b'.').collect();
        if parts.len() != 4 {
            return IPV4_FAST_FAIL;
        }
        let mut out = 0u64;
        for part in parts {
            let ok = (1..=3).contains(&part.len())
                && part.iter().all(u8::is_ascii_digit)
                && !(part.len() > 1 && part[0] == b'0');
            if !ok {
                return IPV4_FAST_FAIL;
            }
            let v: u64 = std::str::from_utf8(part).unwrap().parse().unwrap();
            if v > 255 {
                return IPV4_FAST_FAIL;
            }
            out = (out << 8) | v;
        }
        out
    }

    #[test]
    fn ipv4_fast_equals_reference_on_seeded_inputs() {
        let mut rng = Rng(0x1234_5678_9ABC_DEF1);
        let alphabet = b"0123456789...x";
        for _ in 0..200_000 {
            let len = rng.below(19);
            let s: Vec<u8> = (0..len)
                .map(|_| alphabet[rng.below(alphabet.len())])
                .collect();
            assert_eq!(
                try_parse_ipv4_fast(&s),
                fast_reference(&s),
                "{:?}",
                String::from_utf8_lossy(&s)
            );
        }
        // Every address made of the octet values that sit on an edge.
        let edges = [0u32, 1, 9, 10, 99, 100, 199, 200, 249, 250, 255];
        for a in edges {
            for b in edges {
                for d in edges {
                    let s = format!("{a}.{b}.{a}.{d}");
                    let want = (a << 24 | b << 16 | a << 8 | d) as u64;
                    assert_eq!(try_parse_ipv4_fast(s.as_bytes()), want, "{s}");
                    let s = format!("{s}.");
                    assert_eq!(try_parse_ipv4_fast(s.as_bytes()), want, "{s}");
                }
            }
        }
        for s in [
            "256.1.1.1",
            "1.1.1.256",
            "1.1.1.300",
            "1.1.1.999",
            "1.1.1.1000",
        ] {
            assert_eq!(try_parse_ipv4_fast(s.as_bytes()), IPV4_FAST_FAIL, "{s}");
        }
    }

    #[test]
    fn is_ipv4_cases() {
        for (input, expected) in [
            ("1.2.3.4", true),
            ("1.2.3.4.", true),
            ("4", true),
            ("0x", true),
            ("0x1f", true),
            ("foo.0x1f", true),
            ("0X1f", false), // input is lower case by contract: "0X" is not a prefix here
            ("0x1F", false), // upper hex is not lower-case hex
            ("0xg", false),
            ("1.2.3.0xz", false),
            ("example.com", false),
            ("1.2.3.4..", false),
            ("..", false),
            ("a.1", true),
            ("a.1a", false),
            ("09", true), // all digits: the octal check is the IPv4 parser's job
            ("0", true),
            ("0a", false), // last_label passes ("0a" starts with a digit), then not "0x" -> false
        ] {
            assert_eq!(is_ipv4(input.as_bytes()), expected, "{input:?}");
        }
    }

    #[test]
    fn last_label_equals_its_definition_on_seeded_inputs() {
        // The definition of checkers.h:72-81: false when the last label (after one final dot is
        // cut) is empty, does not start with a digit, or has a byte outside hex digits and x/X.
        fn reference(v: &[u8]) -> bool {
            let v = v.strip_suffix(b".").unwrap_or(v);
            let last = v.rsplit(|&c| c == b'.').next().unwrap_or_default();
            !last.is_empty()
                && last[0].is_ascii_digit()
                && last
                    .iter()
                    .all(|&c| c.is_ascii_hexdigit() || c == b'x' || c == b'X')
        }
        let mut rng = Rng(0xDEAD_BEEF_0000_0001);
        let alphabet = b"0123456789abfgxXAFG.%-\x80";
        for _ in 0..100_000 {
            let len = rng.below(13);
            let s: Vec<u8> = (0..len)
                .map(|_| alphabet[rng.below(alphabet.len())])
                .collect();
            assert_eq!(
                last_label_may_be_a_number(&s),
                reference(&s),
                "{:?}",
                String::from_utf8_lossy(&s)
            );
        }
    }

    /// Lever UP-16: the table of `is_ipv4_number_char` is ada's predicate for every byte.
    #[test]
    fn ipv4_number_char_table() {
        for c in 0..=255u8 {
            assert_eq!(
                IPV4_NUMBER_CHAR[usize::from(c)],
                c.is_ascii_hexdigit() || c == b'x' || c == b'X',
                "{c:#04x}"
            );
        }
        assert_eq!(IPV4_NUMBER_CHAR.iter().filter(|&&b| b).count(), 24);
    }

    #[test]
    fn letters_and_drive_letters() {
        for c in 0..=255u8 {
            assert_eq!(is_alpha(c), c.is_ascii_alphabetic(), "{c:#04x}");
            assert_eq!(is_digit(c), c.is_ascii_digit(), "{c:#04x}");
            assert_eq!(to_lower(c), c | 0x20);
            assert_eq!(
                is_ipv4_number_char(c),
                c.is_ascii_hexdigit() || c == b'x' || c == b'X'
            );
        }
        for (input, drive, normalized) in [
            ("C:", true, true),
            ("c|", true, false),
            ("C:/", true, false),
            ("C:\\x", true, false),
            ("C:?", true, false),
            ("C:#", true, false),
            ("C:x", false, false),
            ("C", false, false),
            ("", false, false),
            ("1:", false, false),
            ("@:", false, false),
            ("C;", false, false),
            ("z|/", true, false),
        ] {
            assert_eq!(
                is_windows_drive_letter(input.as_bytes()),
                drive,
                "{input:?}"
            );
            assert_eq!(
                is_normalized_windows_drive_letter(input.as_bytes()),
                normalized,
                "{input:?}"
            );
        }
    }

    #[test]
    fn path_signature_classes() {
        // The path percent-encode set plus '%', '.', '\' (checkers.cpp:78-82).
        for c in 0..=255u8 {
            let class = path_signature(&[c]);
            let encode =
                crate::character_sets::bit_at(&crate::character_sets::PATH_PERCENT_ENCODE, c);
            let want = match c {
                b'%' => 8,
                b'.' => 4,
                b'\\' => 2,
                _ if encode => 1,
                _ => 0,
            };
            assert_eq!(class, want, "{c:#04x}");
        }
        assert_eq!(path_signature(b""), 0);
        assert_eq!(path_signature(b"abc/def"), 0);
        assert_eq!(path_signature(b"a.b%c\\d e"), 15);
        assert_eq!(path_signature(b"0123456789.abcdef"), 4); // the 8-byte unroll + tail in ada
    }

    #[test]
    fn dns_lengths() {
        let label63 = "a".repeat(63);
        let label64 = "a".repeat(64);
        // 4 labels of 63 + 3 dots = 255; cut to 253 and 254.
        let long = format!("{label63}.{label63}.{label63}.{label63}");
        let d253 = &long[..253];
        let d254 = &long[..254];
        assert!(!d253.ends_with('.'));
        for (input, expected) in [
            ("", false),
            ("a", true),
            ("a.", true),
            (".", false),
            ("a..b", false),
            (".a", false),
            ("example.com", true),
            (label63.as_str(), true),
            (label64.as_str(), false),
            (d253, true),
            (d254, false),
        ] {
            assert_eq!(verify_dns_length(input.as_bytes()), expected, "{input:?}");
        }
        let d254_dot = format!("{}.", &long[..253]);
        assert!(verify_dns_length(d254_dot.as_bytes()));
        let d255_dot = format!("{}.", &long[..254]);
        assert!(!verify_dns_length(d255_dot.as_bytes()));
    }
}

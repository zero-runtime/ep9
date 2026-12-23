//! The numbers of a JSON text against a reader of one unit per step and the parse of core, which is
//! correctly rounded too: each text as one-byte and as two-byte units, by each body, at the end of
//! the text and with more text after it.

use ep9_vm::{JsonScalar, JsonScan, JsonVector};

use super::super::fast::Unit;
use super::{number, short_integer};

/// The end of the number at the start of `t`, or the position of the unit that is an error: the
/// grammar of parse.rs `Parser::number`.
fn grammar(t: &[u8]) -> Result<usize, usize> {
    let digits = |mut at: usize| {
        while t.get(at).is_some_and(u8::is_ascii_digit) {
            at += 1;
        }
        at
    };
    let first = usize::from(t.first() == Some(&b'-'));
    let mut at = match t.get(first) {
        Some(b'0') => first + 1,
        Some(b'1'..=b'9') => digits(first),
        _ => return Err(first),
    };
    if t.get(at) == Some(&b'.') {
        let from = at + 1;
        at = digits(from);
        if at == from {
            return Err(at);
        }
    }
    if matches!(t.get(at), Some(b'e' | b'E')) {
        let from = at + 1 + usize::from(matches!(t.get(at + 1), Some(b'+' | b'-')));
        at = digits(from);
        if at == from {
            return Err(at);
        }
    }
    Ok(at)
}

/// The bits of the value of the number at the start of `t` and its end, or its error.
fn read<U: Unit, S: JsonScan>(t: &[U]) -> Result<(u64, usize), usize> {
    match short_integer(t, 0) {
        // It is never -0 there: `f64::from(0)` would lose the sign.
        Some((n, end)) => Ok((f64::from(n).to_bits(), end)),
        None => number::<U, S>(t, 0).map(|(n, end)| (n.to_bits(), end)),
    }
}

fn by_every_body(t: &[u8], want: Result<(u64, usize), usize>) {
    let wide: Vec<u16> = t.iter().map(|&b| b.into()).collect();
    let name = || String::from_utf8_lossy(t).into_owned();
    assert_eq!(read::<u8, JsonScalar>(t), want, "{}", name());
    assert_eq!(read::<u8, JsonVector>(t), want, "{}", name());
    assert_eq!(read::<u16, JsonScalar>(&wide), want, "{}", name());
    assert_eq!(read::<u16, JsonVector>(&wide), want, "{}", name());
    // Any unit above 0xFF after the number is no part of it, also one with the low byte of a digit.
    if want.is_ok_and(|w| w.1 == t.len()) {
        for u in [0x135, 0xFF31, 0x12E, 0x165] {
            let mut wide = wide.clone();
            wide.extend([u; 9]);
            assert_eq!(read::<u16, JsonVector>(&wide), want, "{}", name());
        }
    }
}

/// `t` at the end of a text, and with other text after it.
fn check(t: &str) {
    let want = |t: &[u8]| {
        let end = grammar(t)?;
        let text = core::str::from_utf8(&t[..end]).expect("ASCII");
        let v: f64 = text.parse().expect("a JSON number is a Rust float literal");
        Ok((v.to_bits(), end))
    };
    let mut text = t.as_bytes().to_vec();
    by_every_body(&text, want(&text));
    for after in [&b",1"[..], b"]", b" \n   \"a\": 12", b"}, {\"long\": 1.5}"] {
        text.truncate(t.len());
        text.extend_from_slice(after);
        by_every_body(&text, want(&text));
    }
}

/// Each text of up to 5 units of the grammar, alone and after 6 digits or a point.
#[test]
fn every_short_text() {
    const UNITS: &[u8] = b"0179.eE+-,\"";
    let count = if cfg!(miri) { 2 } else { 4 };
    for n in 1..=count {
        for k in 0..UNITS.len().pow(n) {
            let mut k = k;
            let mut t = String::new();
            for _ in 0..n {
                t.push(char::from(UNITS[k % UNITS.len()]));
                k /= UNITS.len();
            }
            for before in ["", "-", "123456", "0.12345", "12345678.1234567", "1."] {
                check(&format!("{before}{t}"));
            }
        }
    }
}

/// Every count of digits before and after the point, with every first digit, across the ends of the
/// words of 8 units.
#[test]
fn every_count_of_digits() {
    let digits = "9876543210123456789012345678901234567890";
    let zeros = "0000000000000000000000000000000000000000";
    for whole in 1..24 {
        for places in 0..30 {
            for (a, b) in [(digits, digits), (digits, zeros), (digits, &digits[8..])] {
                let point = if places == 0 { "" } else { "." };
                let b = &b[..places.min(b.len())];
                check(&format!("{}{point}{b}", &a[..whole]));
                check(&format!("-{}{point}{b}", &a[..whole]));
                check(&format!("0.{}{b}1", &zeros[..whole]));
            }
        }
    }
}

/// The numbers that are hard to round, the ends of the range of a double, and the sign of zero.
#[test]
fn hard_numbers() {
    for t in [
        "0",
        "-0",
        "0.0",
        "-0.0",
        "-0.0000000",
        "-0.00000000000000000000000000",
        "0e0",
        "-0e5",
        "0e99999999999999999999",
        "-0e-99999999999999999999",
        // Exact halves: to even.
        "9007199254740991",
        "9007199254740992",
        "9007199254740993",
        "9007199254740993.0",
        "9007199254740993.00000000000000000000000000000001",
        "9007199254740995",
        "9007199254740992.5",
        "4503599627370497.5",
        "4503599627370496.5",
        "4503599627370498.5",
        "900719925474099.25",
        "0.500000000000000166533453693773481063544750213623046875",
        "1.00000000000000011102230246251565404236316680908203125",
        "1.00000000000000011102230246251565404236316680908203124",
        "1.00000000000000011102230246251565404236316680908203126",
        "3.508354649267438",
        "7.3177701707893310e+15",
        "1.448997445238699",
        "8.5e-117",
        "179769313486231580793e289",
        "1e23",
        "8.41e21",
        "2.0919495182368195e19",
        "1.1754941406275178592461758986628081843312458647327962400313859427181746759860647699724722770042717456817626953125e-38",
        // The ends of the range.
        "1.7976931348623157e308",
        "1.7976931348623158e308",
        "1.7976931348623159e308",
        "1e308",
        "1e309",
        "-1e309",
        "1e400",
        "1e99999999999999999999",
        "0.1e310",
        "2.2250738585072014e-308",
        "2.2250738585072011e-308",
        "2.2250738585072012e-308",
        "2.2250738585072009e-308",
        "4.9406564584124654e-324",
        "5e-324",
        "3e-324",
        "2.4703282292062328e-324",
        "2.4703282292062327e-324",
        "2e-324",
        "-2e-324",
        "1e-400",
        "1e-99999999999999999999",
        "123456789012345678901234567890e-340",
        "0.00000000000000000000000000000000000000000000001e-280",
        // Around the counts of digits where the way changes.
        "999999999",
        "1000000000",
        "9999999999",
        "2147483647",
        "2147483648",
        "-2147483648",
        "-2147483649",
        "4294967296",
        "99999999",
        "100000000",
        "999999999999999",
        "9999999999999999",
        "18446744073709551615",
        "18446744073709551616",
        "18446744073709551617",
        "9999999999999999999",
        "99999999999999999999",
        "0.9999999999999999999",
        "0.99999999999999999999",
        "0.0000001234567890123456789",
        "0.0000009999999999999999999",
        "0.0000010000000000000000000",
        "0.00000012345678901234567890",
        "0.000000012345678901234567890123",
        "123456.12345678901234567890",
        "1234567.8",
        "1234567.",
        "12345678.",
        "0.1234567",
        "0.12345678",
        "0.1234567e3",
        "0.123456789012345678e-3",
        "1.0",
        "100.0",
        "-1.0",
        "1234.5600",
        "-65.613616999999977",
        "43.420273000000009",
        "0.3e-5",
        "6.02214076e23",
        "1.5E+3",
        "1e+05",
    ] {
        check(t);
    }
    for n in [100, 400, 1000, 10_000] {
        check(&format!("1{}", "0".repeat(n)));
        check(&format!("0.{}1", "0".repeat(n)));
        check(&format!("{}.{}", "7".repeat(n), "3".repeat(n)));
        check(&format!("0.{}25e{n}", "0".repeat(n)));
        check(&format!("25{}e-{n}", "0".repeat(n)));
    }
}

/// Random decimals. `EP9_DECIMAL_ROUNDS` sets the count.
#[test]
#[cfg_attr(miri, ignore)]
fn random_numbers() {
    let rounds =
        std::env::var("EP9_DECIMAL_ROUNDS").map_or(60_000, |n| n.parse::<u64>().expect("a count"));
    let mut r = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = || {
        r ^= r << 13;
        r ^= r >> 7;
        r ^= r << 17;
        r
    };
    for i in 0..rounds {
        let (a, b) = (next(), next());
        let sign = if a & 1 == 0 { "" } else { "-" };
        match i % 6 {
            // The shortest text of a random double.
            0 => check(&format!(
                "{:?}",
                f64::from_bits(a & !(0x7FF << 52) | (b % 0x7FF) << 52)
            )),
            // A double of an ordinary size, as programs print it.
            1 => check(&format!(
                "{sign}{}",
                (a >> 11) as f64 / (1u64 << (b % 60)) as f64
            )),
            2 => check(&format!(
                "{sign}{}.{:0w$}",
                a >> (b % 64),
                b >> 1 >> (a >> 58),
                w = (b % 20) as usize
            )),
            3 => check(&format!("{sign}{}", a >> (b % 64))),
            // With an exponent; with zeros in front.
            4 => check(&format!(
                "{sign}{}.{}e{}",
                a % 10,
                b >> (a >> 58),
                (b % 660) as i64 - 330
            )),
            _ => check(&format!(
                "{sign}0.{:0w$}",
                b >> (a >> 58),
                w = 1 + (a >> 32) as usize % 30
            )),
        }
    }
}

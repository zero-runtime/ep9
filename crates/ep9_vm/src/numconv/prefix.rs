//! The number at the start of a one-byte text, for the texts that programs convert: few digits.
//! `parseInt`, `parseFloat` and StringToNumber take these first; every other text goes the way of its steps.

use super::is_js_whitespace;

/// TrimString(`text`, start) (§22.1.3.32.1).
#[inline(always)]
fn trim_start(mut text: &[u8]) -> &[u8] {
    while let [b, rest @ ..] = text
        && is_js_whitespace(u16::from(*b))
    {
        text = rest;
    }
    text
}

/// `parseInt(text, radix)` (§19.2.5) with a radix of 2 to 36, or 0 for none, of a text with at least one digit: a
/// number below 10^15. `None`: the caller takes the steps (no digit, a longer number).
pub(crate) fn int_prefix(text: &[u8], radix: u32) -> Option<f64> {
    debug_assert!(radix == 0 || (2..=36).contains(&radix));
    let text = trim_start(text);
    let (negative, digits) = match text {
        [b'-', rest @ ..] => (true, rest),
        [b'+', rest @ ..] => (false, rest),
        _ => (false, text),
    };
    // (a loop of its own for the radix 10)
    let n = match (radix, digits) {
        (0 | 16, [b'0', b'x' | b'X', rest @ ..]) => whole(rest, 16),
        (0 | 10, _) => whole(digits, 10),
        _ => whole(digits, u64::from(radix)),
    }?;
    Some(if negative { -(n as f64) } else { n as f64 })
}

/// The number of the digits at the start of `text`; `None` for no digit, and from 10^15 on.
#[inline(always)]
fn whole(text: &[u8], radix: u64) -> Option<u64> {
    let (mut n, mut used) = (0u64, false);
    for &b in text {
        let mut d = b.wrapping_sub(b'0');
        if d > 9 && radix > 10 {
            // (a letter of either case is 10 to 35)
            d = (b | 0x20).wrapping_sub(b'a').saturating_add(10);
        }
        if u64::from(d) >= radix {
            break;
        }
        n = n * radix + u64::from(d);
        used = true;
        if n >= 1_000_000_000_000_000 {
            return None;
        }
    }
    used.then_some(n)
}

/// `parseFloat(text)` (§19.2.4): of a number by [`float_prefix`], of no text, and of one that starts with a letter.
/// `None`: the caller takes the steps.
pub(crate) fn parse_float(text: &[u8]) -> Option<f64> {
    match trim_start(text) {
        [] => Some(f64::NAN),
        t @ [b'I', ..] if t.starts_with(b"Infinity") => Some(f64::INFINITY),
        [b, ..] if b.is_ascii_alphabetic() => Some(f64::NAN),
        t => float_prefix(t).map(|(x, _)| x),
    }
}

/// The value of the StrDecimalLiteral at the start of a text that starts with a sign, a digit or a point, and the
/// number of bytes that belong to it. `None`: no digit is there, so the caller takes the steps.
pub(crate) fn float_prefix(text: &[u8]) -> Option<(f64, usize)> {
    let (negative, body) = match text {
        [b'-', rest @ ..] => (true, rest),
        [b'+', rest @ ..] => (false, rest),
        _ => (false, text),
    };
    let (mut m, mut digits, mut e, mut i) = (0u64, 0, 0i32, 0);
    let run = |i: &mut usize, m: &mut u64, digits: &mut i32| {
        let from = *i;
        while let Some(d) = body
            .get(*i)
            .map(|b| b.wrapping_sub(b'0'))
            .filter(|&d| d < 10)
        {
            // (past 19 digits `m` is not read)
            *m = m.wrapping_mul(10).wrapping_add(u64::from(d));
            *digits += i32::from(*digits > 0 || d != 0);
            *i += 1;
        }
        *i - from
    };
    let whole = run(&mut i, &mut m, &mut digits);
    if body.get(i) == Some(&b'.') {
        let mut j = i + 1;
        let places = run(&mut j, &mut m, &mut digits);
        if whole == 0 && places == 0 {
            return None;
        }
        e = -i32::try_from(places).ok()?;
        i = j;
    } else if whole == 0 {
        return None;
    }
    let mut short = digits <= 19;
    if matches!(body.get(i), Some(b'e' | b'E')) {
        let mut j = i + 1;
        let below = body.get(j) == Some(&b'-');
        if matches!(body.get(j), Some(b'+' | b'-')) {
            j += 1;
        }
        let (mut exponent, mut n) = (0u64, 0);
        if run(&mut j, &mut exponent, &mut n) > 0 {
            i = j;
            if n > 4 {
                short = false;
            } else if below {
                e -= exponent as i32;
            } else {
                e += exponent as i32;
            }
        }
    }
    let used = text.len() - body.len() + i;
    let x = if !short {
        None
    } else if e == 0 && m <= 1 << 53 {
        Some(m as f64)
    } else {
        ep9_math::decimal_to_double(m, e)
    };
    match x {
        Some(x) => Some((if negative { -x } else { x }, used)),
        None => Some((long(&text[..used])?, used)),
    }
}

/// A number with many digits, or no normal double (`f64::from_str` rounds correctly).
#[cold]
#[inline(never)]
fn long(literal: &[u8]) -> Option<f64> {
    core::str::from_utf8(literal).ok()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefixes_of_a_text() {
        let f = |t: &str| float_prefix(t.as_bytes()).map(|(x, _)| x);
        for (t, want) in [
            ("3.25159", 3.25159),
            ("42", 42.0),
            ("-42px", -42.0),
            ("1.5e10abc", 1.5e10),
            (".5", 0.5),
            ("5.", 5.0),
            ("1e", 1.0),
            ("1e+", 1.0),
            ("0.1", 0.1),
            ("9007199254740993", 9007199254740992.0),
            ("1e-5", 1e-5),
            ("0.30000000000000004", 0.30000000000000004),
            ("00012.5", 12.5),
            ("12345678901234567890123", 1.2345678901234568e22),
            ("0.12345678901234567890123x", 0.12345678901234568),
            ("12345678901234567890.5e-3 7", 12_345_678_901_234_568.0),
            ("1e99999", f64::INFINITY),
            ("-1e400", f64::NEG_INFINITY),
            ("1e-00005", 1e-5),
            ("5e-324", 5e-324),
        ] {
            assert_eq!(f(t), Some(want), "{t}");
        }
        assert!(f("-0").is_some_and(|x| x == 0.0 && x.is_sign_negative()));
        // The bytes of the number: all of them for a StringNumericLiteral.
        for (t, used) in [
            ("-1.5e3", 6),
            ("1.5e", 3),
            ("12px", 2),
            ("5.", 2),
            ("+.5e+1x", 6),
            ("-12345678901234567890e00001e", 27),
        ] {
            assert_eq!(
                float_prefix(t.as_bytes()).map(|(_, n)| n),
                Some(used),
                "{t}"
            );
        }
        for t in ["", ".", "-", "e5", "x", "Infinity"] {
            assert_eq!(f(t), None, "{t}");
        }
        for (t, radix, want) in [
            ("1234", 0, Some(1234.0)),
            ("-12px", 10, Some(-12.0)),
            ("0x1f", 0, Some(31.0)),
            ("-0X1Fg", 16, Some(-31.0)),
            ("0x1f", 10, Some(0.0)),
            ("0x1f", 36, Some(42_819.0)),
            ("ff", 16, Some(255.0)),
            ("zZ9", 36, Some(46_629.0)),
            ("1012", 2, Some(5.0)),
            ("19", 9, Some(1.0)),
            ("a", 11, Some(10.0)),
            ("999999999999999", 0, Some(999_999_999_999_999.0)),
            ("9999999999999999", 0, None),
            ("0x", 0, None),
            ("0x", 16, None),
            ("2", 2, None),
            ("b", 11, None),
            ("{", 36, None),
            ("[", 36, None),
            ("`", 36, None),
            ("@", 36, None),
            ("/", 36, None),
            (":", 36, None),
            ("\u{e1}", 36, None),
            ("px", 0, None),
            (" 1", 0, Some(1.0)),
            ("\n\t -0x1f ", 0, Some(-31.0)),
            ("- 1", 0, None),
            ("", 0, None),
        ] {
            assert_eq!(int_prefix(t.as_bytes(), radix), want, "{t} in {radix}");
        }
        assert_eq!(int_prefix(b"\xa07\xa0", 0), Some(7.0));
        assert!(int_prefix(b"-0", 0).is_some_and(|x| x == 0.0 && x.is_sign_negative()));
        for t in [
            "abc",
            "e5",
            "x",
            "NaN",
            "",
            "  ",
            "I",
            "Infinit",
            "\tinfinity",
        ] {
            assert!(parse_float(t.as_bytes()).is_some_and(f64::is_nan), "{t}");
        }
        for t in ["-Infinity", "+", "-", "-a", "_1", ". 5"] {
            assert_eq!(parse_float(t.as_bytes()), None, "{t}");
        }
        assert_eq!(parse_float(b"1.5e1x"), Some(15.0));
        assert_eq!(parse_float(b" \n1.5 1"), Some(1.5));
        assert_eq!(parse_float(b" Infinityx"), Some(f64::INFINITY));
    }
}

//! The numbers of a JSON text (route JSON-SIMD-READ).
//!
//! ```text
//!  1234.56,        8 units in one word (JsonScan::word8), each less '0'
//!  digits 1234     the first unit that is no digit: n = 4
//!  point           the next one: 2 digits after the point, end = 7
//!  123456 / 100    the point cut out of the word, then the value of its digits by 3 multiplications
//! ```
//!
//! | Number | Where |
//! |---|---|
//! | an integer of 1 to 9 digits | [`short_integer`], in place: one digit per step |
//! | a decimal of up to 7 units | [`number`], in place |
//! | a decimal with up to 6 digits before its point and more than that in all | [`decimal`]: 8 digits per step |
//! | any other one, and one near the end of the text | [`other`]: 8 digits per step |
//!
//! A list has its integers of one length very often (ids, single digits). A processor foresees the
//! branches of the loop of [`short_integer`] then, and the read of the next value does not wait for
//! this one. A count of the digits by a word gives the place as data: up to 50% slower for such a list.
//!
//! The value of the digits m and the exponent e is one IEEE division or multiplication where m and
//! 10^|e| are doubles exactly (Clinger), else `ep9_math::decimal_to_double`, else (more than 19 digits,
//! or an exponent that is far out) Rust's `f64` parse of the text. All three are correctly rounded.
//!
//! The digit steps: Ported for ep9 from simdjson include/simdjson/generic/numberparsing.h and
//! include/simdjson/fallback/numberparsing_defs.h at e341c8b43861b43de29c48ab65f292d997096953 (v3.10.1;
//! Apache-2.0, `THIRD-PARTY-LICENSE`).

use ep9_vm::JsonScan;

use super::fast::{Unit, unit};

/// 10^0 ..= 10^22: each one is a double exactly (5^22 < 2^53).
const POW10: [f64; 23] = [
    1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15, 1e16,
    1e17, 1e18, 1e19, 1e20, 1e21, 1e22,
];

/// 10^0 ..= 10^8.
const TENS: [u64; 9] = {
    let mut t = [1; 9];
    let mut i = 1;
    while i < 9 {
        t[i] = 10 * t[i - 1];
        i += 1;
    }
    t
};

const ZEROS: u64 = 0x3030_3030_3030_3030;

/// The marks (the high bit) of the bytes that are no digits, for a word less [`ZEROS`]: right up
/// to the second one if the first one is a point (a carry leaves a byte only above 0x89).
#[inline(always)]
fn others(x: u64) -> u64 {
    (x.wrapping_add(0x7676_7676_7676_7676) | x) & 0x8080_8080_8080_8080
}

/// The value of the first `n` bytes (1 to 8) of digits, for a word less [`ZEROS`].
#[inline(always)]
fn value(x: u64, n: usize) -> u64 {
    // The first digit is the low byte. The others move to the high end, with zeros before them.
    let x = x << (64 - 8 * n);
    let x = x.wrapping_mul(10).wrapping_add(x >> 8);
    const M: u64 = 0x0000_00FF_0000_00FF;
    let high = (x & M).wrapping_mul(100 + (1_000_000 << 32));
    let low = ((x >> 16) & M).wrapping_mul(1 + (10_000 << 32));
    high.wrapping_add(low) >> 32
}

#[inline(always)]
fn digit<U: Unit>(t: &[U], i: usize) -> Option<u16> {
    unit(t, i).map(|u| u.wrapping_sub(0x30)).filter(|&d| d <= 9)
}

/// The 8 units at `at` less [`ZEROS`], if they are in the text.
#[inline(always)]
fn word<U: Unit, S: JsonScan>(t: &[U], at: usize) -> Option<u64> {
    let w = t.get(at..)?.first_chunk::<8>()?;
    Some(S::word8(w) ^ ZEROS)
}

/// The JSON number at `at` if it is an integer of at most 9 digits and not -0, and its end.
#[inline(always)]
pub(super) fn short_integer<U: Unit>(t: &[U], at: usize) -> Option<(i32, usize)> {
    // Two loops, one for each sign: the place of the digits is `at` plus a constant behind a branch,
    // so the read of a value does not wait for the first unit of the one before it.
    if unit(t, at) == Some(0x2D) {
        integer(t, at + 1, true)
    } else {
        integer(t, at, false)
    }
}

/// [`short_integer`] from its first digit on.
#[inline(always)]
fn integer<U: Unit>(t: &[U], first: usize, negative: bool) -> Option<(i32, usize)> {
    let mut n = i32::from(digit(t, first)?);
    let mut i = first + 1;
    // One compare and one branch for each digit: of an `Option` of the digit the compiler makes a
    // flag, and tests that. The end of the text ends the number as a unit 0 does.
    let after = loop {
        let u = unit(t, i).unwrap_or(0);
        let d = u.wrapping_sub(0x30);
        if d > 9 {
            break u;
        }
        // A zero has no digit after it (`01` is an error).
        if n == 0 || i == first + 9 {
            return None;
        }
        n = n * 10 + i32::from(d);
        i += 1;
    };
    // -0 is no integer.
    if matches!(after, 0x2E | 0x65 | 0x45) || negative && n == 0 {
        return None;
    }
    Some((if negative { -n } else { n }, i))
}

/// The JSON number at `at` that is not a [`short_integer`] and its end, or the position of the unit
/// that is an error.
#[inline(always)]
pub(super) fn number<U: Unit, S: JsonScan>(t: &[U], at: usize) -> Result<(f64, usize), usize> {
    let negative = unit(t, at) == Some(0x2D);
    let first = at + usize::from(negative);
    let sign = |v: f64| if negative { -v } else { v };
    if let Some(x) = word::<U, S>(t, first) {
        let marks = others(x);
        let n = (marks.trailing_zeros() / 8) as usize;
        // A zero has no digit after it (`01` is an error).
        if n < 8 && n != 0 && (n == 1 || x as u8 != 0) && (x >> (8 * n)) as u8 ^ 0x30 == b'.' {
            // The point goes out: the digits before it and after it are one run.
            let whole = (1u64 << (8 * n)) - 1;
            let x7 = x & whole | (x >> 8) & !whole;
            let marks = marks & (marks - 1);
            if marks != 0 {
                let end = (marks.trailing_zeros() / 8) as usize;
                let places = end - n - 1;
                let after = (x >> (8 * end)) as u8 ^ 0x30;
                if places > 0 && after | 0x20 != b'e' {
                    return Ok((sign(value(x7, end - 1) as f64 / POW10[places]), first + end));
                }
            } else {
                let (v, end) = decimal::<U, S>(t, value(x7, 7), 7 - n, first + 8);
                if end != 0 {
                    return Ok((sign(v), end));
                }
            }
        }
    }
    let (v, end) = other::<U, S>(t, at);
    if end & ERROR == 0 {
        Ok((v, end))
    } else {
        Err(end & !ERROR)
    }
}

/// The bit of a position that is an error.
const ERROR: usize = 1 << (usize::BITS - 1);

/// The rest of a decimal whose first 7 digits have the value `head`, `places` of them after its
/// point; its other digits start at `start`. Its value without the sign, and its end. The end is 0 for
/// one that this way does not take: more than 19 digits after the zeros in front, an error, a value
/// that is far out, or fewer than 8 units after its digits.
#[inline(never)]
fn decimal<U: Unit, S: JsonScan>(t: &[U], head: u64, places: usize, start: usize) -> (f64, usize) {
    const NO: (f64, usize) = (0.0, 0);
    let (mut m, mut at) = (head, start);
    let x = loop {
        let Some(x) = word::<U, S>(t, at) else {
            return NO;
        };
        // A branch, so the next step does not wait for the count of the digits.
        if others(x) != 0 {
            break x;
        }
        m = m.wrapping_mul(TENS[8]).wrapping_add(value(x, 8));
        at += 8;
    };
    let n = (others(x).trailing_zeros() / 8) as usize;
    if n != 0 {
        m = m.wrapping_mul(TENS[n]).wrapping_add(value(x, n));
        at += n;
    }
    let after = (x >> (8 * n)) as u8 ^ 0x30;
    let (places, digits) = (places + at - start, 7 + at - start);
    if places == 0 || digits > 19 && (digits > 26 || head >= TENS[26 - digits]) {
        return NO;
    }
    // m is exact.
    let e = -(places as i64);
    if after | 0x20 == b'e' {
        return match exponent(t, at + 1) {
            Ok((x, end)) => scaled(m, e + x).map_or(NO, |v| (v, end)),
            Err(_) => NO,
        };
    }
    // By the count of the digits, not by their value: a list of random doubles goes one way.
    if digits <= 15 {
        return (m as f64 / POW10[places], at);
    }
    ep9_math::decimal_to_double(m, e as i32).map_or(NO, |v| (v, at))
}

/// The double closest to `m` * 10^`e`, or `None` for an `e` that is far out.
#[inline(always)]
fn scaled(m: u64, e: i64) -> Option<f64> {
    if m <= 1 << 53 && (-22..=22).contains(&e) {
        let p = POW10[e.unsigned_abs() as usize];
        return Some(if e >= 0 { m as f64 * p } else { m as f64 / p });
    }
    ep9_math::decimal_to_double(m, i32::try_from(e).ok()?)
}

/// The exponent whose `e` is before `at`, and its end; or the position of the unit that is an error.
#[inline(always)]
fn exponent<U: Unit>(t: &[U], mut at: usize) -> Result<(i64, usize), usize> {
    let minus = unit(t, at) == Some(0x2D);
    if minus || unit(t, at) == Some(0x2B) {
        at += 1;
    }
    let from = at;
    let mut x = 0i64;
    while let Some(d) = digit(t, at) {
        // Past any exponent of the fast ways it stays there.
        x = (x * 10 + i64::from(d)).min(1 << 40);
        at += 1;
    }
    if at == from {
        return Err(at);
    }
    Ok((if minus { -x } else { x }, at))
}

/// Adds the digits at `at` to `m` (it wraps past 19 of them): the place after them.
#[inline(always)]
fn digits<U: Unit, S: JsonScan>(t: &[U], mut at: usize, m: &mut u64) -> usize {
    while let Some(x) = word::<U, S>(t, at) {
        let marks = others(x);
        if marks == 0 {
            *m = m.wrapping_mul(TENS[8]).wrapping_add(value(x, 8));
            at += 8;
            continue;
        }
        let n = (marks.trailing_zeros() / 8) as usize;
        if n != 0 {
            *m = m.wrapping_mul(TENS[n]).wrapping_add(value(x, n));
        }
        return at + n;
    }
    while let Some(d) = digit(t, at) {
        *m = m.wrapping_mul(10).wrapping_add(d.into());
        at += 1;
    }
    at
}

/// Any JSON number at `at` and its end (parse.rs `Parser::number`), or the position of the unit that
/// is an error with the bit [`ERROR`].
#[inline(never)]
fn other<U: Unit, S: JsonScan>(t: &[U], start: usize) -> (f64, usize) {
    let error = |at: usize| (0.0, at | ERROR);
    let negative = unit(t, start) == Some(0x2D);
    let first = start + usize::from(negative);
    let mut m = 0;
    let mut at = match unit(t, first) {
        // No digit comes after a zero: the caller finds it as an error.
        Some(0x30) => first + 1,
        Some(0x31..=0x39) => digits::<U, S>(t, first, &mut m),
        _ => return error(first),
    };
    let mut count = at - first;
    let mut e = 0i64;
    if unit(t, at) == Some(0x2E) {
        let point = at + 1;
        at = digits::<U, S>(t, point, &mut m);
        if at == point {
            return error(at);
        }
        count += at - point;
        e = -((at - point) as i64);
    }
    if matches!(unit(t, at), Some(0x65 | 0x45)) {
        match exponent(t, at + 1) {
            Ok((x, end)) => (e, at) = (e + x, end),
            Err(at) => return error(at),
        }
    }
    // Up to 19 digits m is exact.
    if count <= 19
        && let Some(v) = scaled(m, e)
    {
        return (if negative { -v } else { v }, at);
    }
    let v = U::number_text(&t[start..at], |t| {
        t.parse::<f64>()
            .expect("a JSON number is a Rust float literal")
    });
    (v, at)
}

#[cfg(test)]
mod tests;

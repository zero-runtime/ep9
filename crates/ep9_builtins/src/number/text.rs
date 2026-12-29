//! The short ways of the number texts: `toFixed`, `toPrecision`, `toExponential`, `toString`
//! with a radix, in stack buffers and with no exact big integer.
//!
//! ```text
//! digits of x     keep places wanted                       way
//! d x 10^e        fewer than d has                         cut d, look at the rest
//! (the shortest     the rest is exactly one half of it     compare x with d x 10^e exactly (u128)
//! ones, Schubfach)
//!                 as many as d has, or up to 15            d, and zeros
//!                 16 to 21                                 round(m x 10^k x 2^q) in a u128
//! else                                                     None: the exact decimal of `number.rs`
//! ```
//!
//! Why the cut of the shortest digits rounds as x itself: let T be the half-way point of the cut,
//! a decimal with one digit more than the wanted ones. Each decimal between x and d reads back as x.
//! If T was between them, T would read back as x too. But T has at most as many digits as d, and d
//! is the shortest one and the closest one of its length. So x and d are on the same side of T,
//! or d is T, and then the exact compare answers.
//!
//! Why d with zeros is right for up to 15 places: d is at most 2^-53 x away from x, and two decimals of
//! 15 digits are more than 10^-15 x apart. (A normal double: a smaller one takes the exact way.)

use ep9_math::shortest_decimal;

/// The longest text here: a sign, 21 digits before the point, the point, 21 places, `e+308`.
const CAP: usize = 64;

/// The two decimal digits of each number below 100.
static PAIRS: [[u8; 2]; 100] = {
    let mut t = [[0u8; 2]; 100];
    let mut i = 0;
    while i < 100 {
        t[i] = [b'0' + i as u8 / 10, b'0' + i as u8 % 10];
        i += 1;
    }
    t
};

/// The two lower-case hex digits of each byte.
static HEX_PAIRS: [[u8; 2]; 256] = {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut t = [[0u8; 2]; 256];
    let mut i = 0;
    while i < 256 {
        t[i] = [HEX[i >> 4], HEX[i & 15]];
        i += 1;
    }
    t
};

/// A text in a stack buffer (bytes live in `buf[start..end]`).
pub(crate) struct Text {
    buf: [u8; CAP],
    start: usize,
    end: usize,
}

impl Text {
    fn new() -> Text {
        Text {
            buf: [0; CAP],
            start: 0,
            end: 0,
        }
    }

    fn from_end() -> Text {
        Text {
            buf: [0; CAP],
            start: CAP,
            end: CAP,
        }
    }

    /// The bytes (ASCII).
    pub(crate) fn bytes(&self) -> &[u8] {
        &self.buf[self.start..self.end]
    }

    fn push(&mut self, b: u8) {
        self.buf[self.end] = b;
        self.end += 1;
    }

    fn zeros(&mut self, n: usize) {
        self.buf[self.end..self.end + n].fill(b'0');
        self.end += n;
    }

    #[inline(always)]
    fn push_front(&mut self, b: u8) {
        self.start -= 1;
        self.buf[self.start] = b;
    }

    #[inline(always)]
    fn push_front_pair(&mut self, n: usize) {
        self.start -= 2;
        self.buf[self.start..self.start + 2].copy_from_slice(&PAIRS[n]);
    }

    #[inline(always)]
    fn push_front_hex_pair(&mut self, n: usize) {
        self.start -= 2;
        self.buf[self.start..self.start + 2].copy_from_slice(&HEX_PAIRS[n]);
    }

    fn push_front_zeros(&mut self, n: usize) {
        self.start -= n;
        self.buf[self.start..self.start + n].fill(b'0');
    }

    /// The decimal digits of `n` in at least `least` places, with zeros in front.
    fn number(&mut self, n: u128, least: usize) {
        let mut tmp = [b'0'; 40];
        let mut at = tmp.len();
        let mut high = n;
        // One division of 128 bits for each 18 digits.
        while high > u128::from(u64::MAX) {
            let mut low = (high % 1_000_000_000_000_000_000) as u64;
            high /= 1_000_000_000_000_000_000;
            for _ in 0..9 {
                at -= 2;
                tmp[at..at + 2].copy_from_slice(&PAIRS[(low % 100) as usize]);
                low /= 100;
            }
        }
        let mut v = high as u64;
        while v > u64::from(u32::MAX) {
            let mut low = (v % 100_000_000) as u32;
            v /= 100_000_000;
            for _ in 0..4 {
                at -= 2;
                tmp[at..at + 2].copy_from_slice(&PAIRS[(low % 100) as usize]);
                low /= 100;
            }
        }
        let mut v = v as u32;
        while v >= 100 {
            at -= 2;
            tmp[at..at + 2].copy_from_slice(&PAIRS[(v % 100) as usize]);
            v /= 100;
        }
        if v >= 10 {
            at -= 2;
            tmp[at..at + 2].copy_from_slice(&PAIRS[v as usize]);
        } else if v > 0 {
            at -= 1;
            tmp[at] = b'0' + v as u8;
        }
        let at = at.min(tmp.len() - least);
        let len = tmp.len() - at;
        self.buf[self.end..self.end + len].copy_from_slice(&tmp[at..]);
        self.end += len;
    }

    /// Puts a point before the last `places` bytes.
    fn point_before(&mut self, places: usize) {
        let at = self.end - places;
        self.buf.copy_within(at..self.end, at + 1);
        self.buf[at] = b'.';
        self.end += 1;
    }

    /// `e+12`, `e-7`.
    fn exponent(&mut self, e: i32) {
        self.push(b'e');
        self.push(if e < 0 { b'-' } else { b'+' });
        self.number(u128::from(e.unsigned_abs()), 1);
    }
}

#[inline(always)]
fn write_u32_backwards(out: &mut Text, mut v: u32) {
    while v >= 100 {
        out.push_front_pair((v % 100) as usize);
        v /= 100;
    }
    if v >= 10 {
        out.push_front_pair(v as usize);
    } else {
        out.push_front(b'0' + v as u8);
    }
}

#[inline(always)]
fn write_u64_backwards(out: &mut Text, mut v: u64) {
    while v > u64::from(u32::MAX) {
        let mut low = (v % 100_000_000) as u32;
        v /= 100_000_000;
        for _ in 0..4 {
            out.push_front_pair((low % 100) as usize);
            low /= 100;
        }
    }
    write_u32_backwards(out, v as u32);
}

fn write_u128_backwards(out: &mut Text, mut high: u128) {
    while high > u128::from(u64::MAX) {
        let mut low = (high % 1_000_000_000_000_000_000) as u64;
        high /= 1_000_000_000_000_000_000;
        for _ in 0..9 {
            out.push_front_pair((low % 100) as usize);
            low /= 100;
        }
    }
    write_u64_backwards(out, high as u64);
}

/// Formats `scaled / 10^f` (`f <= 20`) with optional leading `'-'` directly backwards into `Text`.
fn format_fixed_u128(scaled: u128, f: usize, neg: bool) -> Text {
    let mut out = Text::from_end();
    if scaled <= u128::from(u32::MAX) {
        let mut v = scaled as u32;
        if f > 0 {
            let mut rem = f;
            while rem >= 2 {
                out.push_front_pair((v % 100) as usize);
                v /= 100;
                rem -= 2;
            }
            if rem == 1 {
                out.push_front(b'0' + (v % 10) as u8);
                v /= 10;
            }
            out.push_front(b'.');
        }
        write_u32_backwards(&mut out, v);
    } else if scaled <= u128::from(u64::MAX) {
        let mut v = scaled as u64;
        if f > 0 {
            let mut rem = f;
            while rem >= 2 {
                out.push_front_pair((v % 100) as usize);
                v /= 100;
                rem -= 2;
            }
            if rem == 1 {
                out.push_front(b'0' + (v % 10) as u8);
                v /= 10;
            }
            out.push_front(b'.');
        }
        write_u64_backwards(&mut out, v);
    } else if f == 0 {
        write_u128_backwards(&mut out, scaled);
    } else if f <= 19 {
        let div = u128::from(POW10[f]);
        let int_part = scaled / div;
        let mut frac = (scaled % div) as u64;
        let mut rem = f;
        while rem >= 2 {
            out.push_front_pair((frac % 100) as usize);
            frac /= 100;
            rem -= 2;
        }
        if rem == 1 {
            out.push_front(b'0' + (frac % 10) as u8);
        }
        out.push_front(b'.');
        write_u128_backwards(&mut out, int_part);
    } else {
        // f == 20
        const POW10_20: u128 = 100_000_000_000_000_000_000;
        let int_part = scaled / POW10_20;
        let frac = scaled % POW10_20;
        out.push_front_pair((frac % 100) as usize);
        let mut hi = (frac / 100) as u64;
        for _ in 0..9 {
            out.push_front_pair((hi % 100) as usize);
            hi /= 100;
        }
        out.push_front(b'.');
        write_u128_backwards(&mut out, int_part);
    }
    if neg {
        out.push_front(b'-');
    }
    out
}

const POW10: [u64; 20] = {
    let mut t = [1; 20];
    let mut i = 1;
    while i < 20 {
        t[i] = t[i - 1] * 10;
        i += 1;
    }
    t
};

/// The largest k with 2^53 x 10^k below 2^127.
const MAX_SCALE: i32 = 22;

/// `x` = m x 2^q (`x` > 0, finite).
fn parts(x: f64) -> (u64, i32) {
    let bits = x.to_bits();
    let (fraction, biased) = (bits & ((1 << 52) - 1), (bits >> 52) as i32 & 0x7FF);
    if biased == 0 {
        (fraction, -1074)
    } else {
        (fraction | 1 << 52, biased - 1075)
    }
}

/// The number of decimal digits of `d` (at least 1).
#[inline(always)]
fn count(d: u64) -> i32 {
    let est = (((64 - d.leading_zeros()) * 1233) >> 12) as usize;
    (est + usize::from(d >= POW10[est])).max(1) as i32
}

/// The digits of a double above 0: `x` is about `0.d x 10^point`, `d` with `n` digits.
#[derive(Clone, Copy)]
struct Shortest {
    x: f64,
    d: u64,
    e: i32,
    n: i32,
    point: i32,
}

impl Shortest {
    fn of(x: f64) -> Shortest {
        let (d, e) = shortest_decimal(x);
        let n = count(d);
        Shortest {
            x,
            d,
            e,
            n,
            point: n + e,
        }
    }

    /// `x` as an integer number of units of 10^(point - keep), rounded half up: `keep` digits, or
    /// one more after a carry out of the first digit. `None`: the caller takes the exact decimal.
    fn rounded(&self, keep: i32) -> Option<u128> {
        if keep < 0 {
            return Some(0);
        }
        if keep >= self.n {
            if keep <= 15 && self.x >= f64::MIN_POSITIVE {
                return Some(u128::from(self.d * POW10[(keep - self.n) as usize]));
            }
            return self.scaled(keep - self.point);
        }
        let unit = POW10[(self.n - keep) as usize];
        let (q, rest) = (self.d / unit, self.d % unit);
        let up = match rest.cmp(&(unit / 2)) {
            core::cmp::Ordering::Less => false,
            core::cmp::Ordering::Greater => true,
            core::cmp::Ordering::Equal => self.is_at_least_its_digits()?,
        };
        Some(u128::from(q + u64::from(up)))
    }

    /// True if `x` >= d x 10^e, exactly.
    fn is_at_least_its_digits(&self) -> Option<bool> {
        let (m, q) = parts(self.x);
        if self.e >= 0 {
            // An integer below 2^53 is its own digits.
            return (self.x < 9_007_199_254_740_992.0).then_some(true);
        }
        // d x 10^e has a fraction, so x is no integer: q < 0. Both sides times 10^-e x 2^-q.
        if self.e < -MAX_SCALE || q >= 0 {
            return None;
        }
        let left = u128::from(m) * 10u128.pow(self.e.unsigned_abs());
        let (d, shift) = (u128::from(self.d), q.unsigned_abs());
        // Past the 128 bits the right side is the larger one.
        Some(shift < d.leading_zeros() && left >= d << shift)
    }

    /// round(x x 10^k), a half up, in 128 bits.
    fn scaled(&self, k: i32) -> Option<u128> {
        let (m, q) = parts(self.x);
        if !(0..=MAX_SCALE).contains(&k) {
            return None;
        }
        let n = u128::from(m) * 10u128.pow(k as u32);
        if q >= 0 {
            return (q.unsigned_abs() < n.leading_zeros()).then(|| n << q);
        }
        let shift = q.unsigned_abs();
        // n < 2^127, so for a shift of 128 or more n / 2^shift is below one half.
        if shift >= 128 {
            return Some(0);
        }
        Some((n >> shift) + ((n >> (shift - 1)) & 1))
    }
}

/// `toFixed(f)` of a finite `x` below 10^21.
pub(crate) fn fixed(x: f64, f: u32) -> Option<Text> {
    if f > 20 {
        return None;
    }
    let neg = x < 0.0;
    let abs = x.abs();
    if abs == 0.0 {
        let mut out = Text::from_end();
        if f > 0 {
            out.push_front_zeros(f as usize);
            out.push_front(b'.');
        }
        out.push_front(b'0');
        return Some(out);
    }
    // Exact round_half_up(|x| * 10^f) in 128 bits, bypassing shortest_decimal.
    let (m, q) = parts(abs);
    let n = if f <= 19 {
        u128::from(m) * u128::from(POW10[f as usize])
    } else {
        (u128::from(m) * u128::from(POW10[19])) * 10
    };
    let scaled = if q >= 0 {
        let sh = q as u32;
        if sh < n.leading_zeros() {
            n << sh
        } else {
            return None;
        }
    } else {
        let sh = (-q) as u32;
        if sh >= 128 {
            0
        } else {
            (n >> sh) + ((n >> (sh - 1)) & 1)
        }
    };
    Some(format_fixed_u128(scaled, f as usize, neg))
}

/// The `p` digits of `x` (> 0, 1 <= `p` <= 21) rounded half up, and the exponent of the first one.
fn significant(x: f64, p: i32) -> Option<(u128, i32)> {
    let s = Shortest::of(x);
    let mut e = s.point - 1;
    let mut n = s.rounded(p)?;
    if s.d == 1 && p > 15 {
        // The shortest digits are a power of 10, and x can be a little below it: then its first digit is
        // one place lower. One place more shows it.
        let more = s.scaled(p - e)?;
        if more < 10u128.pow(p as u32) {
            return Some((more, e - 1));
        }
    }
    if n >= 10u128.pow(p as u32) {
        n /= 10;
        e += 1;
    }
    Some((n, e))
}

/// `toExponential(f)` of a finite `x`; `f` `None`: as many digits as needed.
pub(crate) fn exponential(x: f64, f: Option<u32>) -> Option<Text> {
    let mut out = Text::new();
    if x < 0.0 {
        out.push(b'-');
    }
    let x = x.abs();
    let (n, p, e) = match f {
        Some(f) if f > 20 => return None,
        _ if x == 0.0 => (0, f.unwrap_or(0) + 1, 0),
        Some(f) => {
            let (n, e) = significant(x, f as i32 + 1)?;
            (n, f + 1, e)
        }
        None => {
            let s = Shortest::of(x);
            (u128::from(s.d), s.n as u32, s.point - 1)
        }
    };
    out.number(n, p as usize);
    if p > 1 {
        out.point_before(p as usize - 1);
    }
    out.exponent(e);
    Some(out)
}

/// `toPrecision(p)` of a finite `x`.
pub(crate) fn precision(x: f64, p: u32) -> Option<Text> {
    if p > 21 {
        return None;
    }
    let mut out = Text::new();
    if x < 0.0 {
        out.push(b'-');
    }
    let x = x.abs();
    let (n, e) = if x == 0.0 {
        (0, 0)
    } else {
        significant(x, p as i32)?
    };
    let places = p as usize;
    if e < -6 || e >= p as i32 {
        out.number(n, places);
        if p > 1 {
            out.point_before(places - 1);
        }
        out.exponent(e);
    } else if e >= 0 {
        out.number(n, places);
        if e as usize + 1 < places {
            out.point_before(places - 1 - e as usize);
        }
    } else {
        out.push(b'0');
        out.push(b'.');
        out.zeros((-(e + 1)) as usize);
        out.number(n, places);
    }
    Some(out)
}

/// `toString(radix)` of an integer below 2^53 in size. (`radix` 2: 53 digits and the sign.)
pub(crate) fn radix_integer(x: f64, radix: u32) -> Option<Text> {
    let abs = x.abs();
    // (NaN is not equal to itself.)
    if abs >= 9_007_199_254_740_992.0 || (x as i64) as f64 != x {
        return None;
    }
    const CHARS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut v = abs as u64;
    let mut out = Text::from_end();
    if radix == 16 {
        while v >= 256 {
            out.push_front_hex_pair((v & 0xff) as usize);
            v >>= 8;
        }
        if v >= 16 {
            out.push_front_hex_pair(v as usize);
        } else {
            out.push_front(CHARS[v as usize]);
        }
    } else if radix.is_power_of_two() {
        let shift = radix.trailing_zeros();
        let mask = u64::from(radix - 1);
        loop {
            out.push_front(CHARS[(v & mask) as usize]);
            v >>= shift;
            if v == 0 {
                break;
            }
        }
    } else {
        let r = u64::from(radix);
        while v > u64::from(u32::MAX) {
            out.push_front(CHARS[(v % r) as usize]);
            v /= r;
        }
        let mut small = v as u32;
        loop {
            out.push_front(CHARS[(small % radix) as usize]);
            small /= radix;
            if small == 0 {
                break;
            }
        }
    }
    if x < 0.0 {
        out.push_front(b'-');
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::number::{exponential_string, fixed_string, precision_string};

    fn text(t: &Text) -> &str {
        core::str::from_utf8(t.bytes()).unwrap()
    }

    /// Each short way against the exact decimal, for one number and all places.
    fn check(x: f64) {
        for p in 0..=21 {
            if x.abs() < 1e21
                && let Some(t) = fixed(x, p)
            {
                assert_eq!(text(&t), fixed_string(x, p), "{x:e} toFixed({p})");
            }
            if let Some(t) = exponential(x, Some(p)) {
                assert_eq!(
                    text(&t),
                    exponential_string(x, p, None),
                    "{x:e} toExponential({p})"
                );
            }
            if p > 0
                && let Some(t) = precision(x, p)
            {
                assert_eq!(text(&t), precision_string(x, p), "{x:e} toPrecision({p})");
            }
        }
    }

    #[test]
    fn known_and_half_way_numbers() {
        for x in [
            0.0,
            -0.0,
            0.5,
            1.5,
            2.5,
            -2.5,
            1.005,
            1.255,
            10.235,
            1.45,
            8.345,
            0.000001,
            1e-7,
            123.456,
            0.1,
            0.2 + 0.1,
            1e20,
            123456789012345680.0,
            999.9999999999999,
            0.9999999999999999,
            9.5,
            99.5,
            0.05,
            0.25,
            0.125,
            0.0625,
            5e-324,
            2.2250738585072014e-308,
            f64::MAX,
            1.7976931348623155e300,
            4.35,
            25.0,
            35.0,
            1e21,
            1e22,
            12345678901234567890.0,
            0.00001,
            999999999999999.9,
            4503599627370497.5,
        ] {
            check(x);
            check(-x);
        }
        assert_eq!(text(&fixed(-0.0, 2).unwrap()), "0.00");
        assert_eq!(text(&fixed(-0.001, 2).unwrap()), "-0.00");
        assert_eq!(text(&fixed(-0.5, 0).unwrap()), "-1");
        assert_eq!(text(&fixed(1e18, 20).unwrap()), fixed_string(1e18, 20));
        assert!(fixed(1e20, 20).is_none());
    }

    #[test]
    fn digit_count_and_radix_integer() {
        assert_eq!(count(0), 1);
        assert_eq!(count(u64::MAX), 20);
        for (i, &p) in POW10.iter().enumerate() {
            if p > 1 {
                assert_eq!(count(p - 1), i as i32, "p-1 for 10^{i}");
            }
            assert_eq!(count(p), i as i32 + 1, "10^{i}");
            assert_eq!(count(p + 1), i as i32 + 1, "10^{i}+1");
        }
        let cases: &[(f64, u32, &str)] = &[
            (0.0, 16, "0"),
            (-0.0, 16, "0"),
            (15.0, 16, "f"),
            (16.0, 16, "10"),
            (255.0, 16, "ff"),
            (256.0, 16, "100"),
            (-(0xdead_beef_u64 as f64), 16, "-deadbeef"),
            (9_007_199_254_740_991.0, 16, "1fffffffffffff"),
            (
                9_007_199_254_740_991.0,
                2,
                "11111111111111111111111111111111111111111111111111111",
            ),
            (-42.0, 8, "-52"),
            (4_294_967_296.0, 3, "102002022201221111211"),
            (9_007_199_254_740_991.0, 36, "2gosa7pa2gv"),
        ];
        for &(x, r, want) in cases {
            assert_eq!(text(&radix_integer(x, r).unwrap()), want, "{x} radix {r}");
        }
        assert!(radix_integer(9_007_199_254_740_992.0, 16).is_none());
        assert!(radix_integer(1.5, 16).is_none());
        assert!(radix_integer(f64::NAN, 16).is_none());
    }

    #[test]
    #[cfg_attr(miri, ignore = "a long loop")]
    fn random_numbers() {
        let mut s = 0x9E37_79B9_7F4A_7C15_u64;
        let mut next = || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            s
        };
        for i in 0..6_000 {
            let r = next();
            // Any double, a decimal with few places, a money value, a half of a small power of 10.
            check(match i % 4 {
                0 => {
                    let x = f64::from_bits(r);
                    if x.is_finite() { x } else { 1.0 }
                }
                1 => (r % 1_000_000) as f64 / POW10[(r >> 40) as usize % 9] as f64,
                2 => (r % 100_000_000) as f64 / 1000.0,
                _ => ((r % 20_000) as f64 + 0.5) / POW10[(r >> 40) as usize % 6] as f64,
            });
        }
    }
}

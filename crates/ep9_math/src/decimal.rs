//! The shortest decimal of a double: the digits of Number::toString (ECMA-262 §6.1.6.1.20).
//!
//! The algorithm is Schubfach (Raffaello Giulietti, "The Schubfach way to render doubles",
//! 2020). It needs three 64 x 128 bit products and no loop, no big integer and no second try.
//!
//! ```text
//! x = c * 2^q. The decimals that read back as x lie between the midpoints to its neighbours:
//!   (4c - 2) * 2^(q-2)  <=  d  <=  (4c + 2) * 2^(q-2)     (bounds in only for an even c; a
//!                                                          power of 2 has 4c - 1 on the left)
//! k = floor(log10(width of that interval)): it holds at least one multiple of 10^k and at
//!     most one of 10^(k+1)
//! vbl, vb, vbr = the left bound, 4x and the right bound, over 10^k, rounded to odd
//!     (one product each with g(-k), 10^-k as 128 bits rounded up): a compare with an even
//!     integer gives the same answer as the exact value would
//! 1. a multiple of 10^(k+1) in the interval: it is the shortest (after its zeros go)
//! 2. else the two multiples of 10^k around x: the one in the interval, or the closer one of
//!    the two; at an exact half the even one
//! ```
//!
//! Step 2 is the last rule of §6.1.6.1.20 step 5 ("If there are two such possible values of s,
//! choose the one that is even") on top of "the closest to x" of its NOTE 2.

/// The smallest and the largest `e` of [`POW10`].
const POW10_MIN: i32 = -292;
const POW10_MAX: i32 = 324;
const POW10_LEN: usize = (POW10_MAX - POW10_MIN + 1) as usize;

/// `ceil(10^e * 2^s)` for each `e`, with the `s` that puts it in [2^127, 2^128).
static POW10: [u128; POW10_LEN] = pow10_table();

/// Limbs of the integers of [`pow10_table`]: 2^1215 / 10^292 still has more than 128 bits.
const LIMBS: usize = 19;

/// The bits of `n` (little-endian limbs) from its highest set bit down, 128 of them, and
/// whether a set bit is below them. `n` with fewer bits gets zeros at the end.
const fn top_128(n: &[u64; LIMBS]) -> (u128, bool) {
    let mut hi = LIMBS - 1;
    while n[hi] == 0 {
        hi -= 1;
    }
    let a = n[hi];
    let b = if hi >= 1 { n[hi - 1] } else { 0 };
    let c = if hi >= 2 { n[hi - 2] } else { 0 };
    let up = a.leading_zeros();
    let mut top = ((a as u128) << 64 | b as u128) << up;
    let mut rest = c;
    if up != 0 {
        top |= (c >> (64 - up)) as u128;
        rest = c << up;
    }
    let mut below = rest != 0;
    let mut i = 0;
    while i + 2 < hi {
        below |= n[i] != 0;
        i += 1;
    }
    (top, below)
}

/// The table, made at compile time from exact integers: 5^e by multiplication (10^e has the
/// same top bits), and floor(2^1215 / 10^n) by division (the floor of a floor is the floor of
/// the whole quotient).
const fn pow10_table() -> [u128; POW10_LEN] {
    let mut t = [0u128; POW10_LEN];
    let mut n = [0u64; LIMBS];
    n[0] = 1;
    let mut e = 0;
    while e <= POW10_MAX {
        let (top, below) = top_128(&n);
        t[(e - POW10_MIN) as usize] = top + below as u128;
        let (mut i, mut carry) = (0, 0u128);
        while i < LIMBS {
            let v = n[i] as u128 * 5 + carry;
            n[i] = v as u64;
            carry = v >> 64;
            i += 1;
        }
        e += 1;
    }
    let mut n = [0u64; LIMBS];
    n[LIMBS - 1] = 1 << 63;
    let mut e = 0;
    while e > POW10_MIN {
        let (mut i, mut rem) = (LIMBS, 0u128);
        while i > 0 {
            i -= 1;
            let v = rem << 64 | n[i] as u128;
            n[i] = (v / 10) as u64;
            rem = v % 10;
        }
        e -= 1;
        // 10^e is no finite binary fraction, so the ceiling is one above the floor.
        t[(e - POW10_MIN) as usize] = top_128(&n).0 + 1;
    }
    t
}

/// The integer part of `g * c / 2^128`, with bit 0 set if a set bit is below it. (`g` is up to
/// one unit above the true power, so a last word of 1 can be the error alone: it counts as 0.)
fn round_to_odd(g: u128, c: u64) -> u64 {
    let low = (g as u64 as u128 * c as u128) >> 64;
    let p = (g >> 64) * c as u128 + low;
    (p >> 64) as u64 | (p as u64 > 1) as u64
}

/// The shortest decimal `d * 10^e` that reads back (round to nearest, ties to even) as `x`, a
/// finite number above 0; of two shortest the closer one to `x`, and at an exact half the even
/// `d`. `d` has at most 17 digits and no zero at its end.
#[inline(never)]
pub fn shortest_decimal(x: f64) -> (u64, i32) {
    debug_assert!(x > 0.0 && x.is_finite());
    let bits = x.to_bits();
    let (fraction, biased) = (bits & ((1 << 52) - 1), (bits >> 52) as i32 & 0x7FF);
    let (c, q) = if biased == 0 {
        (fraction, -1074)
    } else {
        (fraction | 1 << 52, biased - 1075)
    };
    // An integer below 2^53.
    if (-52..=0).contains(&q) && c.trailing_zeros() as i32 >= -q {
        return without_zeros(c >> -q, 0);
    }
    let odd = c & 1;
    // The neighbour below a power of 2 is at half the distance.
    let closer = fraction == 0 && biased > 1;
    // floor(log10(2^q)), or floor(log10(3/4 * 2^q)) for the narrower interval.
    let k = (q * 1_262_611 - if closer { 524_031 } else { 0 }) >> 22;
    // q + floor(log2(10^-k)) + 1: 1 to 4.
    let h = q + ((-k * 1_741_647) >> 19) + 1;
    let g = POW10[(-k - POW10_MIN) as usize];
    let left = round_to_odd(g, (4 * c - 2 + closer as u64) << h);
    let v = round_to_odd(g, (4 * c) << h);
    let right = round_to_odd(g, (4 * c + 2) << h);
    // An odd c has its bounds outside the interval.
    let (low, high) = (left + odd, right - odd);
    let s = v / 4;
    if s >= 10 {
        let tens = s / 10;
        let down = low <= 40 * tens;
        let up = 40 * tens + 40 <= high;
        if down != up {
            return without_zeros(tens + up as u64, k + 1);
        }
    }
    let down = low <= 4 * s;
    let up = 4 * s + 4 <= high;
    let up = if down != up {
        up
    } else {
        let half = 4 * s + 2;
        v > half || (v == half && s & 1 == 1)
    };
    without_zeros(s + up as u64, k)
}

/// `d * 10^e` with the zeros at the end of `d` (not 0) moved to the exponent.
fn without_zeros(mut d: u64, mut e: i32) -> (u64, i32) {
    // Most results of a program's numbers have no zero at the end: one test.
    while d.is_multiple_of(10) {
        if d.is_multiple_of(100_000_000) {
            d /= 100_000_000;
            e += 8;
        } else {
            d /= 10;
            e += 1;
        }
    }
    (d, e)
}

/// The smallest and the largest `e` of [`decimal_to_double`]: every result is a normal double.
const SCALE_MIN: i32 = POW10_MIN;
const SCALE_MAX: i32 = 288;

/// The double closest to `m * 10^e` (ties to even): the value of a decimal text with the digits `m`
/// and `-e` of them after the point. `None` for an `e` outside -292 ..= 288.
///
/// The method is Eisel-Lemire. Ported for ep9 from simdjson include/simdjson/generic/numberparsing.h
/// (`compute_float_64`) at e341c8b43861b43de29c48ab65f292d997096953 (v3.10.1; Apache-2.0,
/// `THIRD-PARTY-LICENSE`): one 64 x 64 bit product with the first 64 bits of 10^e, and in 1 of 512
/// cases a second one with the next 64. "Fast Number Parsing Without Fallback" (Mushtak and Lemire,
/// 2022) proves that these bits decide the rounding for each `m`. Its powers are those of
/// [`shortest_decimal`], rounded down outside -27 ..= 55 (`power_bits`).
#[inline(never)]
pub fn decimal_to_double(m: u64, e: i32) -> Option<f64> {
    if !(SCALE_MIN..=SCALE_MAX).contains(&e) {
        return None;
    }
    if m == 0 {
        return Some(0.0);
    }
    let lz = m.leading_zeros() as i32;
    let w = u128::from(m << lz);
    let g = power_bits(e);
    let mut p = w * (g >> 64);
    if (p >> 64) as u64 & 0x1FF == 0x1FF {
        p += (w * u128::from(g as u64)) >> 64;
    }
    let (upper, lower) = ((p >> 64) as u64, p as u64);
    // 54 bits: the mantissa and one bit below it.
    let top = (upper >> 63) as i32;
    let shift = top + 9;
    let mut mantissa = upper >> shift;
    // An exact half: `m * 10^e` has no bit below these 54, which needs a small power. To even.
    if lower <= 1 && (-4..=23).contains(&e) && mantissa & 3 == 1 && mantissa << shift == upper {
        mantissa &= !1;
    }
    // Rounded; a carry into bit 53 moves the exponent, and leaves the fraction 0.
    mantissa = (mantissa + (mantissa & 1)) >> 1;
    // floor(log2(10^e)) + 63 + the bias, less the places that the product and `m` start lower.
    let biased = ((e * (152_170 + 65_536)) >> 16) + 63 + 1023 + top - lz;
    debug_assert!((1..2046).contains(&biased), "a normal double: {m}e{e}");
    Some(f64::from_bits(((biased as u64 - 1) << 52) + mantissa))
}

/// The first 128 bits of 10^e as the proof of [`decimal_to_double`] wants them: rounded up for
/// -27 ..= -1, exact for 0 ..= 55, else rounded down.
#[inline(always)]
fn power_bits(e: i32) -> u128 {
    POW10[(e - POW10_MIN) as usize] - u128::from(!(-27..=55).contains(&e))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The digits and exponent of `core::fmt`'s `{:e}` (shortest, then closest; the upper one at
    /// an exact half).
    fn core_fmt(x: f64) -> (u64, i32) {
        let t = format!("{x:e}");
        let (m, e) = t.split_once('e').unwrap();
        let frac = m.split_once('.').map_or(0, |(_, f)| f.len() as i32);
        let d: String = m.chars().filter(|c| *c != '.').collect();
        (d.parse().unwrap(), e.parse::<i32>().unwrap() - frac)
    }

    /// `x` against `core::fmt`: the same decimal, or at an exact half the even one below it.
    /// Gives true for such a half.
    fn check(x: f64) -> bool {
        let (d, e) = shortest_decimal(x);
        assert!(d % 10 != 0 && d < 100_000_000_000_000_000, "{x:e}: {d}e{e}");
        let want = core_fmt(x);
        if (d, e) == want {
            return false;
        }
        // The other one of two closest: even, one below, both read back, and x halfway.
        let back = |d: u64| format!("{d}e{e}").parse::<f64>().unwrap();
        assert!(
            want.1 == e && d % 2 == 0 && d + 1 == want.0 && back(d) == x && back(d + 1) == x,
            "{x:e} ({:#018x}): {d}e{e}, core::fmt {}e{}",
            x.to_bits(),
            want.0,
            want.1
        );
        true
    }

    #[test]
    fn table_values() {
        let at = |e: i32| POW10[(e - POW10_MIN) as usize];
        assert_eq!(at(0), 1 << 127);
        assert_eq!(at(1), 0xA << 124);
        assert_eq!(at(27), 0x033B_2E3C_9FD0_803C_E800_0000 << 38);
        assert_eq!(at(-1), 0xCCCC_CCCC_CCCC_CCCC_CCCC_CCCC_CCCC_CCCD);
        assert_eq!(at(-2), 0xA3D7_0A3D_70A3_D70A_3D70_A3D7_0A3D_70A4);
        assert_eq!(at(-292), 0xFF77_B1FC_BEBC_DC4F_25E8_E89C_13BB_0F7B);
        assert_eq!(at(324), 0x9E19_DB92_B4E3_1BA9_6C07_A2C2_6A83_46D2);
        // 10^55 is the last exact one.
        assert_eq!(at(55), 5u128.pow(55) << 5u128.pow(55).leading_zeros());
        // A digest of all entries, from the exact integers of another program (Python).
        let digest = POW10
            .iter()
            .fold(0u128, |h, g| h.wrapping_mul(0x100_0000_01B3) ^ g);
        assert_eq!(digest, 0xD4EF_BEC6_4FDC_015B_D23F_F5C1_24EB_2163);
    }

    #[test]
    #[allow(clippy::excessive_precision)]
    fn shortest_decimal_of_known_values() {
        for (x, want) in [
            (1.0, (1, 0)),
            (100.0, (1, 2)),
            (1e22, (1, 22)),
            (1e23, (1, 23)),
            (0.1, (1, -1)),
            (0.1 + 0.2, (30000000000000004, -17)),
            (123.456, (123456, -3)),
            (5e-324, (5, -324)),
            (f64::from_bits(2), (1, -323)),
            (f64::MIN_POSITIVE, (22250738585072014, -324)),
            (f64::MAX, (17976931348623157, 292)),
            (9007199254740992.0, (9007199254740992, 0)),
            (9007199254740994.0, (9007199254740994, 0)),
            // Halves: the even one.
            (900719925474099.25, (9007199254740992, -1)),
            (1071568155368862.75, (10715681553688628, -1)),
            (0.185214996337890625, (18521499633789062, -17)),
        ] {
            assert_eq!(shortest_decimal(x), want, "{x:e}");
        }
    }

    /// Each power of 2 and of 10 with its neighbours, the first subnormals, and random doubles
    /// of the kinds that programs print. `EP9_DECIMAL_ROUNDS` sets the count of random ones.
    #[test]
    #[cfg_attr(miri, ignore)]
    fn shortest_decimal_is_the_core_fmt_one() {
        let around = |x: f64| {
            for d in -3i64..=3 {
                let y = f64::from_bits((x.to_bits() as i64 + d).max(1) as u64);
                if y.is_finite() {
                    check(y);
                }
            }
        };
        for b in 0..2047u64 {
            around(f64::from_bits(b << 52));
        }
        for p in -323..=308 {
            for m in 1..=9 {
                around(format!("{m}e{p}").parse().unwrap());
            }
        }
        for i in 1..20_000 {
            check(f64::from_bits(i));
        }
        let rounds = std::env::var("EP9_DECIMAL_ROUNDS")
            .map_or(300_000, |n| n.parse::<u64>().expect("a count"));
        let mut r = 0x9E37_79B9_7F4A_7C15u64;
        let mut halves = 0;
        for i in 0..rounds {
            r ^= r << 13;
            r ^= r >> 7;
            r ^= r << 17;
            let x = match i % 6 {
                // Any bits.
                0 => f64::from_bits(r & !(1 << 63)),
                // Math.random().
                1 => (r >> 11) as f64 / (1u64 << 53) as f64,
                // A few decimal places.
                2 => (r % 1_000_000_000) as f64 / [10.0, 100.0, 1e3, 1e6][(r >> 40) as usize % 4],
                // Quarters and eighths near 2^50: the exact halves.
                3 => (1u64 << 50) as f64 + (r % (1 << 52)) as f64 / 8.0,
                // Up to 2^64.
                4 => r as f64,
                // Few significant bits.
                _ => f64::from_bits((r & !(1 << 63)) >> 30 << 30),
            };
            if x > 0.0 && x.is_finite() {
                halves += u64::from(check(x));
            }
        }
        assert!(halves > 100, "{halves} exact halves");
    }

    /// `m * 10^e` against the parse of core, which is correctly rounded too.
    fn check_double(m: u64, e: i32) {
        let want: f64 = format!("{m}e{e}").parse().unwrap();
        let got = decimal_to_double(m, e).expect("an exponent in the range");
        assert_eq!(
            got.to_bits(),
            want.to_bits(),
            "{m}e{e}: {got:e}, core {want:e}"
        );
    }

    /// The powers against exact integers of another program (Python): known ones, and a digest of
    /// all. (The table of simdjson 3.10.1 has other last bits for -26 ..= -18.)
    #[test]
    fn powers_of_the_proof() {
        for (e, want) in [
            (-292, 0xFF77_B1FC_BEBC_DC4F_25E8_E89C_13BB_0F7Au128),
            (-28, 0xFD87_B5F2_8300_CA0D_8BCA_9D6E_1888_53FC),
            (-27, 0x9E74_D1B7_91E0_7E48_775E_A264_CF55_347E),
            (-1, 0xCCCC_CCCC_CCCC_CCCC_CCCC_CCCC_CCCC_CCCD),
            (55, 0xD0CF_4B50_CFE2_0765_FFF4_B4E3_F741_CF6D),
        ] {
            assert_eq!(power_bits(e), want, "10^{e}");
        }
        let digest = (SCALE_MIN..=SCALE_MAX).fold(0u128, |h, e| {
            h.wrapping_mul(0x100_0000_01B3) ^ power_bits(e)
        });
        assert_eq!(digest, 0x6657_47A6_DED5_06D5_2E99_1C63_01DE_835B);
    }

    #[test]
    fn doubles_of_known_decimals() {
        for (m, e) in [
            (0, 0),
            (0, -292),
            (1, 0),
            (1, -292),
            (1, 288),
            (u64::MAX, 288),
            (u64::MAX, -292),
            (u64::MAX, 0),
            // 2^53 and its odd neighbour: an exact half, down and up to even.
            (9_007_199_254_740_992, 0),
            (9_007_199_254_740_993, 0),
            (9_007_199_254_740_995, 0),
            (90_071_992_547_409_925, -1),
            (9_007_199_254_740_993, 23),
            (9_007_199_254_740_993, -4),
            // The carry out of the mantissa.
            (72_057_594_037_927_933, 0),
            // The hard lines of the test suites of fast_float and simdjson.
            (89_255, -22),
            (35_844_466_002_796_428, 282),
            (12_345_678_901_234_567_890, -20),
            (6_250_000_000_000_000_000, -3),
            (9_214_843_084_008_499, 0),
            (7_450_580_596_923_828_125, -27),
            (17_976_931_348_623_157, 288),
            (1_448_997_445_238_699, 0),
            (15_177_100_720_513_508, 0),
        ] {
            check_double(m, e);
        }
        assert_eq!(decimal_to_double(1, -293), None);
        assert_eq!(decimal_to_double(1, 289), None);
    }

    /// Random digits and exponents, the shortest decimals of random doubles, and the decimals of
    /// the points in the middle of two doubles with their neighbours. `EP9_DECIMAL_ROUNDS` sets
    /// the count.
    #[test]
    #[cfg_attr(miri, ignore)]
    fn doubles_are_those_of_core() {
        let rounds = std::env::var("EP9_DECIMAL_ROUNDS")
            .map_or(300_000, |n| n.parse::<u64>().expect("a count"));
        let mut r = 0x2545_F491_4F6C_DD1Du64;
        let mut halves = 0;
        for i in 0..rounds {
            r ^= r << 13;
            r ^= r >> 7;
            r ^= r << 17;
            let e = (r >> 32) as i32 % 40;
            match i % 5 {
                0 => check_double(r, SCALE_MIN + ((r >> 20) % 581) as i32),
                // 1 to 20 digits with a point in or before them.
                1 => check_double(r >> (r % 64), -(e % 20)),
                2 => check_double(r >> 11, e - 20),
                3 => {
                    let x = f64::from_bits(r & !(1 << 63));
                    if x.is_finite() && x > 1e-270 && x < 1e290 {
                        let (m, e) = shortest_decimal(x);
                        check_double(m, e);
                        assert_eq!(decimal_to_double(m, e), Some(x));
                    }
                }
                // An odd 54-bit integer over 2^k: exactly between two doubles.
                _ => {
                    let k = (r % 5) as u32;
                    let odd = (r >> 10 | 1 << 53 | 1) >> k << k | 1 << k;
                    if let Some(m) = (odd >> k).checked_mul(5u64.pow(k)) {
                        halves += 1;
                        for m in [m - 1, m, m + 1] {
                            check_double(m, -(k as i32));
                        }
                    }
                }
            }
        }
        assert!(halves > 1000 || rounds < 300_000, "{halves} exact halves");
    }
}

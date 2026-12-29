//! `Math.hypot` (H36 row `Math.hypot`): a port of V8 `MathHypot`, IEEE operations only, so
//! the result has the same bits as node.
//!
//! Ported for ep9 from V8 `src/builtins/math.tq` (`MathHypot`, its general path; main at
//! f8008f466663464cf3f14474da2c8c91b1be1fcb, 2026-10-27):
//!
//! ```text
//! Copyright 2019 the V8 project authors. All rights reserved. Use of this
//! source code is governed by a BSD-style license that can be found in the
//! LICENSE file.
//! ```
//!
//! Licence text: `THIRD-PARTY-LICENSE` ("V8"). The general path normalizes by the largest
//! |value| and adds the squares with Kahan compensation. V8 also has `FastMathHypot` for up to
//! three arguments; it does the same operations in the same order, so it gives the same bits.
//! ep9 change: the caller does `ToNumber` on each argument (in order) and passes the numbers.

/// `Math.hypot(...values)` for the numbers `values` (already `ToNumber`ed): +∞ if one value is
/// ±∞, else NaN if one is NaN, else +0 if all are ±0 (also for no values), else
/// `sqrt(Σ (|v|/max)^2) * max` with Kahan summation, as V8 computes it.
#[inline(never)]
pub fn hypot_js(values: &[f64]) -> f64 {
    if let &[x, y, z] = values {
        let (a, b, c) = (x.abs(), y.abs(), z.abs());
        if a < f64::INFINITY && b < f64::INFINITY && c < f64::INFINITY {
            let max = if a > b {
                if a > c { a } else { c }
            } else if b > c {
                b
            } else {
                c
            };
            if max == 0.0 {
                return 0.0;
            }
            // Exact Kahan summation in (a, b, c) order (same operations as the loop below).
            let (n0, n1, n2) = (a / max, b / max, c / max);
            let s0 = n0 * n0;
            let s1 = n1 * n1;
            let p1 = s0 + s1;
            let comp = (p1 - s0) - s1;
            let s2 = n2 * n2 - comp;
            return (p1 + s2).sqrt() * max;
        }
    }
    let mut one_arg_is_nan = false;
    let mut max = 0.0f64;
    for &value in values {
        if value.is_nan() {
            one_arg_is_nan = true;
        } else {
            let abs_value = value.abs();
            if abs_value > max {
                max = abs_value;
            }
        }
    }
    if max == f64::INFINITY {
        return f64::INFINITY;
    } else if one_arg_is_nan {
        return f64::NAN;
    } else if max == 0.0 {
        return 0.0;
    }
    // Kahan summation, each value normalized by the largest one (no overflow).
    let mut sum = 0.0f64;
    let mut compensation = 0.0f64;
    for &value in values {
        // V8 keeps 0 for a NaN entry; there is none here.
        let n = value.abs() / max;
        let summand = n * n - compensation;
        let preliminary = sum + summand;
        compensation = (preliminary - sum) - summand;
        sum = preliminary;
    }
    sum.sqrt() * max
}

/// [`hypot_js`] of two values: the same operations but for the ones whose result is known. The larger |value| over
/// itself is 1, the first compensation is 0, and nothing reads the second one.
#[inline]
pub fn hypot2_js(x: f64, y: f64) -> f64 {
    let (x, y) = (x.abs(), y.abs());
    let (max, min) = if x > y { (x, y) } else { (y, x) };
    // (a NaN fails each compare)
    if max < f64::INFINITY && min >= 0.0 {
        if max == 0.0 {
            return 0.0;
        }
        let n = min / max;
        return (1.0 + n * n).sqrt() * max;
    }
    hypot_js(&[x, y])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hypot_of_two_has_the_same_bits() {
        let special = [
            0.0,
            -0.0,
            1.0,
            -1.0,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::MAX,
            f64::MIN_POSITIVE,
            5e-324,
            1e-310,
            1e308,
            0.1,
        ];
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let runs = if cfg!(miri) { 200 } else { 200_000 };
        let random: Vec<(f64, f64)> = (0..runs)
            .map(|i| {
                let x = f64::from_bits(next());
                // (each second pair has the same exponent, so that both values count)
                let y = f64::from_bits(next());
                let near = f64::from_bits((x.to_bits() >> 52 << 52) | (y.to_bits() << 12 >> 12));
                (x, if i % 2 == 0 { y } else { near })
            })
            .collect();
        let pairs = special.iter().flat_map(|&x| special.map(|y| (x, y)));
        for (x, y) in pairs.chain(random) {
            let (want, got) = (hypot_js(&[x, y]), hypot2_js(x, y));
            assert!(
                want.to_bits() == got.to_bits() || want.is_nan() && got.is_nan(),
                "{x} {y}: {want} {got}"
            );
        }
    }

    #[test]
    fn hypot_special_values() {
        assert_eq!(hypot_js(&[]).to_bits(), 0);
        assert_eq!(hypot_js(&[-0.0]).to_bits(), 0);
        assert_eq!(hypot_js(&[-0.0, -0.0]).to_bits(), 0);
        assert_eq!(hypot_js(&[f64::NAN, f64::NEG_INFINITY]), f64::INFINITY);
        assert!(hypot_js(&[f64::NAN, 1.0]).is_nan());
        assert_eq!(hypot_js(&[-3.0]), 3.0);
        assert_eq!(hypot_js(&[3.0, 4.0]), 5.0);
        assert_eq!(hypot_js(&[1e308, 1e308]), 1.4142135623730951e308);
        assert_eq!(hypot_js(&[5e-324, 5e-324]), 5e-324);
    }

    /// Values from node v24.22.1 (V8 13.6.233.17-node.58).
    #[test]
    fn hypot_matches_node() {
        // node -p "Math.hypot(1, 2, 3)" and so on
        assert_eq!(hypot_js(&[1.0, 2.0, 3.0]), 3.741657386773941);
        assert_eq!(hypot_js(&[0.1, 0.2, 0.3, 0.4]), 0.5477225575051662);
        assert_eq!(hypot_js(&[1.0, 1.0, 1.0]), 1.7320508075688772);
    }

    /// The unrolled 3-argument fast path produces the exact bits of the general loop.
    #[test]
    fn hypot_of_three_has_the_same_bits() {
        fn hypot_loop(values: &[f64]) -> f64 {
            let mut one_arg_is_nan = false;
            let mut max = 0.0f64;
            for &value in values {
                if value.is_nan() {
                    one_arg_is_nan = true;
                } else {
                    let abs_value = value.abs();
                    if abs_value > max {
                        max = abs_value;
                    }
                }
            }
            if max == f64::INFINITY {
                return f64::INFINITY;
            } else if one_arg_is_nan {
                return f64::NAN;
            } else if max == 0.0 {
                return 0.0;
            }
            let mut sum = 0.0f64;
            let mut compensation = 0.0f64;
            for &value in values {
                let n = value.abs() / max;
                let summand = n * n - compensation;
                let preliminary = sum + summand;
                compensation = (preliminary - sum) - summand;
                sum = preliminary;
            }
            sum.sqrt() * max
        }
        let special = [
            0.0,
            -0.0,
            1.0,
            -1.0,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::MAX,
            f64::MIN_POSITIVE,
            5e-324,
            1e308,
            0.1,
        ];
        for &x in &special {
            for &y in &special {
                for &z in &special {
                    let (want, got) = (hypot_loop(&[x, y, z]), hypot_js(&[x, y, z]));
                    assert!(
                        want.to_bits() == got.to_bits() || want.is_nan() && got.is_nan(),
                        "{x} {y} {z}: {want} {got}"
                    );
                }
            }
        }
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let runs = if cfg!(miri) { 200 } else { 50_000 };
        for i in 0..runs {
            let x = f64::from_bits(next());
            let y = f64::from_bits(next());
            let z = f64::from_bits(next());
            let near =
                |v: f64| f64::from_bits((x.to_bits() >> 52 << 52) | (v.to_bits() << 12 >> 12));
            let (y, z) = if i & 1 == 0 {
                (y, z)
            } else {
                (near(y), near(z))
            };
            let (want, got) = (hypot_loop(&[x, y, z]), hypot_js(&[x, y, z]));
            assert!(
                want.to_bits() == got.to_bits() || want.is_nan() && got.is_nan(),
                "{x} {y} {z}: {want} {got}"
            );
        }
    }
}

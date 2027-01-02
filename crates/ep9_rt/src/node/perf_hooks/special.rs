//! The functions of probability for the tests of a histogram: `erfc` and `lgamma` (FreeBSD's msun, after fdlibm:
//! `THIRD-PARTY-LICENSE`, "fdlibm"), and on them the distributions of node's `src/histogram.cc` (v24.22.1, MIT:
//! `THIRD-PARTY-LICENSE`, "Node.js").

use ep9_math::{exp, log, log1p};

/// erf below 0.84375: p and q.
const PP: [f64; 5] = [
    0.12837916709551256,
    -0.3250421072470015,
    -0.02848174957559851,
    -0.005770270296489442,
    -2.3763016656650163e-5,
];
/// (1 first)
const QQ: [f64; 6] = [
    1.0,
    0.39791722395915535,
    0.0650222499887673,
    0.005081306281875766,
    0.00013249473800432164,
    -3.960228278775368e-6,
];
/// erf from 0.84375 to 1.25.
const PA: [f64; 7] = [
    -0.0023621185607526594,
    0.41485611868374833,
    -0.3722078760357013,
    0.31834661990116175,
    -0.11089469428239668,
    0.035478304325618236,
    -0.002166375594868791,
];
/// (1 first)
const QA: [f64; 7] = [
    1.0,
    0.10642088040084423,
    0.540397917702171,
    0.07182865441419627,
    0.12617121980876164,
    0.01363708391202905,
    0.011984499846799107,
];
/// erfc from 1.25 to 1 / 0.35.
const RA: [f64; 8] = [
    -0.009864944034847148,
    -0.6938585727071818,
    -10.558626225323291,
    -62.375332450326006,
    -162.39666946257347,
    -184.60509290671104,
    -81.2874355063066,
    -9.814329344169145,
];
/// (1 first)
const SA: [f64; 9] = [
    1.0,
    19.651271667439257,
    137.65775414351904,
    434.56587747522923,
    645.3872717332679,
    429.00814002756783,
    108.63500554177944,
    6.570249770319282,
    -0.0604244152148581,
];
/// erfc from there to 28.
const RB: [f64; 7] = [
    -0.0098649429247001,
    -0.799283237680523,
    -17.757954917754752,
    -160.63638485582192,
    -637.5664433683896,
    -1025.0951316110772,
    -483.5191916086514,
];
/// (1 first)
const SB: [f64; 8] = [
    1.0,
    30.33806074348246,
    325.7925129965739,
    1536.729586084437,
    3199.8582195085955,
    2553.0504064331644,
    474.52854120695537,
    -22.44095244658582,
];
/// lgamma below 8: p and q.
const LG_P: [f64; 7] = [
    -0.07721566490153287,
    0.21498241596060885,
    0.325778796408931,
    0.14635047265246445,
    0.02664227030336386,
    0.0018402845140733772,
    3.194753265841009e-5,
];
/// (1 first)
const LG_Q: [f64; 7] = [
    1.0,
    1.3920053346762105,
    0.7219355475671381,
    0.17193386563280308,
    0.01864591917156529,
    0.0007779424963818936,
    7.326684307446256e-6,
];
/// lgamma from 8 on.
const LG_W: [f64; 7] = [
    0.4189385332046727,
    0.08333333333333297,
    -0.0027777777772877554,
    0.0007936505586430196,
    -0.00059518755745034,
    0.0008363399189962821,
    -0.0016309293409657527,
];
/// lgamma around 1: p and q.
const LG_U: [f64; 7] = [
    0.0,
    -0.07721566490153287,
    0.6328270640250934,
    1.4549225013723477,
    0.9777175279633727,
    0.22896372806469245,
    0.013381091853678766,
];
/// (1 first)
const LG_V: [f64; 6] = [
    1.0,
    2.4559779371304113,
    2.128489763798934,
    0.7692851504566728,
    0.10422264559336913,
    0.003217092422824239,
];

/// `c[0] + c[1] x + c[2] x^2 ..`
fn poly(c: &[f64], x: f64) -> f64 {
    c.iter().rev().fold(0.0, |sum, &c| c + x * sum)
}

/// 1 - erf(x).
fn erfc(x: f64) -> f64 {
    let a = x.abs();
    if x.is_nan() {
        return x;
    }
    if a < 0.84375 {
        if a < 1.387_778_780_781_445_7e-17 {
            return 1.0 - x;
        }
        let z = x * x;
        let y = poly(&PP, z) / poly(&QQ, z);
        if x < 0.25 {
            return 1.0 - (x + x * y);
        }
        return 0.5 - (x - 0.5 + x * y);
    }
    let tail = if a < 1.25 {
        let s = a - 1.0;
        1.0 - 0.845_062_911_510_467_5 - poly(&PA, s) / poly(&QA, s)
    } else if a < 28.0 {
        let s = 1.0 / (a * a);
        let part = if a < 1.0 / 0.35 {
            poly(&RA, s) / poly(&SA, s)
        } else {
            poly(&RB, s) / poly(&SB, s)
        };
        // (msun: exp(first) * exp(rest); here one exp of the sum, and its rounding error after it)
        let z = f64::from_bits(a.to_bits() & !0xffff_ffff);
        let (first, rest) = (-z * z - 0.5625, (z - a) * (z + a) + part);
        let sum = first + rest;
        let error = rest - (sum - first);
        let e = exp(sum);
        (e + e * error) / a
    } else {
        0.0
    };
    if x < 0.0 { 2.0 - tail } else { tail }
}

/// The log of the gamma function of `x` above 0. (msun has two more forms between 0.23 and 2; here the value comes from the
/// one of `x + 1`, with an error of a few units of the last place.)
fn lgamma(x: f64) -> f64 {
    if x >= 8.0 {
        let z = 1.0 / x;
        let (first, rest) = LG_W.split_first().unwrap_or((&0.0, &[]));
        let w = first + z * poly(rest, z * z);
        return (x - 0.5) * (log(x) - 1.0) + w;
    }
    if x < 2.0 {
        // lgamma(x) = lgamma(x + 1) - log(x)
        let (r, y) = if x < 0.9 {
            (-log(x), x)
        } else {
            (0.0, x - 1.0)
        };
        if y < 0.2316 {
            return r - 0.5 * y + poly(&LG_U, y) / poly(&LG_V, y);
        }
        return lgamma(y + 2.0) - log(y + 1.0) + r;
    }
    let whole = x.floor();
    let y = x - whole;
    let mut r = 0.5 * y + y * poly(&LG_P, y) / poly(&LG_Q, y);
    let mut product = 1.0;
    let mut i = 2.0;
    while i < whole {
        product *= y + i;
        i += 1.0;
    }
    if product != 1.0 {
        r += log(product);
    }
    r
}

/// The continued fraction of the incomplete beta function (Lentz's method).
fn beta_fraction(a: f64, b: f64, x: f64) -> f64 {
    let small = |v: f64| if v.abs() < 1e-30 { 1e-30 } else { v };
    let (ab, above, below) = (a + b, a + 1.0, a - 1.0);
    let mut c = 1.0;
    let mut d = 1.0 / small(1.0 - ab * x / above);
    let mut h = d;
    for m in 1..=200 {
        let m = f64::from(m);
        let m2 = 2.0 * m;
        let even = m * (b - m) * x / ((below + m2) * (a + m2));
        d = small(1.0 + even * d);
        c = small(1.0 + even / c);
        d = 1.0 / d;
        h *= d * c;
        let odd = -(a + m) * (ab + m) * x / ((a + m2) * (above + m2));
        d = small(1.0 + odd * d);
        c = small(1.0 + odd / c);
        d = 1.0 / d;
        let step = d * c;
        h *= step;
        if (step - 1.0).abs() <= 3e-12 {
            break;
        }
    }
    h
}

fn stirling(x: f64) -> f64 {
    let one = 1.0 / x;
    let two = one * one;
    one * (1.0 / 12.0
        + two * (-1.0 / 360.0 + two * (1.0 / 1260.0 + two * (-1.0 / 1680.0 + two / 1188.0))))
}

/// A beta distribution.
#[derive(Clone, Copy)]
pub(super) struct Beta {
    pub(super) a: f64,
    pub(super) b: f64,
    log_norm: f64,
    pub(super) mean: f64,
    pub(super) deviation: f64,
    skewness: f64,
    kurtosis: f64,
    log_scale: f64,
    pub(super) symmetry: f64,
    /// The form of the density for large shapes.
    large_front: bool,
    /// The form of the distribution for larger ones.
    pub(super) large: bool,
}

impl Beta {
    pub(super) fn new(a: f64, b: f64, approximate: bool) -> Beta {
        let sum = a + b;
        let mean = a / sum;
        let large_front = approximate && a >= 8.0 && b >= 8.0;
        let variance = mean * (1.0 - mean) / (sum + 1.0);
        let skewness = 2.0 * (b - a) * (sum + 1.0).sqrt() / ((sum + 2.0) * (a * b).sqrt());
        let kurtosis = 6.0 * ((a - b) * (a - b) * (sum + 1.0) - a * b * (sum + 2.0))
            / (a * b * (sum + 2.0) * (sum + 3.0));
        let (log_norm, log_scale) = if large_front {
            let scale = 0.5 * log(sum * mean * (1.0 - mean) / (2.0 * std::f64::consts::PI));
            (0.0, scale + stirling(sum) - stirling(a) - stirling(b))
        } else {
            (lgamma(sum) - lgamma(a) - lgamma(b), 0.0)
        };
        Beta {
            a,
            b,
            log_norm,
            mean,
            deviation: variance.sqrt(),
            skewness,
            kurtosis,
            log_scale,
            symmetry: (a + 1.0) / (sum + 2.0),
            large_front,
            large: approximate && a * b / sum >= 25_000.0,
        }
    }

    /// The distribution of 1 - x.
    pub(super) fn reflected(&self) -> Beta {
        Beta {
            a: self.b,
            b: self.a,
            mean: 1.0 - self.mean,
            skewness: -self.skewness,
            symmetry: 1.0 - self.symmetry,
            ..*self
        }
    }

    fn front(&self, x: f64) -> f64 {
        if x <= 0.0 || x >= 1.0 {
            return 0.0;
        }
        let (a, b, mean) = (self.a, self.b, self.mean);
        exp(if self.large_front {
            a * log1p((x - mean) / mean) + b * log1p((mean - x) / (1.0 - mean)) + self.log_scale
        } else {
            self.log_norm + a * log(x) + b * log(1.0 - x)
        })
    }

    /// The Edgeworth series around the normal distribution.
    fn large_cdf(&self, x: f64) -> (f64, f64) {
        let z = (x - self.mean) / self.deviation;
        let normal = 0.5 * erfc(-z / std::f64::consts::SQRT_2);
        if z.abs() >= 8.0 {
            return (normal, 0.0);
        }
        let (s, k) = (self.skewness, self.kurtosis);
        let z2 = z * z;
        let z3 = z2 * z;
        let density = exp(-0.5 * z2) / (2.0 * std::f64::consts::PI).sqrt();
        let more = 1.0
            + s / 6.0 * (z3 - 3.0 * z)
            + k / 24.0 * (z2 * z2 - 6.0 * z2 + 3.0)
            + s * s / 72.0 * (z3 * z3 - 15.0 * (z2 * z2) + 45.0 * z2 - 15.0);
        let front = x * (1.0 - x) * density / self.deviation * more.max(0.0);
        let less = s / 6.0 * (1.0 - z2)
            - k / 24.0 * (z3 - 3.0 * z)
            - s * s / 72.0 * (z3 * z2 - 10.0 * z3 + 15.0 * z);
        ((normal + density * less).clamp(0.0, 1.0), front)
    }

    /// The part of the distribution up to `x`, and the density there times x (1 - x).
    pub(super) fn cdf(&self, x: f64) -> (f64, f64) {
        if x <= 0.0 {
            return (0.0, 0.0);
        }
        if x >= 1.0 {
            return (1.0, 0.0);
        }
        if self.large {
            return self.large_cdf(x);
        }
        let front = self.front(x);
        let part = if x < self.symmetry {
            front * beta_fraction(self.a, self.b, x) / self.a
        } else {
            1.0 - front * beta_fraction(self.b, self.a, 1.0 - x) / self.b
        };
        (part, front)
    }
}

fn beta_cdf(a: f64, b: f64, x: f64) -> f64 {
    Beta::new(a, b, false).cdf(x).0
}

/// The standard normal distribution.
pub(super) fn normal_cdf(x: f64) -> f64 {
    0.5 * erfc(-x * std::f64::consts::SQRT_2 / 2.0)
}

/// Student's t distribution with `df` degrees of freedom.
pub(super) fn student_cdf(t: f64, df: f64) -> f64 {
    let square = t * t;
    let all = df + square;
    let half = if square < df {
        0.5 - 0.5 * beta_cdf(0.5, df / 2.0, square / all)
    } else {
        0.5 * beta_cdf(df / 2.0, 0.5, df / all)
    };
    if t >= 0.0 { 1.0 - half } else { half }
}

/// The t with `p` of Student's distribution above it. (The lower half is searched: it has all digits of a small `p`.)
pub(super) fn student_upper(p: f64, df: f64) -> f64 {
    let (mut low, mut high) = (0.0, 1.0);
    while student_cdf(-high, df) > p {
        high *= 2.0;
    }
    for _ in 0..100 {
        let middle = (low + high) / 2.0;
        if student_cdf(-middle, df) > p {
            low = middle;
        } else {
            high = middle;
        }
    }
    (low + high) / 2.0
}

/// At most `k` of `n` tries, each with the chance `p`.
pub(super) fn binomial_cdf(k: i64, n: i64, p: f64) -> f64 {
    if k < 0 {
        return 0.0;
    }
    if k >= n {
        return 1.0;
    }
    beta_cdf((n - k) as f64, (k + 1) as f64, 1.0 - p)
}

#[cfg(test)]
mod tests {
    use super::{erfc, lgamma, student_cdf};

    fn near(got: f64, want: f64) {
        let error = (got - want).abs() / want.abs().max(1e-300);
        assert!(error < 1e-13, "{got} is not {want}");
    }

    #[test]
    fn known_values() {
        near(erfc(0.1), 0.887_537_083_981_715);
        near(erfc(0.5), 0.479_500_122_186_953_5);
        near(erfc(1.0), 0.157_299_207_050_285_13);
        near(erfc(2.0), 0.004_677_734_981_047_266);
        near(erfc(5.0), 1.537_459_794_428_035e-12);
        near(erfc(-1.0), 1.842_700_792_949_715);
        near(lgamma(0.5), 0.572_364_942_924_700_1);
        near(lgamma(0.1), 2.252_712_651_734_206);
        near(lgamma(1.3), -0.108_174_809_507_860_48);
        near(lgamma(1.75), -0.084_401_121_020_485_55);
        near(lgamma(4.5), 2.453_736_570_842_442_3);
        near(lgamma(100.0), 359.134_205_369_575_4);
        assert_eq!(lgamma(1.0), 0.0);
        assert!(lgamma(2.0).abs() < 1e-16);
        near(student_cdf(1.0, 1.0), 0.75);
    }
}

//! The statistics of node's histograms: a port of `src/histogram.cc` (v24.22.1, MIT: `THIRD-PARTY-LICENSE`, "Node.js").
//! Confidence intervals, the tests that compare two histograms, and the density of `qrde` (Harrell-Davis quantiles).

use super::hdr::{Bucket, Hdr, Snapshot};
use super::special::{Beta, binomial_cdf, normal_cdf, student_cdf, student_upper};

/// The deviation of a sample (by `n - 1`), squared.
fn sample_variance(h: &Hdr) -> f64 {
    let d = h.deviation();
    let n = h.total as f64;
    d * d * n / (n - 1.0)
}

/// `[mean, lower, upper]`
pub(super) fn mean_ci(h: &Hdr, confidence: f64) -> [f64; 3] {
    let mean = h.mean();
    if h.total < 2 {
        return [mean, f64::NAN, f64::NAN];
    }
    let variance = sample_variance(h);
    if variance == 0.0 {
        return [mean; 3];
    }
    let n = h.total as f64;
    let margin = student_upper((1.0 - confidence) / 2.0, n - 1.0) * (variance / n).sqrt();
    [mean, mean - margin, mean + margin]
}

/// `[value, lower, upper]`
pub(super) fn percentile_ci(h: &Hdr, percent: f64, confidence: f64) -> [i64; 3] {
    let value = h.percentile(percent);
    let n = h.total;
    if n < 2 {
        return [value; 3];
    }
    let p = percent / 100.0;
    let tail = (1.0 - confidence) / 2.0;
    // The last rank with no more than `tail` below it, and the first one with no more than that above it.
    let (mut low, mut high) = (0, n);
    while low < high {
        let middle = low + (high - low + 1) / 2;
        if binomial_cdf(middle - 1, n, p) <= tail {
            low = middle;
        } else {
            high = middle - 1;
        }
    }
    let first = low as f64 / n as f64 * 100.0;
    (low, high) = (0, n);
    while low < high {
        let middle = low + (high - low) / 2;
        if binomial_cdf(middle - 1, n, p) >= 1.0 - tail {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    let last = low as f64 / n as f64 * 100.0;
    [value, h.percentile(first), h.percentile(last)]
}

/// The counts of both, place by place.
fn pairs<'a>(a: &'a Hdr, b: &'a Hdr) -> impl Iterator<Item = (i64, i64)> + 'a {
    let n = a.counts.len().max(b.counts.len());
    let fill = |h: &'a Hdr| h.counts.iter().copied().chain(std::iter::repeat(0));
    fill(a).zip(fill(b)).take(n)
}

/// The largest distance between the two distributions.
pub(super) fn ks_test(a: &Hdr, b: &Hdr) -> f64 {
    if a.total == 0 || b.total == 0 {
        return 0.0;
    }
    let (mut seen_a, mut seen_b, mut most) = (0i64, 0i64, 0.0f64);
    for (x, y) in pairs(a, b) {
        seen_a = seen_a.wrapping_add(x);
        seen_b = seen_b.wrapping_add(y);
        let d = seen_a as f64 / a.total as f64 - seen_b as f64 / b.total as f64;
        most = most.max(d.abs());
    }
    most
}

/// The result of `welchTest` with nothing to compare.
pub(super) const NO_WELCH: [f64; 5] = [0.0, 0.0, 1.0, 0.0, 0.0];

/// `[t, degrees of freedom, p, lower, upper]`
pub(super) fn welch_test(a: &Hdr, b: &Hdr, confidence: f64) -> [f64; 5] {
    if a.total < 2 || b.total < 2 {
        return NO_WELCH;
    }
    let (n1, n2) = (a.total as f64, b.total as f64);
    let (e1, e2) = (sample_variance(a) / n1, sample_variance(b) / n2);
    let sum = e1 + e2;
    if sum == 0.0 {
        return NO_WELCH;
    }
    let distance = a.mean() - b.mean();
    let t = distance / sum.sqrt();
    let df = (sum * sum) / (e1 * e1 / (n1 - 1.0) + e2 * e2 / (n2 - 1.0));
    let p = 2.0 * student_cdf(-t.abs(), df);
    let margin = student_upper((1.0 - confidence) / 2.0, df) * sum.sqrt();
    [t, df, p, distance - margin, distance + margin]
}

/// The pairs with the larger value in `a`, and those with two equal ones.
fn larger_and_equal(a: &Hdr, b: &Hdr) -> (f64, f64) {
    let (mut below, mut larger, mut equal) = (0i64, 0.0, 0.0);
    for (x, y) in pairs(a, b) {
        larger += x as f64 * below as f64;
        equal += x as f64 * y as f64;
        below = below.wrapping_add(y);
    }
    (larger, equal)
}

/// `[u, z, p]`
pub(super) fn mann_whitney(a: &Hdr, b: &Hdr) -> [f64; 3] {
    if a.total == 0 || b.total == 0 {
        return [0.0, 0.0, 1.0];
    }
    let (larger, equal) = larger_and_equal(a, b);
    let u = larger + 0.5 * equal;
    let (n1, n2) = (a.total as f64, b.total as f64);
    let n = n1 + n2;
    let mut ties = 0.0;
    for (x, y) in pairs(a, b) {
        let t = x.wrapping_add(y) as f64;
        if t > 1.0 {
            ties += t * t * t - t;
        }
    }
    let variance = (n1 * n2 / 12.0) * (n + 1.0 - ties / (n * (n - 1.0)));
    if variance <= 0.0 {
        return [u, 0.0, 1.0];
    }
    let z = (u - n1 * n2 / 2.0) / variance.sqrt();
    [u, z, 2.0 * normal_cdf(-z.abs())]
}

pub(super) fn cohens_d(a: &Hdr, b: &Hdr) -> f64 {
    if a.total < 2 || b.total < 2 {
        return 0.0;
    }
    let (n1, n2) = (a.total as f64, b.total as f64);
    let both = (n1 - 1.0) * sample_variance(a) + (n2 - 1.0) * sample_variance(b);
    let deviation = (both / (n1 + n2 - 2.0)).sqrt();
    if deviation == 0.0 {
        return 0.0;
    }
    (a.mean() - b.mean()) / deviation
}

pub(super) fn cliffs_d(a: &Hdr, b: &Hdr) -> f64 {
    if a.total == 0 || b.total == 0 {
        return 0.0;
    }
    let (larger, equal) = larger_and_equal(a, b);
    let all = a.total as f64 * b.total as f64;
    (larger - (all - larger - equal)) / all
}

// ---- qrde ------------------------------------------------------------------------------------------------

/// `dequantize`: which places are ranges, and not one value.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Spread {
    None,
    Hdr,
    All,
}

#[derive(Default)]
pub(super) struct Density {
    pub(super) quantiles: Vec<f64>,
    pub(super) densities: Vec<f64>,
    pub(super) corrections: usize,
}

struct Places<'a> {
    all: &'a [Bucket],
    total: f64,
    spread: Spread,
}

impl Places<'_> {
    fn is_range(&self, b: &Bucket) -> bool {
        b.count > 1
            && match self.spread {
                Spread::None => false,
                Spread::Hdr => b.size > 1.0,
                Spread::All => true,
            }
    }

    /// The ends of place `i`. The first and the last one have one half.
    fn range(&self, i: usize) -> (f64, f64) {
        let Some(b) = self.all.get(i) else {
            return (0.0, 0.0);
        };
        if !self.is_range(b) {
            return (b.value, b.value);
        }
        let half = b.size / 2.0;
        let alone = self.all.len() == 1;
        let below = if i == 0 && !alone { 0.0 } else { half };
        let above = if i + 1 == self.all.len() && !alone {
            0.0
        } else {
            half
        };
        (b.value - below, b.value + above)
    }

    fn seen(&self, i: usize) -> i64 {
        self.all.get(i).map_or(0, |b| b.seen)
    }

    /// The places that a distribution weighs: its tails outside of them have less than 2^-80.
    fn weighed(&self, beta: &Beta, reflected: &Beta) -> Option<(usize, usize)> {
        const TAIL: f64 = 8.271_806_125_530_277e-25;
        let n = self.all.len();
        let total = self.seen(n - 1);
        let (mut low, mut high) = (0, n);
        while low < high {
            let middle = low + (high - low) / 2;
            let part = beta.cdf(self.seen(middle) as f64 / self.total).0;
            if !part.is_finite() {
                return None;
            }
            if part < TAIL {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        if low == n {
            return None;
        }
        let first = low;
        high = n;
        while low < high {
            let middle = low + (high - low) / 2;
            let left = (total - self.seen(middle)) as f64 / self.total;
            let part = reflected.cdf(left).0;
            if !part.is_finite() {
                return None;
            }
            if part > TAIL {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        (low < n).then_some((first, low + 1))
    }

    fn first_with(&self, seen: f64) -> usize {
        self.all.partition_point(|b| (b.seen as f64) < seen)
    }

    /// The Harrell-Davis quantile at `p`.
    fn quantile(&self, p: f64) -> f64 {
        let n = self.total;
        let beta = Beta::new((n + 1.0) * p, (n + 1.0) * (1.0 - p), true);
        let reflected = beta.reflected();
        let len = self.all.len();
        let (mut begin, mut end) = (0, len);
        if beta.large {
            let low = (beta.mean - 12.0 * beta.deviation).max(0.0);
            let high = (beta.mean + 12.0 * beta.deviation).min(1.0);
            begin = self.first_with(low * n);
            end = (self.first_with(high * n).max(begin) + 1).min(len);
        } else if len >= 512
            && let Some(found) = self.weighed(&beta, &reflected)
        {
            (begin, end) = found;
        }
        let mut last_seen = if begin == 0 { 0 } else { self.seen(begin - 1) };
        let (mut last_cdf, mut last_front) = (0.0, 0.0);
        if last_seen != 0 {
            let (cdf, front) = beta.cdf(last_seen as f64 / n);
            if cdf.is_finite() && front.is_finite() {
                last_cdf = cdf.clamp(0.0, 1.0);
                last_front = front;
            } else {
                (begin, end, last_seen) = (0, len, 0);
            }
        }
        let total = self.seen(len - 1);
        let mut sum = self.range(0).0 * last_cdf;
        // What is above the last place, once the upper half is reached: small weights there keep their digits.
        let mut above: Option<f64> = None;
        let places = self.all.iter().enumerate().take(end).skip(begin);
        for (i, b) in places {
            let u0 = last_seen as f64 / n;
            let u1 = b.seen as f64 / n;
            let (mass, front) = if u1 <= beta.symmetry {
                let (cdf, front) = beta.cdf(u1);
                let cdf = clamp(cdf, last_cdf, 1.0);
                let mass = cdf - last_cdf;
                last_cdf = cdf;
                (mass, front)
            } else {
                let (rest, front) = reflected.cdf((total - b.seen) as f64 / n);
                let most = above.unwrap_or(1.0 - last_cdf);
                let rest = clamp(rest, 0.0, most);
                above = Some(rest);
                (most - rest, front)
            };
            if self.is_range(b) {
                // (I_x(a + 1, b) = I_x(a, b) - front / a: the moment needs no second distribution)
                let shapes = beta.a + beta.b;
                let width = b.count as f64 / n;
                let moment = (beta.a / shapes - u0) * mass - (front - last_front) / shapes;
                let moment = clamp(moment, 0.0, width * mass);
                let (low, high) = self.range(i);
                sum += low * mass + (high - low) * moment / width;
            } else {
                sum += b.value * mass;
            }
            last_front = front;
            last_seen = b.seen;
        }
        let rest = above.unwrap_or(1.0 - last_cdf);
        sum + self.range(len - 1).1 * clamp(rest, 0.0, 1.0)
    }
}

/// `f64::clamp` for limits that a rounding can bring out of order.
fn clamp(v: f64, low: f64, high: f64) -> f64 {
    if v < low {
        low
    } else if v > high {
        high
    } else {
        v
    }
}

/// The quantiles at `probabilities` (from 0 to 1, going up), and the densities between them.
pub(super) fn qrde(snapshot: &Snapshot, probabilities: &[f64], spread: Spread) -> Density {
    let mut out = Density::default();
    let Some(last) = snapshot.buckets.len().checked_sub(1) else {
        return out;
    };
    let places = Places {
        all: &snapshot.buckets,
        total: snapshot.total as f64,
        spread,
    };
    let (low, high) = (places.range(0).0, places.range(last).1);
    let mut before = low;
    out.quantiles.push(low);
    for &p in probabilities
        .iter()
        .skip(1)
        .take(probabilities.len().saturating_sub(2))
    {
        let mut v = clamp(places.quantile(p), low, high);
        if v < before {
            v = before;
            out.corrections += 1;
        }
        out.quantiles.push(v);
        before = v;
    }
    out.quantiles.push(high);
    for (q, p) in out.quantiles.windows(2).zip(probabilities.windows(2)) {
        let (&[q0, q1], &[p0, p1]) = (q, p) else {
            continue;
        };
        let width = q1 - q0;
        out.densities.push(if width == 0.0 {
            f64::INFINITY
        } else {
            (p1 - p0) / width
        });
    }
    out
}

//! The counts of a histogram: HdrHistogram's form, in Rust, with what node adds to it (`src/histogram.h`, v24.22.1, MIT:
//! `THIRD-PARTY-LICENSE`, "Node.js").
//!
//! ```text
//!  value ─► its highest bits (`figures` decimal digits of them) ─► one place of `counts`
//!    places 0 ..          one for each unit
//!    each next half       2, 4, 8 .. units to a place
//! ```
//!
//! A place stands for the values from [`Hdr::lowest_of`] to [`Hdr::highest_of`]. No JS value is in here, and a histogram can
//! be in the hands of more than one thread ([`Shared`]).

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use ep9_math::{exp, log};

pub(super) struct Hdr {
    pub(super) lowest: i64,
    pub(super) highest: i64,
    pub(super) figures: u32,
    /// The bits that no place shows: the values of one unit.
    unit: u32,
    /// log2 of the places of a half.
    half_bits: u32,
    mask: i64,
    /// How many places there are.
    pub(super) places: usize,
    /// The counts up to the highest place that had one: the rest (350 KB for the usual options) is not in memory.
    pub(super) counts: Vec<i64>,
    /// No place from here on has a count.
    used: usize,
    pub(super) total: i64,
    pub(super) min: i64,
    pub(super) max: i64,
    /// Only for `export()`.
    pub(super) ratio: f64,
}

impl Hdr {
    /// None: these options make no histogram.
    pub(super) fn new(lowest: i64, highest: i64, figures: u32) -> Option<Hdr> {
        if lowest < 1 || !(1..=5).contains(&figures) || lowest.checked_mul(2)? > highest {
            return None;
        }
        let single = 2 * 10i64.pow(figures);
        let count_bits = (64 - (single - 1).leading_zeros()).max(1);
        let half_bits = count_bits - 1;
        let unit = lowest.ilog2();
        if unit + half_bits > 61 {
            return None;
        }
        let count = 1i64 << count_bits;
        let mut buckets = 1usize;
        let mut end = count << unit;
        while end <= highest {
            buckets += 1;
            if end > i64::MAX / 2 {
                break;
            }
            end <<= 1;
        }
        Some(Hdr {
            lowest,
            highest,
            figures,
            unit,
            half_bits,
            mask: (count - 1) << unit,
            places: (buckets + 1) << half_bits,
            counts: Vec::new(),
            used: 0,
            total: 0,
            min: i64::MAX,
            max: 0,
            ratio: 1.0,
        })
    }

    /// The most memory that the counts can take.
    pub(super) fn weight(&self) -> usize {
        self.places * size_of::<i64>()
    }

    /// The count of the place `i`; None: there is no such place.
    #[inline]
    pub(super) fn count_mut(&mut self, i: usize) -> Option<&mut i64> {
        if i >= self.counts.len() {
            self.grow(i);
        }
        self.counts.get_mut(i)
    }

    #[cold]
    #[inline(never)]
    fn grow(&mut self, i: usize) {
        if i < self.places {
            let len = (i + 1).next_power_of_two().clamp(64, self.places.max(64));
            self.counts.reserve_exact(len - self.counts.len());
            self.counts.resize(len.min(self.places), 0);
        }
    }

    /// The bits below the place of `v`, and its highest bits. `v` is not negative.
    #[inline]
    fn split(&self, v: i64) -> (u32, i64) {
        let top = 64 - (v | self.mask).leading_zeros();
        let shift = top - self.half_bits - 1;
        (shift, v >> shift)
    }

    /// The place of `v`, which can be behind the last one.
    #[inline]
    fn place(&self, v: i64) -> usize {
        let (shift, high) = self.split(v);
        // (`high` has a 1 at its top from the second half on)
        (((shift - self.unit) as usize) << self.half_bits) + high as usize
    }

    /// The lowest value of place `i`.
    #[inline]
    pub(super) fn value_at(&self, i: usize) -> i64 {
        let half = 1usize << self.half_bits;
        let (bucket, high) = match i >> self.half_bits {
            0 => (0, i),
            n => (n - 1, (i & (half - 1)) + half),
        };
        (high as i64) << (bucket as u32 + self.unit)
    }

    /// How many values are at the place of `v`.
    pub(super) fn size_of(&self, v: i64) -> i64 {
        1 << self.split(v).0
    }

    fn lowest_of(&self, v: i64) -> i64 {
        let (shift, high) = self.split(v);
        high << shift
    }

    fn highest_of(&self, v: i64) -> i64 {
        // (the last place ends at the last i64)
        self.lowest_of(v)
            .wrapping_add(self.size_of(v))
            .wrapping_sub(1)
    }

    pub(super) fn middle_of(&self, v: i64) -> i64 {
        self.lowest_of(v) + (self.size_of(v) >> 1)
    }

    /// False: the value has no place.
    #[inline]
    pub(super) fn record(&mut self, v: i64, n: i64) -> bool {
        if v < 0 || v > self.highest {
            return false;
        }
        let i = self.place(v);
        let Some(count) = self.count_mut(i) else {
            return false;
        };
        *count = count.wrapping_add(n);
        self.used = self.used.max(i + 1);
        self.total = self.total.wrapping_add(n);
        if v < self.min && v != 0 {
            self.min = v;
        }
        self.max = self.max.max(v);
        true
    }

    /// `v`, and each value below it in steps of `step` down to one step: the calls that waited behind `v`.
    fn record_corrected(&mut self, v: i64, step: i64) -> bool {
        if !self.record(v, 1) {
            return false;
        }
        let mut missing = v - step;
        while step > 0 && missing >= step {
            if !self.record(missing, 1) {
                return false;
            }
            missing -= step;
        }
        true
    }

    /// The places with a count: the lowest value of each, and its count.
    pub(super) fn recorded(&self) -> impl Iterator<Item = (i64, i64)> + '_ {
        let places = self.counts.iter().take(self.used).enumerate();
        (places.filter(|&(_, &n)| n != 0)).map(|(i, &n)| (self.value_at(i), n))
    }

    /// After a write to `counts` itself: the numbers that follow from them.
    pub(super) fn recount(&mut self) {
        let first = self.counts.iter().skip(1).position(|&n| n > 0);
        let last = self.counts.iter().rposition(|&n| n > 0);
        self.total = self.counts.iter().filter(|&&n| n > 0).sum();
        self.min = first.map_or(i64::MAX, |i| self.value_at(i + 1));
        self.max = last.map_or(0, |i| self.highest_of(self.value_at(i)));
        self.find_used();
    }

    pub(super) fn find_used(&mut self) {
        let last = self.counts.iter().rposition(|&n| n != 0);
        self.used = last.map_or(0, |i| i + 1);
    }

    pub(super) fn reset(&mut self) {
        self.counts.iter_mut().take(self.used).for_each(|n| *n = 0);
        self.used = 0;
        self.total = 0;
        self.min = i64::MAX;
        self.max = 0;
    }

    /// Adds the counts of `from`. Gives how many had no place here.
    fn add(&mut self, from: &Hdr) -> i64 {
        let mut dropped = 0;
        for (v, n) in from.recorded() {
            if !self.record(v, n) {
                dropped += n;
            }
        }
        dropped
    }

    pub(super) fn min(&self) -> i64 {
        if self.counts.first().is_some_and(|&n| n > 0) {
            return 0;
        }
        match self.min {
            i64::MAX => i64::MAX,
            min => self.lowest_of(min),
        }
    }

    pub(super) fn max(&self) -> i64 {
        match self.max {
            0 => 0,
            max => self.highest_of(max),
        }
    }

    pub(super) fn mean(&self) -> f64 {
        let mut sum = 0i64;
        for (v, n) in self.recorded() {
            sum = sum.wrapping_add(n.wrapping_mul(self.middle_of(v)));
        }
        sum as f64 / self.total as f64
    }

    pub(super) fn deviation(&self) -> f64 {
        let mean = self.mean();
        let mut sum = 0.0;
        for (v, n) in self.recorded() {
            let d = self.middle_of(v) as f64 - mean;
            sum += d * d * n as f64;
        }
        (sum / self.total as f64).sqrt()
    }

    /// The sums of the squares and of the powers `n` of the distances from the mean, each by the count of values.
    fn moments(&self, power: fn(f64, f64) -> f64) -> (f64, f64) {
        let mean = self.mean();
        let (mut squares, mut others) = (0.0, 0.0);
        for (v, n) in self.recorded() {
            let d = self.middle_of(v) as f64 - mean;
            squares += n as f64 * (d * d);
            others += power(n as f64, d);
        }
        let total = self.total as f64;
        (squares / total, others / total)
    }

    pub(super) fn skewness(&self) -> f64 {
        if self.total < 3 {
            return 0.0;
        }
        let (squares, cubes) = self.moments(|n, d| n * (d * d) * d);
        if squares == 0.0 {
            return 0.0;
        }
        cubes / (squares * squares.sqrt())
    }

    pub(super) fn kurtosis(&self) -> f64 {
        if self.total < 4 {
            return 0.0;
        }
        let (squares, fourths) = self.moments(|n, d| n * (d * d) * (d * d));
        if squares == 0.0 {
            return 0.0;
        }
        fourths / (squares * squares) - 3.0
    }

    /// The part of the values that are not above `v`.
    pub(super) fn cdf(&self, v: i64) -> f64 {
        if self.total == 0 {
            return 0.0;
        }
        let end = self.place(v.max(0));
        if end >= self.used {
            return 1.0;
        }
        let below: i64 = self.counts.iter().take(end + 1).sum();
        below as f64 / self.total as f64
    }

    pub(super) fn count_at(&self, v: i64) -> i64 {
        if v < 0 {
            return 0;
        }
        self.counts.get(self.place(v)).copied().unwrap_or(0)
    }

    /// The value below which `percent` of the values are.
    pub(super) fn percentile(&self, percent: f64) -> i64 {
        let want = self.rank(percent);
        let mut seen = 0i64;
        for (v, n) in self.recorded() {
            seen = seen.wrapping_add(n);
            if seen >= want {
                return self.highest_of(v);
            }
        }
        self.highest_of(0)
    }

    fn rank(&self, percent: f64) -> i64 {
        let n = percent.min(100.0) / 100.0 * self.total as f64 + 0.5;
        (n as i64).max(1)
    }

    /// The values of `percents`, which go up. (With no value node gives the 1 that it counts with.)
    pub(super) fn percentiles_at(&self, percents: &[f64]) -> Vec<i64> {
        let wants = percents.iter().map(|&p| self.rank(p));
        let mut recorded = self.recorded();
        let (mut seen, mut value) = (0i64, None);
        wants
            .map(|want| {
                while seen < want {
                    let Some((v, n)) = recorded.next() else {
                        break;
                    };
                    seen = seen.wrapping_add(n);
                    value = Some(self.highest_of(v));
                }
                value.unwrap_or(want)
            })
            .collect()
    }

    /// The values at 0, 50, 75, 87.5 .. percent, and at 100.
    pub(super) fn percentiles(&self) -> Vec<(f64, i64)> {
        let mut out = Vec::new();
        let (mut seen, mut next, mut value) = (0i64, 0.0, 0);
        for (v, n) in self.recorded() {
            seen = seen.wrapping_add(n);
            value = v;
            let now = 100.0 * seen as f64 / self.total as f64;
            while next <= now {
                out.push((next, v));
                if seen >= self.total {
                    break;
                }
                let halves = (log(100.0 / (100.0 - next)) / log(2.0)) as u32 + 1;
                next += 100.0 / (1u64 << halves.min(60)) as f64;
            }
            if seen >= self.total {
                break;
            }
        }
        out.push((100.0, value));
        out
    }

    /// The counts up to each level: `first`, then what `next` makes of it. `f` gets the value that reached the level. It
    /// says whether to go on.
    pub(super) fn steps<E>(
        &self,
        first: i64,
        next: impl Fn(i64) -> i64,
        mut f: impl FnMut(i64, i64) -> Result<(), E>,
    ) -> Result<(), E> {
        // (`at`: the places that are read)
        let (mut at, mut value, mut seen) = (0, 0, 0i64);
        let mut level = first;
        let mut low = self.lowest_of(level);
        loop {
            let more = at <= self.places && self.value_at(at) > low;
            if seen >= self.total && !more {
                return Ok(());
            }
            let mut added = 0i64;
            while value < low {
                if at >= self.places {
                    return f(value, added);
                }
                let n = self.counts.get(at).copied().unwrap_or(0);
                value = self.value_at(at);
                at += 1;
                added = added.wrapping_add(n);
                seen = seen.wrapping_add(n);
            }
            f(value, added)?;
            level = next(level);
            low = self.lowest_of(level);
        }
    }
}

// ---- node's histogram ------------------------------------------------------------------------------------

/// What `createHistogram` takes.
#[derive(Clone, Copy)]
pub(super) struct HistScale {
    pub(super) lowest: i64,
    pub(super) highest: i64,
    pub(super) figures: u32,
    pub(super) half_life: f64,
    pub(super) threshold: i64,
}

/// The moving averages, which `halfLife` turns on.
#[derive(Clone, Copy, Default)]
pub(super) struct Ewma {
    /// 0: off.
    pub(super) alpha: f64,
    pub(super) threshold: i64,
    pub(super) mean: f64,
    pub(super) variance: f64,
    pub(super) errors: f64,
    pub(super) started: bool,
}

impl Ewma {
    fn add(&mut self, v: f64) {
        if self.alpha <= 0.0 {
            return;
        }
        let over = if v > self.threshold as f64 { 1.0 } else { 0.0 };
        if !self.started {
            self.mean = v;
            self.variance = 0.0;
            self.started = true;
            if self.threshold > 0 {
                self.errors = over;
            }
            return;
        }
        let d = v - self.mean;
        self.mean += self.alpha * d;
        self.variance = (1.0 - self.alpha) * (self.variance + self.alpha * d * d);
        if self.threshold > 0 {
            self.errors += self.alpha * (over - self.errors);
        }
    }
}

/// A place with a count, for `qrde`.
pub(super) struct Bucket {
    pub(super) value: f64,
    /// How many values the place stands for.
    pub(super) size: f64,
    pub(super) count: i64,
    /// The count of this place and of all below it.
    pub(super) seen: i64,
}

#[derive(Default)]
pub(super) struct Snapshot {
    pub(super) total: i64,
    pub(super) buckets: Vec<Bucket>,
}

pub(super) struct Hist {
    pub(super) hdr: Hdr,
    pub(super) exceeds: u64,
    last: Option<Instant>,
    pub(super) ewma: Ewma,
    /// The places for `qrde({ cache: true })`, until the next write.
    snapshot: Option<Arc<Snapshot>>,
}

/// A histogram: of one object, or of more in other threads after a `postMessage`.
pub(crate) type Shared = Arc<Mutex<Hist>>;

pub(super) fn open(h: &Shared) -> MutexGuard<'_, Hist> {
    h.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Both histograms, in an order that is the same for each thread. None: they are one.
pub(super) fn open_both<'a>(
    a: &'a Shared,
    b: &'a Shared,
) -> Option<(MutexGuard<'a, Hist>, MutexGuard<'a, Hist>)> {
    if Arc::ptr_eq(a, b) {
        return None;
    }
    if Arc::as_ptr(a) < Arc::as_ptr(b) {
        let a = open(a);
        return Some((a, open(b)));
    }
    let b = open(b);
    Some((open(a), b))
}

impl Hist {
    pub(super) fn new(o: HistScale) -> Option<Hist> {
        let mut ewma = Ewma {
            threshold: o.threshold,
            ..Ewma::default()
        };
        if o.half_life > 0.0 {
            ewma.alpha = 1.0 - exp(-log(2.0) / o.half_life);
        }
        Some(Hist {
            hdr: Hdr::new(o.lowest, o.highest, o.figures)?,
            exceeds: 0,
            last: None,
            ewma,
            snapshot: None,
        })
    }

    pub(super) fn shared(self) -> Shared {
        Arc::new(Mutex::new(self))
    }

    fn wrote(&mut self, v: i64, has_place: bool) {
        if has_place {
            self.snapshot = None;
            self.ewma.add(v as f64);
        } else {
            self.exceeds += 1;
        }
    }

    #[inline]
    pub(super) fn record(&mut self, v: i64) {
        let has_place = self.hdr.record(v, 1);
        self.wrote(v, has_place);
    }

    pub(super) fn record_corrected(&mut self, v: i64, step: i64) {
        let has_place = self.hdr.record_corrected(v, step);
        self.wrote(v, has_place);
    }

    /// The time since the last call, in ns. The first call has none.
    pub(super) fn record_delta(&mut self) {
        let now = Instant::now();
        if let Some(last) = self.last.replace(now) {
            let ns = now.saturating_duration_since(last).as_nanos();
            self.record(i64::try_from(ns).unwrap_or(i64::MAX));
        }
    }

    pub(super) fn reset(&mut self) {
        self.hdr.reset();
        self.snapshot = None;
        self.exceeds = 0;
        self.last = None;
        self.ewma = Ewma {
            alpha: self.ewma.alpha,
            threshold: self.ewma.threshold,
            ..Ewma::default()
        };
    }

    pub(super) fn add(&mut self, other: &Hist) {
        self.exceeds += other.exceeds;
        self.last = self.last.max(other.last);
        self.hdr.add(&other.hdr);
        self.snapshot = None;
    }

    /// `h.add(h)`.
    pub(super) fn double(&mut self) {
        self.exceeds *= 2;
        self.hdr
            .counts
            .iter_mut()
            .for_each(|n| *n = n.wrapping_mul(2));
        self.hdr.total = self.hdr.total.wrapping_mul(2);
        self.snapshot = None;
    }

    pub(super) fn subtract_self(&mut self) {
        self.hdr.reset();
        self.snapshot = None;
        self.exceeds = 0;
    }

    pub(super) fn subtract(&mut self, other: &Hist) {
        let others = other.hdr.counts.iter().chain(std::iter::repeat(&0));
        for (n, &less) in self.hdr.counts.iter_mut().zip(others) {
            *n = n.saturating_sub(less).max(0);
        }
        self.hdr.recount();
        self.snapshot = None;
        self.exceeds = self.exceeds.saturating_sub(other.exceeds);
    }

    /// The places with a count. With `keep` they stay for the next call.
    pub(super) fn places(&mut self, keep: bool) -> Arc<Snapshot> {
        if keep && let Some(made) = &self.snapshot {
            return Arc::clone(made);
        }
        let mut seen = 0i64;
        let buckets = self.hdr.recorded().map(|(v, count)| {
            seen = seen.wrapping_add(count);
            Bucket {
                value: self.hdr.middle_of(v) as f64,
                size: self.hdr.size_of(v) as f64,
                count,
                seen,
            }
        });
        let made = Arc::new(Snapshot {
            total: self.hdr.total,
            buckets: buckets.collect(),
        });
        if keep {
            self.snapshot = Some(Arc::clone(&made));
        }
        made
    }
}

// ---- the window ------------------------------------------------------------------------------------------

/// The last `chunks` parts of a stream of values: each part is a histogram, and the oldest one is used again.
pub(super) struct Window {
    options: HistScale,
    /// The number of a part, and its histogram.
    chunks: Vec<(u64, Option<Hist>)>,
    by_time: bool,
    /// The values of a part, or its time in ns.
    rotate_at: u64,
    start: Instant,
    current: u64,
    in_current: u64,
}

/// The number of a part with nothing in it.
const NONE: u64 = u64::MAX;

impl Window {
    /// None: these options make no histogram.
    pub(super) fn new(
        options: HistScale,
        chunks: usize,
        by_time: bool,
        rotate_at: u64,
    ) -> Option<Window> {
        let first = Hist::new(options)?;
        let mut all: Vec<_> = (0..chunks).map(|_| (NONE, None)).collect();
        if let Some(place) = all.first_mut() {
            place.1 = Some(first);
        }
        Some(Window {
            options,
            chunks: all,
            by_time,
            rotate_at,
            start: Instant::now(),
            current: 0,
            in_current: 0,
        })
    }

    fn part_now(&self) -> u64 {
        if self.by_time {
            let ns = self.start.elapsed().as_nanos() / u128::from(self.rotate_at);
            return u64::try_from(ns).unwrap_or(NONE - 1);
        }
        self.current
    }

    /// The memory of the histograms.
    pub(super) fn weight(&self) -> usize {
        let made = self.chunks.iter().filter_map(|(_, h)| h.as_ref());
        made.map(|h| h.hdr.weight()).sum()
    }

    pub(super) fn record(&mut self, v: i64) {
        if !self.by_time && self.in_current == self.rotate_at {
            self.current += 1;
            self.in_current = 0;
        }
        let part = self.part_now();
        let at = part as usize % self.chunks.len().max(1);
        let Some((number, place)) = self.chunks.get_mut(at) else {
            return;
        };
        if place.is_none() {
            *place = Hist::new(self.options);
        }
        let Some(h) = place else {
            return;
        };
        if *number != part {
            h.reset();
            *number = part;
        }
        h.record(v);
        self.in_current += 1;
    }

    /// One histogram with all that is in the window.
    pub(super) fn snapshot(&self) -> Option<Hist> {
        let mut all = Hist::new(self.options)?;
        let part = self.part_now();
        for (number, h) in &self.chunks {
            let is_in = *number <= part && part - number < self.chunks.len() as u64;
            if let Some(h) = h
                && is_in
            {
                all.add(h);
            }
        }
        Some(all)
    }

    pub(super) fn reset(&mut self) {
        self.chunks
            .iter_mut()
            .for_each(|(number, _)| *number = NONE);
        self.start = Instant::now();
        self.current = 0;
        self.in_current = 0;
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// The counts take memory when the values come, and a place with no memory has the count 0.
    #[test]
    fn a_histogram_grows_with_its_values() {
        let mut h = Hdr::new(1, (1 << 53) - 1, 3).unwrap();
        assert_eq!((h.places, h.counts.capacity()), (44 * 1024, 0));
        assert_eq!((h.min(), h.max(), h.count_at(5)), (i64::MAX, 0, 0));
        assert!(h.record(5, 2));
        assert_eq!(h.counts.len(), 64);
        assert!(h.record(1_000_000, 1));
        assert_eq!(h.counts.len(), 16384);
        assert!(h.record((1 << 53) - 1, 1));
        assert_eq!(h.counts.len(), h.places);
        assert!(!h.record(1 << 53, 1) && !h.record(-1, 1));
        assert_eq!((h.total, h.used), (4, h.places));
        assert_eq!(h.recorded().map(|(_, n)| n).collect::<Vec<_>>(), [2, 1, 1]);

        // A small one: the last place is no power of 2 away.
        let mut h = Hdr::new(1, 2, 1).unwrap();
        assert!(h.record(2, 1) && h.counts.len() <= h.places, "{}", h.places);
        assert!(h.count_mut(h.places).is_none());
    }
}

//! The local time zone offsets that `Cx::local_tz_offset_ms` asked for last.
//!
//! The zone lookup of the C runtime is slow (on macOS each call reads TZ and asks for a change of
//! the system zone), and a program asks for the fields of one date many times, or for many dates
//! that are near to each other. So `local_tz_offset_ms` keeps two things for the thread: its
//! answers per whole second, and ranges of time with one offset ([`Ranges`]):
//!
//! ```text
//! a UTC time in the range of the last answer ──────────────> its offset
//! (second of t, is_utc) ─ in the table ─────────────────────> the offset
//!                       └ not there ─> LocalTZA, which needs the offset at 1 (UTC) or 4 (local)
//!                                      UTC seconds: a range has the second -> its offset
//!                                                   else -> ep9_platform, a new or longer range
//! the clock is in another second (2^30 ns) than at the last read, or REFRESH answers were
//! given -> all is forgotten, so a program sees a new system zone
//! ```

use core::cell::{Cell, RefCell};

use ep9_platform::time::{local_offset_ms, local_offset_ms_by, utc_offset_secs, zone_is_custom};

/// The entries of an [`OffsetTable`], a power of 2.
const OFFSETS: usize = 64;

/// The key of an empty entry (no time value in the Date range has it).
const EMPTY: i64 = i64::MIN;

/// The largest magnitude of a time with an entry: the Date range (§21.4.1.1) and two days, for
/// a local time and the days around it. Each quotient by 1000 is below 2^43, where an f64 keeps
/// it apart from the next integer, so the second of `t` alone gives the platform's answer.
const MAX_MS: u64 = 8_640_000_000_000_000 + 2 * 86_400_000;

/// The answers before the zone is asked for again, for a program that never reads the clock: some
/// milliseconds of a program that does nothing else.
pub(crate) const REFRESH: u32 = 1 << 17;

/// The offsets that `ep9_platform::time::local_offset_ms` gave for some seconds, direct mapped,
/// and the ranges.
struct OffsetTable {
    /// The clock (in units of 2^30 ns) at the last read.
    clock: Cell<i64>,
    /// The answers that may still come from here; 0: forget all first.
    left: Cell<u32>,
    /// UTC times around the last one that all have one offset: the first and the last time and the
    /// offset, in milliseconds.
    window: Cell<(f64, f64, f64)>,
    /// (2 x second + is_utc, the offset in milliseconds).
    entries: [Cell<(i64, i32)>; OFFSETS],
    ranges: RefCell<Ranges>,
    /// `zone_is_custom` at the last [`OffsetTable::forget`]: then no range is made.
    custom: Cell<bool>,
    /// How many times all was forgotten.
    forgotten: Cell<u64>,
}

/// No time is between its two ends.
const NO_WINDOW: (f64, f64, f64) = (1.0, 0.0, 0.0);

thread_local! {
    static TABLE: OffsetTable = const {
        OffsetTable {
            clock: Cell::new(0),
            left: Cell::new(0),
            window: Cell::new(NO_WINDOW),
            entries: [const { Cell::new((EMPTY, 0)) }; OFFSETS],
            ranges: RefCell::new(Ranges::new()),
            custom: Cell::new(false),
            forgotten: Cell::new(0),
        }
    };
}

impl OffsetTable {
    /// The clock is at `ns`.
    fn note_clock(&self, ns: i128) {
        let now = (ns >> 30) as i64;
        if self.clock.replace(now) != now {
            self.left.set(0);
        }
    }

    #[cold]
    #[inline(never)]
    fn forget(&self) {
        self.entries.iter().for_each(|e| e.set((EMPTY, 0)));
        self.ranges.borrow_mut().clear();
        self.window.set(NO_WINDOW);
        self.custom.set(zone_is_custom());
        self.forgotten.set(self.forgotten.get() + 1);
        self.left.set(REFRESH);
    }

    /// `ep9_platform::time::local_offset_ms(t_ms, is_utc)`.
    #[inline]
    fn offset_ms(&self, t_ms: f64, is_utc: bool) -> f64 {
        let left = self.left.get();
        let (first, last, offset) = self.window.get();
        // (false for NaN)
        if is_utc && first <= t_ms && t_ms <= last && left != 0 {
            self.left.set(left - 1);
            return offset;
        }
        self.look_up(t_ms, is_utc)
    }

    /// [`Self::offset_ms`] of a local time, or of a time that is not in the last range.
    #[inline(never)]
    fn look_up(&self, t_ms: f64, is_utc: bool) -> f64 {
        let ms = t_ms as i64;
        // (NaN, a fraction and a time past the range have no entry)
        if ms as f64 != t_ms || ms.unsigned_abs() > MAX_MS {
            return local_offset_ms(t_ms, is_utc);
        }
        if self.left.get() == 0 {
            self.forget();
        }
        self.left.set(self.left.get() - 1);
        let s = ms.div_euclid(1000);
        let key = s * 2 + i64::from(is_utc);
        // The high bits of a multiplicative hash: the seconds of a program are often a whole
        // number of days apart.
        let i = ((key as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32) as usize % OFFSETS;
        let (k, offset) = self.entries[i].get();
        if k == key {
            let offset = f64::from(offset);
            if is_utc {
                self.set_window(s, s, offset);
            }
            return offset;
        }
        let offset = if self.custom.get() {
            local_offset_ms(t_ms, is_utc)
        } else {
            local_offset_ms_by(t_ms, is_utc, |s| {
                self.ranges.borrow_mut().offset(s, &utc_offset_secs)
            })
        };
        if f64::from(offset as i32) == offset {
            self.entries[i].set((key, offset as i32));
        }
        if is_utc {
            let r = self.ranges.borrow().last();
            if r.has(s) {
                self.set_window(r.first, r.last, offset);
            } else {
                self.set_window(s, s, offset);
            }
        }
        offset
    }

    /// Each time in the seconds `first..=last` has the offset `offset` (in milliseconds).
    fn set_window(&self, first: i64, last: i64, offset: f64) {
        let last = (last * 1000 + 999) as f64;
        self.window.set(((first * 1000) as f64, last, offset));
    }
}

/// The clock was read: `ns` since the epoch.
pub(crate) fn note_clock(ns: i128) {
    TABLE.with(|t| t.note_clock(ns));
}

/// `ep9_platform::time::local_offset_ms(t_ms, is_utc)`, from the table of the thread if it has
/// the second of `t_ms`.
pub(crate) fn offset_ms(t_ms: f64, is_utc: bool) -> f64 {
    TABLE.with(|t| t.offset_ms(t_ms, is_utc))
}

/// Forgets every answer: the next one asks the system.
pub(crate) fn forget() {
    TABLE.with(OffsetTable::forget);
}

/// How many times the table of the thread was made new: while the number stays, each answer of
/// [`offset_ms`] for a whole number of milliseconds is about the zone that the system had then.
pub(crate) fn epoch() -> u64 {
    TABLE.with(|t| t.forgotten.get())
}

// ---- ranges of one offset ------------------------------------------------------------------

/// The ranges of a [`Ranges`]: 16 years of a zone with two changes per year.
const RANGES: usize = 32;

/// Two seconds that are at most this far apart (36.4 hours) and have one offset have that offset at
/// every second between them. In the tz database (2026f, with and without the older data of its
/// file `backzone`, which some systems build in) the shortest time that a zone leaves an offset and
/// comes back to it is 3 days and 23.7 hours (Africa/Freetown in September 1939, `backzone`), then 6
/// days and 23 hours (Brazil in October 2000, Gaza from 2040 on). A test reads the zone files of the
/// system for it. V8 takes 19 days (`kDefaultDSTDeltaInSec`), which is wrong for these zones. A
/// zone of the user's own (`zone_is_custom`) has no ranges.
const STEP: i64 = 1 << 17;

/// The UTC seconds `first..=last`, which all have the offset `offset` (in seconds). `first_known`
/// and `last_known`: the second before `first`, or after `last`, has another offset or none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Range {
    first: i64,
    last: i64,
    offset: i64,
    first_known: bool,
    last_known: bool,
}

impl Range {
    /// A second that no time value has.
    const NONE: Range = Range::one(i64::MIN / 1000, 0);

    /// The second `s` alone.
    const fn one(s: i64, offset: i64) -> Range {
        Range {
            first: s,
            last: s,
            offset,
            first_known: false,
            last_known: false,
        }
    }

    #[inline]
    fn has(&self, s: i64) -> bool {
        self.first <= s && s <= self.last
    }
}

/// Some ranges of time with one offset each, as V8's `DateCache` keeps them: a second near a range
/// moves the end of that range by [`STEP`] with one ask, so dates in order cost one ask per 36
/// hours, and a second far from every range costs one ask, as with no ranges.
struct Ranges {
    /// The first `len` are in the order of time, and no two share a second.
    ranges: [Range; RANGES],
    len: usize,
    /// The place of the range that had the last second.
    recent: usize,
    /// The place of the range that goes away when a new one finds no room.
    next: usize,
    /// The last seconds that were far from every range, and their offsets: one becomes a range
    /// when a second near it comes, so dates in no order do not push the ranges out.
    alone: [(i64, i64); ALONE],
    next_alone: usize,
}

/// The seconds in [`Ranges::alone`].
const ALONE: usize = 4;

impl Ranges {
    const fn new() -> Ranges {
        Ranges {
            ranges: [Range::NONE; RANGES],
            len: 0,
            recent: 0,
            next: 0,
            alone: [(EMPTY, 0); ALONE],
            next_alone: 0,
        }
    }

    fn clear(&mut self) {
        self.ranges[0] = Range::NONE;
        (self.len, self.recent) = (0, 0);
        self.alone = [(EMPTY, 0); ALONE];
    }

    /// The range that had the last second (one with no time value in it if there is none).
    fn last(&self) -> Range {
        self.ranges[self.recent % RANGES]
    }

    /// `ask(s)`, where `ask` gives the offset of the zone at a UTC second (`None`: it cannot).
    #[inline]
    fn offset(&mut self, s: i64, ask: &impl Fn(i64) -> Option<i64>) -> Option<i64> {
        let r = &self.ranges[self.recent % RANGES];
        if r.has(s) {
            return Some(r.offset);
        }
        self.find(s, ask)
    }

    #[inline(never)]
    fn find(&mut self, s: i64, ask: &impl Fn(i64) -> Option<i64>) -> Option<i64> {
        // The ranges before place `at` start at or before `s`, the others after it.
        let at = self.ranges[..self.len].partition_point(|r| r.first <= s);
        let before = at.checked_sub(1).map(|i| self.ranges[i]);
        if let Some(r) = before.filter(|r| r.has(s)) {
            self.recent = at - 1;
            return Some(r.offset);
        }
        let after = self.ranges[..self.len].get(at).copied();
        if before.is_some_and(|r| !r.last_known && s - r.last <= STEP) {
            return self.grow(at - 1, true, s, ask);
        }
        if after.is_some_and(|r| !r.first_known && r.first - s <= STEP) {
            return self.grow(at, false, s, ask);
        }
        for i in 0..ALONE {
            let (a, offset) = self.alone[i];
            if s.abs_diff(a) <= STEP as u64 {
                self.alone[i].0 = EMPTY;
                let at = self.ranges[..self.len].partition_point(|r| r.first <= a);
                // (a range that grew may have it now)
                if at == 0 || !self.ranges[at - 1].has(a) {
                    self.insert(at, Range::one(a, offset));
                    return self.find(s, ask);
                }
            }
        }
        let offset = ask(s)?;
        self.alone[self.next_alone % ALONE] = (s, offset);
        self.next_alone = self.next_alone % ALONE + 1;
        Some(offset)
    }

    /// The offset at `s`, which is behind the end of range `i` (`up`: its last second, else its
    /// first) and at most [`STEP`] from it. Moves that end: by STEP, or to the next range, if the
    /// offset there is the same; else to the last second before the change.
    fn grow(
        &mut self,
        i: usize,
        up: bool,
        s: i64,
        ask: &impl Fn(i64) -> Option<i64>,
    ) -> Option<i64> {
        let r = self.ranges[i];
        let (end, dir) = if up { (r.last, 1) } else { (r.first, -1) };
        // The next range in this direction, if it starts at most STEP from the end.
        let j = if up { Some(i + 1) } else { i.checked_sub(1) };
        let next = j.filter(|&j| j < self.len).map(|j| self.ranges[j]);
        let near = next.map(|n| if up { n.first } else { n.last });
        let near = near.filter(|n| (n - end).abs() <= STEP);
        let far = near.unwrap_or(end + dir * STEP);
        let far_offset = match (near, next) {
            (Some(_), Some(n)) => Some(n.offset),
            _ => ask(far),
        };
        let known = far_offset != Some(r.offset);
        if !known && near.is_some() {
            // One offset from here to the next range: the two are one range.
            let a = i - usize::from(!up);
            let b = self.remove(a + 1);
            let a = &mut self.ranges[a];
            (a.last, a.last_known) = (b.last, b.last_known);
            self.recent = i - usize::from(!up);
            return Some(r.offset);
        }
        let (mut same, mut other) = (end, far);
        if known {
            // The change is between the two. (`same` and each second that takes its place are at
            // most STEP from `end`, so the range has no other change.)
            while (other - same).abs() > 1 {
                let mid = same + (other - same) / 2;
                if ask(mid) == Some(r.offset) {
                    same = mid;
                } else {
                    other = mid;
                }
            }
        } else {
            same = far;
        }
        let r = &mut self.ranges[i];
        if up {
            (r.last, r.last_known) = (same, known);
        } else {
            (r.first, r.first_known) = (same, known);
        }
        if r.has(s) {
            self.recent = i;
            return Some(r.offset);
        }
        // `s` is behind the change, whose first second is `other`: a range from `other` to `s` if
        // they have one offset (they are less than STEP apart).
        let offset = ask(s)?;
        let mut new = Range::one(s, offset);
        if ask(other) == Some(offset) {
            if up {
                (new.first, new.first_known) = (other, true);
            } else {
                (new.last, new.last_known) = (other, true);
            }
        }
        self.insert(if up { i + 1 } else { i }, new);
        Some(offset)
    }

    /// Takes the range at place `i` out.
    fn remove(&mut self, i: usize) -> Range {
        let r = self.ranges[i];
        self.ranges.copy_within(i + 1..self.len, i);
        self.len -= 1;
        r
    }

    /// Puts `r` at place `at`, its place in the order of time; without room one range goes away.
    fn insert(&mut self, mut at: usize, r: Range) {
        if self.len == RANGES {
            let gone = self.next % RANGES;
            self.next = gone + 1;
            self.remove(gone);
            at -= usize::from(gone < at);
        }
        self.ranges.copy_within(at..self.len, at + 1);
        self.ranges[at] = r;
        self.len += 1;
        self.recent = at;
    }

    /// The rules of `ranges` (tests).
    #[cfg(test)]
    fn check(&self) {
        let r = &self.ranges[..self.len];
        assert!(r.iter().all(|r| r.first <= r.last), "{r:?}");
        assert!(r.windows(2).all(|w| w[0].last < w[1].first), "{r:?}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::cell::RefCell;

    const DAY: i64 = 86_400;

    /// A zone: the offset before the first change, then (second, offset from it on).
    struct Zone {
        first: i64,
        changes: Vec<(i64, i64)>,
        /// The seconds that the zone was asked for.
        asked: RefCell<Vec<i64>>,
    }

    impl Zone {
        fn new(first: i64, changes: &[(i64, i64)]) -> Zone {
            Zone {
                first,
                changes: changes.to_vec(),
                asked: RefCell::default(),
            }
        }

        fn at(&self, s: i64) -> i64 {
            let n = self.changes.partition_point(|&(t, _)| t <= s);
            if n == 0 {
                self.first
            } else {
                self.changes[n - 1].1
            }
        }

        /// The offset at `s` from `r`; it must be the offset of the zone.
        fn check(&self, r: &mut Ranges, s: i64) {
            let got = r.offset(s, &|s| {
                self.asked.borrow_mut().push(s);
                Some(self.at(s))
            });
            assert_eq!(got, Some(self.at(s)), "second {s}");
            r.check();
        }

        fn asks(&self) -> usize {
            self.asked.borrow_mut().drain(..).count()
        }
    }

    /// Two changes per year for 40 years around 1970, one with an offset that is no whole hour.
    fn two_per_year() -> Zone {
        let changes: Vec<_> = (-40..40)
            .map(|i| {
                (
                    i * 182 * DAY + 7200,
                    if i % 2 == 0 { 34_200 } else { 37_800 },
                )
            })
            .collect();
        Zone::new(-1172, &changes)
    }

    #[test]
    fn dates_in_order_ask_once_per_step() {
        let mut r = Ranges::new();
        let z = Zone::new(3600, &[]);
        // 23.4 hours apart, 4000 of them: 10.7 years; then once more, and backwards.
        for i in 0..4000 {
            z.check(&mut r, 1_167_000_000 + i * 84_267);
        }
        let asks = z.asks();
        assert!(asks as i64 <= 4000 * 84_267 / STEP + 2, "{asks} asks");
        for i in (0..4000).rev() {
            z.check(&mut r, 1_167_000_000 + i * 84_267);
        }
        assert_eq!(z.asks(), 0);
        for i in 0..4000 {
            z.check(&mut r, 1_167_000_000 - i * 84_267);
        }
        assert!(z.asks() as i64 <= 4000 * 84_267 / STEP + 2);
    }

    #[test]
    fn both_sides_of_each_change_in_every_direction() {
        let z = two_per_year();
        let near = |t: i64| [t - 1, t, t + 1, t - 2, t - DAY, t + DAY, t - STEP, t + STEP];
        // Forwards and backwards over the changes, with one set of ranges.
        let mut r = Ranges::new();
        for &(t, _) in z.changes.iter().chain(z.changes.iter().rev()) {
            for s in near(t) {
                z.check(&mut r, s);
            }
        }
        // Each pair of seconds near a change, with no range at the start.
        for a in near(z.changes[41].0) {
            for b in near(z.changes[41].0) {
                let mut r = Ranges::new();
                for s in [a, b, a + 1, b - 1, a, b] {
                    z.check(&mut r, s);
                }
            }
        }
        // Every hour of 3 years, both ways: the changes are found once, not at each hour.
        let mut r = Ranges::new();
        z.asks();
        for h in 0..(3 * 365 * 24) {
            z.check(&mut r, h * 3600);
        }
        let asks = z.asks() as i64;
        assert!(asks < 3 * 365 * DAY / STEP + 7 * 24, "{asks} asks");
        for h in (0..(3 * 365 * 24)).rev() {
            z.check(&mut r, h * 3600);
        }
        assert_eq!(z.asks(), 0);
    }

    /// The shortest offsets of the tz database ([`STEP`]) and one just longer than STEP, back to the
    /// offset before.
    #[test]
    fn a_short_offset_is_seen_from_each_side() {
        for gap in [344_400, 601_200, STEP + 1] {
            let z = Zone::new(-3600, &[(0, -2400), (gap, -3600), (9 * gap, -2400)]);
            for start in (-2 * gap..2 * gap).step_by(7207) {
                for step in [3600, 84_267, 3 * DAY, 6 * DAY, STEP, STEP + 1] {
                    for dir in [1, -1] {
                        let mut r = Ranges::new();
                        for i in 0..12 {
                            z.check(&mut r, start + dir * i * step);
                        }
                    }
                }
            }
        }
    }

    /// The changes in a compiled zone file (RFC 8536): (second, offset from it on), after the first
    /// offset. `None`: no such file, or one without the 64-bit part.
    #[cfg(unix)]
    fn changes_of(file: &[u8]) -> Option<Vec<(i64, i64)>> {
        let be = |at: usize| Some(i32::from_be_bytes(*file.get(at..)?.first_chunk()?));
        // The counts of a header at `at`: isut, isstd, leap, time, type, char.
        let counts = |at: usize| -> Option<[usize; 6]> {
            let mut c = [0; 6];
            for (i, n) in c.iter_mut().enumerate() {
                *n = be(at + 20 + 4 * i)? as usize;
            }
            Some(c)
        };
        if !file.starts_with(b"TZif") || *file.get(4)? < b'2' {
            return None;
        }
        let c = counts(0)?;
        let second = 44 + c[3] * 5 + c[4] * 6 + c[5] + c[2] * 8 + c[1] + c[0];
        let c = counts(second)?;
        let (times, index) = (second + 44, second + 44 + c[3] * 8);
        let offset = |ty: usize| Some(i64::from(be(index + c[3] + ty * 6)?));
        let mut out = vec![(i64::MIN / 2, offset(0)?)];
        for i in 0..c[3] {
            let s = i64::from_be_bytes(*file.get(times + i * 8..)?.first_chunk()?);
            let o = offset(usize::from(*file.get(index + i)?))?;
            if o != out.last()?.1 {
                out.push((s, o));
            }
        }
        Some(out)
    }

    /// The rule of [`STEP`] for each zone file of this system.
    #[test]
    #[cfg(unix)]
    fn no_zone_of_the_system_comes_back_to_an_offset_within_a_step() {
        let (mut dirs, mut zones) = (vec![std::path::PathBuf::from("/usr/share/zoneinfo")], 0);
        while let Some(dir) = dirs.pop() {
            for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let path = e.path();
                if e.file_type().is_ok_and(|t| t.is_dir()) {
                    dirs.push(path);
                    continue;
                }
                let Some(c) = std::fs::read(&path).ok().and_then(|f| changes_of(&f)) else {
                    continue;
                };
                zones += 1;
                for (i, w) in c.windows(2).enumerate() {
                    let left = w[1].0;
                    let back = c[i + 2..].iter().take_while(|n| n.0 - left <= STEP);
                    for b in back {
                        assert_ne!(b.1, w[0].1, "{} at {left}", path.display());
                    }
                }
            }
        }
        println!("{zones} zone files");
    }

    /// Changes nearer than STEP with 3 different offsets, and a zone that cannot convert a time.
    #[test]
    fn near_changes_and_an_end_of_the_zone() {
        let z = Zone::new(0, &[(100, 3600), (100 + DAY, 7200)]);
        for start in (-2 * STEP..2 * STEP).step_by(8009) {
            for d in [1, 3600, DAY, 4 * DAY, STEP] {
                let mut r = Ranges::new();
                for s in [start, start + d, start - d, 99, 100, 99 + DAY, 100 + DAY] {
                    z.check(&mut r, s);
                }
            }
        }
        let mut r = Ranges::new();
        let ask = |s: i64| (s >= 0).then_some(60);
        for s in [2 * DAY, DAY, 0, 1, -1, -DAY, 5 * DAY, 0] {
            assert_eq!(r.offset(s, &ask), ask(s), "second {s}");
        }
    }

    #[test]
    fn random_seconds_and_more_ranges_than_the_table_holds() {
        let z = two_per_year();
        let mut r = Ranges::new();
        let mut x = 0x2545_F491_4F6C_DD1Du64;
        for i in 0..200_000u64 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let span = [45 * 365 * DAY, 400 * DAY, 20 * DAY][(i / 997 % 3) as usize];
            z.check(&mut r, (x % (2 * span as u64)) as i64 - span);
        }
    }
}

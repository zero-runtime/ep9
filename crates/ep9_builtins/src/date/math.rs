//! The date math of ECMA-262 §21.4.1 over f64 time values (milliseconds since
//! 1970-01-01T00:00:00Z), with no Value and no time zone: Day, TimeWithinDay, DayFromYear,
//! YearFromTime, MonthFromTime, DateFromTime, WeekDay, the hour/minute/second/ms parts,
//! MakeTime, MakeDay, MakeDate, MakeFullYear and TimeClip.
//!
//! Every function takes the spec's mathematical values as f64. A NaN in gives a NaN out where
//! the spec says so (MakeTime, MakeDay, MakeDate, TimeClip); the field functions take a finite
//! time value (callers test NaN first).

pub const MS_PER_SECOND: f64 = 1000.0;
pub const MS_PER_MINUTE: f64 = 60_000.0;
pub const MS_PER_HOUR: f64 = 3_600_000.0;
pub const MS_PER_DAY: f64 = 86_400_000.0;

/// The largest time value magnitude (§21.4.1.1): 100,000,000 days.
pub const MAX_TIME: f64 = 8.64e15;

/// MakeDay accepts years in this range only (as V8 does: a wider year cannot give a time
/// value in range, and the day arithmetic stays exact).
const MAX_YEAR: f64 = 1_000_000.0;

/// The whole milliseconds of `t`. The day math of the field functions runs on them and on days
/// in i64 (no float division, no `fmod`). A time value (after TimeClip) and its local time are
/// integers of a magnitude below 2^53 (§21.4.1.1), so the cast is exact.
///
/// ```text
/// t (ms) ─ div 86,400,000 ─> day number ─> civil: years that start on 1 March, in eras of
///        └ rem ─> the time in the day       400 years (146,097 days), so the leap day is the
///                                           last day of its year
/// ```
fn ms_of(t: f64) -> i64 {
    t as i64
}

const DAY: i64 = 86_400_000;

/// Day(t) (§21.4.1.3).
pub fn day(t: f64) -> f64 {
    ms_of(t).div_euclid(DAY) as f64
}

/// TimeWithinDay(t) (§21.4.1.3).
pub fn time_within_day(t: f64) -> f64 {
    ms_of(t).rem_euclid(DAY) as f64
}

/// InLeapYear (§21.4.1.9) of the year `y`, as 0 or 1.
fn leap(y: i64) -> i64 {
    i64::from(y % 4 == 0 && (y % 100 != 0 || y % 400 == 0))
}

/// DayFromYear(y) (§21.4.1.5).
fn day_from_year(y: i64) -> i64 {
    365 * (y - 1970) + (y - 1969).div_euclid(4) - (y - 1901).div_euclid(100)
        + (y - 1601).div_euclid(400)
}

/// The first day within the year of each month (non-leap year).
const MONTH_START: [i64; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];

/// The date of a day number.
#[derive(Clone, Copy)]
struct Civil {
    /// YearFromTime (§21.4.1.7).
    year: i64,
    /// MonthFromTime (§21.4.1.11), 0-11.
    month: i64,
    /// DateFromTime (§21.4.1.12), 1-31.
    date: i64,
}

/// The date of the day `day` (days since 1970-01-01).
fn civil(day: i64) -> Civil {
    // Days since 0000-03-01, the first day of an era.
    let z = day + 719_468;
    let era = z.div_euclid(146_097);
    let in_era = z.rem_euclid(146_097);
    // The year in the era: the days without the leap days before them, over 365.
    let y = (in_era - in_era / 1_460 + in_era / 36_524 - in_era / 146_096) / 365;
    let in_year = in_era - (365 * y + y / 4 - y / 100);
    // The month from March = 0: the months from March have 153 days per 5.
    let m = (5 * in_year + 2) / 153;
    let date = in_year - (153 * m + 2) / 5 + 1;
    let (month, next) = if m < 10 { (m + 2, 0) } else { (m - 10, 1) };
    Civil {
        year: era * 400 + y + next,
        month,
        date,
    }
}

thread_local! {
    /// The day that [`civil_of`] took last and its date: a program reads several fields of one time.
    static LAST: core::cell::Cell<(i64, Civil)> =
        const { core::cell::Cell::new((0, Civil { year: 1970, month: 0, date: 1 })) };
}

/// The date of the time value `t`.
fn civil_of(t: f64) -> Civil {
    civil_of_day(ms_of(t).div_euclid(DAY))
}

/// [`civil`] of the day `day`, or the date that is kept for it.
#[inline]
fn civil_of_day(day: i64) -> Civil {
    let (last, c) = LAST.get();
    if last == day {
        return c;
    }
    let c = civil(day);
    LAST.set((day, c));
    c
}

/// YearFromTime(t) (§21.4.1.7): the largest integral y with TimeFromYear(y) ≤ t.
pub fn year_from_time(t: f64) -> f64 {
    civil_of(t).year as f64
}

/// MonthFromTime(t) (§21.4.1.11), 0-11.
pub fn month_from_time(t: f64) -> f64 {
    civil_of(t).month as f64
}

/// DateFromTime(t) (§21.4.1.12), 1-31.
pub fn date_from_time(t: f64) -> f64 {
    civil_of(t).date as f64
}

/// WeekDay(t) (§21.4.1.13), 0 (Sunday) - 6.
pub fn week_day(t: f64) -> f64 {
    (ms_of(t).div_euclid(DAY) + 4).rem_euclid(7) as f64
}

/// HourFromTime(t) (§21.4.1.14).
pub fn hour_from_time(t: f64) -> f64 {
    (ms_of(t).rem_euclid(DAY) / 3_600_000) as f64
}

/// MinFromTime(t) (§21.4.1.15).
pub fn min_from_time(t: f64) -> f64 {
    (ms_of(t).rem_euclid(3_600_000) / 60_000) as f64
}

/// SecFromTime(t) (§21.4.1.16).
pub fn sec_from_time(t: f64) -> f64 {
    (ms_of(t).rem_euclid(60_000) / 1_000) as f64
}

/// msFromTime(t) (§21.4.1.17).
pub fn ms_from_time(t: f64) -> f64 {
    ms_of(t).rem_euclid(1_000) as f64
}

/// x modulo y with the sign of y (the spec's "modulo"). `ep9_math::fmod`, not float `%`
/// (H36: `%` lowers to the C `fmod`).
fn modulo(x: f64, y: f64) -> f64 {
    let r = ep9_math::fmod(x, y);
    if r < 0.0 { r + y } else { r + 0.0 }
}

/// ToIntegerOrInfinity of a number (§7.1.5): NaN gives 0 (callers test finiteness first).
fn to_integer(x: f64) -> f64 {
    if x.is_nan() { 0.0 } else { x.trunc() + 0.0 }
}

/// MakeTime(hour, min, sec, ms) (§21.4.1.27).
pub fn make_time(hour: f64, min: f64, sec: f64, ms: f64) -> f64 {
    // 1. If hour, min, sec or ms is not finite, return NaN.
    if !(hour.is_finite() && min.is_finite() && sec.is_finite() && ms.is_finite()) {
        return f64::NAN;
    }
    // 2-5. h, m, s, milli = ToIntegerOrInfinity of each.
    let (h, m, s, milli) = (
        to_integer(hour),
        to_integer(min),
        to_integer(sec),
        to_integer(ms),
    );
    // 6. Return ((h × msPerHour + m × msPerMinute) + s × msPerSecond) + milli, in IEEE 754
    //    arithmetic (the ECMAScript * and +).
    ((h * MS_PER_HOUR + m * MS_PER_MINUTE) + s * MS_PER_SECOND) + milli
}

/// MakeDay(year, month, date) (§21.4.1.28).
pub fn make_day(year: f64, month: f64, date: f64) -> f64 {
    // 1. If year, month or date is not finite, return NaN.
    if !(year.is_finite() && month.is_finite() && date.is_finite()) {
        return f64::NAN;
    }
    // 2-4. y, m, dt = ToIntegerOrInfinity of each.
    let (y, m, dt) = (to_integer(year), to_integer(month), to_integer(date));
    // (a month of the year itself: `ym` is `y`, and `mn` is `m`)
    if (0.0..12.0).contains(&m) && y.abs() <= MAX_YEAR {
        return first_of_month(y as i64, m as usize) as f64 + dt - 1.0;
    }
    // 5. Let ym be y + floor(m / 12).
    let ym = y + (m / 12.0).floor();
    // 6. If ym is not finite, return NaN. (Also NaN where no time value can be in range.)
    if !ym.is_finite() || ym.abs() > MAX_YEAR {
        return f64::NAN;
    }
    // 7. Let mn be m modulo 12. (m can be far above 2^63 when ym is in range only if y is too,
    //    so the float remainder stays.)
    let mn = modulo(m, 12.0) as usize;
    // 8. Find t with YearFromTime(t) = ym, MonthFromTime(t) = mn, DateFromTime(t) = 1.
    //    (|ym| is at most MAX_YEAR, so the integer math is exact.)
    // 9. Return Day(t) + dt - 1𝔽.
    first_of_month(ym as i64, mn) as f64 + dt - 1.0
}

/// The day number of the first day of the month `mn` (0-11) of the year `ym`.
fn first_of_month(ym: i64, mn: usize) -> i64 {
    day_from_year(ym) + MONTH_START[mn] + if mn >= 2 { leap(ym) } else { 0 }
}

/// MakeDay(year, month, date) of integers; `None` for its NaN.
fn whole_day(year: i64, month: i64, date: i64) -> Option<i64> {
    let ym = year + month.div_euclid(12);
    if ym.abs() > MAX_YEAR as i64 {
        return None;
    }
    Some(first_of_month(ym, month.rem_euclid(12) as usize) + date - 1)
}

/// The fields that a setter writes (`date.rs` `Set`), with their integers, each an int32; `None` for one that the
/// call does not have: the field stays.
#[derive(Clone, Copy)]
pub(crate) enum Whole {
    /// hour, min, sec, ms.
    Time([Option<i64>; 4]),
    /// year, month, date.
    Date([Option<i64>; 3]),
}

/// The time value `t` (an integer in the range of TimeClip, or its local time) with the fields of `new`:
/// MakeDate of its day and time with them (§21.4.4.20-31), in integers. `None`: MakeDay gives NaN.
///
/// It is the value of the float steps: they are exact below 2^53, and a larger sum is outside the range of TimeClip
/// in both.
pub(crate) fn with_fields(t: f64, new: Whole) -> Option<f64> {
    let t = ms_of(t);
    let day = t.div_euclid(DAY);
    let time = t - day * DAY;
    let made = match new {
        Whole::Time([hour, min, sec, ms]) => {
            // (each field that stays is cut out of the time, with no division for the others)
            let hour = hour.unwrap_or(time / 3_600_000);
            let min = min.unwrap_or(time / 60_000 % 60);
            let sec = sec.unwrap_or(time / 1_000 % 60);
            let ms = ms.unwrap_or(time % 1_000);
            day * DAY + hour * 3_600_000 + min * 60_000 + sec * 1_000 + ms
        }
        Whole::Date([year, month, date]) => {
            let old = civil_of_day(day);
            let date = date.unwrap_or(old.date);
            // (another date of the same month: no year to count)
            let (year, month, first) = if year.is_none() && month.is_none() {
                (old.year, old.month, day - (old.date - 1))
            } else {
                let (year, month) = (year.unwrap_or(old.year), month.unwrap_or(old.month));
                let (year, month) = (year + month.div_euclid(12), month.rem_euclid(12));
                if year.abs() > MAX_YEAR as i64 {
                    return None;
                }
                (year, month, first_of_month(year, month as usize))
            };
            let day = first + date - 1;
            // Each month has these dates, so this is [`civil`] of the new day: the next getter or setter needs it.
            if (1..=28).contains(&date) {
                LAST.set((day, Civil { year, month, date }));
            }
            day * DAY + time
        }
    };
    Some(made as f64)
}

/// MakeDate(MakeDay(year, month, date), MakeTime(hour, min, sec, ms)) of the int32 `f` in this order.
pub(crate) fn time_of_fields(f: [i64; 7]) -> f64 {
    let [year, month, date, hour, min, sec, ms] = f;
    match whole_day(year, month, date) {
        Some(day) => (day * DAY + hour * 3_600_000 + min * 60_000 + sec * 1_000 + ms) as f64,
        None => f64::NAN,
    }
}

/// [`time_of_fields`] with MakeFullYear of the year (`new Date(y, m, ...)`, Date.UTC).
pub(crate) fn time_of_full_year(f: [i64; 7]) -> f64 {
    let [year, month, date, hour, min, sec, ms] = f;
    let year = if (0..=99).contains(&year) {
        1900 + year
    } else {
        year
    };
    time_of_fields([year, month, date, hour, min, sec, ms])
}

/// TimeClip of an integer: no cut of a fraction (`f64::trunc` is a call on x86-64).
pub(crate) fn clip(time: f64) -> f64 {
    if time.abs() <= MAX_TIME {
        time
    } else {
        f64::NAN
    }
}

/// MakeDate(day, time) (§21.4.1.29).
pub fn make_date(day: f64, time: f64) -> f64 {
    // 1. If day or time is not finite, return NaN.
    if !(day.is_finite() && time.is_finite()) {
        return f64::NAN;
    }
    // 2. Let tv be day × msPerDay + time.
    let tv = day * MS_PER_DAY + time;
    // 3. If tv is not finite, return NaN.
    if !tv.is_finite() {
        return f64::NAN;
    }
    tv
}

/// MakeFullYear(year) (§21.4.1.30): years 0-99 are 1900-1999.
pub fn make_full_year(year: f64) -> f64 {
    // 1. If year is NaN, return NaN.
    if year.is_nan() {
        return f64::NAN;
    }
    // 2. Let truncated be ToIntegerOrInfinity(year).
    let truncated = if year.is_infinite() {
        year
    } else {
        year.trunc() + 0.0
    };
    // 3. If truncated is in the inclusive interval from 0 to 99, return 1900𝔽 + truncated.
    if (0.0..=99.0).contains(&truncated) {
        return 1900.0 + truncated;
    }
    // 4. Return truncated.
    truncated
}

/// TimeClip(time) (§21.4.1.31).
pub fn time_clip(time: f64) -> f64 {
    // 1. If time is not finite, return NaN.
    // 2. If abs(time) > 8.64 × 10^15, return NaN.
    if !time.is_finite() || time.abs() > MAX_TIME {
        return f64::NAN;
    }
    // 3. Return 𝔽(! ToIntegerOrInfinity(time)) (-0 becomes +0).
    time.trunc() + 0.0
}

/// The fields of a finite time value: (year, month 0-11, date 1-31, hours, minutes, seconds,
/// ms, weekday 0-6).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fields {
    pub year: f64,
    pub month: f64,
    pub date: f64,
    pub hour: f64,
    pub min: f64,
    pub sec: f64,
    pub ms: f64,
    pub week_day: f64,
}

impl Fields {
    /// The fields of the finite time value `t`.
    pub fn of(t: f64) -> Fields {
        let ms = ms_of(t);
        let (day, time) = (ms.div_euclid(DAY), ms.rem_euclid(DAY));
        let c = civil(day);
        Fields {
            year: c.year as f64,
            month: c.month as f64,
            date: c.date as f64,
            hour: (time / 3_600_000) as f64,
            min: (time / 60_000 % 60) as f64,
            sec: (time / 1_000 % 60) as f64,
            ms: (time % 1_000) as f64,
            week_day: (day + 4).rem_euclid(7) as f64,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The field functions of the spec text on f64 (the code before the integer day math), as
    /// the reference.
    mod spec {
        use super::super::modulo;

        const MONTH_START: [f64; 12] = [
            0.0, 31.0, 59.0, 90.0, 120.0, 151.0, 181.0, 212.0, 243.0, 273.0, 304.0, 334.0,
        ];

        pub fn day(t: f64) -> f64 {
            (t / 86_400_000.0).floor()
        }

        pub fn days_in_year(y: f64) -> f64 {
            if modulo(y, 4.0) != 0.0 || (modulo(y, 100.0) == 0.0 && modulo(y, 400.0) != 0.0) {
                365.0
            } else {
                366.0
            }
        }

        pub fn day_from_year(y: f64) -> f64 {
            365.0 * (y - 1970.0) + ((y - 1969.0) / 4.0).floor() - ((y - 1901.0) / 100.0).floor()
                + ((y - 1601.0) / 400.0).floor()
        }

        pub fn year(t: f64) -> f64 {
            let d = day(t);
            let mut y = (d / 365.2425).floor() + 1970.0;
            while day_from_year(y) > d {
                y -= 1.0;
            }
            while day_from_year(y + 1.0) <= d {
                y += 1.0;
            }
            y
        }

        pub fn month_and_date(t: f64) -> (f64, f64) {
            let y = year(t);
            let d = day(t) - day_from_year(y);
            let leap = days_in_year(y) - 365.0;
            let start = |m: usize| MONTH_START[m] + if m >= 2 { leap } else { 0.0 };
            let m = (0..12).rev().find(|&m| d >= start(m)).unwrap();
            (m as f64, d - start(m) + 1.0)
        }

        pub fn part(t: f64, unit: f64, count: f64) -> f64 {
            modulo((t / unit).floor(), count)
        }
    }

    /// The integer fields equal the spec's float steps at `t`, and [`Fields::of`] equals the
    /// single functions.
    fn check_fields(t: f64) {
        let (month, date) = spec::month_and_date(t);
        let want = Fields {
            year: spec::year(t),
            month,
            date,
            hour: spec::part(t, MS_PER_HOUR, 24.0),
            min: spec::part(t, MS_PER_MINUTE, 60.0),
            sec: spec::part(t, MS_PER_SECOND, 60.0),
            ms: modulo(t, 1000.0),
            week_day: modulo(spec::day(t) + 4.0, 7.0),
        };
        assert_eq!(Fields::of(t), want, "{t}");
        let single = Fields {
            year: year_from_time(t),
            month: month_from_time(t),
            date: date_from_time(t),
            hour: hour_from_time(t),
            min: min_from_time(t),
            sec: sec_from_time(t),
            ms: ms_from_time(t),
            week_day: week_day(t),
        };
        assert_eq!(single, want, "{t}");
        assert_eq!(day(t), spec::day(t), "{t}");
        assert_eq!(time_within_day(t), modulo(t, MS_PER_DAY), "{t}");
    }

    #[test]
    fn integer_fields_equal_the_spec_steps() {
        // Around both ends of the range (a local time is up to a day outside it), the epoch,
        // each era start and each first of January and March of 1890 to 2110.
        let mut edges = vec![-MAX_TIME, MAX_TIME, 0.0];
        for era in -680..=688 {
            edges.push((f64::from(era) * 146_097.0 - 719_468.0) * MS_PER_DAY);
        }
        for y in 1890..=2110 {
            edges.push(make_day(f64::from(y), 0.0, 1.0) * MS_PER_DAY);
            edges.push(make_day(f64::from(y), 2.0, 1.0) * MS_PER_DAY);
        }
        for e in edges {
            for d in [
                0.0,
                1.0,
                999.0,
                1000.0,
                59_999.0,
                60_000.0,
                3_599_999.0,
                3_600_000.0,
                43_200_001.0,
                86_399_999.0,
                86_400_000.0,
            ] {
                for t in [e + d, e - d] {
                    if t.abs() <= MAX_TIME + MS_PER_DAY {
                        check_fields(t);
                    }
                }
            }
        }
        // Random times: over the whole range, and within 200 years of the epoch.
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        for i in 0..200_000 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let span = if i % 2 == 0 {
                8_640_000_000_000_000
            } else {
                6_311_433_600_000
            };
            check_fields((x % (2 * span + 1)) as i64 as f64 - span as f64);
        }
    }

    #[test]
    fn make_day_equals_the_spec_steps() {
        let spec_day = |y: f64, m: f64, dt: f64| {
            let (y, m, dt) = (to_integer(y), to_integer(m), to_integer(dt));
            let ym = y + (m / 12.0).floor();
            if !ym.is_finite() || ym.abs() > MAX_YEAR {
                return f64::NAN;
            }
            let mn = modulo(m, 12.0) as usize;
            let leap = spec::days_in_year(ym) - 365.0;
            let start = [
                0.0, 31.0, 59.0, 90.0, 120.0, 151.0, 181.0, 212.0, 243.0, 273.0, 304.0, 334.0,
            ];
            spec::day_from_year(ym) + start[mn] + if mn >= 2 { leap } else { 0.0 } + dt - 1.0
        };
        let years = [
            -1_000_001.0,
            -1_000_000.0,
            -271_821.0,
            -401.0,
            -400.0,
            -100.0,
            -4.0,
            -1.0,
            -0.5,
            0.0,
            1.0,
            4.0,
            99.9,
            1600.0,
            1899.0,
            1900.0,
            1970.0,
            2000.0,
            2023.0,
            2024.0,
            2100.0,
            275_760.0,
            999_999.0,
            1_000_000.0,
            1_000_001.0,
            1e15,
            -1e300,
        ];
        let months = [
            -1e300,
            -1e7,
            -25.0,
            -13.0,
            -12.0,
            -11.5,
            -1.0,
            -0.0,
            0.0,
            1.0,
            1.9,
            2.0,
            11.0,
            12.0,
            13.0,
            23.0,
            1200.0,
            11_999_989.0,
            1.2e7,
            1e17,
            1e300,
        ];
        let dates = [
            -1e18, -400.0, -1.5, 0.0, 1.0, 28.0, 29.0, 31.5, 366.0, 1e9, 1e300,
        ];
        for y in years {
            for m in months {
                for dt in dates {
                    let (a, b) = (make_day(y, m, dt), spec_day(y, m, dt));
                    assert!(
                        a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan()),
                        "{y} {m} {dt}: {a} {b}"
                    );
                }
            }
        }
    }

    #[test]
    fn fields_at_the_edges() {
        // -8.64e15 is -271821-04-20T00:00:00.000Z (a Tuesday); 8.64e15 is
        // +275760-09-13T00:00:00.000Z (a Saturday).
        let lo = Fields::of(-MAX_TIME);
        assert_eq!(
            (lo.year, lo.month, lo.date, lo.week_day),
            (-271_821.0, 3.0, 20.0, 2.0)
        );
        let hi = Fields::of(MAX_TIME);
        assert_eq!(
            (hi.year, hi.month, hi.date, hi.week_day),
            (275_760.0, 8.0, 13.0, 6.0)
        );
        let e = Fields::of(-1.0);
        assert_eq!(
            (e.year, e.month, e.date, e.hour, e.min, e.sec, e.ms),
            (1969.0, 11.0, 31.0, 23.0, 59.0, 59.0, 999.0)
        );
    }

    /// The integer steps of the setters and of Date.UTC against the float steps of the text of the spec.
    #[test]
    fn whole_fields_equal_the_float_steps() {
        let ints = [
            0,
            1,
            -1,
            2,
            11,
            12,
            13,
            23,
            24,
            28,
            29,
            31,
            59,
            60,
            99,
            100,
            366,
            999,
            1000,
            1970,
            2024,
            -271_821,
            275_760,
            999_999,
            1_000_000,
            1_000_001,
            86_400_000,
            i64::from(i32::MAX),
            i64::from(i32::MIN),
        ];
        let times = [
            0.0,
            -1.0,
            1.0,
            951_782_400_000.0,
            1_709_210_096_789.0,
            -62_167_219_200_001.0,
            MAX_TIME,
            -MAX_TIME,
            MAX_TIME + 50_400_000.0,
            -MAX_TIME - 43_200_000.0,
        ];
        let same = |a: f64, b: f64| assert!(a == b || a.is_nan() && b.is_nan(), "{a} {b}");
        for t in times {
            let f = Fields::of(t);
            for (i, &a) in ints.iter().enumerate() {
                let b = ints[(i * 7 + 3) % ints.len()];
                let (x, y) = (a as f64, b as f64);
                let of = |w| clip(with_fields(t, w).unwrap_or(f64::NAN));
                let time = |h, m, s, ms| time_clip(make_date(day(t), make_time(h, m, s, ms)));
                let date = |y, m, d| time_clip(make_date(make_day(y, m, d), time_within_day(t)));
                let (a, b) = (Some(a), Some(b));
                same(
                    of(Whole::Time([None, None, None, a])),
                    time(f.hour, f.min, f.sec, x),
                );
                same(
                    of(Whole::Time([None, None, a, b])),
                    time(f.hour, f.min, x, y),
                );
                same(
                    of(Whole::Time([None, a, None, None])),
                    time(f.hour, x, f.sec, f.ms),
                );
                same(of(Whole::Time([a, b, None, None])), time(x, y, f.sec, f.ms));
                same(of(Whole::Time([a, None, b, b])), time(x, f.min, y, y));
                same(of(Whole::Date([None, None, a])), date(f.year, f.month, x));
                same(of(Whole::Date([None, a, b])), date(f.year, x, y));
                same(of(Whole::Date([a, None, None])), date(x, f.month, f.date));
                same(of(Whole::Date([a, b, None])), date(x, y, f.date));
                let (p, q) = (a.unwrap(), b.unwrap());
                same(
                    clip(time_of_full_year([p, q, 3, q, 5, p, 7])),
                    time_clip(make_date(
                        make_day(make_full_year(x), y, 3.0),
                        make_time(y, 5.0, x, 7.0),
                    )),
                );
            }
        }
    }

    #[test]
    fn make_day_round_trips_every_day_of_400_years() {
        let mut d = day_from_year(1600) as f64;
        for y in 1600..2000 {
            for m in 0..12 {
                let n = if m == 1 {
                    28.0 + leap(i64::from(y)) as f64
                } else {
                    [
                        31.0, 0.0, 31.0, 30.0, 31.0, 30.0, 31.0, 31.0, 30.0, 31.0, 30.0, 31.0,
                    ][m]
                };
                for dt in 1..=(n as i32) {
                    assert_eq!(make_day(f64::from(y), m as f64, f64::from(dt)), d);
                    let f = Fields::of(d * MS_PER_DAY);
                    assert_eq!(
                        (f.year, f.month, f.date),
                        (f64::from(y), m as f64, f64::from(dt))
                    );
                    d += 1.0;
                }
            }
        }
    }

    #[test]
    fn make_day_month_overflow_and_nan() {
        assert_eq!(make_day(2020.0, 12.0, 1.0), make_day(2021.0, 0.0, 1.0));
        assert_eq!(make_day(2020.0, -1.0, 1.0), make_day(2019.0, 11.0, 1.0));
        assert_eq!(make_day(2020.0, 1.0, 30.0), make_day(2020.0, 2.0, 1.0));
        assert!(make_day(f64::INFINITY, 0.0, 1.0).is_nan());
        assert!(make_day(1e300, 0.0, 1.0).is_nan());
        assert!(make_day(2020.0, f64::NAN, 1.0).is_nan());
    }

    #[test]
    fn time_clip_edges() {
        assert_eq!(time_clip(MAX_TIME), MAX_TIME);
        assert_eq!(time_clip(-MAX_TIME), -MAX_TIME);
        assert!(time_clip(MAX_TIME + 1.0).is_nan());
        assert!(time_clip(-MAX_TIME - 1.0).is_nan());
        assert!(time_clip(f64::NAN).is_nan());
        assert!(time_clip(f64::INFINITY).is_nan());
        let z = time_clip(-0.5);
        assert!(z == 0.0 && z.is_sign_positive());
        assert_eq!(time_clip(1.9), 1.0);
        assert_eq!(time_clip(-1.9), -1.0);
    }

    #[test]
    fn make_time_and_full_year() {
        assert_eq!(make_time(1.0, 2.0, 3.0, 4.5), 3_723_004.0);
        assert!(make_time(f64::NAN, 0.0, 0.0, 0.0).is_nan());
        assert_eq!(make_full_year(99.9), 1999.0);
        assert_eq!(make_full_year(100.0), 100.0);
        assert_eq!(make_full_year(-0.5), 1900.0);
        assert!(make_full_year(f64::NAN).is_nan());
    }
}

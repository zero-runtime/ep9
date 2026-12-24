//! The time zone name in the text of a Date: `GMT+0100 (Central European Standard Time)`, the
//! tzName of TimeZoneString (ECMA-262 §21.4.4.41.3), which is implementation-defined.
//!
//! The rule is that of V8: a zone has two long English names, for standard time and for daylight
//! time, and a date has one of them. (V8 asks ICU for the name of the zone and not for the name at
//! the date, so a date of 1950 in New York is in "Eastern Daylight Time" and not in "GMT-04:00".)
//!
//! ```text
//! ZoneNames::new(id)       the zone of the tz data, once per system zone
//!   name(ms, offset)       daylight time at the date (outside 1970 to 2038 at the same day of a
//!                          year of 2008 to 2035)? ──> its name, made at its first use:
//!     standard, daylight     the name at a time of 2025 that has it, else (daylight time) at the
//!                            last one that the zone had
//! ```

use std::rc::Rc;

use ep9_temporal::tzdb;
use icu_calendar::Date;
use icu_datetime::NoCalendarFormatter;
use icu_datetime::fieldsets::zone::SpecificLong;
use icu_locale_core::locale;
use icu_time::zone::{IanaParser, UtcOffset, ZoneNameTimestamp};

use crate::available;

/// Two times of 2025, 15 January and 15 July: the names of a zone "now".
const NOW: [i64; 2] = [1_736_899_200, 1_752_537_600];

/// The names of a time zone.
#[derive(Debug)]
pub struct ZoneNames {
    id: String,
    zone: tzdb::Zone,
    /// Of standard time and of daylight time. The outer `None`: no date asked for it yet.
    names: [Option<Option<Rc<str>>>; 2],
}

impl ZoneNames {
    /// The names of the time zone `id` (an IANA name). `None`: the tz data does not have it.
    pub fn new(id: &str) -> Option<ZoneNames> {
        Some(ZoneNames {
            id: id.to_string(),
            zone: tzdb::zone(id)?,
            names: [None, None],
        })
    }

    /// The IANA name that the caller gave.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The name for a date at the epoch milliseconds `ms`, where the system says that the offset is
    /// `offset_ms`. `None`: the tz data has another offset there, so the system means another zone,
    /// or the zone has no name.
    pub fn name(&mut self, ms: i64, offset_ms: i64) -> Option<&Rc<str>> {
        let at = ms.div_euclid(1000);
        let (seconds, mut daylight) = self.zone.offset_at(at);
        if i64::from(seconds) != offset_ms.div_euclid(1000) {
            return None;
        }
        if !(0..=i64::from(i32::MAX)).contains(&at) {
            daylight = self.zone.offset_at(equivalent_time(at)?).1;
        }
        let (id, zone) = (&self.id, self.zone);
        let name = &mut self.names[usize::from(daylight)];
        name.get_or_insert_with(|| {
            let (at, seconds) = time_of_name(zone, daylight);
            long_name(id, at, seconds).map(Rc::from)
        })
        .as_ref()
    }
}

/// V8's `DateCache::EquivalentTime` (src/date/date.h): the same time of the same day in a year of
/// 2008 to 2035 that starts on the same day of the week and is a leap year too if this one is.
fn equivalent_time(at: i64) -> Option<i64> {
    /// The days of 400 years, after which the calendar is the same again.
    const CYCLE: i64 = 146_097;
    let epoch = Date::try_new_iso(1970, 1, 1).ok()?.to_rata_die();
    let date = Date::from_rata_die(
        epoch + at.div_euclid(86_400).rem_euclid(CYCLE),
        icu_calendar::Iso,
    );
    let year = date.year().extended_year();
    let new_year = Date::try_new_iso(year, 1, 1).ok()?.to_rata_die();
    let weekday = i32::try_from((new_year - epoch + 4).rem_euclid(7)).ok()?;
    let recent = if date.is_in_leap_year() { 1956 } else { 1967 } + weekday * 12 % 28;
    let year = 2008 + (recent + 3 * 28 - 2008) % 28;
    let same = Date::try_new_iso(year, date.month().ordinal, date.day_of_month().0).ok()?;
    Some((same.to_rata_die() - epoch) * 86_400 + at.rem_euclid(86_400))
}

/// The second, and the offset then, whose name the zone has for all its daylight times or for all its
/// standard times.
fn time_of_name(zone: tzdb::Zone, daylight: bool) -> (i64, i32) {
    let now = NOW.map(|at| (at, zone.offset_at(at)));
    let same = now.iter().find(|(_, (_, d))| *d == daylight);
    let last = || match daylight {
        true => zone.last_daylight(NOW[0]),
        false => None,
    };
    same.map(|&(at, (seconds, _))| (at, seconds))
        .or_else(last)
        .unwrap_or((now[0].0, now[0].1.0))
}

/// The long English name of the time zone `id` at the second `at`, where it has the offset `seconds`.
fn long_name(id: &str, at: i64, seconds: i32) -> Option<String> {
    let (id, _) = available::named_time_zone(id)?;
    let zone = IanaParser::new()
        .parse(&id)
        .with_offset(UtcOffset::try_from_seconds(seconds).ok())
        .with_zone_name_timestamp(ZoneNameTimestamp::from_epoch_seconds(at));
    let names = NoCalendarFormatter::try_new(locale!("en").into(), SpecificLong).ok()?;
    Some(names.format(&zone).to_string())
}

#[cfg(test)]
mod tests {
    use super::ZoneNames;

    /// (zone, epoch seconds, offset in seconds, the text of node 24).
    const NODE: [(&str, i64, i64, &str); 22] = [
        ("UTC", 0, 0, "Coordinated Universal Time"),
        ("Etc/UTC", 0, 0, "Coordinated Universal Time"),
        ("GMT", 0, 0, "Greenwich Mean Time"),
        ("Etc/GMT+5", 0, -18_000, "GMT-05:00"),
        (
            "Europe/Berlin",
            1_705_276_800,
            3600,
            "Central European Standard Time",
        ),
        (
            "Europe/Berlin",
            1_721_001_600,
            7200,
            "Central European Summer Time",
        ),
        ("Europe/London", 1_721_001_600, 3600, "British Summer Time"),
        (
            "America/New_York",
            1_705_276_800,
            -18_000,
            "Eastern Standard Time",
        ),
        (
            "America/New_York",
            -615_340_800,
            -14_400,
            "Eastern Daylight Time",
        ),
        (
            "America/Los_Angeles",
            1_721_001_600,
            -25_200,
            "Pacific Daylight Time",
        ),
        ("Asia/Tokyo", 1_721_001_600, 32_400, "Japan Standard Time"),
        (
            "Asia/Calcutta",
            1_721_001_600,
            19_800,
            "India Standard Time",
        ),
        ("Asia/Kathmandu", 1_721_001_600, 20_700, "Nepal Time"),
        (
            "Australia/Sydney",
            1_705_276_800,
            39_600,
            "Australian Eastern Daylight Time",
        ),
        (
            "Europe/Istanbul",
            1_721_001_600,
            10_800,
            "Türkiye Standard Time",
        ),
        (
            "Pacific/Auckland",
            1_721_001_600,
            43_200,
            "New Zealand Standard Time",
        ),
        // A date before 1970 or after 2037 has the name of the same day in a year of our time: this one
        // is in daylight time.
        (
            "America/Buenos_Aires",
            -614_260_800,
            -10_800,
            "Argentina Standard Time",
        ),
        (
            "America/New_York",
            2_541_499_200,
            -14_400,
            "Eastern Daylight Time",
        ),
        // (daylight time until 2019)
        (
            "America/Sao_Paulo",
            950_000_000,
            -7200,
            "Brasilia Summer Time",
        ),
        // One offset, daylight time up to 7 September 2016 and standard time from then on.
        (
            "Europe/Istanbul",
            1_473_177_600,
            10_800,
            "Eastern European Summer Time",
        ),
        (
            "Europe/Istanbul",
            1_473_292_800,
            10_800,
            "Türkiye Standard Time",
        ),
        (
            "Europe/Moscow",
            1_340_000_000,
            14_400,
            "Moscow Standard Time",
        ),
    ];

    /// The name for a date, as `date.rs` asks for it.
    fn name_for(id: &str, ms: i64, offset_ms: i64) -> Option<String> {
        let mut names = ZoneNames::new(id)?;
        names.name(ms, offset_ms).map(|name| name.to_string())
    }

    /// The name of a date does not depend on the dates before it.
    #[test]
    fn the_order_of_the_dates_says_nothing() {
        let dates = NODE.iter().filter(|d| d.0 == "Europe/Istanbul");
        let dates: Vec<_> = dates.cloned().collect();
        for turn in 0..dates.len() {
            let mut names = ZoneNames::new("Europe/Istanbul").expect("a zone");
            for i in 0..2 * dates.len() {
                let (_, at, offset, name) = dates[(i + turn) % dates.len()];
                let found = names.name(at * 1000, offset * 1000);
                assert_eq!(found.map(|n| &**n), Some(name), "at {at}");
            }
        }
    }

    #[test]
    fn names_of_node() {
        for (id, at, offset, name) in NODE {
            let found = name_for(id, at * 1000, offset * 1000);
            assert_eq!(found.as_deref(), Some(name), "{id} at {at}");
        }
    }

    #[test]
    fn no_name_for_another_offset_or_an_unknown_zone() {
        assert_eq!(name_for("Europe/Berlin", 0, 0), None);
        assert_eq!(name_for("Not/AZone", 0, 0), None);
        assert_eq!(name_for("", 0, 0), None);
    }
}

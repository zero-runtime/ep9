//! The formats of numbers and fixed texts only, with no ICU4X run (DTF-TEMPLATE): "11/27/2023, 10:48:39 PM".
//!
//! ```text
//!  format(r, ms) ─ a template for r? ─ yes ─> the numbers of the local time of ms in its texts
//!                                    ├ r came once ─> learn: the ICU4X way for the SAMPLES; for each piece
//!                                    │                the one maker (year, 2-digit hour of h12, a fixed text,
//!                                    │                ...) that gives the text of the piece in each sample
//!                                    │                └ a piece with no maker: r has none (kept too)
//!                                    └ else ─> the ICU4X way
//! ```
//!
//! | Rule | Why |
//! |---|---|
//! | a maker is of the letter of the field, and it agrees with ICU4X in each sample | the samples have each hour that an hour cycle writes in its own way (0, 12, before and after), 1 and 2 digits in each field, both day periods, and a year of each class below |
//! | the calendar "gregory" and the numbering system "latn" | the digits and the fields are those of the makers |
//! | the years 1000 to 9999 | an earlier year has other pieces, a later one a sign or a group. In between ICU4X knows two classes of years (`YearAmbiguity`, icu_calendar `cal/gregorian.rs`): 1950 to 2049 can go without the century, all others not |
//! | only numbers of the year, the month, the day, the hour, the minute and the second ([`is_numeric`]) | the texts of a name, an era, a zone and a flexible day period are not in the samples |
//!
//! The templates are Rust memory of the thread, as the ICU4X formatters are (`crate::cache`).

use std::cell::RefCell;
use std::rc::Rc;

use ep9_temporal::tzdb::{self, Zone};

use super::{Resolved, StyleCut, c, format_pieces, parse_offset_minutes};

/// The local times of the samples: year, month, day, hour, minute, second.
const SAMPLES: [[i64; 6]; 8] = [
    [2001, 2, 3, 4, 5, 6],
    [2023, 11, 27, 22, 48, 39],
    [2024, 12, 31, 0, 0, 0],
    [1969, 10, 9, 12, 30, 59],
    [1999, 1, 10, 13, 9, 10],
    [2010, 9, 30, 9, 10, 9],
    [2036, 7, 4, 23, 59, 58],
    // (a year that needs its century: the pattern can have other widths; one digit in each field)
    [2150, 2, 3, 4, 5, 6],
];

/// What writes one piece.
#[derive(Clone, Debug)]
enum Maker {
    Text(String),
    /// A field of the local time (its index in a sample) in at least this many digits.
    Number(usize, usize),
    /// The last two digits of the year.
    ShortYear,
    /// The hour of an hour cycle, in at least this many digits.
    Hour(Cycle, usize),
    /// The day period before noon, and from noon on.
    DayPeriod(String, String),
}

#[derive(Clone, Copy, Debug)]
enum Cycle {
    H11,
    H12,
    H23,
    H24,
}

const HOUR: usize = 3;

impl Maker {
    /// Writes the piece for the local time `at`.
    fn write(&self, at: &[i64; 6], out: &mut String) {
        let (n, width) = match self {
            Maker::Text(text) => return out.push_str(text),
            Maker::DayPeriod(am, pm) => return out.push_str(if at[HOUR] < 12 { am } else { pm }),
            Maker::Number(field, width) => (at[*field], *width),
            Maker::ShortYear => (at[0].rem_euclid(100), 2),
            Maker::Hour(cycle, width) => {
                let h = at[HOUR];
                let n = match cycle {
                    Cycle::H11 => h % 12,
                    Cycle::H12 => (h + 11) % 12 + 1,
                    Cycle::H23 => h,
                    Cycle::H24 => (h + 23) % 24 + 1,
                };
                (n, *width)
            }
        };
        // (each number is below 10,000)
        let digits = [n / 1000, n / 100 % 10, n / 10 % 10, n % 10];
        let first = digits.iter().position(|&d| d != 0).unwrap_or(3);
        for d in &digits[first.min(4 - width)..] {
            out.push((b'0' + *d as u8) as char);
        }
    }

    /// The makers of a field with the UTS 35 letter `letter`.
    fn of(letter: char) -> Vec<Maker> {
        let both = |field| vec![Maker::Number(field, 1), Maker::Number(field, 2)];
        match letter {
            'y' => vec![Maker::Number(0, 1), Maker::ShortYear],
            'M' | 'L' => both(1),
            'd' => both(2),
            'm' => both(4),
            's' => both(5),
            'h' | 'H' | 'K' | 'k' => [Cycle::H11, Cycle::H12, Cycle::H23, Cycle::H24]
                .into_iter()
                .flat_map(|c| [Maker::Hour(c, 1), Maker::Hour(c, 2)])
                .collect(),
            _ => Vec::new(),
        }
    }
}

/// The local times of a `[[TimeZone]]`.
#[derive(Clone, Copy, Debug)]
enum Clock {
    Offset(i64),
    Zone(Zone),
}

impl Clock {
    fn of(tz: &str) -> Option<Clock> {
        match parse_offset_minutes(tz) {
            Some(m) => Some(Clock::Offset(i64::from(m) * 60)),
            None => tzdb::zone(tz).map(Clock::Zone),
        }
    }

    /// The local date and time at the epoch milliseconds `ms`.
    fn at(self, ms: i64) -> [i64; 6] {
        let utc = ms.div_euclid(1000);
        let offset = match self {
            Clock::Offset(s) => s,
            Clock::Zone(zone) => i64::from(zone.offset_at(utc).0),
        };
        let local = utc + offset;
        let (days, s) = (local.div_euclid(86_400), local.rem_euclid(86_400));
        let [y, m, d] = civil(days);
        [y, m, d, s / 3600, s / 60 % 60, s % 60]
    }
}

/// The proleptic Gregorian date of the day `days` since 1970-01-01 (the inverse of
/// `super::epoch_days`): years from March on, so a leap day is the last one.
fn civil(days: i64) -> [i64; 3] {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    [y, m, doy - (153 * mp + 2) / 5 + 1]
}

/// The makers of a format, and its clock.
#[derive(Debug)]
struct Template {
    clock: Clock,
    makers: Vec<Maker>,
}

impl Template {
    /// The template of `r`, a format of [`is_numeric`], if each of its pieces has a maker (the module docs).
    fn learn(r: &Resolved) -> Option<Template> {
        let clock = Clock::of(&r.time_zone)?;
        let mut makers: Vec<Vec<Maker>> = Vec::new();
        for (i, want) in SAMPLES.iter().enumerate() {
            let [y, m, d, h, min, s] = *want;
            let day = super::epoch_days(y as i32, m as u8, d as u8);
            let utc = day * 86_400 + h * 3600 + min * 60 + s;
            // The offset at about that time; a sample that is then another local time teaches less.
            let there = clock.at(utc * 1000);
            let [ty, tm, td, th, tmin, ts] = there;
            let day = super::epoch_days(ty as i32, tm as u8, td as u8);
            let offset = day * 86_400 + th * 3600 + tmin * 60 + ts - utc;
            let ms = (utc - offset) * 1000;
            let at = clock.at(ms);
            if at != *want {
                return None;
            }
            let pieces = format_pieces(r, ms)?;
            if i == 0 {
                makers = pieces
                    .iter()
                    .map(|p| match p.letter() {
                        None => vec![Maker::Text(p.text.clone())],
                        // (the text for the other half of the day comes with the second sample)
                        Some('a') => vec![Maker::DayPeriod(p.text.clone(), String::new())],
                        Some(letter) => Maker::of(letter),
                    })
                    .collect();
            }
            if makers.len() != pieces.len() {
                return None;
            }
            for (makers, p) in makers.iter_mut().zip(&pieces) {
                if let [Maker::DayPeriod(_, pm)] = &mut makers[..]
                    && pm.is_empty()
                    && at[HOUR] >= 12
                {
                    *pm = p.text.clone();
                }
                makers.retain(|m| {
                    let mut text = String::new();
                    m.write(&at, &mut text);
                    text == p.text
                });
                if makers.is_empty() {
                    return None;
                }
            }
        }
        let makers = makers.into_iter().map(|mut m| m.swap_remove(0)).collect();
        Some(Template { clock, makers })
    }

    fn format(&self, ms: i64) -> Option<String> {
        let at = self.clock.at(ms);
        if !(1000..=9999).contains(&at[0]) {
            return None;
        }
        let mut out = String::with_capacity(32);
        self.makers.iter().for_each(|m| m.write(&at, &mut out));
        Some(out)
    }
}

/// The most templates of a thread.
const KEPT: usize = 64;

/// A template goes for another one only when it was not used in so many calls: with more formats in turn than
/// places, the first ones keep theirs and the others take the ICU4X way, so no loop learns again and again.
const IDLE: u64 = 8192;

/// A resolved format and its template, if it has one.
struct Entry {
    of: Resolved,
    template: Option<Template>,
}

/// The templates of a thread. A format has one from its second time on: [`Template::learn`] costs as much as
/// some 8 formats.
struct Templates {
    /// The count of the calls, for [`Place::used`].
    now: u64,
    places: Vec<Place>,
    /// The hashes of the last formats that came and got no place, as a ring.
    came: [u64; KEPT],
    next: usize,
}

struct Place {
    hash: u64,
    used: u64,
    entry: Rc<Entry>,
}

thread_local! {
    static TEMPLATES: RefCell<Templates> = const {
        RefCell::new(Templates { now: 0, places: Vec::new(), came: [0; KEPT], next: 0 })
    };
}

/// What [`Templates::find`] knows of a format.
enum Found {
    Kept(Rc<Entry>),
    /// It came before, and the template of it gets this place.
    Learn(usize),
    /// The ICU4X way.
    No,
}

impl Templates {
    fn find(&mut self, r: &Resolved, hash: u64) -> Found {
        self.now += 1;
        let now = self.now;
        let kept = (self.places.iter_mut()).find(|p| p.hash == hash && p.entry.of == *r);
        if let Some(p) = kept {
            p.used = now;
            return Found::Kept(Rc::clone(&p.entry));
        }
        if !self.came.contains(&hash) {
            self.came[self.next] = hash;
            self.next = (self.next + 1) % KEPT;
            return Found::No;
        }
        let places = &self.places;
        if places.len() < KEPT {
            return Found::Learn(places.len());
        }
        let idle = places.iter().position(|p| now - p.used > IDLE);
        idle.map_or(Found::No, Found::Learn)
    }

    fn keep(&mut self, i: usize, place: Place) {
        match self.places.get_mut(i) {
            Some(old) => *old = place,
            None => self.places.push(place),
        }
    }
}

/// A hash of the fields in which two formats of [`is_numeric`] differ most.
fn hash_of(r: &Resolved) -> u64 {
    let start = u64::from(r.components.pack()) << 16 | u64::from(r.styles.pack());
    let texts = r.locale.bytes().chain(r.time_zone.bytes());
    texts.fold(start, |h, b| {
        (h.rotate_left(5) ^ u64::from(b)).wrapping_mul(0x517C_C1B7_2722_0A95)
    })
}

/// True for the kinds of formats that can have a template (the module docs): the test
/// `each_kind_gives_the_text_of_the_icu_way` goes through them.
fn is_numeric(r: &Resolved) -> bool {
    let fields = [c::YEAR, c::MONTH, c::DAY, c::HOUR, c::MINUTE, c::SECOND];
    let digits = |(i, &v): (usize, &u8)| v == 0 || (v <= 2 && fields.contains(&i));
    // (the styles "full" and "long" have names)
    let short = |style: Option<usize>| style.is_none_or(|s| s >= 2);
    r.calendar == "gregory"
        && r.numbering_system == "latn"
        && r.cut == StyleCut::None
        && short(r.styles.date_style)
        && short(r.styles.time_style)
        && r.components.0.iter().enumerate().all(digits)
}

/// The string of the time value `ms` (a TimeClip result) in the format `r`; `None`: the ICU4X way.
pub(super) fn format(r: &Resolved, ms: i64) -> Option<String> {
    if !is_numeric(r) {
        return None;
    }
    let hash = hash_of(r);
    let entry = match TEMPLATES.with_borrow_mut(|t| t.find(r, hash)) {
        Found::Kept(entry) => entry,
        Found::No => return None,
        Found::Learn(i) => {
            // (with no borrow held: the samples run the whole ICU4X way)
            let entry = Rc::new(Entry {
                of: r.clone(),
                template: Template::learn(r),
            });
            TEMPLATES.with_borrow_mut(|t| {
                let place = Place {
                    hash,
                    used: t.now,
                    entry: Rc::clone(&entry),
                };
                t.keep(i, place);
            });
            entry
        }
    };
    entry.template.as_ref()?.format(ms)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::date_time_format::{Components, Styles, default_hour_cycle, format_ms, join};

    fn numeric(locale: &str, tz: &str, fields: &[(usize, &str)], styles: Styles) -> Resolved {
        let mut components = Components::default();
        for (i, v) in fields {
            components.set(*i, v);
        }
        let hc = super::super::index_of(&super::super::HOUR_CYCLES, &default_hour_cycle(locale));
        let has_hour = components.0[c::HOUR] != 0 || styles.time_style.is_some();
        Resolved {
            locale: locale.into(),
            calendar: "gregory".into(),
            numbering_system: "latn".into(),
            time_zone: tz.into(),
            styles: Styles {
                hour_cycle: has_hour.then_some(hc as usize),
                ..styles
            },
            components,
            hc: hc as usize,
            request: components,
            cut: StyleCut::None,
        }
    }

    /// For each format the template gives the text of the ICU4X way, or there is none.
    #[test]
    fn a_template_gives_the_text_of_the_icu_way() {
        let date = [
            (c::YEAR, "numeric"),
            (c::MONTH, "numeric"),
            (c::DAY, "numeric"),
        ];
        let time = [
            (c::HOUR, "numeric"),
            (c::MINUTE, "numeric"),
            (c::SECOND, "numeric"),
        ];
        let all = [date, time].concat();
        let two = [
            (c::YEAR, "2-digit"),
            (c::MONTH, "2-digit"),
            (c::DAY, "2-digit"),
            (c::HOUR, "2-digit"),
        ];
        let named = [
            (c::YEAR, "numeric"),
            (c::MONTH, "long"),
            (c::DAY, "numeric"),
        ];
        let none = Styles::default();
        let short = Styles {
            date_style: Some(3),
            time_style: Some(3),
            ..none
        };
        let mut templates = 0;
        for locale in [
            "en-US", "en-GB", "de", "fr", "ja", "zh", "ar-EG", "ko", "sv", "pt-BR", "he",
        ] {
            for tz in ["UTC", "America/New_York", "Asia/Kolkata", "+05:30"] {
                for (fields, styles) in [
                    (&date[..], none),
                    (&time, none),
                    (&all, none),
                    (&two, none),
                    (&named, none),
                    (&[], short),
                ] {
                    let r = numeric(locale, tz, fields, styles);
                    forget();
                    // 40 years around 1990 in steps that meet each hour, month and minute.
                    for k in -60i64..60 {
                        let ms = 631_152_000_000 + k * 10_519_201_123;
                        let icu = format_ms(&r, ms).map(|p| join(&p));
                        if let Some(text) = format(&r, ms) {
                            templates += 1;
                            assert_eq!(Some(text), icu, "{locale} {tz} {fields:?} {ms}");
                        }
                    }
                }
            }
        }
        assert!(templates > 5_000, "{templates} texts came from a template");
        // A month name has no template, and neither has a year of 3 digits.
        forget();
        let twice = |r: &Resolved, ms| [format(r, ms), format(r, ms)][1].clone();
        let r = numeric("en-US", "UTC", &named, none);
        assert_eq!(twice(&r, 0), None);
        let r = numeric("en-US", "UTC", &date, none);
        assert_eq!(twice(&r, 0).as_deref(), Some("1/1/1970"));
        assert_eq!(format(&r, -50_000_000_000_000), None);
    }

    /// Empties the table, so that the next formats get a place.
    fn forget() {
        TEMPLATES.with_borrow_mut(|t| t.places.clear());
    }

    /// Each kind of format that [`is_numeric`] takes, in a locale, an hour cycle and a time zone that go round:
    /// the text of the ICU4X way in years before 0, from 1 to 9999 and after, and at both sides of each year
    /// where one of the two changes its way.
    #[test]
    fn each_kind_gives_the_text_of_the_icu_way() {
        const LOCALES: [&str; 13] = [
            "en-US", "en-AU", "de", "ja", "sr-Latn", "ko", "bg", "pt-BR", "en-GB", "zh-TW", "hu",
            "fr-CA", "lv",
        ];
        const ZONES: [&str; 5] = [
            "UTC",
            "America/New_York",
            "Asia/Kolkata",
            "-03:30",
            "Europe/Dublin",
        ];
        const FIELDS: [usize; 6] = [c::YEAR, c::MONTH, c::DAY, c::HOUR, c::MINUTE, c::SECOND];
        const EDGES: [i64; 14] = [
            -5000, -1, 0, 1, 99, 999, 1000, 1949, 1950, 2049, 2050, 9999, 10_000, 20_000,
        ];
        let fields = (1..3u32.pow(6)).map(|k| {
            let mut components = Components::default();
            for (i, field) in FIELDS.into_iter().enumerate() {
                components.0[field] = (k / 3u32.pow(i as u32) % 3) as u8;
            }
            (components, None, None)
        });
        let style = [None, Some(2), Some(3)];
        let styles = (style.into_iter())
            .flat_map(|d| style.map(|t| (Components::default(), d, t)))
            .filter(|(_, d, t)| d.is_some() || t.is_some());
        let (mut texts, mut year) = (0, 0);
        for (k, (components, date_style, time_style)) in fields.chain(styles).enumerate() {
            let has_hour = components.0[c::HOUR] != 0 || time_style.is_some();
            for turn in 0..2 {
                let (at, hc) = (k * 2 + turn, (k / 3 + turn) % 4);
                let r = Resolved {
                    styles: Styles {
                        hour_cycle: has_hour.then_some(hc),
                        date_style,
                        time_style,
                    },
                    hc,
                    components,
                    request: components,
                    ..numeric(LOCALES[at % 13], ZONES[at % 5], &[], Styles::default())
                };
                assert!(is_numeric(&r));
                forget();
                format(&r, 0);
                for n in 0..20 {
                    // (steps that meet each year of a century, month, day, hour and minute)
                    year = (year + 337) % 9999;
                    let y = EDGES.get(n).copied().unwrap_or(year + 1);
                    let (month, day) = (1 + (n + k) % 12, 1 + (7 * n + k) % 28);
                    let days =
                        crate::date_time_format::epoch_days(y as i32, month as u8, day as u8);
                    let ms =
                        days * 86_400_000 + (n + 5 * k) as i64 % 24 * 3_600_000 + k as i64 * 61_001;
                    let icu = format_ms(&r, ms).map(|p| join(&p));
                    if let Some(text) = format(&r, ms) {
                        texts += 1;
                        assert_eq!(Some(text), icu, "{r:?} {ms}");
                    }
                }
            }
        }
        assert!(texts > 10_000, "{texts} texts came from a template");
    }

    /// The kinds that have none: a name, an era, a zone, a part of a second, other digits.
    #[test]
    fn a_format_with_other_texts_has_no_template() {
        let day = [(c::DAY, "numeric"), (c::HOUR, "numeric")];
        for (field, value) in [
            (c::WEEKDAY, "short"),
            (c::ERA, "short"),
            (c::MONTH, "narrow"),
            (c::DAY_PERIOD, "long"),
            (c::FRACTIONAL_SECOND_DIGITS, "2"),
            (c::TIME_ZONE_NAME, "longGeneric"),
        ] {
            let with = [&day[..], &[(field, value)]].concat();
            assert!(!is_numeric(&numeric("en", "UTC", &with, Styles::default())));
        }
        let plain = numeric("en", "UTC", &day, Styles::default());
        assert!(is_numeric(&plain));
        for style in [Some(0), Some(1)] {
            let with = |date_style, time_style| Styles {
                hour_cycle: None,
                date_style,
                time_style,
            };
            assert!(!is_numeric(&numeric("en", "UTC", &[], with(style, None))));
            assert!(!is_numeric(&numeric("en", "UTC", &[], with(None, style))));
        }
        let other = |change: fn(&mut Resolved)| {
            let mut r = plain.clone();
            change(&mut r);
            is_numeric(&r)
        };
        assert!(!other(|r| r.numbering_system = "arab".into()));
        assert!(!other(|r| r.calendar = "buddhist".into()));
        assert!(!other(|r| r.cut = StyleCut::Date));
    }

    /// With more formats in turn than places, the first ones keep their places, and a place that nobody uses
    /// goes to another format after [`IDLE`] calls.
    #[test]
    fn more_formats_than_places_learn_once() {
        let r = |i: usize| {
            let mut r = numeric("en", "UTC", &[(c::DAY, "numeric")], Styles::default());
            r.time_zone = format!("+{:02}:{:02}", i / 60, i % 60);
            (hash_of(&r), r)
        };
        let mut t = Templates {
            now: 0,
            places: Vec::new(),
            came: [0; KEPT],
            next: 0,
        };
        // One round over some formats: how many were kept, and how many learned.
        let mut round = |formats: &mut dyn Iterator<Item = usize>| {
            let (mut kept, mut learned) = (0, 0);
            for (hash, of) in formats.map(r) {
                match t.find(&of, hash) {
                    Found::Kept(e) => {
                        assert_eq!(e.of, of);
                        kept += 1;
                    }
                    Found::Learn(i) => {
                        let (used, template) = (t.now, None);
                        let entry = Rc::new(Entry { of, template });
                        t.keep(i, Place { hash, used, entry });
                        learned += 1;
                    }
                    Found::No => {}
                }
            }
            (kept, learned)
        };
        assert_eq!(round(&mut (0..1)), (0, 0));
        assert_eq!(round(&mut (0..KEPT)), (0, 1));
        assert_eq!(round(&mut (0..KEPT)), (1, KEPT - 1));
        for n in [KEPT, KEPT + 1, KEPT + 1, KEPT + 7, 10 * KEPT, 10 * KEPT] {
            assert_eq!(round(&mut (0..n)), (KEPT, 0), "{n} formats");
        }
        round(&mut (0..IDLE as usize).map(|_| 0));
        for want in [(1, 0), (1, 1), (2, 0)] {
            assert_eq!(round(&mut [0, 1000].into_iter()), want);
        }
    }

    /// [`civil`] is the inverse of `epoch_days`.
    #[test]
    fn a_day_gives_its_date() {
        for days in (-1_000_000..1_000_000).step_by(377).chain(-800..800) {
            let [y, m, d] = civil(days);
            assert!((1..=12).contains(&m) && (1..=31).contains(&d));
            assert_eq!(
                crate::date_time_format::epoch_days(y as i32, m as u8, d as u8),
                days
            );
        }
        assert_eq!(civil(0), [1970, 1, 1]);
        assert_eq!(civil(19_782), [2024, 2, 29]);
    }
}

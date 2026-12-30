//! Fast formatting templates with no ICU4X run (DTF-TEMPLATE): covers numeric formats
//! ("11/27/2023, 10:48:39 PM"), weekday/month-name formats ("Monday, July 15, 2024"), fixed-zone
//! styles ("Monday, July 15, 2024 at 12:34:56 PM UTC"), and `formatToParts`.
//!
//! ```text
//!  format(r, ms) ─ a template for r? ─ yes ─> the local fields of ms in its makers
//!                                    ├ r came once ─> learn: the ICU4X way for SAMPLES /
//!                                    │                NAMED_SAMPLES; for each piece the one
//!                                    │                maker (year, 2-digit hour of h12,
//!                                    │                weekday, month, fixed text, ...) that
//!                                    │                gives the exact piece in every sample
//!                                    │                └ any piece without a maker: none
//!                                    └ else ─> the ICU4X way
//! ```
//!
//! | Rule | Why |
//! |---|---|
//! | a maker matches the piece's Table 18 part type and exact text in every sample | the samples cover every hour that an hour cycle formats distinctly (0, 4, 12, 13, 22), 1 and 2 digits, both day periods, all 12 months, all 7 weekdays, and both year-ambiguity classes |
//! | the calendar "gregory" and the numbering system "latn" | the digits, 12 months and 7 weekdays are those of the makers |
//! | the years 1000 to 9999 | an earlier year has other pieces, a later one a sign or grouping. In between ICU4X knows two classes (`YearAmbiguity`): 1950..=2049 can drop the century, others cannot |
//! | no era, no fractionalSecondDigits, no flexible dayPeriod, and no zone name for non-fixed IANA zones | those depend on more than the fixed tables or vary with DST |
//!
//! The templates live in Rust memory of the thread (never in a GC slot), either directly inside
//! `CachedDtf` for `Intl.DateTimeFormat` objects or in `TEMPLATES` for `Date.prototype.toLocale*`.

use std::cell::RefCell;
use std::rc::Rc;

use ep9_temporal::tzdb::{self, Zone};
use ep9_vm::{Cx, JsResult, Local};

use super::pattern::Piece;
use super::{
    CachedDtf, Resolved, ResolvedZone, StyleCut, c, format_pieces, format_pieces_cached,
    parse_offset_minutes, part_type,
};
use crate::intl;

/// The local times of the numeric-only samples: year, month, day, hour, minute, second.
const SAMPLES: [[i64; 6]; 8] = [
    [2001, 2, 3, 4, 5, 6],
    [2023, 11, 27, 22, 48, 39],
    [2024, 12, 31, 0, 0, 0],
    [1969, 10, 9, 12, 30, 59],
    [1999, 1, 10, 13, 9, 10],
    [2010, 9, 30, 9, 10, 9],
    [2036, 7, 4, 23, 59, 58],
    // A year that needs its century: the pattern can have other widths; one digit in each field.
    [2150, 2, 3, 4, 5, 6],
];

/// The local times of the named samples: covers all 12 months (1..=12), all 7 weekdays
/// (0=Sun..=6=Sat), both AM and PM, every hour needed to separate all 4 hour cycles × 2 widths
/// (0, 4, 12, 13, 22, 23), 1- and 2-digit values in every numeric field, and both
/// `YearAmbiguity` classes (1950..=2049 and 2150), avoiding DST spring-forward transitions.
const NAMED_SAMPLES: [[i64; 6]; 13] = [
    [2001, 1, 7, 4, 5, 6],     // Jan, Sun (0), AM
    [2023, 2, 13, 22, 48, 39], // Feb, Mon (1), PM
    [2024, 3, 19, 12, 30, 59], // Mar, Tue (2), PM noon
    [2024, 4, 10, 13, 9, 10],  // Apr, Wed (3), PM 1-digit h12
    [2024, 5, 2, 9, 10, 9],    // May, Thu (4), AM
    [2024, 6, 7, 15, 0, 5],    // Jun, Fri (5), PM
    [2024, 7, 6, 23, 59, 58],  // Jul, Sat (6), PM
    [2024, 8, 4, 6, 15, 30],   // Aug, Sun (0), AM
    [2024, 9, 9, 18, 25, 45],  // Sep, Mon (1), PM
    [1969, 10, 9, 14, 35, 12], // Oct, Thu (4), PM
    [2023, 11, 22, 8, 40, 20], // Nov, Wed (3), AM
    [2024, 12, 31, 0, 0, 0],   // Dec, Tue (2), AM midnight
    [2150, 2, 3, 4, 5, 6],     // Feb, Tue (2), AM CenturyRequired
];

const HOUR: usize = 3;

/// Whether `tz` is a fixed-offset time zone whose offset and formatted zone name never change
/// with DST or historical transitions.
pub(super) fn is_fixed_zone(tz: &str) -> bool {
    matches!(tz, "UTC" | "Etc/UTC" | "Etc/GMT" | "GMT") || parse_offset_minutes(tz).is_some()
}

/// Whether `r` is eligible for a [`Template`].
pub(super) fn can_template(r: &Resolved) -> bool {
    if r.calendar != "gregory"
        || r.numbering_system != "latn"
        || r.cut != StyleCut::None
        || r.components.0[c::ERA] != 0
        || r.components.0[c::FRACTIONAL_SECOND_DIGITS] != 0
        || r.components.0[c::DAY_PERIOD] != 0
    {
        return false;
    }
    let has_zone =
        r.components.0[c::TIME_ZONE_NAME] != 0 || matches!(r.styles.time_style, Some(0 | 1));
    !has_zone || is_fixed_zone(&r.time_zone)
}

/// Whether `r` uses only numeric fields (and AM/PM), so the 8-sample [`SAMPLES`] table suffices.
fn is_numeric_only(r: &Resolved) -> bool {
    let fields = [c::YEAR, c::MONTH, c::DAY, c::HOUR, c::MINUTE, c::SECOND];
    let digits = |(i, &v): (usize, &u8)| v == 0 || (v <= 2 && fields.contains(&i));
    r.styles.date_style.is_none_or(|s| s == 3)
        && r.styles.time_style.is_none_or(|s| s >= 2)
        && r.components.0.iter().enumerate().all(digits)
}

/// Static text encoding of a [`Template`], for choosing the fastest JS string allocation path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Encoding {
    /// Every static text is pure ASCII (UTF-8 bytes == Latin-1 bytes).
    Ascii,
    /// Every static text fits in Latin-1 (`ch <= '\u{FF}'`), with at least one non-ASCII char.
    Latin1,
    /// At least one static text has a char above U+00FF.
    Unicode,
}

fn str_encoding(s: &str) -> Encoding {
    if s.is_ascii() {
        Encoding::Ascii
    } else if s.chars().all(|ch| u32::from(ch) <= 0xFF) {
        Encoding::Latin1
    } else {
        Encoding::Unicode
    }
}

fn combine_encoding(a: Encoding, b: Encoding) -> Encoding {
    match (a, b) {
        (Encoding::Unicode, _) | (_, Encoding::Unicode) => Encoding::Unicode,
        (Encoding::Latin1, _) | (_, Encoding::Latin1) => Encoding::Latin1,
        (Encoding::Ascii, Encoding::Ascii) => Encoding::Ascii,
    }
}

#[derive(Clone, Copy, Debug)]
enum Cycle {
    H11,
    H12,
    H23,
    H24,
}

impl Cycle {
    #[inline]
    fn hour(self, h: i64) -> i64 {
        match self {
            Cycle::H11 => h % 12,
            Cycle::H12 => (h + 11) % 12 + 1,
            Cycle::H23 => h,
            Cycle::H24 => (h + 23) % 24 + 1,
        }
    }
}

/// Formats `n` (`0..=9999`) with minimum `width` (`1` or `2`) into `buf`, returning byte length.
#[inline]
fn write_digits_buf(n: i64, width: usize, buf: &mut [u8; 4]) -> usize {
    let n = n as u32;
    if n < 10 {
        if width >= 2 {
            buf[0] = b'0';
            buf[1] = b'0' + n as u8;
            2
        } else {
            buf[0] = b'0' + n as u8;
            1
        }
    } else if n < 100 {
        buf[0] = b'0' + (n / 10) as u8;
        buf[1] = b'0' + (n % 10) as u8;
        2
    } else if n < 1000 {
        buf[0] = b'0' + (n / 100) as u8;
        buf[1] = b'0' + (n / 10 % 10) as u8;
        buf[2] = b'0' + (n % 10) as u8;
        3
    } else {
        let hi = n / 100;
        let lo = n % 100;
        buf[0] = b'0' + (hi / 10) as u8;
        buf[1] = b'0' + (hi % 10) as u8;
        buf[2] = b'0' + (lo / 10) as u8;
        buf[3] = b'0' + (lo % 10) as u8;
        4
    }
}

/// Appends a Latin-1-compatible string `s` into `buf[*len..]`. Returns `false` if it overflows.
#[inline]
fn push_latin1_str(buf: &mut [u8; 192], len: &mut usize, s: &str, ascii: bool) -> bool {
    if ascii || s.is_ascii() {
        let bytes = s.as_bytes();
        if *len + bytes.len() > buf.len() {
            return false;
        }
        buf[*len..*len + bytes.len()].copy_from_slice(bytes);
        *len += bytes.len();
        true
    } else {
        for ch in s.chars() {
            if *len >= buf.len() {
                return false;
            }
            buf[*len] = ch as u8;
            *len += 1;
        }
        true
    }
}

/// Converts a static template string `s` to a JS string value without bloating the atom table:
/// 1-byte ASCII hits the single-char cache, short ASCII (`<= 4` bytes, e.g. `", "`, `"AM"`,
/// `"UTC"`, `"Jan"`) hits the atom table, longer ASCII allocates Latin-1 directly.
#[inline]
fn static_part_str<'s>(cx: &mut Cx<'s>, s: &str, known_ascii: bool) -> JsResult<Local<'s>> {
    if known_ascii || s.is_ascii() {
        let bytes = s.as_bytes();
        if bytes.len() == 1 {
            return Ok(cx.string_of_unit(u16::from(bytes[0])).value());
        }
        if bytes.len() <= 4 {
            return Ok(cx.key(s).value());
        }
        return Ok(cx.new_string_latin1(bytes)?.value());
    }
    Ok(cx.new_string(s)?.value())
}

/// What writes one piece of a [`Template`].
#[derive(Clone, Debug)]
enum MakerKind {
    Text(String),
    /// A field of the local time (its index in a sample) in at least this many digits.
    Number(usize, usize),
    /// The last two digits of the year.
    ShortYear,
    /// The hour of an hour cycle, in at least this many digits.
    Hour(Cycle, usize),
    /// The day period before noon, and from noon on.
    DayPeriod(String, String),
    /// Weekday names indexed by `(days + 4).rem_euclid(7)` (0 = Sunday .. 6 = Saturday).
    Weekday(Box<[String; 7]>),
    /// Month names indexed by `(month - 1)` (0 = January .. 11 = December).
    Month(Box<[String; 12]>),
}

/// One part producer with its Table 18 part type (`"literal"`, `"year"`, `"month"`, ...).
#[derive(Clone, Debug)]
struct Maker {
    part_type: &'static str,
    kind: MakerKind,
}

impl Maker {
    /// Appends the piece text for `at` / `weekday` to `out`.
    fn write(&self, at: &[i64; 6], weekday: usize, out: &mut String) {
        let (n, width) = match &self.kind {
            MakerKind::Text(text) => return out.push_str(text),
            MakerKind::DayPeriod(am, pm) => {
                return out.push_str(if at[HOUR] < 12 { am } else { pm });
            }
            MakerKind::Weekday(names) => return out.push_str(&names[weekday]),
            MakerKind::Month(names) => return out.push_str(&names[(at[1] - 1) as usize]),
            MakerKind::Number(field, width) => (at[*field], *width),
            MakerKind::ShortYear => (at[0].rem_euclid(100), 2),
            MakerKind::Hour(cycle, width) => (cycle.hour(at[HOUR]), *width),
        };
        let mut buf = [0u8; 4];
        let len = write_digits_buf(n, width, &mut buf);
        for &b in &buf[..len] {
            out.push(b as char);
        }
    }

    /// Appends the piece bytes into a Latin-1 stack buffer. Returns `false` if it overflows.
    #[inline]
    fn write_latin1(
        &self,
        at: &[i64; 6],
        weekday: usize,
        ascii: bool,
        buf: &mut [u8; 192],
        len: &mut usize,
    ) -> bool {
        let (n, width) = match &self.kind {
            MakerKind::Text(text) => return push_latin1_str(buf, len, text, ascii),
            MakerKind::DayPeriod(am, pm) => {
                let s = if at[HOUR] < 12 { am } else { pm };
                return push_latin1_str(buf, len, s, ascii);
            }
            MakerKind::Weekday(names) => {
                return push_latin1_str(buf, len, &names[weekday], ascii);
            }
            MakerKind::Month(names) => {
                return push_latin1_str(buf, len, &names[(at[1] - 1) as usize], ascii);
            }
            MakerKind::Number(field, width) => (at[*field], *width),
            MakerKind::ShortYear => (at[0].rem_euclid(100), 2),
            MakerKind::Hour(cycle, width) => (cycle.hour(at[HOUR]), *width),
        };
        let mut digits = [0u8; 4];
        let dlen = write_digits_buf(n, width, &mut digits);
        if *len + dlen > buf.len() {
            return false;
        }
        buf[*len..*len + dlen].copy_from_slice(&digits[..dlen]);
        *len += dlen;
        true
    }

    /// Formats this piece directly as a JS string value for `formatToParts`.
    #[inline]
    fn to_js_value<'s>(
        &self,
        cx: &mut Cx<'s>,
        at: &[i64; 6],
        weekday: usize,
        known_ascii: bool,
    ) -> JsResult<Local<'s>> {
        let (n, width) = match &self.kind {
            MakerKind::Text(text) => return static_part_str(cx, text, known_ascii),
            MakerKind::DayPeriod(am, pm) => {
                let s = if at[HOUR] < 12 { am } else { pm };
                return static_part_str(cx, s, known_ascii);
            }
            MakerKind::Weekday(names) => {
                return static_part_str(cx, &names[weekday], known_ascii);
            }
            MakerKind::Month(names) => {
                return static_part_str(cx, &names[(at[1] - 1) as usize], known_ascii);
            }
            MakerKind::Number(field, width) => (at[*field], *width),
            MakerKind::ShortYear => (at[0].rem_euclid(100), 2),
            MakerKind::Hour(cycle, width) => (cycle.hour(at[HOUR]), *width),
        };
        let mut buf = [0u8; 4];
        let len = write_digits_buf(n, width, &mut buf);
        if len == 1 {
            Ok(cx.string_of_unit(u16::from(buf[0])).value())
        } else {
            Ok(cx.new_string_latin1(&buf[..len])?.value())
        }
    }

    fn encoding(&self) -> Encoding {
        match &self.kind {
            MakerKind::Text(s) => str_encoding(s),
            MakerKind::DayPeriod(am, pm) => combine_encoding(str_encoding(am), str_encoding(pm)),
            MakerKind::Weekday(names) => names.iter().fold(Encoding::Ascii, |acc, s| {
                combine_encoding(acc, str_encoding(s))
            }),
            MakerKind::Month(names) => names.iter().fold(Encoding::Ascii, |acc, s| {
                combine_encoding(acc, str_encoding(s))
            }),
            MakerKind::Number(_, _) | MakerKind::ShortYear | MakerKind::Hour(_, _) => {
                Encoding::Ascii
            }
        }
    }
}

/// Candidate maker during [`Template::learn_with`].
enum Candidate {
    Text(String),
    Number(usize, usize),
    ShortYear,
    Hour(Cycle, usize),
    DayPeriod(Option<String>, Option<String>),
    Weekday([Option<String>; 7]),
    Month([Option<String>; 12]),
}

const NONE_STR: Option<String> = None;

impl Candidate {
    fn for_piece(
        p: &Piece,
        allow_named: bool,
        fixed_zone: bool,
    ) -> Option<(&'static str, Vec<Candidate>)> {
        let Some(letter) = p.letter() else {
            return Some(("literal", vec![Candidate::Text(p.text.clone())]));
        };
        let candidates = match letter {
            'y' => vec![Candidate::Number(0, 1), Candidate::ShortYear],
            'M' | 'L' => {
                if allow_named {
                    vec![
                        Candidate::Number(1, 1),
                        Candidate::Number(1, 2),
                        Candidate::Month([NONE_STR; 12]),
                    ]
                } else {
                    vec![Candidate::Number(1, 1), Candidate::Number(1, 2)]
                }
            }
            'd' => vec![Candidate::Number(2, 1), Candidate::Number(2, 2)],
            'E' | 'c' | 'e' if allow_named => vec![Candidate::Weekday([NONE_STR; 7])],
            'a' => vec![Candidate::DayPeriod(None, None)],
            'h' | 'H' | 'K' | 'k' => [Cycle::H11, Cycle::H12, Cycle::H23, Cycle::H24]
                .into_iter()
                .flat_map(|c| [Candidate::Hour(c, 1), Candidate::Hour(c, 2)])
                .collect(),
            'm' => vec![Candidate::Number(4, 1), Candidate::Number(4, 2)],
            's' => vec![Candidate::Number(5, 1), Candidate::Number(5, 2)],
            'z' | 'Z' | 'O' | 'v' | 'V' | 'X' | 'x' if fixed_zone => {
                vec![Candidate::Text(p.text.clone())]
            }
            _ => return None,
        };
        Some((part_type(letter), candidates))
    }

    fn accept(&mut self, at: &[i64; 6], weekday: usize, text: &str) -> bool {
        let (n, width) = match self {
            Candidate::Text(s) => return s == text,
            Candidate::DayPeriod(am, pm) => {
                let slot = if at[HOUR] < 12 { am } else { pm };
                return match slot {
                    Some(existing) => existing == text,
                    None => {
                        *slot = Some(text.to_string());
                        true
                    }
                };
            }
            Candidate::Weekday(names) => {
                return match &mut names[weekday] {
                    Some(existing) => existing == text,
                    slot @ None => {
                        *slot = Some(text.to_string());
                        true
                    }
                };
            }
            Candidate::Month(names) => {
                return match &mut names[(at[1] - 1) as usize] {
                    Some(existing) => existing == text,
                    slot @ None => {
                        *slot = Some(text.to_string());
                        true
                    }
                };
            }
            Candidate::Number(field, width) => (at[*field], *width),
            Candidate::ShortYear => (at[0].rem_euclid(100), 2),
            Candidate::Hour(cycle, width) => (cycle.hour(at[HOUR]), *width),
        };
        let mut buf = [0u8; 4];
        let len = write_digits_buf(n, width, &mut buf);
        text.as_bytes() == &buf[..len]
    }

    fn into_maker(self) -> Option<MakerKind> {
        match self {
            Candidate::Text(s) => (!s.is_empty()).then_some(MakerKind::Text(s)),
            Candidate::Number(f, w) => Some(MakerKind::Number(f, w)),
            Candidate::ShortYear => Some(MakerKind::ShortYear),
            Candidate::Hour(c, w) => Some(MakerKind::Hour(c, w)),
            Candidate::DayPeriod(Some(am), Some(pm)) if !am.is_empty() && !pm.is_empty() => {
                Some(MakerKind::DayPeriod(am, pm))
            }
            Candidate::Weekday(names) => {
                let [s0, s1, s2, s3, s4, s5, s6] = names;
                let arr = [s0?, s1?, s2?, s3?, s4?, s5?, s6?];
                if arr.iter().any(String::is_empty) {
                    return None;
                }
                Some(MakerKind::Weekday(Box::new(arr)))
            }
            Candidate::Month(names) => {
                let [s0, s1, s2, s3, s4, s5, s6, s7, s8, s9, s10, s11] = names;
                let arr = [s0?, s1?, s2?, s3?, s4?, s5?, s6?, s7?, s8?, s9?, s10?, s11?];
                if arr.iter().any(String::is_empty) {
                    return None;
                }
                Some(MakerKind::Month(Box::new(arr)))
            }
            _ => None,
        }
    }
}

struct Slot {
    part_type: &'static str,
    candidates: Vec<Candidate>,
}

/// Drops empty pieces and merges adjacent literal pieces so [`Template::learn_with`] matches
/// `pattern::parts(&pieces)` 1-to-1.
fn normalize_pieces(pieces: Vec<Piece>) -> Vec<Piece> {
    let mut out: Vec<Piece> = Vec::with_capacity(pieces.len());
    for p in pieces {
        if p.text.is_empty() {
            continue;
        }
        if p.is_literal()
            && let Some(last) = out.last_mut()
            && last.is_literal()
        {
            last.text.push_str(&p.text);
            continue;
        }
        out.push(p);
    }
    out
}

/// The local times of a `[[TimeZone]]`.
#[derive(Clone, Copy, Debug)]
enum Clock {
    Utc,
    Offset(i64),
    Zone(Zone),
}

impl Clock {
    fn of(tz: &str) -> Option<Clock> {
        if matches!(tz, "UTC" | "Etc/UTC" | "Etc/GMT" | "GMT") {
            return Some(Clock::Utc);
        }
        match parse_offset_minutes(tz) {
            Some(0) => Some(Clock::Utc),
            Some(m) => {
                // Only template fixed offsets accepted by `zoned_at`'s `UtcOffset` (±18:00) so
                // pre-warmup ICU4X and post-warmup template formatting never disagree.
                let secs = m * 60;
                icu_time::zone::UtcOffset::try_from_seconds(secs)
                    .ok()
                    .map(|_| Clock::Offset(i64::from(secs)))
            }
            None => tzdb::zone(tz).map(Clock::Zone),
        }
    }

    fn from_resolved_zone(zone: ResolvedZone) -> Option<Clock> {
        match zone {
            ResolvedZone::FixedUtc(_) => Some(Clock::Utc),
            ResolvedZone::FixedOffset { offset_secs, .. } => {
                if offset_secs == 0 {
                    Some(Clock::Utc)
                } else {
                    icu_time::zone::UtcOffset::try_from_seconds(offset_secs)
                        .ok()
                        .map(|_| Clock::Offset(i64::from(offset_secs)))
                }
            }
            ResolvedZone::Iana { zone, .. } => Some(Clock::Zone(zone)),
            ResolvedZone::Unknown => None,
        }
    }

    /// The days since 1970-01-01 and local `[year, month, day, hour, minute, second]` at `ms`.
    #[inline]
    fn at_with_days(self, ms: i64) -> (i64, [i64; 6]) {
        let utc = ms.div_euclid(1000);
        let local = match self {
            Clock::Utc => utc,
            Clock::Offset(s) => utc + s,
            Clock::Zone(zone) => utc + i64::from(zone.offset_at(utc).0),
        };
        let (days, s) = (local.div_euclid(86_400), local.rem_euclid(86_400));
        let [y, m, d] = civil(days);
        (days, [y, m, d, s / 3600, s / 60 % 60, s % 60])
    }
}

/// The proleptic Gregorian date of the day `days` since 1970-01-01 (the inverse of
/// `super::epoch_days`): years from March on, so a leap day is the last one.
#[inline]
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

thread_local! {
    /// Reusable buffer for non-Latin-1 (or >192-byte) template formatting into `Cx`.
    static SCRATCH: RefCell<String> = const { RefCell::new(String::new()) };
}

/// The makers of a format, its clock, and its static text encoding.
#[derive(Debug)]
pub(super) struct Template {
    clock: Clock,
    makers: Vec<Maker>,
    encoding: Encoding,
}

impl Template {
    /// Learns a template for `r` using `clock` and `get_pieces`.
    fn learn_with(
        r: &Resolved,
        clock: Clock,
        mut get_pieces: impl FnMut(i64) -> Option<Vec<Piece>>,
    ) -> Option<Template> {
        let numeric_only = is_numeric_only(r);
        let samples: &[[i64; 6]] = if numeric_only {
            &SAMPLES
        } else {
            &NAMED_SAMPLES
        };
        let allow_named = !numeric_only;
        let fixed_zone = is_fixed_zone(&r.time_zone);
        let mut slots: Vec<Slot> = Vec::new();
        for (i, want) in samples.iter().enumerate() {
            let [y, m, d, h, min, s] = *want;
            let day = super::epoch_days(y as i32, m as u8, d as u8);
            let utc = day * 86_400 + h * 3600 + min * 60 + s;
            let (_, there) = clock.at_with_days(utc * 1000);
            let [ty, tm, td, th, tmin, ts] = there;
            let there_day = super::epoch_days(ty as i32, tm as u8, td as u8);
            let offset = there_day * 86_400 + th * 3600 + tmin * 60 + ts - utc;
            let ms = (utc - offset) * 1000;
            let (days, at) = clock.at_with_days(ms);
            if at != *want {
                return None;
            }
            let weekday = (days + 4).rem_euclid(7) as usize;
            let pieces = normalize_pieces(get_pieces(ms)?);
            if i == 0 {
                slots = Vec::with_capacity(pieces.len());
                for p in &pieces {
                    let (pt, candidates) = Candidate::for_piece(p, allow_named, fixed_zone)?;
                    slots.push(Slot {
                        part_type: pt,
                        candidates,
                    });
                }
            }
            if slots.len() != pieces.len() {
                return None;
            }
            for (slot, p) in slots.iter_mut().zip(&pieces) {
                let pt = p.letter().map_or("literal", part_type);
                if pt != slot.part_type {
                    return None;
                }
                slot.candidates
                    .retain_mut(|c| c.accept(&at, weekday, &p.text));
                if slot.candidates.is_empty() {
                    return None;
                }
            }
        }
        let mut makers: Vec<Maker> = Vec::with_capacity(slots.len());
        for slot in slots {
            let kind = slot
                .candidates
                .into_iter()
                .find_map(Candidate::into_maker)?;
            if slot.part_type == "literal"
                && let MakerKind::Text(text) = &kind
                && let Some(last) = makers.last_mut()
                && last.part_type == "literal"
                && let MakerKind::Text(prev) = &mut last.kind
            {
                prev.push_str(text);
                continue;
            }
            makers.push(Maker {
                part_type: slot.part_type,
                kind,
            });
        }
        let encoding = makers.iter().fold(Encoding::Ascii, |acc, m| {
            combine_encoding(acc, m.encoding())
        });
        Some(Template {
            clock,
            makers,
            encoding,
        })
    }

    /// Learns a template for `r`.
    pub(super) fn learn(r: &Resolved) -> Option<Template> {
        if !can_template(r) {
            return None;
        }
        let clock = Clock::of(&r.time_zone)?;
        Self::learn_with(r, clock, |ms| format_pieces(r, ms))
    }

    /// Learns a template for `cached`, reusing its pre-resolved zone and locale data.
    pub(super) fn learn_cached(cached: &CachedDtf) -> Option<Template> {
        if !can_template(&cached.resolved) {
            return None;
        }
        let clock = Clock::from_resolved_zone(cached.zone_cache)?;
        Self::learn_with(&cached.resolved, clock, |ms| {
            format_pieces_cached(cached, ms)
        })
    }

    /// Formats `ms` into a Rust `String`. Returns `None` outside years `1000..=9999`.
    #[cfg(test)]
    pub(super) fn format(&self, ms: i64) -> Option<String> {
        let (days, at) = self.clock.at_with_days(ms);
        if !(1000..=9999).contains(&at[0]) {
            return None;
        }
        let weekday = (days + 4).rem_euclid(7) as usize;
        let mut out = String::with_capacity(64);
        for m in &self.makers {
            m.write(&at, weekday, &mut out);
        }
        Some(out)
    }

    /// Formats `ms` into `(type, value)` parts (for unit tests).
    #[cfg(test)]
    pub(super) fn format_to_parts(&self, ms: i64) -> Option<Vec<(&'static str, String)>> {
        let (days, at) = self.clock.at_with_days(ms);
        if !(1000..=9999).contains(&at[0]) {
            return None;
        }
        let weekday = (days + 4).rem_euclid(7) as usize;
        let mut out = Vec::with_capacity(self.makers.len());
        for m in &self.makers {
            let mut val = String::new();
            m.write(&at, weekday, &mut val);
            out.push((m.part_type, val));
        }
        Some(out)
    }

    /// Formats `ms` directly into a JS string on `cx` (stack Latin-1 buffer, 0 Rust heap allocs
    /// for ASCII/Latin-1 formats). Returns `Ok(None)` outside years `1000..=9999`.
    pub(super) fn format_to_js<'s>(&self, cx: &mut Cx<'s>, ms: i64) -> JsResult<Option<Local<'s>>> {
        let (days, at) = self.clock.at_with_days(ms);
        if !(1000..=9999).contains(&at[0]) {
            return Ok(None);
        }
        let weekday = (days + 4).rem_euclid(7) as usize;
        if self.encoding != Encoding::Unicode {
            let mut buf = [0u8; 192];
            let mut len = 0usize;
            let ascii = self.encoding == Encoding::Ascii;
            let mut fits = true;
            for m in &self.makers {
                if !m.write_latin1(&at, weekday, ascii, &mut buf, &mut len) {
                    fits = false;
                    break;
                }
            }
            if fits {
                return Ok(Some(cx.new_string_latin1(&buf[..len])?.into()));
            }
        }
        SCRATCH.with_borrow_mut(|out| {
            out.clear();
            for m in &self.makers {
                m.write(&at, weekday, out);
            }
            Ok(Some(cx.new_string(out)?.into()))
        })
    }

    /// Formats `ms` directly into a JS array of `{ type, value }` objects using the realm-scoped
    /// part template and `LateArray`. Returns `Ok(None)` outside years `1000..=9999`.
    pub(super) fn format_to_parts_js<'s>(
        &self,
        cx: &mut Cx<'s>,
        ms: i64,
    ) -> JsResult<Option<Local<'s>>> {
        let (days, at) = self.clock.at_with_days(ms);
        if !(1000..=9999).contains(&at[0]) {
            return Ok(None);
        }
        cx.poll_interrupt()?;
        let weekday = (days + 4).rem_euclid(7) as usize;
        let known_ascii = self.encoding == Encoding::Ascii;
        let tmpl = intl::part_template(cx)?;
        let len = self.makers.len() as u64;
        let mut arr = cx.late_array(len);
        for (i, m) in self.makers.iter().enumerate() {
            let t = cx.key(m.part_type).value();
            let v = m.to_js_value(cx, &at, weekday, known_ascii)?;
            let o = intl::make_part_object(cx, tmpl, t, v)?;
            cx.put_late(&mut arr, i as u64, o.into())?;
        }
        Ok(Some(cx.end_late_array(arr, len).into()))
    }
}

/// The most templates of a thread (for `Date.prototype.toLocale*`).
const KEPT: usize = 64;

/// A template goes for another one only when it was not used in so many calls: with more formats
/// in turn than places, the first ones keep theirs and the others take the ICU4X way, so no loop
/// learns again and again.
const IDLE: u64 = 8192;

/// A resolved format and its template, if it has one.
struct Entry {
    of: Resolved,
    template: Option<Template>,
}

/// The templates of a thread. A format has one from its second time on: [`Template::learn`] costs
/// as much as some 8-13 formats.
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

/// A hash of the fields in which two templatable formats differ most.
fn hash_of(r: &Resolved) -> u64 {
    let start = u64::from(r.components.pack()) << 16 | u64::from(r.styles.pack());
    let texts = r.locale.bytes().chain(r.time_zone.bytes());
    texts.fold(start, |h, b| {
        (h.rotate_left(5) ^ u64::from(b)).wrapping_mul(0x517C_C1B7_2722_0A95)
    })
}

fn lookup_or_learn(r: &Resolved) -> Option<Rc<Entry>> {
    if !can_template(r) {
        return None;
    }
    let hash = hash_of(r);
    match TEMPLATES.with_borrow_mut(|t| t.find(r, hash)) {
        Found::Kept(entry) => Some(entry),
        Found::No => None,
        Found::Learn(i) => {
            // With no borrow held: the samples run the whole ICU4X way.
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
            Some(entry)
        }
    }
}

/// The string of the time value `ms` (a TimeClip result) in the format `r`; `None`: the ICU4X way.
#[cfg(test)]
pub(super) fn format(r: &Resolved, ms: i64) -> Option<String> {
    lookup_or_learn(r)?.template.as_ref()?.format(ms)
}

/// Formats `ms` directly into a JS string on `cx` via `TEMPLATES` (used by `to_locale_string`).
pub(super) fn format_to_js<'s>(
    cx: &mut Cx<'s>,
    r: &Resolved,
    ms: i64,
) -> JsResult<Option<Local<'s>>> {
    let Some(entry) = lookup_or_learn(r) else {
        return Ok(None);
    };
    match entry.template.as_ref() {
        Some(t) => t.format_to_js(cx, ms),
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::date_time_format::{Components, Styles, default_hour_cycle, format_ms, join};

    fn make_resolved(locale: &str, tz: &str, fields: &[(usize, &str)], styles: Styles) -> Resolved {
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
                    let r = make_resolved(locale, tz, fields, styles);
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
        // Named month now gets a template; era has no template; 3-digit year falls back to None.
        forget();
        let twice = |r: &Resolved, ms| [format(r, ms), format(r, ms)][1].clone();
        let r = make_resolved("en-US", "UTC", &named, none);
        assert_eq!(twice(&r, 0).as_deref(), Some("January 1, 1970"));
        let era = make_resolved(
            "en-US",
            "UTC",
            &[(c::ERA, "short"), (c::YEAR, "numeric")],
            none,
        );
        assert_eq!(twice(&era, 0), None);
        let r = make_resolved("en-US", "UTC", &date, none);
        assert_eq!(twice(&r, 0).as_deref(), Some("1/1/1970"));
        assert_eq!(format(&r, -50_000_000_000_000), None);
    }

    /// Empties the table, so that the next formats get a place.
    fn forget() {
        TEMPLATES.with_borrow_mut(|t| t.places.clear());
    }

    /// Each kind of numeric format in a locale, hour cycle and time zone that go round:
    /// the text of the ICU4X way in years before 0, from 1 to 9999 and after, and at both sides
    /// of each year where one of the two changes its way.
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
                    ..make_resolved(LOCALES[at % 13], ZONES[at % 5], &[], Styles::default())
                };
                assert!(can_template(&r));
                forget();
                format(&r, 0);
                for n in 0..20 {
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

    /// All 4 dateStyle × 4 timeStyle combinations (plus each style alone) across 15 locales and
    /// fixed & DST zones: both `format` text AND `formatToParts` `(type, value)` pairs match
    /// `format_ms` bit-for-bit across all 12 months, all 7 weekdays, all hours, and edge years.
    #[test]
    fn styles_and_parts_match_icu_across_locales_and_zones() {
        const LOCALES: [&str; 15] = [
            "en-US", "en-GB", "de", "fr", "ja", "zh", "ar-EG", "ko", "ru", "pl", "es", "pt-BR",
            "he", "sv", "tr",
        ];
        const ZONES: [&str; 5] = ["UTC", "Etc/UTC", "GMT", "+05:30", "America/New_York"];

        // 12 dates covering all 12 months (1..=12), all 7 weekdays (0..=6), and key hours.
        let mut timestamps: Vec<(i32, i64)> = Vec::new();
        let hours = [0i64, 1, 4, 9, 11, 12, 13, 15, 18, 21, 22, 23];
        for m in 1..=12u8 {
            let d = (m % 7) + 1;
            let days = crate::date_time_format::epoch_days(2024, m, d);
            let h = hours[(m - 1) as usize];
            let ms =
                days * 86_400_000 + h * 3_600_000 + i64::from(m) * 60_000 + i64::from(d) * 1000;
            timestamps.push((2024, ms));
        }
        // 7 consecutive days covering every weekday 0..=6 in a fixed month.
        for d in 1..=7u8 {
            let days = crate::date_time_format::epoch_days(2026, 7, d);
            let ms = days * 86_400_000 + i64::from(d) * 3_600_000 + 34 * 60_000 + 56 * 1000;
            timestamps.push((2026, ms));
        }
        // Edge years (999 and 10000 must return None; 1000..=9999 must match ICU4X).
        for y in [999i32, 1000, 1949, 1950, 2049, 2050, 9999, 10000] {
            let days = crate::date_time_format::epoch_days(y, 6, 15);
            let ms = days * 86_400_000 + 14 * 3_600_000 + 5 * 60_000 + 9 * 1000;
            timestamps.push((y, ms));
        }

        let check =
            |locale: &str, tz: &str, ds: Option<usize>, ts: Option<usize>, hits: &mut usize| {
                let r = make_resolved(
                    locale,
                    tz,
                    &[],
                    Styles {
                        hour_cycle: None,
                        date_style: ds,
                        time_style: ts,
                    },
                );
                let is_dst_zone_name = matches!(ts, Some(0 | 1)) && !is_fixed_zone(tz);
                if is_dst_zone_name {
                    assert!(
                        !can_template(&r),
                        "DST zone with full/long timeStyle must not template"
                    );
                    assert!(Template::learn(&r).is_none());
                    return;
                }
                let Some(tmpl) = Template::learn(&r) else {
                    return;
                };
                *hits += 1;
                for &(y, ms) in &timestamps {
                    if !(1000..=9999).contains(&y) {
                        assert_eq!(tmpl.format(ms), None, "{locale} {tz} {ds:?} {ts:?} y={y}");
                        assert_eq!(
                            tmpl.format_to_parts(ms),
                            None,
                            "{locale} {tz} {ds:?} {ts:?} y={y}"
                        );
                        continue;
                    }
                    let icu_parts = format_ms(&r, ms).expect("ICU4X parts");
                    let icu_text = join(&icu_parts);
                    let got_text = tmpl.format(ms).expect("template text");
                    let got_parts = tmpl.format_to_parts(ms).expect("template parts");
                    assert_eq!(
                        got_text, icu_text,
                        "text mismatch {locale} {tz} {ds:?} {ts:?} {ms}"
                    );
                    assert_eq!(
                        got_parts, icu_parts,
                        "parts mismatch {locale} {tz} {ds:?} {ts:?} {ms}"
                    );
                }
            };

        let mut hits = 0usize;
        // All 15 locales × all 4×4 (dateStyle, timeStyle) in UTC, plus dateStyle-only & timeStyle-only.
        for (li, locale) in LOCALES.into_iter().enumerate() {
            for ds in 0..4usize {
                for ts in 0..4usize {
                    check(locale, "UTC", Some(ds), Some(ts), &mut hits);
                }
                check(
                    locale,
                    ZONES[(li + ds) % ZONES.len()],
                    Some(ds),
                    None,
                    &mut hits,
                );
                check(
                    locale,
                    ZONES[(li + ds) % ZONES.len()],
                    None,
                    Some(ds),
                    &mut hits,
                );
            }
        }
        // All 5 zones × all 4×4 styles on 5 representative locales (ASCII, Latin-1, CJK, Cyrillic).
        for locale in ["en-US", "de", "fr", "ja", "ru"] {
            for tz in ZONES {
                for ds in 0..4usize {
                    for ts in 0..4usize {
                        check(locale, tz, Some(ds), Some(ts), &mut hits);
                    }
                }
            }
        }
        // Explicitly verify our key benchmark formats get templates.
        let full = make_resolved(
            "en-US",
            "UTC",
            &[],
            Styles {
                hour_cycle: None,
                date_style: Some(0),
                time_style: Some(1),
            },
        );
        let full_t = Template::learn(&full).expect("en-US full/long UTC must learn template");
        assert_eq!(full_t.encoding, Encoding::Ascii);
        let med = make_resolved(
            "en-US",
            "UTC",
            &[],
            Styles {
                hour_cycle: None,
                date_style: Some(2),
                time_style: Some(2),
            },
        );
        let med_t = Template::learn(&med).expect("en-US medium/medium UTC must learn template");
        assert_eq!(med_t.encoding, Encoding::Ascii);
        assert!(
            hits > 400,
            "expected >400 learned style templates, got {hits}"
        );
    }

    /// Formats that must NOT produce a template: era, flexible dayPeriod, fractionalSecondDigits,
    /// zone names on DST/non-fixed zones, non-latn digits, non-gregory calendars, StyleCut.
    #[test]
    fn a_format_with_other_texts_has_no_template() {
        let day = [(c::DAY, "numeric"), (c::HOUR, "numeric")];
        for (field, value) in [
            (c::ERA, "short"),
            (c::DAY_PERIOD, "long"),
            (c::FRACTIONAL_SECOND_DIGITS, "2"),
        ] {
            let with = [&day[..], &[(field, value)]].concat();
            assert!(!can_template(&make_resolved(
                "en",
                "UTC",
                &with,
                Styles::default()
            )));
        }
        // Zone name / full & long timeStyle: allowed on fixed zones, forbidden on DST IANA zones.
        let with_tz = [&day[..], &[(c::TIME_ZONE_NAME, "short")]].concat();
        assert!(can_template(&make_resolved(
            "en",
            "UTC",
            &with_tz,
            Styles::default()
        )));
        assert!(can_template(&make_resolved(
            "en",
            "+05:30",
            &with_tz,
            Styles::default()
        )));
        assert!(!can_template(&make_resolved(
            "en",
            "America/New_York",
            &with_tz,
            Styles::default()
        )));
        for style in [Some(0), Some(1)] {
            let time_only = Styles {
                hour_cycle: None,
                date_style: None,
                time_style: style,
            };
            assert!(can_template(&make_resolved("en", "UTC", &[], time_only)));
            assert!(can_template(&make_resolved(
                "en",
                "Etc/UTC",
                &[],
                time_only
            )));
            assert!(can_template(&make_resolved("en", "GMT", &[], time_only)));
            assert!(can_template(&make_resolved("en", "+05:30", &[], time_only)));
            assert!(!can_template(&make_resolved(
                "en",
                "America/New_York",
                &[],
                time_only
            )));
            assert!(
                Template::learn(&make_resolved("en", "America/New_York", &[], time_only)).is_none()
            );
        }
        // Weekday & month names are now supported.
        for (field, value) in [(c::WEEKDAY, "short"), (c::MONTH, "long")] {
            let with = [&day[..], &[(field, value)]].concat();
            assert!(can_template(&make_resolved(
                "en",
                "UTC",
                &with,
                Styles::default()
            )));
        }
        let plain = make_resolved("en", "UTC", &day, Styles::default());
        assert!(can_template(&plain));
        let other = |change: fn(&mut Resolved)| {
            let mut r = plain.clone();
            change(&mut r);
            can_template(&r)
        };
        assert!(!other(|r| r.numbering_system = "arab".into()));
        assert!(!other(|r| r.calendar = "buddhist".into()));
        assert!(!other(|r| r.cut = StyleCut::Date));
    }

    /// With more formats in turn than places, the first ones keep their places, and a place that
    /// nobody uses goes to another format after [`IDLE`] calls.
    #[test]
    fn more_formats_than_places_learn_once() {
        let r = |i: usize| {
            let mut r = make_resolved("en", "UTC", &[(c::DAY, "numeric")], Styles::default());
            r.time_zone = format!("+{:02}:{:02}", i / 60, i % 60);
            (hash_of(&r), r)
        };
        let mut t = Templates {
            now: 0,
            places: Vec::new(),
            came: [0; KEPT],
            next: 0,
        };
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

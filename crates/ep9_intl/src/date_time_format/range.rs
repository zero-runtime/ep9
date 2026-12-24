//! Intl.DateTimeFormat.prototype.formatRange and formatRangeToParts (ECMA-402 §11.3.5,
//! §11.3.6; ids 45.5 and 45.6; INTL W5 DTF-RANGE): PartitionDateTimeRangePattern on the
//! pieces of the W4 format path, in the ICU4C form that V8 and test262 follow.
//!
//! ```text
//! formatRange(x, y) ─ RequireInternalSlot; undefined -> TypeError (before ToNumber)
//!   ─ ToDateTimeFormattable x, y ─ Temporal: the same kind (else TypeError), the per-kind
//!     format and the ISO fields (HandleDateTimeValue); a number: TimeClip (NaN -> RangeError)
//!   ─ px, py: the pieces of format(x), format(y) (`format_pieces_at`, `pattern::adjust`)
//!   ─ no local field value differs down to the smallest field of the format ("practically
//!     equal"; the values, not the texts: `differences`) ─> px, all "shared"
//!   ─ date and time fields, the date the same ─> the date of px, its joiner, the range of
//!     the time pieces (ICU4C: the date plus the time range)
//!   ─ a time-only format on the same date (or the time of the same date): the collapse
//!     (`collapse`; a field that it writes once must be the same at both ends): the
//!     ICU4X range output of the time field set (DateRangeFormatter<TimeFieldSet>), read
//!     through writeable::PartsWrite: the fields of its RANGE_START part are a prefix of
//!     the time fields of px, the fields of its RANGE_END part a suffix of those of py, and
//!     the text between is the separator ("1:00 – 3:30 PM"); a template that does not fit
//!     the pieces (a field that the W4 path drops or adds, fractional seconds) ─> the fallback
//!   ─ a date-only format (a date or a calendar period field set), another date: the same
//!     collapse, with a template read from the ICU4X range patterns data of the field set
//!     (`date_template`; "Jan 3 – 5, 2019"): the pattern of the greatest date field that
//!     differs, not the ICU4X range formatter (`range_formatter_for`); a date field that it
//!     writes once must have the same calendar value at both ends (`same_date_values`), and
//!     a month name the context of the single format (`fit`)
//!   ─ else the fallback: px, the range glue of the locale (DatetimePatternsRangeGlueV1), py
//!     ("Jan 3, 2019, 1:00 PM – Jan 5, 2019, 3:30 PM")
//!   ─ sources: the ICU4C rule (FormattedValueFieldPositionIteratorImpl::addOverlapSpans):
//!     the field types that occur twice; from the first to the last of their first
//!     occurrences "startRange", of their second occurrences "endRange", the rest "shared"
//! ```
//!
//! No ICU4X object is in a slot: the range formatters and the glue live in `crate::cache`
//! (INTL-I1-D7). No float math (H36): a time value goes through `time_clip` only.

use std::fmt;
use std::rc::Rc;

use ep9_temporal::intl_view::{self, Kind};
use ep9_vm::{Args, Cx, JsResult, Local};
use icu_calendar::Iso;
use icu_calendar::types::YearAmbiguity;
use icu_datetime::DateTimeFormatterPreferences;
use icu_datetime::fieldsets::enums::{
    CalendarPeriodFieldSet, CompositeFieldSet, DateFieldSet, TimeFieldSet,
};
use icu_datetime::options::{Length, YearStyle};
use icu_datetime::parts::{RANGE_END, RANGE_START};
use icu_datetime::provider::range_patterns::{
    DateGreatestDifferenceField, PackedRangePatterns, PatternsByGreatestDifferenceULE,
    RangePatternInfo,
};
use icu_datetime::range::DateRangeFormatter;
use icu_locale_core::Locale;
use icu_time::zone::models::AtTime;
use icu_time::{TimeZoneInfo, ZonedDateTime};
use writeable::{Part, PartsWrite, Writeable};

use super::pattern::{self, Piece};
use super::{
    Resolved, StyleCut, c, field_set, format_pieces_at, part_type, plain_input, prefs_tag, read,
    temporal_format, time_clip, zoned,
};
use crate::cache::{self, Service};
use crate::number_format::range::Source;
use crate::tag;

/// The ICU4X input of one end of the range.
type Input = ZonedDateTime<Iso, TimeZoneInfo<AtTime>>;

/// The cache bit of a range formatter (the `formatter_for` keys are below 2^40).
const RANGE_BIT: u64 = 1 << 40;

/// The cache options of the range glue of a locale (no formatter key has this value; the
/// decimal sign of `pattern::adjust` uses `u64::MAX`).
const GLUE_KEY: u64 = u64::MAX - 1;

/// Where a piece of the range comes from: the format of x, of y, or the range separator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Origin {
    X,
    Y,
    Separator,
}

/// A part of the range result: the Table 18 type, the value and the source.
type RangePart = (&'static str, String, Source);

// ---- the builtins ---------------------------------------------------------------------------

/// Intl.DateTimeFormat.prototype.formatRange ( startDate, endDate ) (11.3.5).
pub(super) fn format_range<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    // 4. Return ? FormatDateTimeRange(dtf, startDate, endDate): the string of the parts.
    let parts = range_parts(cx, this, args)?;
    let s: String = parts.iter().map(|(_, v, _)| v.as_str()).collect();
    Ok(cx.new_string(&s)?.into())
}

/// Intl.DateTimeFormat.prototype.formatRangeToParts ( startDate, endDate ) (11.3.6).
pub(super) fn format_range_to_parts<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    // 4. Return ? FormatDateTimeRangeToParts(dtf, startDate, endDate) (11.5.11): an array of
    //    { type, value, source } in order.
    let parts = range_parts(cx, this, args)?;
    let array = cx.new_array();
    for (i, (t, v, s)) in parts.iter().enumerate() {
        cx.poll_interrupt()?;
        let o = cx.new_object();
        let t = cx.new_string(t)?;
        cx.create_data_property_or_throw(o, "type", t)?;
        let v = cx.new_string(v)?;
        cx.create_data_property_or_throw(o, "value", v)?;
        let s = cx.new_string(s.name())?;
        cx.create_data_property_or_throw(o, "source", s)?;
        cx.create_data_property_index_or_throw(array, i as u64, o)?;
    }
    Ok(array.into())
}

/// Steps 1-3 of formatRange and formatRangeToParts, then PartitionDateTimeRangePattern
/// (11.5.9, ECMA-402 with Temporal) of the two arguments: the parts with their sources.
fn range_parts<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Vec<RangePart>> {
    // 1-2. Let dtf be the this value; ? RequireInternalSlot(dtf, [[InitializedDateTimeFormat]]).
    let r = read(cx, this)?;
    // 3. If startDate is undefined or endDate is undefined, throw a TypeError exception.
    let (start, end) = (args.get(0), args.get(1));
    if start.is_undefined() || end.is_undefined() {
        return Err(cx.throw_type_error(
            "Intl.DateTimeFormat: formatRange needs a start date and an end date",
        ));
    }
    // FormatDateTimeRange 1-2. Let x be ? ToDateTimeFormattable(startDate); let y be
    // ? ToDateTimeFormattable(endDate): a Temporal object other than a Duration stays, else
    // ? ToNumber (x first).
    let kx = temporal_kind(cx, start);
    let nx = match kx {
        Some(_) => 0.0,
        None => cx.to_number(start)?,
    };
    let ky = temporal_kind(cx, end);
    let ny = match ky {
        Some(_) => 0.0,
        None => cx.to_number(end)?,
    };
    // PartitionDateTimeRangePattern 1. If IsTemporalObject(x) or IsTemporalObject(y), then
    //   a. If SameTemporalType(x, y) is false, throw a TypeError exception.
    // 2-3. HandleDateTimeValue(dtf, x), then (dtf, y): the format and the ICU4X inputs.
    let (t, ix, iy) = match (kx, ky) {
        (None, None) => {
            // HandleDateTimeOthers: TimeClip; NaN is a RangeError (x first).
            let (Some(a), Some(b)) = (time_clip(nx), time_clip(ny)) else {
                return Err(cx.throw_range_error("Invalid time value"));
            };
            let (ix, iy) = (zoned(&r.time_zone, a), zoned(&r.time_zone, b));
            (r, ix, iy)
        }
        (Some(a), Some(b)) if a == b => {
            let (t, ix) = temporal_input(cx, &r, a, start)?;
            let (_, iy) = temporal_input(cx, &r, b, end)?;
            (t, ix, iy)
        }
        _ => {
            return Err(cx.throw_type_error(
                "Intl.DateTimeFormat: the start and end of a range must be of the same type",
            ));
        }
    };
    match range_pieces(&t, &ix, &iy) {
        Some((pieces, single)) => Ok(to_parts(&pieces, single)),
        None => Err(cx.throw_type_error("Intl.DateTimeFormat: no date-time data")),
    }
}

/// The Temporal kind of `v` if ToDateTimeFormattable keeps it (a Temporal object other than
/// a Duration).
fn temporal_kind(cx: &Cx<'_>, v: Local<'_>) -> Option<Kind> {
    intl_view::kind(cx, v).filter(|k| *k != Kind::Duration)
}

/// HandleDateTimeValue ( dateTimeFormat, x ) for the Temporal value `v` of the kind `kind`
/// (ECMA-402 with Temporal; the checks of `format_temporal`, in its order): a TypeError for a
/// ZonedDateTime, a RangeError for a calendar that is not the calendar of `r` (or iso8601
/// for PlainDate and PlainDateTime), a TypeError for a null format. The format of the kind
/// and the ICU4X input.
fn temporal_input<'s>(
    cx: &mut Cx<'s>,
    r: &Resolved,
    kind: Kind,
    v: Local<'s>,
) -> JsResult<(Resolved, Input)> {
    if kind == Kind::ZonedDateTime {
        return Err(cx.throw_type_error(
            "Intl.DateTimeFormat cannot format a Temporal.ZonedDateTime: use its toLocaleString",
        ));
    }
    if let Some(cal) = intl_view::calendar_id(cx, v)? {
        let iso_ok = matches!(kind, Kind::PlainDate | Kind::PlainDateTime);
        if cal != r.calendar && !(iso_ok && cal == "iso8601") {
            return Err(cx.throw_range_error(&format!(
                "the calendar {cal} of the Temporal value is not the calendar {} of the format",
                r.calendar
            )));
        }
    }
    let Some(t) = temporal_format(r, kind, false) else {
        return Err(cx.throw_type_error(
            "Intl.DateTimeFormat: the options have no field of this Temporal type",
        ));
    };
    let input = match intl_view::epoch_ns(cx, v)? {
        // An Instant: the epoch milliseconds (the floor) in the zone of the format.
        Some(ns) => zoned(&t.time_zone, ns.div_euclid(1_000_000) as i64),
        None => plain_input(cx, v)?,
    };
    Ok((t, input))
}

// ---- the range of two formatted values ------------------------------------------------------

/// Whether the UTS 35 field letter `ch` is a time field (a time zone name too: ICU4C puts it
/// in the time skeleton).
fn is_time_letter(ch: char) -> bool {
    matches!(
        ch,
        'h' | 'H'
            | 'K'
            | 'k'
            | 'm'
            | 's'
            | 'S'
            | 'A'
            | 'a'
            | 'b'
            | 'B'
            | 'z'
            | 'Z'
            | 'O'
            | 'v'
            | 'V'
            | 'X'
            | 'x'
    )
}

/// The part type of a piece ("literal" for a literal).
fn piece_type(p: &Piece) -> &'static str {
    p.field.map_or("literal", |(ch, _)| part_type(ch))
}

/// The index and part type of each field piece of `ps`.
fn fields(ps: &[Piece]) -> Vec<(usize, &'static str)> {
    ps.iter()
        .enumerate()
        .filter(|(_, p)| p.field.is_some())
        .map(|(i, p)| (i, piece_type(p)))
        .collect()
}

/// The Table 7 rank (ECMA-402 range pattern fields: era, year, month, day, AmPm and
/// dayPeriod, hour, minute, second, fractional second) of the UTS 35 field letter `ch`; the
/// weekday goes with the day, a year name with the year. `None`: not a Table 7 field (a time
/// zone name).
fn rank(ch: char) -> Option<u8> {
    Some(match ch {
        'G' => 0,
        'y' | 'Y' | 'u' | 'U' | 'r' => 1,
        'M' | 'L' => 2,
        'd' | 'E' | 'c' | 'e' => 3,
        'a' | 'b' | 'B' => 4,
        'h' | 'H' | 'K' | 'k' => 5,
        'm' => 6,
        's' => 7,
        'S' => 8,
        _ => return None,
    })
}

/// The local field values of an end of the range (ToLocalTime in the calendar of the
/// format), in Table 7 order: era, year, month, day, (day period: the text), hour, minute,
/// second, fractional second.
fn local_fields(t: &Resolved, input: &Input) -> [i64; 8] {
    use icu_calendar::{AnyCalendar, Ref};
    // The era code and the year, month and day of the calendar of the format (the ISO
    // values for a calendar that ICU4X does not have: not the case for a resolved calendar).
    let (era, year, month, day) = match pattern::calendar_kind(&t.calendar) {
        Some(kind) => {
            let calendar = AnyCalendar::new(kind);
            let d = input.date.to_calendar(Ref(&calendar));
            let era = d.year().era().map_or(0, |e| era_number(e.era.as_str()));
            (
                era,
                d.year().extended_year(),
                d.month().ordinal,
                d.day_of_month().0,
            )
        }
        None => (
            0,
            input.date.year().extended_year(),
            input.date.month().ordinal,
            input.date.day_of_month().0,
        ),
    };
    // FractionalSecondDigits: floor(ms × 10^(digits - 3)) (step 11.d.iv; 3 if none).
    let digits = u32::from(t.components.0[c::FRACTIONAL_SECOND_DIGITS]);
    let digits = if digits == 0 { 3 } else { digits.min(3) };
    let ms = input.time.subsecond.number() / 1_000_000;
    let fraction = ms / 10u32.pow(3 - digits);
    [
        era,
        i64::from(year),
        i64::from(month),
        i64::from(day),
        i64::from(input.time.hour.number()),
        i64::from(input.time.minute.number()),
        i64::from(input.time.second.number()),
        i64::from(fraction),
    ]
}

/// A number for the era code `code` (its bytes; the codes are short ASCII), so that two
/// codes compare as two numbers.
fn era_number(code: &str) -> i64 {
    code.bytes()
        .take(7)
        .fold(1i64, |n, b| n << 8 | i64::from(b))
}

/// Which fields differ between the ends `ix` and `iy` of the range of `t` (with the formats
/// `px` and `py`): (a date field, a time field). relevantFieldsEqual (PartitionDateTimeRange
/// Pattern step 11): the local field values of each Table 7 field, in table order, down to
/// the smallest field of the format (a smaller field has no range pattern: checkMoreFields
/// is false); a field of the format that is not shown counts (the year of {month, day}: no
/// two values of different years are equal); AmPm is "am" (an hour below 12) or "pm", the day
/// period is its text (step 11.d.iii: a string of the locale), each its own row: when the
/// smallest field is a day period or below it, both rows count (the loop stops only at a
/// row, and AmPm is the row before DayPeriod); the fractional second is floor(ms ×
/// 10^(digits - 3)). Not the shown texts: the years 1920 and 2020 are both "20" with year
/// "2-digit"; 11:00 and 13:00 are both "siang" in id. Formats whose field types do not line
/// up: both.
fn differences(t: &Resolved, ix: &Input, iy: &Input, px: &[Piece], py: &[Piece]) -> (bool, bool) {
    let compared = |ps: &[Piece]| -> Vec<&'static str> {
        ps.iter()
            .filter_map(|p| {
                let (ch, _) = p.field?;
                rank(ch).map(|_| part_type(ch))
            })
            .collect()
    };
    if compared(px) != compared(py) {
        return (true, true);
    }
    let Some(smallest) = px.iter().filter_map(|p| rank(p.field?.0)).max() else {
        return (false, false);
    };
    let (vx, vy) = (local_fields(t, ix), local_fields(t, iy));
    // Table 7 rank of each value of `local_fields`.
    const RANKS: [u8; 8] = [0, 1, 2, 3, 5, 6, 7, 8];
    let mut out = (false, false);
    for ((a, b), r) in vx.iter().zip(&vy).zip(RANKS) {
        if r <= smallest && a != b {
            if r <= 3 {
                out.0 = true;
            } else {
                out.1 = true;
            }
        }
    }
    if smallest >= 4 {
        // [[AmPm]]: "am" if the hour is below 12, else "pm". Its own Table 7 row,
        // before [[DayPeriod]]: the flexible day period can be the same text on both sides
        // of noon (id "siang" from 10:00 to 15:00), so the text alone is not enough.
        if (vx[4] < 12) != (vy[4] < 12) {
            out.1 = true;
        }
        // [[DayPeriod]] (step 11.d.iii): the day period text of the locale.
        let period = |ps: &[Piece]| {
            ps.iter()
                .find(|p| p.field.is_some_and(|(ch, _)| rank(ch) == Some(4)))
                .map(|p| p.text.clone())
        };
        if period(px) != period(py) {
            out.1 = true;
        }
    }
    out
}

/// `t` with an era at both ends, if the range goes from one era of the Gregorian calendar to the other:
/// "1/1/6 BC – 3/3/2024 AD" (ICU4C and node). `px`: the format of the start by `t`; it has a year also
/// for a month with an hour (ICU4X has no such format). `None`: `t` as it is.
pub(super) fn with_eras(t: &Resolved, ix: &Input, iy: &Input, px: &[Piece]) -> Option<Resolved> {
    let asks = t.components.0[c::ERA] != 0;
    if asks || !super::has_ad_eras(t) || !has_letter(px, 'y') {
        return None;
    }
    let era = |input: &Input| local_fields(t, input)[0];
    (era(ix) != era(iy)).then(|| {
        let mut out = t.clone();
        out.components.0[c::ERA] = 2;
        out
    })
}

/// Whether one of `pieces` is the field `ch`.
fn has_letter(pieces: &[Piece], ch: char) -> bool {
    pieces.iter().any(|p| p.letter() == Some(ch))
}

/// Gives the month and the day of `pieces` (one end of a range of `t`, which is made by
/// [`with_eras`]) the digits of the range pattern of the locale: "d/M/y G" in Galician, "dd.MM.y G" in
/// German. ICU4X has the digits of its short date style there. For a date with no time: with one
/// ICU4C and node have the digits of a format with no era, which [`pattern::adjust`] gives. No range
/// pattern, or a name in place of a number: `pieces` stay.
fn era_widths(t: &Resolved, ix: &Input, iy: &Input, pieces: &mut [Piece]) {
    let mut letters = pieces.iter().filter_map(Piece::letter);
    if t.styles.date_style.is_some() || letters.any(is_time_letter) {
        return;
    }
    let Some(items) = date_template(t, field_set(t), ix, iy) else {
        return;
    };
    let of = |letters: [char; 2]| {
        let mut fields = items.iter().filter_map(|item| item.letter);
        let field = fields.find(|(ch, _)| letters.contains(ch));
        field.map(|(_, n)| n)
    };
    let (month, day) = (of(['M', 'L']), of(['d', 'd']));
    let is_name = |n: usize| n >= 3;
    let shown = pieces.iter().filter_map(|p| p.field);
    let shown = shown.filter(|(ch, _)| matches!(ch, 'M' | 'L'));
    if month.map(is_name) != shown.map(|(_, n)| is_name(n)).next() {
        return;
    }
    for p in pieces {
        let (ch, width) = match (p.field, month, day) {
            (Some((ch @ ('M' | 'L'), 1 | 2)), Some(n), _) => (ch, n),
            (Some((ch @ 'd', _)), _, Some(n)) => (ch, n),
            _ => continue,
        };
        p.text = pattern::numeric_width(&p.text, width, &t.numbering_system);
        p.field = Some((ch, width));
    }
}

/// The range pieces of `t` from `ix` to `iy` (PartitionDateTimeRangePattern after
/// HandleDateTimeValue), each with its origin; `true` if x and y are practically equal (all
/// parts "shared"). `None` if ICU4X has no data (not the case with the compiled data).
fn range_pieces(t: &Resolved, ix: &Input, iy: &Input) -> Option<(Vec<(Piece, Origin)>, bool)> {
    let mut px = format_pieces_at(t, ix, true)?;
    let eras = with_eras(t, ix, iy, &px);
    let t = eras.as_ref().unwrap_or(t);
    let mut py = format_pieces_at(t, iy, true)?;
    if eras.is_some() {
        px = format_pieces_at(t, ix, true)?;
        era_widths(t, ix, iy, &mut px);
        era_widths(t, ix, iy, &mut py);
    }
    let (date_differs, time_differs) = differences(t, ix, iy, &px, &py);
    // 14. relevantFieldsEqual: the format of x, every part "shared".
    if !date_differs && !time_differs {
        let px = format_pieces_at(t, ix, false)?;
        return Some((px.into_iter().map(|p| (p, Origin::X)).collect(), true));
    }
    let letters = |ps: &[Piece]| -> (bool, bool) {
        let mut out = (false, false);
        for (ch, _) in ps.iter().filter_map(|p| p.field) {
            if is_time_letter(ch) {
                out.1 = true;
            } else {
                out.0 = true;
            }
        }
        out
    };
    let (has_date, has_time) = letters(&px);
    let out = match (has_date, has_time) {
        // The same date, another time: the date and the time range (ICU4C fallbackFormat
        // with fromToOnSameDay: the date-time glue of the date and the time range).
        (true, true) if !date_differs => match (split_date_time(&px), split_date_time(&py)) {
            (Some(sx), Some(sy)) if sx.time_first == sy.time_first => {
                let range = time_range(&time_part(t), ix, iy, sx.time, sy.time);
                let date = sx.date.iter().map(|p| (p.clone(), Origin::X));
                let joiner = sx.joiner.iter().map(|p| (p.clone(), Origin::X));
                if sx.time_first {
                    range.into_iter().chain(joiner).chain(date).collect()
                } else {
                    date.chain(joiner).chain(range).collect()
                }
            }
            _ => fallback(t, &px, &py),
        },
        // A time format with the same date (no date shown: the date of the ends counts;
        // another date is the [[Default]] range pattern, the fallback).
        (false, true) if !date_differs => time_range(t, ix, iy, &px, &py),
        // A date format: the collapse by the date range pattern (`date_template`), else the
        // fallback.
        (true, false) => collapse(t, ix, iy, &px, &py).unwrap_or_else(|| fallback(t, &px, &py)),
        // Date and time fields with another date: the fallback (ICU4C and ICU4X too).
        _ => fallback(t, &px, &py),
    };
    Some((out, false))
}

/// The range of the time pieces `tx` and `ty` (the formats of `ix` and `iy` by the time-only
/// format `t`): the collapse, with a time zone name at the end kept once after the range
/// when it is the same ("1:00 – 3:30 PM UTC"; the ICU4C interval pattern "h:mm – h:mm a v");
/// else the fallback.
fn time_range(
    t: &Resolved,
    ix: &Input,
    iy: &Input,
    tx: &[Piece],
    ty: &[Piece],
) -> Vec<(Piece, Origin)> {
    if let (Some((core_x, zone_x)), Some((core_y, zone_y))) = (split_zone(tx), split_zone(ty))
        && zone_x == zone_y
        && let Some(mut out) = collapse(&without_zone(t), ix, iy, core_x, core_y)
    {
        out.extend(zone_x.iter().map(|p| (p.clone(), Origin::X)));
        return out;
    }
    collapse(t, ix, iy, tx, ty).unwrap_or_else(|| fallback(t, tx, ty))
}

/// `ps` cut after its last field before a time zone name that is its last field: (the
/// pieces before, the literal and the zone name). `None` if the last field is not a zone.
fn split_zone(ps: &[Piece]) -> Option<(&[Piece], &[Piece])> {
    let f = fields(ps);
    let [.., (before, _), (_, "timeZoneName")] = f.as_slice() else {
        return None;
    };
    Some(ps.split_at(before + 1))
}

/// The time-only format `t` without its time zone name.
fn without_zone(t: &Resolved) -> Resolved {
    let mut s = t.clone();
    s.components.0[c::TIME_ZONE_NAME] = 0;
    if s.styles.time_style.is_some() && s.cut == StyleCut::None {
        s.cut = StyleCut::Time;
    }
    s
}

/// A format cut into its date fields, the literal between, and its time fields.
struct DateTimeSplit<'a> {
    /// The date fields with the literals before them (or after them, if the time is first).
    date: &'a [Piece],
    /// The literals between the date and the time.
    joiner: &'a [Piece],
    /// The time fields with the literals after them (or before them, if the time is first).
    time: &'a [Piece],
    /// Whether the time comes first.
    time_first: bool,
}

/// `ps` cut into its date and its time (`None` if the date and time fields are mixed).
fn split_date_time(ps: &[Piece]) -> Option<DateTimeSplit<'_>> {
    let kinds: Vec<(usize, bool)> = ps
        .iter()
        .enumerate()
        .filter_map(|(i, p)| p.field.map(|(ch, _)| (i, is_time_letter(ch))))
        .collect();
    let mut changes = kinds.windows(2).filter(|w| w[0].1 != w[1].1);
    let w = changes.next()?;
    if changes.next().is_some() {
        return None;
    }
    let (a, b) = (w[0].0, w[1].0);
    let time_first = w[0].1;
    let (first, joiner, second) = (&ps[..=a], &ps[a + 1..b], &ps[b..]);
    let (date, time) = if time_first {
        (second, first)
    } else {
        (first, second)
    };
    Some(DateTimeSplit {
        date,
        joiner,
        time,
        time_first,
    })
}

/// The time-only format of the date-time format `t` (the field set of the time range).
fn time_part(t: &Resolved) -> Resolved {
    let mut s = t.clone();
    if s.styles.date_style.is_some() || s.styles.time_style.is_some() {
        s.styles.date_style = None;
        if s.cut == StyleCut::DateTime {
            s.cut = StyleCut::Time;
        }
    } else {
        for i in [c::WEEKDAY, c::ERA, c::YEAR, c::MONTH, c::DAY] {
            s.components.0[i] = 0;
        }
    }
    s
}

/// The fallback range: `px`, the range glue of the locale of `t` ("{0} – {1}"), `py`.
fn fallback(t: &Resolved, px: &[Piece], py: &[Piece]) -> Vec<(Piece, Origin)> {
    let glue = glue_of(t);
    let literal = |s: &str| {
        (
            Piece {
                field: None,
                text: s.to_string(),
            },
            Origin::Separator,
        )
    };
    let x = px.iter().map(|p| (p.clone(), Origin::X));
    let y = py.iter().map(|p| (p.clone(), Origin::Y));
    let mut out = vec![literal(&glue.before)];
    if glue.reversed {
        out.extend(y);
        out.push(literal(&glue.between));
        out.extend(x);
    } else {
        out.extend(x);
        out.push(literal(&glue.between));
        out.extend(y);
    }
    out.push(literal(&glue.after));
    out
}

/// The range glue of a locale (the CLDR intervalFormatFallback): the text before, between
/// and after the two dates, and whether the end date comes first.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Glue {
    before: String,
    between: String,
    after: String,
    reversed: bool,
}

/// The cached range glue of the data locale of `t` (ICU4X `DatetimePatternsRangeGlueV1`;
/// " – " if the data has none).
fn glue_of(t: &Resolved) -> Glue {
    let data_locale = tag::remove_unicode_extension(&t.locale);
    let glue = cache::get_or_make(Service::DateTimeFormat, &data_locale, GLUE_KEY, || {
        load_glue(&data_locale)
    });
    glue.map_or_else(
        || Glue {
            before: String::new(),
            between: " \u{2013} ".to_string(),
            after: String::new(),
            reversed: false,
        },
        |g| g.as_ref().clone(),
    )
}

/// The range glue of `data_locale` from the ICU4X data (the baked provider falls back to the
/// parent locales).
fn load_glue(data_locale: &str) -> Option<Glue> {
    use icu_datetime::provider::Baked;
    use icu_datetime::provider::pattern::GenericPatternItem;
    use icu_datetime::provider::range_patterns::DatetimePatternsRangeGlueV1;
    use icu_provider::prelude::*;
    let locale = DataLocale::from(&tag::icu_locale(data_locale));
    let req = DataRequest {
        id: DataIdentifierBorrowed::for_locale(&locale),
        ..Default::default()
    };
    let data = DataProvider::<DatetimePatternsRangeGlueV1>::load(&Baked, req).ok()?;
    let mut texts = [String::new(), String::new(), String::new()];
    let mut placeholders = Vec::new();
    for item in data.payload.get().pattern.items.iter() {
        match item {
            GenericPatternItem::Placeholder(n) => placeholders.push(n),
            GenericPatternItem::Literal(ch) => texts[placeholders.len().min(2)].push(ch),
        }
    }
    let [before, between, after] = texts;
    let reversed = match placeholders.as_slice() {
        [0, 1] => false,
        [1, 0] => true,
        _ => return None,
    };
    Some(Glue {
        before: before.replace('\u{202f}', " "),
        between: between.replace('\u{202f}', " "),
        after: after.replace('\u{202f}', " "),
        reversed,
    })
}

/// The collapsed range of `px` and `py` (the formats of `ix` and `iy` by `t`): the ICU4X
/// range output of the same field set as a template, with its literals and with the field
/// texts of the W4 path. The fields of its RANGE_START part take the first fields of `px`,
/// the fields of its RANGE_END part the last fields of `py` (of the same types, together all
/// fields); its literals stay (the interval pattern has its own: ja "H時mm分～H時mm分" for the
/// format "H:mm"). `None` when the template does not fit the pieces (then the caller uses
/// the fallback): no range formatter for the field set, a field that the W4 path drops or
/// adds, fractional seconds (CLDR has no interval pattern with them), or a single format.
fn collapse(
    t: &Resolved,
    ix: &Input,
    iy: &Input,
    px: &[Piece],
    py: &[Piece],
) -> Option<Vec<(Piece, Origin)>> {
    if px
        .iter()
        .chain(py)
        .any(|p| p.field.is_some_and(|(ch, _)| ch == 'S'))
    {
        return None;
    }
    let (fx, fy) = (fields(px), fields(py));
    let n = fx.len();
    if fy.len() != n || fx.iter().zip(&fy).any(|(a, b)| a.1 != b.1) {
        return None;
    }
    let items = template(t, ix, iy)?;
    let side_types = |side: Source| -> Vec<&'static str> {
        items
            .iter()
            .filter(|i| i.side == side)
            .filter_map(|i| i.field)
            .collect()
    };
    let (start, end) = (side_types(Source::StartRange), side_types(Source::EndRange));
    let (n1, n2) = (start.len(), end.len());
    if n1 == 0 || n2 == 0 || n1 > n || n2 > n || n1 + n2 < n {
        return None;
    }
    let types = |f: &[(usize, &'static str)]| f.iter().map(|(_, t)| *t).collect::<Vec<_>>();
    if types(&fx[..n1]) != start || types(&fy[n - n2..]) != end {
        return None;
    }
    // A field that the template writes once (a field of x after its first n1, a field of y
    // before its last n2) stands for both ends: its text must be the same in both after
    // `pattern::adjust` (ICU4X picks the template by the AM/PM field; "in the afternoon" and
    // "in the evening" are both PM), and a date field must also have the same calendar value
    // (`same_date_values`): two months can have the same name (sw month "narrow": June and
    // July are both "J"; the ICU4X sw month pattern "d – d MMM y" writes the month once).
    let once = |i: usize| i >= n1 || i < n - n2;
    if (0..n).any(|i| once(i) && px[fx[i].0].text != py[fy[i].0].text) {
        return None;
    }
    let once_letters = (0..n)
        .filter(|&i| once(i))
        .filter_map(|i| px[fx[i].0].field);
    if !same_date_values(t, ix, iy, once_letters) {
        return None;
    }
    let (mut xs, mut ys) = (fx[..n1].iter(), fy[n - n2..].iter());
    let mut out = Vec::with_capacity(items.len());
    for item in &items {
        let piece = match (item.field, item.side) {
            (Some(_), Source::StartRange) => (fit(item, &px[xs.next()?.0])?, Origin::X),
            (Some(_), Source::EndRange) => (fit(item, &py[ys.next()?.0])?, Origin::Y),
            (Some(_), Source::Shared) => return None,
            (None, side) => (
                Piece {
                    field: None,
                    text: item.text.replace('\u{202f}', " "),
                },
                match side {
                    Source::StartRange => Origin::X,
                    Source::EndRange => Origin::Y,
                    Source::Shared => Origin::Separator,
                },
            ),
        };
        out.push(piece);
    }
    Some(out)
}

/// Whether the date fields `letters` (the fields that a template writes once) have the same
/// calendar value at both ends `ix` and `iy` of the range of `t`. The values are those of
/// `local_fields`: both ends in the calendar of the format; the era by its code; the year by
/// the extended year of that calendar (not the year of the era: Heisei 31 and Reiwa 1 are
/// both 2019, with two era codes); the month by its ordinal in the year (a leap month has its
/// own ordinal); the day of the month. A field stands for one calendar unit, so the values of
/// its Table 7 rank and of every larger rank must be equal: a month needs the same era, year
/// and month (the ordinal 6 is Adar I in the Hebrew year 5779 and Adar in 5780), a weekday
/// (the rank of the day) the same date. A time field or a zone name: no check (the pieces
/// of a time collapse have no date field, `range_pieces`).
fn same_date_values(
    t: &Resolved,
    ix: &Input,
    iy: &Input,
    letters: impl Iterator<Item = (char, usize)>,
) -> bool {
    let Some(r) = letters
        .filter_map(|(ch, _)| rank(ch))
        .filter(|r| *r <= 3)
        .max()
    else {
        return true;
    };
    let (vx, vy) = (local_fields(t, ix), local_fields(t, iy));
    let r = usize::from(r);
    vx[..=r] == vy[..=r]
}

/// The piece `p` for the template field `item`, if the field can stand for it: a month of a
/// range pattern and of the piece are both numbers (count 1-2) or both names (count 3-5),
/// and two names are both format names ('M') or both stand-alone names ('L'). The literals
/// of a pattern go with its widths and its context, and the ICU4X 2.4 range data can have a
/// name where the single format has a number (fi: "d. MMM" for "3.1." would give "3. 1 –
/// 4. 3"), a number where it has a name (cs: "3. ledna. – 4. března. 2019"), or a
/// stand-alone name where it has a format name (ca with an era: the single format "d MMM
/// 'del' y G" has "de gen.", the day pattern "d–d LLL, y G" wants "gen.": "3–5 de gen., 2019
/// dC"); then the fallback. A time template (`range_formatter_for`) has no letters: no
/// check.
fn fit(item: &Item, p: &Piece) -> Option<Piece> {
    if let (Some((a, n)), Some((b, m))) = (item.letter, p.field)
        && matches!(a, 'M' | 'L')
        && matches!(b, 'M' | 'L')
        && ((n <= 2) != (m <= 2) || (n >= 3 && a != b))
    {
        return None;
    }
    Some(p.clone())
}

/// The cached ICU4X range formatter of the time-only format `t` (`None`: a field set with
/// a date or a zone: no template).
///
/// Only the time field sets: the icu_datetime 2.4 DateRangeFormatter of a date or period
/// field set writes range patterns whose text fields have widths that the formatter did not
/// load (`NamesNotLoaded`: a `debug_assert!` panic in a debug build), in many locales and in
/// every length (the W5 DTF-RANGE probe in a debug build: 20,444 of 157,680 date ranges of
/// 73 locales and 12 calendars, 1,274 of the 13,140 gregorian ones; "MMM" in the long
/// "d. MMMM y" of de). The time field sets had none (0 of 886,950 time ranges: all CLDR
/// locales, with -u-hc, -u-nu and -u-ca keys, 3 lengths, 5 precisions). A date range reads
/// its template from the range patterns data instead (`date_template`): the collapse takes
/// only the field types and the literals of a template, so no name is written.
fn range_formatter_for(t: &Resolved) -> Option<Rc<DateRangeFormatter<TimeFieldSet>>> {
    let CompositeFieldSet::Time(fs) = field_set(t) else {
        return None;
    };
    let key = prefs_tag(t);
    let bits = u64::from(t.components.pack())
        | u64::from(t.styles.pack()) << 24
        | (t.cut as u64) << 33
        | RANGE_BIT;
    cache::get_or_make(Service::DateTimeFormat, &key, bits, || {
        let make = |tag: &str| {
            let locale = Locale::try_from_str(tag).unwrap_or(Locale::UNKNOWN);
            DateRangeFormatter::try_new(DateTimeFormatterPreferences::from(&locale), fs).ok()
        };
        // A numbering system with no ICU4X digits: the locale's own (as `formatter_for`).
        make(&key).or_else(|| {
            let data_locale = tag::remove_unicode_extension(&t.locale);
            make(&format!("{data_locale}-u-ca-{}", t.calendar))
        })
    })
}

/// The text runs of the range template of `t` from `ix` to `iy`: the ICU4X range output of
/// a time field set, the range pattern of a date field set (`date_template`). `None`: no
/// template, a field outside both halves, or a start field after an end field.
fn template(t: &Resolved, ix: &Input, iy: &Input) -> Option<Vec<Item>> {
    let items = match field_set(t) {
        fs @ (CompositeFieldSet::Date(_) | CompositeFieldSet::CalendarPeriod(_)) => {
            date_template(t, fs, ix, iy)?
        }
        _ => {
            let f = range_formatter_for(t)?;
            let mut sink = RangeSink::default();
            f.format(ix, iy).write_to_parts(&mut sink).ok()?;
            sink.items
        }
    };
    let mut seen_end = false;
    for item in &items {
        match (item.field, item.side) {
            (Some(_), Source::Shared) => return None,
            (Some(_), Source::StartRange) if seen_end => return None,
            (Some(_), Source::EndRange) => seen_end = true,
            _ => {}
        }
    }
    Some(items)
}

// ---- the date range template (the ICU4X range patterns data) --------------------------------

/// The pattern variant of a packed pattern cell (ICU4X `PackedSkeletonVariant`): the
/// standard pattern, variant 0 (a full year) or variant 1 (a year with its era).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Variant {
    Standard,
    Full,
    WithEra,
}

/// An item of a range pattern: a field (its UTS 35 letter and count) or a literal character.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Token {
    Field(char, usize),
    Literal(char),
}

/// The range template of the date-only format `t` (field set `fs`) from `ix` to `iy`, read
/// from the ICU4X range patterns data as the icu_datetime 2.4 DateRangeFormatter selects it
/// (`DateRangePatternSelectionData::select`), with no names: the data of the calendar of
/// `t` and of the field set (its marker attributes, "ym0d" for year, month and day), the
/// cell of its length and of its year variant, the pattern of the greatest field that
/// differs (era, year, month, day: the local values of `local_fields`; ICU4X takes the next
/// larger field that has a pattern). A "full range" pattern splits at its first repeated
/// field type ("MMM d – " | "d, y"); a "symmetric" one is the pattern, the range glue of the
/// locale and the pattern again ("M/d/y" | " – " | "M/d/y"). `None` (then the fallback):
/// no data, no pattern for that field or a larger one, a glue with the end first.
fn date_template(t: &Resolved, fs: CompositeFieldSet, ix: &Input, iy: &Input) -> Option<Vec<Item>> {
    use icu_calendar::{AnyCalendar, Ref};
    let (attributes, length, year_style) = date_skeleton(fs)?;
    let kind = pattern::calendar_kind(&t.calendar)?;
    let (vx, vy) = (local_fields(t, ix), local_fields(t, iy));
    let field = [
        DateGreatestDifferenceField::Era,
        DateGreatestDifferenceField::Year,
        DateGreatestDifferenceField::Month,
        DateGreatestDifferenceField::Day,
    ]
    .into_iter()
    .zip(vx.iter().zip(&vy))
    .find(|(_, (a, b))| a != b)?
    .0;
    // The variant by the year of the start (ICU4X `resolve_date_variant`); a field set with
    // no year has no year in its input: "era and century required".
    let ambiguity = match year_style {
        Some(_) => {
            let calendar = AnyCalendar::new(kind);
            let year = ix.date.to_calendar(Ref(&calendar)).year();
            year.era()
                .map_or(YearAmbiguity::EraRequired, |e| e.ambiguity)
        }
        None => YearAmbiguity::EraAndCenturyRequired,
    };
    let mut variant = date_variant(year_style.flatten().unwrap_or_default(), ambiguity);
    if matches!(variant, Variant::WithEra)
        && !matches!(field, DateGreatestDifferenceField::Era)
        && matches!(super::year_style(t, ix), Some(YearStyle::NoEra))
    {
        // Both ends are in one era, and the format does not ask for it.
        variant = Variant::Full;
    }
    let data_locale = tag::remove_unicode_extension(&t.locale);
    let (symmetric, tokens) =
        range_pattern(kind, &data_locale, attributes, length, variant, field)?;
    let mut items: Vec<Item> = Vec::new();
    let mut push = |side: Source, tokens: &[Token]| {
        for token in tokens {
            match *token {
                Token::Field(ch, n) => items.push(Item {
                    side,
                    field: Some(part_type(ch)),
                    letter: Some((ch, n)),
                    text: String::new(),
                }),
                Token::Literal(ch) => match items.last_mut() {
                    Some(last) if last.field.is_none() && last.side == side => last.text.push(ch),
                    _ => items.push(Item {
                        side,
                        field: None,
                        letter: None,
                        text: ch.to_string(),
                    }),
                },
            }
        }
    };
    if symmetric {
        let glue = glue_of(t);
        if glue.reversed {
            return None;
        }
        let literal = |s: &str| s.chars().map(Token::Literal).collect::<Vec<_>>();
        push(Source::Shared, &literal(&glue.before));
        push(Source::StartRange, &tokens);
        push(Source::Shared, &literal(&glue.between));
        push(Source::EndRange, &tokens);
        push(Source::Shared, &literal(&glue.after));
    } else {
        // ICU4X `split_on_repeated_field`: the end half starts at the first field whose type
        // the start half has.
        let mut seen: Vec<&'static str> = Vec::new();
        let split = tokens
            .iter()
            .position(|token| match *token {
                Token::Field(ch, _) if seen.contains(&part_type(ch)) => true,
                Token::Field(ch, _) => {
                    seen.push(part_type(ch));
                    false
                }
                Token::Literal(_) => false,
            })
            .unwrap_or(tokens.len());
        push(Source::StartRange, &tokens[..split]);
        push(Source::EndRange, &tokens[split..]);
    }
    items.retain(|i| i.field.is_some() || !i.text.is_empty());
    Some(items)
}

/// The marker attributes (ICU4X `id_str`), the length and, for a field set with a year,
/// `Some` of its year style of the date or calendar period field set `fs`; `None` for a
/// field set with a time or a zone, and for a month alone: node keeps the fallback spacing
/// there ("Januar – März"), and the ICU4X range data has "Januar–März" (de, fr, pl, is, az).
fn date_skeleton(
    fs: CompositeFieldSet,
) -> Option<(&'static str, Length, Option<Option<YearStyle>>)> {
    Some(match fs {
        CompositeFieldSet::Date(d) => match d {
            DateFieldSet::D(f) => ("d", f.length, None),
            DateFieldSet::MD(f) => ("m0d", f.length, None),
            DateFieldSet::YMD(f) => ("ym0d", f.length, Some(f.year_style)),
            DateFieldSet::DE(f) => ("de", f.length, None),
            DateFieldSet::MDE(f) => ("m0de", f.length, None),
            DateFieldSet::YMDE(f) => ("ym0de", f.length, Some(f.year_style)),
            DateFieldSet::E(f) => ("e", f.length, None),
            _ => return None,
        },
        CompositeFieldSet::CalendarPeriod(p) => match p {
            CalendarPeriodFieldSet::YM(f) => ("ym0", f.length, Some(f.year_style)),
            CalendarPeriodFieldSet::Y(f) => ("y", f.length, Some(f.year_style)),
            _ => return None,
        },
        _ => return None,
    })
}

/// The pattern variant of a date (ICU4X `resolve_date_variant`): by the year style of the
/// format and the ambiguity of the year of the start.
fn date_variant(style: YearStyle, ambiguity: YearAmbiguity) -> Variant {
    use YearAmbiguity::{CenturyRequired, EraAndCenturyRequired, EraRequired, Unambiguous};
    match style {
        YearStyle::WithEra => Variant::WithEra,
        YearStyle::Full => match ambiguity {
            EraAndCenturyRequired | EraRequired => Variant::WithEra,
            CenturyRequired | Unambiguous => Variant::Full,
        },
        YearStyle::Auto => match ambiguity {
            Unambiguous | EraRequired => Variant::Standard,
            CenturyRequired => Variant::Full,
            EraAndCenturyRequired => Variant::WithEra,
        },
        // NoEra (and any later style).
        _ => match ambiguity {
            Unambiguous | EraRequired => Variant::Standard,
            CenturyRequired | EraAndCenturyRequired => Variant::Full,
        },
    }
}

/// The range pattern of `field` in the ICU4X data of the calendar `kind`, the data locale
/// `data_locale` (the baked provider falls back to the parent locales), the marker
/// attributes, the length and the variant: (whether it is symmetric, its items).
fn range_pattern(
    kind: icu_calendar::AnyCalendarKind,
    data_locale: &str,
    attributes: &'static str,
    length: Length,
    variant: Variant,
    field: DateGreatestDifferenceField,
) -> Option<(bool, Vec<Token>)> {
    use icu_calendar::AnyCalendarKind as K;
    use icu_datetime::provider::range_patterns::{
        DatetimePatternsRangeDateBuddhistV1, DatetimePatternsRangeDateChineseV1,
        DatetimePatternsRangeDateCopticV1, DatetimePatternsRangeDateDangiV1,
        DatetimePatternsRangeDateEthiopianV1, DatetimePatternsRangeDateGregorianV1,
        DatetimePatternsRangeDateHebrewV1, DatetimePatternsRangeDateHijriV1,
        DatetimePatternsRangeDateIndianV1, DatetimePatternsRangeDateJapaneseV1,
        DatetimePatternsRangeDatePersianV1, DatetimePatternsRangeDateRocV1,
    };
    use icu_provider::prelude::*;
    let locale = DataLocale::from(&tag::icu_locale(data_locale));
    let attributes = DataMarkerAttributes::try_from_str(attributes).ok()?;
    let req = DataRequest {
        id: DataIdentifierBorrowed::for_marker_attributes_and_locale(attributes, &locale),
        ..Default::default()
    };
    let read = |packed: &PackedRangePatterns<'_>| -> Option<(bool, Vec<Token>)> {
        let info = RangePatternInfo::from(
            packed_element(packed, length, variant)?.get_date_pattern(field)?,
        );
        let symmetric = matches!(info, RangePatternInfo::Symmetric(_));
        let tokens = info
            .pattern()
            .items
            .iter()
            .map(|item| match item {
                icu_datetime::provider::pattern::PatternItem::Field(f) => {
                    use icu_datetime::provider::fields::FieldLength as L;
                    let n = match f.length {
                        L::Two => 2,
                        L::Three => 3,
                        L::Four => 4,
                        L::Five => 5,
                        L::Six => 6,
                        L::One | L::NumericOverride(_) => 1,
                    };
                    Token::Field(char::from(f.symbol), n)
                }
                icu_datetime::provider::pattern::PatternItem::Literal(ch) => Token::Literal(ch),
            })
            .collect();
        Some((symmetric, tokens))
    };
    macro_rules! load {
        ($marker:ty) => {
            read(
                DataProvider::<$marker>::load(&icu_datetime::provider::Baked, req)
                    .ok()?
                    .payload
                    .get(),
            )
        };
    }
    match kind {
        K::Buddhist => load!(DatetimePatternsRangeDateBuddhistV1),
        K::Chinese => load!(DatetimePatternsRangeDateChineseV1),
        K::Coptic => load!(DatetimePatternsRangeDateCopticV1),
        K::Dangi => load!(DatetimePatternsRangeDateDangiV1),
        K::Ethiopian | K::EthiopianAmeteAlem => load!(DatetimePatternsRangeDateEthiopianV1),
        K::Hebrew => load!(DatetimePatternsRangeDateHebrewV1),
        K::Indian => load!(DatetimePatternsRangeDateIndianV1),
        K::HijriTabularTypeIIFriday | K::HijriTabularTypeIIThursday | K::HijriUmmAlQura => {
            load!(DatetimePatternsRangeDateHijriV1)
        }
        K::Japanese => load!(DatetimePatternsRangeDateJapaneseV1),
        K::Persian => load!(DatetimePatternsRangeDatePersianV1),
        K::Roc => load!(DatetimePatternsRangeDateRocV1),
        _ => load!(DatetimePatternsRangeDateGregorianV1),
    }
}

/// The cell of `length` and `variant` of the packed range patterns `packed` (a port of
/// icu_datetime 2.4 `GenericPackedPatterns::get_element`, which is crate-private; the header
/// constants of `provider::packed_pattern::constants`): bits 0-1 say which standard lengths
/// share a pattern, bit 2 that every variant cell has its own pattern, else 3 bits per
/// variant cell (0: the standard pattern of the length, n: element n - 1).
fn packed_element<'a>(
    packed: &'a PackedRangePatterns<'_>,
    length: Length,
    variant: Variant,
) -> Option<&'a PatternsByGreatestDifferenceULE> {
    const LMS: u32 = 0;
    const L_MS: u32 = 1;
    const LM_S: u32 = 2;
    const LMS_MASK: u32 = 0x3;
    const Q_BIT: u32 = 0x4;
    const CHUNK_MASK: u32 = 0x7;
    let header = packed.header;
    let lms = header & LMS_MASK;
    // 0 long, 1 medium, 2 short (a later length: medium, the ICU4X default).
    let l = match length {
        Length::Long => 0u32,
        Length::Short => 2,
        _ => 1,
    };
    let index = match variant {
        Variant::Standard => match (l, lms) {
            (0, _) | (1, LMS | LM_S) | (2, LMS) => 0,
            (1, _) | (2, L_MS | LM_S) => 1,
            _ => 2,
        },
        Variant::Full | Variant::WithEra => {
            let v = u32::from(variant == Variant::WithEra);
            if header & Q_BIT == 0 {
                let chunk = (header >> (3 + 3 * (3 * v + l))) & CHUNK_MASK;
                if chunk == 0 {
                    return packed_element(packed, length, Variant::Standard);
                }
                chunk - 1
            } else {
                let s_offset = match lms {
                    LMS => 0,
                    L_MS | LM_S => 1,
                    _ => 2,
                };
                s_offset + 1 + 3 * v + l
            }
        }
    };
    packed.elements.get(index as usize)
}

/// A text run of the ICU4X range output: its half, its field (the part value; `None` for a
/// literal), the UTS 35 letter and count of its field when the template comes from a range
/// pattern (`date_template`), and its text.
#[derive(Debug)]
struct Item {
    side: Source,
    field: Option<&'static str>,
    letter: Option<(char, usize)>,
    text: String,
}

/// A `writeable::PartsWrite` sink that keeps the half (RANGE_START, RANGE_END) and the
/// outermost datetime part of each text run; a new field part starts a new item.
#[derive(Default)]
struct RangeSink {
    side: Option<Source>,
    field: Option<&'static str>,
    new_field: bool,
    items: Vec<Item>,
}

impl fmt::Write for RangeSink {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let side = self.side.unwrap_or(Source::Shared);
        match self.items.last_mut() {
            Some(last) if !self.new_field && last.side == side && last.field == self.field => {
                last.text.push_str(s);
            }
            _ => self.items.push(Item {
                side,
                field: self.field,
                letter: None,
                text: s.to_string(),
            }),
        }
        self.new_field = false;
        Ok(())
    }
}

impl PartsWrite for RangeSink {
    type SubPartsWrite = RangeSink;

    fn with_part(
        &mut self,
        part: Part,
        mut f: impl FnMut(&mut RangeSink) -> fmt::Result,
    ) -> fmt::Result {
        if part == RANGE_START || part == RANGE_END {
            let old = self.side;
            self.side = Some(if part == RANGE_START {
                Source::StartRange
            } else {
                Source::EndRange
            });
            let r = f(self);
            self.side = old;
            return r;
        }
        if self.field.is_none() && part.category == "datetime" {
            self.field = Some(part.value);
            self.new_field = true;
            let r = f(self);
            self.field = None;
            self.new_field = false;
            return r;
        }
        // A part inside a field (the digits of a number).
        f(self)
    }
}

// ---- the parts ------------------------------------------------------------------------------

/// The sources of `pieces` by the ICU4C rule (module doc): the field types that occur twice
/// give two spans; the span of their first occurrences takes the source of the value it
/// comes from (x: "startRange"), the other span the other source, the rest is "shared".
fn sources(pieces: &[(Piece, Origin)]) -> Vec<Source> {
    let types: Vec<Option<&'static str>> = pieces
        .iter()
        .map(|(p, _)| p.field.map(|(ch, _)| part_type(ch)))
        .collect();
    let (mut s1a, mut s1b, mut s2a, mut s2b) = (usize::MAX, 0, usize::MAX, 0);
    for (i, ti) in types.iter().enumerate() {
        let Some(ti) = ti else {
            continue;
        };
        if let Some(j) = (i + 1..types.len()).find(|&j| types[j] == Some(ti)) {
            s1a = s1a.min(i);
            s1b = s1b.max(i);
            s2a = s2a.min(j);
            s2b = s2b.max(j);
        }
    }
    if s1a == usize::MAX {
        return vec![Source::Shared; pieces.len()];
    }
    let (first, second) = if pieces[s1a].1 == Origin::Y {
        (Source::EndRange, Source::StartRange)
    } else {
        (Source::StartRange, Source::EndRange)
    };
    (0..pieces.len())
        .map(|i| {
            if (s1a..=s1b).contains(&i) {
                first
            } else if (s2a..=s2b).contains(&i) {
                second
            } else {
                Source::Shared
            }
        })
        .collect()
}

/// The parts of the range pieces `pieces` (`single`: all "shared"): a field's type by its
/// letter; literals next to each other with one source are one part; empty texts go.
fn to_parts(pieces: &[(Piece, Origin)], single: bool) -> Vec<RangePart> {
    let srcs = if single {
        vec![Source::Shared; pieces.len()]
    } else {
        sources(pieces)
    };
    let mut out: Vec<RangePart> = Vec::new();
    for ((p, _), s) in pieces.iter().zip(srcs) {
        if p.text.is_empty() {
            continue;
        }
        let t = piece_type(p);
        if t == "literal"
            && let Some(last) = out.last_mut()
            && last.0 == "literal"
            && last.2 == s
        {
            last.1.push_str(&p.text);
            continue;
        }
        out.push((t, p.text.clone(), s));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn piece(field: Option<(char, usize)>, text: &str) -> Piece {
        Piece {
            field,
            text: text.to_string(),
        }
    }

    #[test]
    fn sources_follow_the_icu4c_overlap_spans() {
        // "Jan 3 – 5, 2019": only the day occurs twice.
        let ps = vec![
            (piece(Some(('M', 3)), "Jan"), Origin::X),
            (piece(None, " "), Origin::X),
            (piece(Some(('d', 1)), "3"), Origin::X),
            (piece(None, " – "), Origin::Separator),
            (piece(Some(('d', 1)), "5"), Origin::Y),
            (piece(None, ", "), Origin::Y),
            (piece(Some(('y', 1)), "2019"), Origin::Y),
        ];
        let got: Vec<String> = to_parts(&ps, false)
            .iter()
            .map(|(t, v, s)| format!("{t}:{v}:{}", s.name()))
            .collect();
        assert_eq!(
            got,
            [
                "month:Jan:shared",
                "literal: :shared",
                "day:3:startRange",
                "literal: – :shared",
                "day:5:endRange",
                "literal:, :shared",
                "year:2019:shared"
            ]
        );
        // No field twice: all shared.
        assert!(sources(&ps[..3]).iter().all(|s| *s == Source::Shared));
    }

    #[test]
    fn a_date_time_format_splits_at_the_joiner() {
        let ps = vec![
            piece(Some(('M', 1)), "8"),
            piece(None, "/"),
            piece(Some(('d', 1)), "4"),
            piece(None, ", "),
            piece(Some(('h', 1)), "12"),
            piece(None, ":"),
            piece(Some(('m', 2)), "30"),
            piece(None, " "),
            piece(Some(('a', 1)), "AM"),
        ];
        let s = split_date_time(&ps).expect("a split");
        assert!(!s.time_first);
        assert_eq!(s.date.len(), 3);
        assert_eq!(s.joiner, &ps[3..4]);
        assert_eq!(s.time.len(), 5);
        // Date, time, date: no split.
        let mixed = vec![
            piece(Some(('d', 1)), "4"),
            piece(Some(('h', 1)), "1"),
            piece(Some(('M', 1)), "8"),
        ];
        assert!(split_date_time(&mixed).is_none());
    }

    #[test]
    fn fit_keeps_the_kind_and_the_context_of_a_month() {
        let item = |letter: (char, usize)| Item {
            side: Source::EndRange,
            field: Some(part_type(letter.0)),
            letter: Some(letter),
            text: String::new(),
        };
        // The same kind and context: the piece.
        assert!(fit(&item(('M', 3)), &piece(Some(('M', 4)), "January")).is_some());
        assert!(fit(&item(('L', 1)), &piece(Some(('M', 2)), "01")).is_some());
        // A name for a number (fi), a number for a name (cs): the fallback.
        assert!(fit(&item(('M', 3)), &piece(Some(('M', 1)), "1")).is_none());
        assert!(fit(&item(('M', 1)), &piece(Some(('M', 4)), "ledna")).is_none());
        // A stand-alone name for a format name (ca "gen." for "de gen."), and the reverse.
        assert!(fit(&item(('L', 3)), &piece(Some(('M', 3)), "de gen.")).is_none());
        assert!(fit(&item(('M', 4)), &piece(Some(('L', 4)), "gener")).is_none());
        // Not a month, and a time template (no letters): the piece.
        assert!(fit(&item(('d', 1)), &piece(Some(('d', 2)), "03")).is_some());
        let time = Item {
            side: Source::StartRange,
            field: Some("hour"),
            letter: None,
            text: String::new(),
        };
        assert!(fit(&time, &piece(Some(('h', 1)), "1")).is_some());
    }
}

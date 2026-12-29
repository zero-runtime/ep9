// Copyright 2011 the V8 project authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.
//
// Ported for ep9 from V8 src/date/dateparser.h, src/date/dateparser.cc and
// src/date/dateparser-inl.h at 932ddd7ca4c885883ee964168004437f78858380.
// The V8 licence text is in THIRD-PARTY-LICENSE (entry "V8 (BSD-3-Clause)").

//! Date.parse (ECMA-262 §21.4.3.2) without the time zone: a port of V8's date parser
//! (`src/date/dateparser.{h,cc}`, `dateparser-inl.h`; node v26), so a string that node parses
//! gives node's value here. A string that V8 does not take goes to the forms of `toString`,
//! `toDateString` and `toUTCString` (`parse_legacy`): it adds the round trip of a negative
//! year ("Fri Jan 01 -0001"), which V8 gives as NaN (§21.4.3.2 asks for the round trip).
//!
//! Two changes from V8 (the spec wins over node's values here):
//! - A weekday name and then a 4-digit year 0-99 ("00YY") as the 3rd word after it (the
//!   text of `toString`, `toDateString` and `toUTCString` for such a year): `parse_legacy`
//!   reads it first, so "Thu, 01 Jan 0099 00:00:00 GMT" is the year 99 (§21.4.3.2 round
//!   trip). V8 gives 1999. Without a weekday ("May 1 99", "Jan 01 0099"), or when
//!   `parse_legacy` does not take the string, V8's 2-digit year rule stays.
//! - An ES5 date with the year "-000000" ("-000000-01-01", "-000000-01") is NaN
//!   (§21.4.1.32.1: -000000 is not a valid year). V8 goes on with the legacy loop and
//!   gives 2001-01-01 (local time).
//!
//! ```text
//! V8 (UTF-16 units; a unit 0 ends the input, as in V8)
//!   ES5     [±YY]YYYY [-MM [-DD]] [THH:mm [:ss [.s+]] [Z | ±HH:mm | ±HHmm]]
//!           all of it: done (a date-only form is UTC, a date-time form without an
//!           offset is local time); a bad time part: NaN; else the legacy loop goes on
//!           from the first token that does not fit
//!   legacy  tokens: numbers, words (a month name by its first 3 letters, am/pm, a zone
//!           name ut utc z gmt est edt cst cdt mst mdt pst pdt, t), signs, ':' '.' ')',
//!           white space, "(...)" and other units (skipped)
//!           n: or n:: or n.ms -> time; n after a time -> the next time field; else a
//!           date field (at most 3); a sign after a time or a zone -> an offset (hh,
//!           hhmm, hh:); a word or a sign after a number that is none of these -> NaN
//!   date    3 numbers: Y/M/D if the first is not 1-31, else M/D/Y; with a month name:
//!           D Y if the first is 1-31, else Y D; a missing field is 1; a year of 0-49
//!           is 20YY and 50-99 is 19YY (not in the ES5 form)
//! legacy  [Www[,]]  (Mmm DD Y | DD Mmm Y | M/D/Y | Y/M/D)  [HH:mm[:ss]]
//!         [GMT[±HHMM] | UTC | Z]  [(text)]   (the forms ep9 had before; Y may be negative)
//! ```

use super::math::{make_date, make_day, make_time, time_of_fields};

/// A parsed date: a UTC time value, or a local time value that the caller converts with
/// UTC(t) (§21.4.1.26). Either may be out of range; the caller applies TimeClip.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Parsed {
    Utc(f64),
    Local(f64),
}

/// [`parse`] of a text in the form that `toISOString`, `toUTCString`, RFC-2822 or `toString`
/// (without a zone comment) writes: `YYYY-MM-DD[THH:mm[:ss[.sss]][Z]]`,
/// `Www, DD Mmm YYYY HH:MM:SS ZZZ`, `Www, D Mmm YYYY HH:MM:SS ZZZ` or
/// `Www Mmm DD YYYY HH:MM:SS GMT±HHMM`. `None`: another form, or a field that is out of its
/// range (the day of a short month for ISO, hour 24, or a low year `< 100` for RFC): [`parse`]
/// says what that is.
pub fn parse_plain(s: &[u8]) -> Option<Parsed> {
    if let Some(p) = parse_iso_plain(s) {
        return Some(p);
    }
    if s.first().is_some_and(u8::is_ascii_alphabetic) {
        return parse_rfc_plain(s);
    }
    None
}

/// Fast path for ISO-8601 `YYYY-MM-DD[THH:mm[:ss[.sss]][Z]]`.
#[inline(always)]
fn parse_iso_plain(s: &[u8]) -> Option<Parsed> {
    let two = |at: usize| match s.get(at..at + 2)? {
        &[a @ b'0'..=b'9', b @ b'0'..=b'9'] => Some(i32::from(a - b'0') * 10 + i32::from(b - b'0')),
        _ => None,
    };
    let is = |at: usize, b: u8| s.get(at) == Some(&b);
    let (year, month, day) = (two(0)? * 100 + two(2)?, two(5)?, two(8)?);
    let days = match month {
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => return None,
    };
    if !(is(4, b'-') && is(7, b'-') && (1..=days).contains(&day)) {
        return None;
    }
    let time = |[hour, minute, second, ms]: [i32; 4]| {
        time_of_fields([year, month - 1, day, hour, minute, second, ms].map(i64::from))
    };
    if s.len() == 10 {
        return Some(Parsed::Utc(time([0; 4])));
    }
    let (hour, minute) = (two(11)?, two(14)?);
    let (mut at, mut second, mut ms) = (16, 0, 0);
    if is(at, b':') {
        second = two(17)?;
        at = 19;
        if is(at, b'.') {
            ms = two(20)? * 10 + i32::from(*s.get(22).filter(|b| b.is_ascii_digit())? - b'0');
            at = 23;
        }
    }
    if !(is(10, b'T') && is(13, b':') && hour < 24 && minute < 60 && second < 60) {
        return None;
    }
    let t = time([hour, minute, second, ms]);
    match s.get(at..)? {
        [] => Some(Parsed::Local(t)),
        [b'Z'] => Some(Parsed::Utc(t)),
        _ => None,
    }
}

/// Packs 3 ASCII bytes into a `u32` for fast `match` dispatch.
const fn pack3(b: &[u8; 3]) -> u32 {
    (b[0] as u32) | ((b[1] as u32) << 8) | ((b[2] as u32) << 16)
}

/// Packs `s[at..at + 3]` with ASCII letters folded to lower case (`b | 0x20` maps only ASCII
/// letters into `b'a'..=b'z'`, never another byte).
#[inline(always)]
fn pack3_lower(s: &[u8], at: usize) -> u32 {
    u32::from(s[at] | 0x20)
        | (u32::from(s[at + 1] | 0x20) << 8)
        | (u32::from(s[at + 2] | 0x20) << 16)
}

/// Parses 2 ASCII digits at `s[at..at + 2]` (caller checks `s.len()`).
#[inline(always)]
fn two_digits(s: &[u8], at: usize) -> Option<i32> {
    let a = s[at].wrapping_sub(b'0');
    let b = s[at + 1].wrapping_sub(b'0');
    if a < 10 && b < 10 {
        Some(i32::from(a) * 10 + i32::from(b))
    } else {
        None
    }
}

/// True if `s[at..at + 3]` is one of the 7 three-letter weekday names (ASCII case-insensitive).
/// Rejects keywords like `Jan` or `GMT` so V8 parity is exact.
#[inline(always)]
fn is_weekday3(s: &[u8], at: usize) -> bool {
    const SUN: u32 = pack3(b"sun");
    const MON: u32 = pack3(b"mon");
    const TUE: u32 = pack3(b"tue");
    const WED: u32 = pack3(b"wed");
    const THU: u32 = pack3(b"thu");
    const FRI: u32 = pack3(b"fri");
    const SAT: u32 = pack3(b"sat");
    matches!(pack3_lower(s, at), SUN | MON | TUE | WED | THU | FRI | SAT)
}

/// 3-letter month name at `s[at..at + 3]` (ASCII case-insensitive) as `1..=12`.
#[inline(always)]
fn month3(s: &[u8], at: usize) -> Option<i32> {
    const JAN: u32 = pack3(b"jan");
    const FEB: u32 = pack3(b"feb");
    const MAR: u32 = pack3(b"mar");
    const APR: u32 = pack3(b"apr");
    const MAY: u32 = pack3(b"may");
    const JUN: u32 = pack3(b"jun");
    const JUL: u32 = pack3(b"jul");
    const AUG: u32 = pack3(b"aug");
    const SEP: u32 = pack3(b"sep");
    const OCT: u32 = pack3(b"oct");
    const NOV: u32 = pack3(b"nov");
    const DEC: u32 = pack3(b"dec");
    Some(match pack3_lower(s, at) {
        JAN => 1,
        FEB => 2,
        MAR => 3,
        APR => 4,
        MAY => 5,
        JUN => 6,
        JUL => 7,
        AUG => 8,
        SEP => 9,
        OCT => 10,
        NOV => 11,
        DEC => 12,
        _ => return None,
    })
}

/// 3-letter time zone name at `s[at..at + 3]` (ASCII case-insensitive) as an offset in hours.
#[inline(always)]
fn zone3_hours(s: &[u8], at: usize) -> Option<i32> {
    const GMT: u32 = pack3(b"gmt");
    const UTC: u32 = pack3(b"utc");
    const EDT: u32 = pack3(b"edt");
    const EST: u32 = pack3(b"est");
    const CDT: u32 = pack3(b"cdt");
    const CST: u32 = pack3(b"cst");
    const MDT: u32 = pack3(b"mdt");
    const MST: u32 = pack3(b"mst");
    const PDT: u32 = pack3(b"pdt");
    const PST: u32 = pack3(b"pst");
    Some(match pack3_lower(s, at) {
        GMT | UTC => 0,
        EDT => -4,
        EST | CDT => -5,
        CST | MDT => -6,
        MST | PDT => -7,
        PST => -8,
        _ => return None,
    })
}

/// Fast path for RFC-2822 / `toUTCString` (`29` or `28` bytes) and `toString` without a zone
/// comment (`33` bytes). Only handles years `>= 100` (so V8's 2-digit year rule and
/// `is_formatted_low_year` never apply) and standard field ranges; everything else returns `None`
/// and falls through to [`parse`].
fn parse_rfc_plain(s: &[u8]) -> Option<Parsed> {
    match s.len() {
        29 => {
            // "Www, DD Mmm YYYY HH:MM:SS ZZZ"
            if !(s[3] == b','
                && s[4] == b' '
                && s[7] == b' '
                && s[11] == b' '
                && s[16] == b' '
                && s[19] == b':'
                && s[22] == b':'
                && s[25] == b' '
                && is_weekday3(s, 0))
            {
                return None;
            }
            let day = two_digits(s, 5)?;
            let month = month3(s, 8)?;
            let year = two_digits(s, 12)? * 100 + two_digits(s, 14)?;
            let hour = two_digits(s, 17)?;
            let minute = two_digits(s, 20)?;
            let second = two_digits(s, 23)?;
            let tz_hours = zone3_hours(s, 26)?;
            if !((1..=31).contains(&day) && year >= 100 && hour < 24 && minute < 60 && second < 60)
            {
                return None;
            }
            let tv = time_of_fields([year, month - 1, day, hour, minute, second, 0].map(i64::from));
            Some(Parsed::Utc(tv - f64::from(tz_hours) * 3_600_000.0))
        }
        28 => {
            // "Www, D Mmm YYYY HH:MM:SS ZZZ"
            if !(s[3] == b','
                && s[4] == b' '
                && s[6] == b' '
                && s[10] == b' '
                && s[15] == b' '
                && s[18] == b':'
                && s[21] == b':'
                && s[24] == b' '
                && is_weekday3(s, 0))
            {
                return None;
            }
            let d = s[5].wrapping_sub(b'0');
            if !(1..=9).contains(&d) {
                return None;
            }
            let day = i32::from(d);
            let month = month3(s, 7)?;
            let year = two_digits(s, 11)? * 100 + two_digits(s, 13)?;
            let hour = two_digits(s, 16)?;
            let minute = two_digits(s, 19)?;
            let second = two_digits(s, 22)?;
            let tz_hours = zone3_hours(s, 25)?;
            if !(year >= 100 && hour < 24 && minute < 60 && second < 60) {
                return None;
            }
            let tv = time_of_fields([year, month - 1, day, hour, minute, second, 0].map(i64::from));
            Some(Parsed::Utc(tv - f64::from(tz_hours) * 3_600_000.0))
        }
        33 => {
            // "Www Mmm DD YYYY HH:MM:SS GMT±HHMM" (or UTC±HHMM)
            if !(s[3] == b' '
                && s[7] == b' '
                && s[10] == b' '
                && s[15] == b' '
                && s[18] == b':'
                && s[21] == b':'
                && s[24] == b' '
                && is_weekday3(s, 0)
                && zone3_hours(s, 25) == Some(0))
            {
                return None;
            }
            let month = month3(s, 4)?;
            let day = two_digits(s, 8)?;
            let year = two_digits(s, 11)? * 100 + two_digits(s, 13)?;
            let hour = two_digits(s, 16)?;
            let minute = two_digits(s, 19)?;
            let second = two_digits(s, 22)?;
            let sign = match s[28] {
                b'+' => 1,
                b'-' => -1,
                _ => return None,
            };
            let off_h = two_digits(s, 29)?;
            let off_m = two_digits(s, 31)?;
            if !((1..=31).contains(&day)
                && year >= 100
                && hour < 24
                && minute < 60
                && second < 60
                && off_h < 24
                && off_m < 60)
            {
                return None;
            }
            let tv = time_of_fields([year, month - 1, day, hour, minute, second, 0].map(i64::from));
            let off_ms = f64::from(sign * (off_h * 3600 + off_m * 60)) * 1000.0;
            Some(Parsed::Utc(tv - off_ms))
        }
        _ => None,
    }
}

/// Parses `s`: `None` if neither V8's parser nor the legacy forms take it.
pub fn parse(s: &str) -> Option<Parsed> {
    // §21.4.3.2: Date.parse(x.toString()) and Date.parse(x.toUTCString()) give x. For a year
    // 0-99 these forms write "00YY"; V8's 2-digit year rule (99 -> 1999) must not apply.
    if is_formatted_low_year(s)
        && let Some(p) = parse_legacy(s)
    {
        return Some(p);
    }
    let parsed = if s.is_ascii() {
        parse_v8(s.as_bytes())
    } else {
        parse_v8(&s.encode_utf16().collect::<Vec<u16>>())
    };
    parsed.or_else(|| parse_legacy(s))
}

/// A weekday name (an optional ',' after it) and a 4-digit year 0-99 ("00YY") as the 3rd
/// word after it: "Www, DD Mmm 00YY ..." or "Www Mmm DD 00YY ..." (the forms of format.rs).
fn is_formatted_low_year(s: &str) -> bool {
    use super::format::DAY_NAMES;
    let trimmed = s.trim_start_matches(' ');
    let b = trimmed.as_bytes();
    if b.is_empty() || !b[0].is_ascii_alphabetic() {
        return false;
    }
    // (most texts have no such word)
    if !b.windows(3).any(|w| w == b" 00") {
        return false;
    }
    let mut words = trimmed.split(' ').filter(|w| !w.is_empty());
    let Some(day) = words.next() else {
        return false;
    };
    if name_index(&DAY_NAMES, day.strip_suffix(',').unwrap_or(day)).is_none() {
        return false;
    }
    matches!(words.nth(2), Some(y) if y.len() == 4
        && y.starts_with("00")
        && y.bytes().all(|c| c.is_ascii_digit()))
}

// ---- V8's date parser ---------------------------------------------------------------------

/// The digits of a number that count (V8 kMaxSignificantDigits); later digits are read and
/// dropped.
const MAX_SIGNIFICANT_DIGITS: usize = 9;

/// The kind of a word token (V8 KeywordType).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kw {
    Invalid,
    MonthName,
    TimeZoneName,
    TimeSeparator,
    AmPm,
}

/// The first 3 units of a word in one number.
const fn packed(pre: [u32; 3]) -> u64 {
    pre[0] as u64 | (pre[1] as u64) << 21 | (pre[2] as u64) << 42
}

/// Packs a 3-byte lower-case keyword prefix (0-padded) for [`keyword`].
const fn pack_kw(b: &[u8; 3]) -> u64 {
    packed([b[0] as u32, b[1] as u32, b[2] as u32])
}

/// KeywordTable::Lookup: the kind and value of a word with the prefix `pre` and `len` units.
/// A word longer than 3 units matches only a month name.
fn keyword(pre: [u32; 3], len: usize) -> (Kw, i32) {
    const JAN: u64 = pack_kw(b"jan");
    const FEB: u64 = pack_kw(b"feb");
    const MAR: u64 = pack_kw(b"mar");
    const APR: u64 = pack_kw(b"apr");
    const MAY: u64 = pack_kw(b"may");
    const JUN: u64 = pack_kw(b"jun");
    const JUL: u64 = pack_kw(b"jul");
    const AUG: u64 = pack_kw(b"aug");
    const SEP: u64 = pack_kw(b"sep");
    const OCT: u64 = pack_kw(b"oct");
    const NOV: u64 = pack_kw(b"nov");
    const DEC: u64 = pack_kw(b"dec");
    const AM: u64 = pack_kw(b"am\0");
    const PM: u64 = pack_kw(b"pm\0");
    const UT: u64 = pack_kw(b"ut\0");
    const UTC: u64 = pack_kw(b"utc");
    const Z: u64 = pack_kw(b"z\0\0");
    const GMT: u64 = pack_kw(b"gmt");
    const CDT: u64 = pack_kw(b"cdt");
    const CST: u64 = pack_kw(b"cst");
    const EDT: u64 = pack_kw(b"edt");
    const EST: u64 = pack_kw(b"est");
    const MDT: u64 = pack_kw(b"mdt");
    const MST: u64 = pack_kw(b"mst");
    const PDT: u64 = pack_kw(b"pdt");
    const PST: u64 = pack_kw(b"pst");
    const T: u64 = pack_kw(b"t\0\0");
    let (kind, value) = match packed(pre) {
        JAN => (Kw::MonthName, 1),
        FEB => (Kw::MonthName, 2),
        MAR => (Kw::MonthName, 3),
        APR => (Kw::MonthName, 4),
        MAY => (Kw::MonthName, 5),
        JUN => (Kw::MonthName, 6),
        JUL => (Kw::MonthName, 7),
        AUG => (Kw::MonthName, 8),
        SEP => (Kw::MonthName, 9),
        OCT => (Kw::MonthName, 10),
        NOV => (Kw::MonthName, 11),
        DEC => (Kw::MonthName, 12),
        AM => (Kw::AmPm, 0),
        PM => (Kw::AmPm, 12),
        UT | UTC | Z | GMT => (Kw::TimeZoneName, 0),
        CDT | EST => (Kw::TimeZoneName, -5),
        CST | MDT => (Kw::TimeZoneName, -6),
        EDT => (Kw::TimeZoneName, -4),
        MST | PDT => (Kw::TimeZoneName, -7),
        PST => (Kw::TimeZoneName, -8),
        T => (Kw::TimeSeparator, 0),
        _ => return (Kw::Invalid, 0),
    };
    if len <= 3 || kind == Kw::MonthName {
        (kind, value)
    } else {
        (Kw::Invalid, 0)
    }
}

/// A token (V8 DateToken).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tok {
    /// A bad ES5 time part: the whole parse fails.
    Invalid,
    /// A unit that is none of the others, or a "(...)" group.
    Unknown,
    WhiteSpace,
    /// Digits: the value of the first 9 significant digits and the count of all digits
    /// (leading zeros too).
    Number(i32, usize),
    /// One of `: - + . )`.
    Symbol(u8),
    End,
    /// A word (units from 'A' up, not white space): its kind, value and length.
    Word(Kw, i32, usize),
}

impl Tok {
    fn is_number(self) -> bool {
        matches!(self, Tok::Number(..))
    }

    /// The value of a number token (0 for any other token; callers check first).
    fn number(self) -> i32 {
        match self {
            Tok::Number(n, _) => n,
            _ => 0,
        }
    }

    fn is_fixed_number(self, len: usize) -> bool {
        matches!(self, Tok::Number(_, l) if l == len)
    }

    /// The sign of a `+` (1) or `-` (-1) token.
    fn sign(self) -> Option<i32> {
        match self {
            Tok::Symbol(b'+') => Some(1),
            Tok::Symbol(b'-') => Some(-1),
            _ => None,
        }
    }

    fn is_kind(self, kind: Kw) -> bool {
        matches!(self, Tok::Word(k, ..) if k == kind)
    }

    /// The word "z" (V8 IsKeywordZ).
    fn is_z(self) -> bool {
        self == Tok::Word(Kw::TimeZoneName, 0, 1)
    }
}

/// ECMAScript WhiteSpace (V8 IsWhiteSpace: TAB, VT, FF, ZWNBSP and the Zs category).
#[inline(always)]
fn is_white_space(c: u32) -> bool {
    if c < 0x80 {
        return matches!(c, 0x20 | 0x09 | 0x0B | 0x0C);
    }
    matches!(
        c,
        0xA0 | 0x1680 | 0x2000..=0x200A | 0x202F | 0x205F | 0x3000 | 0xFEFF
    )
}

/// WhiteSpace or LineTerminator (V8 IsWhiteSpaceOrLineTerminator).
#[inline(always)]
fn is_white_space_or_line_end(c: u32) -> bool {
    if c < 0x80 {
        return matches!(c, 0x20 | 0x09..=0x0D);
    }
    matches!(
        c,
        0xA0 | 0x1680 | 0x2000..=0x200A | 0x2028 | 0x2029 | 0x202F | 0x205F | 0x3000 | 0xFEFF
    )
}

/// V8 word character (`>= 'A'` and not WhiteSpace; no ASCII char `>= 'A'` is whitespace).
#[inline(always)]
fn is_word_unit(c: u32) -> bool {
    c >= u32::from(b'A') && (c < 0x80 || !is_white_space(c))
}

fn is_digit(c: u32) -> bool {
    (u32::from(b'0')..=u32::from(b'9')).contains(&c)
}

/// V8 InputReader and DateStringTokenizer: one token of look-ahead.
struct Scanner<'a, T> {
    s: &'a [T],
    i: usize,
    next: Tok,
}

impl<'a, T: Copy + Into<u32>> Scanner<'a, T> {
    fn new(s: &'a [T]) -> Self {
        let mut sc = Scanner {
            s,
            i: 0,
            next: Tok::End,
        };
        sc.next = sc.scan();
        sc
    }

    /// The unit at the cursor; 0 at the end (a unit 0 in the string ends it too, as in V8).
    fn ch(&self) -> u32 {
        self.s.get(self.i).map_or(0, |&u| u.into())
    }

    fn peek(&self) -> Tok {
        self.next
    }

    fn next(&mut self) -> Tok {
        let t = self.next;
        self.next = self.scan();
        t
    }

    fn skip_symbol(&mut self, c: u8) -> bool {
        if self.next == Tok::Symbol(c) {
            self.next = self.scan();
            true
        } else {
            false
        }
    }

    /// DateStringTokenizer::Scan.
    fn scan(&mut self) -> Tok {
        let start = self.i;
        let ch = self.ch();
        if ch == 0 {
            return Tok::End;
        }
        if is_digit(ch) {
            // ReadUnsignedNumeral: leading zeros, then at most 9 digits that count.
            while self.ch() == u32::from(b'0') {
                self.i += 1;
            }
            let (mut n, mut k) = (0i32, 0usize);
            while is_digit(self.ch()) {
                if k < MAX_SIGNIFICANT_DIGITS {
                    // At most 9 digits: below 10^9, no overflow.
                    n = n * 10 + (self.ch() - u32::from(b'0')) as i32;
                }
                k += 1;
                self.i += 1;
            }
            return Tok::Number(n, self.i - start);
        }
        if matches!(ch, 0x29 | 0x2B | 0x2D | 0x2E | 0x3A) {
            // One of `) + - . :`.
            self.i += 1;
            return Tok::Symbol(ch as u8);
        }
        if is_word_unit(ch) {
            // ReadWord: the lower-case prefix (V8 `c | 0x20`; only ASCII letters can match).
            let mut pre = [0u32; 3];
            let mut len = 0;
            loop {
                let c = self.ch();
                if !is_word_unit(c) {
                    break;
                }
                if len < 3 {
                    pre[len] = c | 0x20;
                }
                len += 1;
                self.i += 1;
            }
            let (kind, value) = keyword(pre, len);
            return Tok::Word(kind, value, len);
        }
        if is_white_space_or_line_end(ch) {
            self.i += 1;
            return Tok::WhiteSpace;
        }
        if ch == u32::from(b'(') {
            // SkipParentheses: to the matching ')' or the end.
            let mut balance = 0i32;
            loop {
                let c = self.ch();
                if c == u32::from(b')') {
                    balance -= 1;
                } else if c == u32::from(b'(') {
                    balance += 1;
                }
                self.i += 1;
                if balance <= 0 || self.ch() == 0 {
                    break;
                }
            }
            return Tok::Unknown;
        }
        self.i += 1;
        Tok::Unknown
    }
}

/// x in lo..=hi (V8 Between).
fn between(x: i32, lo: i32, hi: i32) -> bool {
    (lo..=hi).contains(&x)
}

fn is_month(x: i32) -> bool {
    between(x, 1, 12)
}

fn is_day(x: i32) -> bool {
    between(x, 1, 31)
}

fn is_hour(x: i32) -> bool {
    between(x, 0, 23)
}

fn is_minute(x: i32) -> bool {
    between(x, 0, 59)
}

/// V8 DayComposer: up to 3 numbers and a month name.
#[derive(Default)]
struct Day {
    comp: [i32; 3],
    n: usize,
    named_month: Option<i32>,
    iso: bool,
}

impl Day {
    fn add(&mut self, v: i32) -> bool {
        if self.n < 3 {
            self.comp[self.n] = v;
            self.n += 1;
            true
        } else {
            false
        }
    }

    /// DayComposer::Write: (year, month 0-11, day).
    fn write(mut self) -> Option<(i32, i32, i32)> {
        if self.n < 1 {
            return None;
        }
        // Day and month default to 1 (then there are always 3 fields, as in V8).
        while self.n < 3 {
            self.comp[self.n] = 1;
            self.n += 1;
        }
        let c = self.comp;
        let (mut year, month, day) = match self.named_month {
            // Y M D, or M D Y.
            None if self.iso || !is_day(c[0]) => (c[0], c[1], c[2]),
            None => (c[2], c[0], c[1]),
            // Y D (YMD, MYD, YDM), or D Y (DMY, MDY, DYM).
            Some(m) if !is_day(c[0]) => (c[0], m, c[1]),
            Some(m) => (c[1], m, c[0]),
        };
        if !self.iso {
            if between(year, 0, 49) {
                year += 2000;
            } else if between(year, 50, 99) {
                year += 1900;
            }
        }
        if !is_month(month) || !is_day(day) {
            return None;
        }
        Some((year, month - 1, day))
    }
}

/// V8 TimeComposer: hour, minute, second, ms and an am/pm offset.
#[derive(Default)]
struct Time {
    comp: [i32; 4],
    n: usize,
    hour_offset: Option<i32>,
}

impl Time {
    fn is_empty(&self) -> bool {
        self.n == 0
    }

    /// A minute, second or ms is due next and `v` fits it.
    fn is_expecting(&self, v: i32) -> bool {
        match self.n {
            1 | 2 => is_minute(v),
            3 => between(v, 0, 999),
            _ => false,
        }
    }

    fn add(&mut self, v: i32) -> bool {
        if self.n < 4 {
            self.comp[self.n] = v;
            self.n += 1;
            true
        } else {
            false
        }
    }

    fn add_final(&mut self, v: i32) -> bool {
        if !self.add(v) {
            return false;
        }
        while self.n < 4 {
            self.comp[self.n] = 0;
            self.n += 1;
        }
        true
    }

    /// TimeComposer::Write: (hour, minute, second, ms).
    fn write(mut self) -> Option<[i32; 4]> {
        while self.n < 4 {
            self.comp[self.n] = 0;
            self.n += 1;
        }
        let [mut hour, minute, second, ms] = self.comp;
        if let Some(offset) = self.hour_offset {
            if !between(hour, 0, 12) {
                return None;
            }
            hour = hour % 12 + offset;
        }
        let in_range =
            is_hour(hour) && is_minute(minute) && is_minute(second) && between(ms, 0, 999);
        // A 24th hour is allowed if minutes, seconds and ms are 0.
        if !in_range && (hour != 24 || minute != 0 || second != 0 || ms != 0) {
            return None;
        }
        Some([hour, minute, second, ms])
    }
}

/// V8 TimeZoneComposer: a sign, an hour and a minute.
#[derive(Default)]
struct Zone {
    sign: Option<i32>,
    hour: Option<i32>,
    minute: Option<i32>,
}

impl Zone {
    /// A zone name: an offset in hours.
    fn set(&mut self, hours: i32) {
        let sign = if hours < 0 { -1 } else { 1 };
        self.sign = Some(sign);
        self.hour = Some(hours * sign);
        self.minute = Some(0);
    }

    fn is_expecting(&self, v: i32) -> bool {
        self.hour.is_some() && self.minute.is_none() && is_minute(v)
    }

    fn is_utc(&self) -> bool {
        self.hour == Some(0) && self.minute == Some(0)
    }

    fn is_empty(&self) -> bool {
        self.hour.is_none()
    }

    /// TimeZoneComposer::Write: the offset in seconds, `Some(None)` for none (local time),
    /// `None` when it is too large (V8 checks it against the Smi range: 2^31 - 1 in node).
    fn write(self) -> Option<Option<i64>> {
        let Some(sign) = self.sign else {
            return Some(None);
        };
        // V8 adds in unsigned 32-bit arithmetic (it wraps).
        let h = self.hour.unwrap_or(0) as u32;
        let m = self.minute.unwrap_or(0) as u32;
        let total = h.wrapping_mul(3600).wrapping_add(m.wrapping_mul(60));
        if total > i32::MAX as u32 {
            return None;
        }
        Some(Some(i64::from(sign) * i64::from(total)))
    }
}

/// V8 ReadMilliseconds: the first 3 significant digits of the numeral, by its length.
fn read_ms(t: Tok) -> i32 {
    let Tok::Number(n, len) = t else {
        return 0;
    };
    match len {
        1 => n * 100,
        2 => n * 10,
        3 => n,
        _ => n / 10i32.pow(len.min(MAX_SIGNIFICANT_DIGITS) as u32 - 3),
    }
}

/// V8 ParseES5DateTime: the token for the legacy loop to go on with (`Tok::End` when the
/// whole string is an ES5 date-time, `Tok::Invalid` when it fails for good).
fn parse_es5<T: Copy + Into<u32>>(
    sc: &mut Scanner<'_, T>,
    day: &mut Day,
    time: &mut Time,
    tz: &mut Zone,
) -> Tok {
    // The date: [('-'|'+')yy]yyyy['-'MM['-'DD]].
    if let Some(sign) = sc.peek().sign() {
        // Keep the sign token for the legacy loop if it is not used here.
        let sign_tok = sc.next();
        if !sc.peek().is_fixed_number(6) {
            return sign_tok;
        }
        let year = sc.next().number();
        if sign < 0 && year == 0 {
            // §21.4.1.32.1: -000000 is not a valid year, so the string is NaN. V8 returns the
            // sign token here and its legacy loop reads "-000000-01-01" as 2001-01-01.
            return Tok::Invalid;
        }
        day.add(sign * year);
    } else if sc.peek().is_fixed_number(4) {
        day.add(sc.next().number());
    } else {
        return sc.next();
    }
    if sc.skip_symbol(b'-') {
        if !sc.peek().is_fixed_number(2) || !is_month(sc.peek().number()) {
            return sc.next();
        }
        day.add(sc.next().number());
        if sc.skip_symbol(b'-') {
            if !sc.peek().is_fixed_number(2) || !is_day(sc.peek().number()) {
                return sc.next();
            }
            day.add(sc.next().number());
        }
    }
    // The time: 'T'HH':'mm[':'ss['.'sss]][Z|(+|-)hh:mm].
    if !sc.peek().is_kind(Kw::TimeSeparator) {
        if sc.peek() != Tok::End {
            return sc.next();
        }
    } else {
        sc.next();
        if !sc.peek().is_fixed_number(2) || !between(sc.peek().number(), 0, 24) {
            return Tok::Invalid;
        }
        // 24:00[:00[.000]], but no other time that starts with 24.
        let hour_is_24 = sc.peek().number() == 24;
        time.add(sc.next().number());
        if !sc.skip_symbol(b':') {
            return Tok::Invalid;
        }
        if !sc.peek().is_fixed_number(2)
            || !is_minute(sc.peek().number())
            || (hour_is_24 && sc.peek().number() > 0)
        {
            return Tok::Invalid;
        }
        time.add(sc.next().number());
        if sc.skip_symbol(b':') {
            if !sc.peek().is_fixed_number(2)
                || !is_minute(sc.peek().number())
                || (hour_is_24 && sc.peek().number() > 0)
            {
                return Tok::Invalid;
            }
            time.add(sc.next().number());
            if sc.skip_symbol(b'.') {
                if !sc.peek().is_number() || (hour_is_24 && sc.peek().number() > 0) {
                    return Tok::Invalid;
                }
                // More or less than the 3 digits.
                time.add(read_ms(sc.next()));
            }
        }
        if sc.peek().is_z() {
            sc.next();
            tz.set(0);
        } else if let Some(sign) = sc.peek().sign() {
            sc.next();
            tz.sign = Some(sign);
            if sc.peek().is_fixed_number(4) {
                // The hhmm form.
                let hm = sc.next().number();
                let (h, m) = (hm / 100, hm % 100);
                if !is_hour(h) || !is_minute(m) {
                    return Tok::Invalid;
                }
                tz.hour = Some(h);
                tz.minute = Some(m);
            } else {
                // The hh:mm form.
                if !sc.peek().is_fixed_number(2) || !is_hour(sc.peek().number()) {
                    return Tok::Invalid;
                }
                tz.hour = Some(sc.next().number());
                if !sc.skip_symbol(b':') {
                    return Tok::Invalid;
                }
                if !sc.peek().is_fixed_number(2) || !is_minute(sc.peek().number()) {
                    return Tok::Invalid;
                }
                tz.minute = Some(sc.next().number());
            }
        }
        if sc.peek() != Tok::End {
            return Tok::Invalid;
        }
    }
    // A date-only form is UTC; a date-time form without an offset is local time.
    if tz.is_empty() && time.is_empty() {
        tz.set(0);
    }
    day.iso = true;
    Tok::End
}

/// V8 DateParser::Parse on the units `s`: the bytes of an ASCII text, or UTF-16.
fn parse_v8<T: Copy + Into<u32>>(s: &[T]) -> Option<Parsed> {
    let mut sc = Scanner::new(s);
    let (mut day, mut time, mut tz) = (Day::default(), Time::default(), Zone::default());
    let mut token = parse_es5(&mut sc, &mut day, &mut time, &mut tz);
    if token == Tok::Invalid {
        return None;
    }
    let mut has_read_number = day.n > 0;
    while token != Tok::End {
        match token {
            Tok::Number(n, _) => {
                has_read_number = true;
                if sc.skip_symbol(b':') {
                    if sc.skip_symbol(b':') {
                        // n "::"
                        if !time.is_empty() {
                            return None;
                        }
                        time.add(n);
                        time.add(0);
                    } else {
                        // n ":"
                        if !time.add(n) {
                            return None;
                        }
                        if sc.peek() == Tok::Symbol(b'.') {
                            sc.next();
                        }
                    }
                } else if sc.skip_symbol(b'.') && time.is_expecting(n) {
                    // V8 takes the '.' first: when no time field is due, it is gone and n is
                    // read as below.
                    time.add(n);
                    if !sc.peek().is_number() {
                        return None;
                    }
                    let ms = read_ms(sc.next());
                    time.add_final(ms);
                } else if tz.is_expecting(n) {
                    tz.minute = Some(n);
                } else if time.is_expecting(n) {
                    time.add_final(n);
                    // The end, white space, "Z", "+" or "-" must follow a last time field.
                    let p = sc.peek();
                    if p != Tok::End && p != Tok::WhiteSpace && !p.is_z() && p.sign().is_none() {
                        return None;
                    }
                } else {
                    if !day.add(n) {
                        return None;
                    }
                    sc.skip_symbol(b'-');
                }
            }
            Tok::Word(kind, value, _) => {
                if kind == Kw::AmPm && !time.is_empty() {
                    time.hour_offset = Some(value);
                } else if kind == Kw::MonthName {
                    day.named_month = Some(value);
                    sc.skip_symbol(b'-');
                } else if kind == Kw::TimeZoneName && has_read_number {
                    tz.set(value);
                } else if has_read_number || sc.peek().is_number() {
                    // A word that is none of these: not after a number, and not right
                    // before one.
                    return None;
                }
            }
            Tok::Symbol(_) if token.sign().is_some() && (tz.is_utc() || !time.is_empty()) => {
                // An offset (only after UTC or a time).
                tz.sign = token.sign();
                // The number may be missing.
                let (mut n, mut len) = (0, 0);
                if let Tok::Number(v, l) = sc.peek() {
                    sc.next();
                    (n, len) = (v, l);
                }
                has_read_number = true;
                if sc.peek() == Tok::Symbol(b':') {
                    tz.hour = Some(n);
                    tz.minute = None;
                } else if len == 1 || len == 2 {
                    // "GMT-8"
                    tz.hour = Some(n);
                    tz.minute = Some(0);
                } else if len == 3 || len == 4 {
                    // "GMT-0800"
                    tz.hour = Some(n / 100);
                    tz.minute = Some(n % 100);
                } else {
                    return None;
                }
            }
            Tok::Symbol(c) if (token.sign().is_some() || c == b')') && has_read_number => {
                // A sign or ')' after a number that is not an offset.
                return None;
            }
            // Other units and white space.
            _ => {}
        }
        token = sc.next();
    }
    let (year, month, date) = day.write()?;
    let [hour, minute, second, ms] = time.write()?;
    let offset = tz.write()?;
    let tv = time_of_fields([year, month, date, hour, minute, second, ms].map(i64::from));
    Some(match offset {
        Some(seconds) => Parsed::Utc(tv - seconds as f64 * 1000.0),
        None => Parsed::Local(tv),
    })
}

/// The index of `w` in `names`, ignoring ASCII case.
fn name_index(names: &[&str], w: &str) -> Option<usize> {
    names.iter().position(|n| n.eq_ignore_ascii_case(w))
}

/// A run of 1-`max` decimal digits as a number.
fn number(w: &str, max: usize) -> Option<f64> {
    if w.is_empty() || w.len() > max || !w.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    w.parse().ok()
}

/// The forms of `toString`, `toDateString` and `toUTCString` (§21.4.4.41, §21.4.4.43), with
/// an optional `(text)` tail.
fn parse_legacy(s: &str) -> Option<Parsed> {
    use super::format::{DAY_NAMES, MONTH_NAMES};
    let blanked;
    let s = match s.find('(') {
        // A slash date: each "(...)" is a space (V8 SkipParentheses), so the words after a
        // comment are still read and checked.
        Some(i) if s[..i].contains('/') => {
            blanked = blank_comments(s)?;
            blanked.as_str()
        }
        // Drop a "(time zone name)" tail.
        Some(i) => {
            if !s.ends_with(')') {
                return None;
            }
            &s[..i]
        }
        None => s,
    };
    let mut words = s.split(' ').filter(|w| !w.is_empty()).peekable();
    // An optional weekday name (not checked against the date, as in other engines).
    if let Some(w) = words.peek() {
        let name = w.strip_suffix(',').unwrap_or(w);
        if name_index(&DAY_NAMES, name).is_some() {
            words.next();
        }
    }
    let a = words.next()?;
    let date = if a.contains('/') {
        // "M/D/Y" or "Y/M/D" (V8's legacy parser).
        slash_date(a)?
    } else {
        // "Mmm DD" (toString) or "DD Mmm" (toUTCString).
        let b = words.next()?;
        let (month, day) = match name_index(&MONTH_NAMES, a) {
            Some(m) => (m, number(b, 2)?),
            None => (name_index(&MONTH_NAMES, b)?, number(a, 2)?),
        };
        if !(1.0..=31.0).contains(&day) {
            return None;
        }
        // The year: an optional '-' and digits.
        let y = words.next()?;
        let year = match y.strip_prefix('-') {
            Some(digits) => -number(digits, 6)?,
            None => number(y, 6)?,
        };
        make_day(year, month as f64, day)
    };
    let mut time = None;
    let mut offset = None;
    for w in words {
        if let Some(rest) = w.strip_prefix("GMT").or_else(|| w.strip_prefix("UTC")) {
            if offset.is_some() {
                return None;
            }
            offset = Some(if rest.is_empty() {
                0.0
            } else {
                hhmm_offset(rest)?
            });
        } else if w == "Z" && offset.is_none() {
            offset = Some(0.0);
        } else if w.contains(':') && time.is_none() && offset.is_none() {
            let mut parts = w.split(':');
            let h = number(parts.next()?, 2)?;
            let m = number(parts.next()?, 2)?;
            let sec = match parts.next() {
                Some(p) => number(p, 2)?,
                None => 0.0,
            };
            if parts.next().is_some() || h > 24.0 || m > 59.0 || sec > 59.0 {
                return None;
            }
            // 24:00 is the end of the day; V8 gives NaN for 24:30 and 24:00:01.
            if h == 24.0 && (m != 0.0 || sec != 0.0) {
                return None;
            }
            time = Some(make_time(h, m, sec, 0.0));
        } else {
            return None;
        }
    }
    let tv = make_date(date, time.unwrap_or(0.0));
    Some(match offset {
        Some(o) => Parsed::Utc(tv - o),
        None => Parsed::Local(tv),
    })
}

/// `s` with each balanced "(...)" (nested too) as one space; `None` if a parenthesis is not
/// balanced (NaN; V8 reads an open one to the end).
fn blank_comments(s: &str) -> Option<String> {
    let mut out = String::with_capacity(s.len());
    let mut depth = 0u32;
    for c in s.chars() {
        match c {
            '(' => {
                if depth == 0 {
                    out.push(' ');
                }
                depth += 1;
            }
            ')' => depth = depth.checked_sub(1)?,
            _ if depth > 0 => {}
            _ => out.push(c),
        }
    }
    (depth == 0).then_some(out)
}

/// A numeric slash date as a day number (MakeDay): "Y/M/D" when the first value is 0 or above
/// 31, else "M/D/Y" (V8 DayComposer::Write, by value: "001/02/03" is M/D/Y). The first field
/// has 1-6 digits, M and D 1-2, Y 1-6. Exactly three fields, each only ASCII digits, so an
/// empty field ("8//4/2011"), a sign or a fourth field gives `None`. V8 takes more forms
/// ("8/4", "08/004/2011", "8/4/2011/"); this function gives `None` for them (NaN), never a
/// value that differs from V8's.
fn slash_date(w: &str) -> Option<f64> {
    let mut parts = w.split('/');
    let (a, b, c) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let first = number(a, 6)?;
    let (year, month, day) = if !(1.0..=31.0).contains(&first) {
        (first, number(b, 2)?, number(c, 2)?)
    } else {
        (number(c, 6)?, first, number(b, 2)?)
    };
    if !(1.0..=12.0).contains(&month) || !(1.0..=31.0).contains(&day) {
        return None;
    }
    // V8 DayComposer::Write: a year of 0-49 is 20YY, 50-99 is 19YY (by value, so "0099" too).
    let year = if year < 50.0 {
        year + 2000.0
    } else if year < 100.0 {
        year + 1900.0
    } else {
        year
    };
    Some(make_day(year, month - 1.0, day))
}

/// "+HHMM" or "-HHMM" as milliseconds.
fn hhmm_offset(w: &str) -> Option<f64> {
    let (sign, digits) = match w.as_bytes().first()? {
        b'+' => (1.0, &w[1..]),
        b'-' => (-1.0, &w[1..]),
        _ => return None,
    };
    // Four ASCII digits: the slices below then cut at char boundaries (a 4-byte word with a
    // multibyte char in it would panic there).
    if digits.len() != 4 || !digits.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let h = number(&digits[..2], 2)?;
    let m = number(&digits[2..], 2)?;
    if h > 23.0 || m > 59.0 {
        return None;
    }
    Some(sign * make_time(h, m, 0.0, 0.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::date::format::{date_string, iso_string, time_string, time_zone_string, utc_string};
    use crate::date::math::MAX_TIME;

    fn utc(s: &str) -> Option<f64> {
        match parse(s)? {
            Parsed::Utc(t) => Some(t),
            Parsed::Local(_) => panic!("{s}: a local time"),
        }
    }

    #[test]
    fn iso_forms() {
        assert_eq!(utc("1970-01-01T00:00:00.000Z"), Some(0.0));
        assert_eq!(utc("1970"), Some(0.0));
        assert_eq!(utc("1970-02"), Some(31.0 * 86_400_000.0));
        assert_eq!(utc("2021-01-01T10:00+01:00"), Some(1_609_491_600_000.0));
        assert_eq!(utc("2021-01-01T24:00Z"), Some(1_609_545_600_000.0));
        assert_eq!(
            utc("2021-01-01T00:00:00.123456Z"),
            Some(1_609_459_200_123.0)
        );
        assert_eq!(utc("2021-01-01T00:00:00.5Z"), Some(1_609_459_200_500.0));
        assert_eq!(utc("+275760-09-13T00:00:00.000Z"), Some(MAX_TIME));
        assert_eq!(utc("-271821-04-20T00:00:00.000Z"), Some(-MAX_TIME));
        assert_eq!(parse("1970-01-01T00:00"), Some(Parsed::Local(0.0)));
        for bad in [
            "-000000-03-31T00:45Z",
            "-000000-03-31T01:45",
            // §21.4.1.32.1 (node gives 2001-01-01 for the first two, a V8 quirk).
            "-000000-01-01",
            "-000000-01",
            "-000000",
            "2021-13-01",
            "2021-00-01",
            "2021-01-00",
            "2021-01-01T24:00:01Z",
            "2021-01-01T10:60Z",
            "2021-01-01T10:00:60Z",
            "2021-01-01T00:00:00.Z",
            "2021-01-01T00:00:00.000+24:00",
            "2021-01-01T",
            "",
            "x",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
        // +000000 is the year 0; -000001 is a year (node's values).
        assert_eq!(utc("+000000-01-01"), Some(-62_167_219_200_000.0));
        assert_eq!(utc("-000001-01-01"), Some(-62_198_755_200_000.0));
        // Not the ES5 form: V8's legacy loop reads them (node's values).
        assert_eq!(parse("2021-1-01"), Some(Parsed::Local(1_609_459_200_000.0)));
        assert_eq!(parse("202"), Some(Parsed::Local(-55_792_713_600_000.0)));
    }

    /// [`parse_plain`] gives what [`parse`] gives, or nothing.
    #[test]
    fn the_plain_form_is_the_same() {
        let dates = [
            "2024-03-05",
            "0000-01-01",
            "0099-12-31",
            "9999-12-31",
            "2023-02-28",
            "2023-02-29",
            "2024-02-29",
            "2024-04-31",
            "2024-13-01",
            "2024-00-10",
            "2024-01-00",
            "2024-01-32",
            "2024/01/02",
            "20x4-01-01",
            "2024-1-01",
            "+02024-01-01",
            " 2024-01-01",
        ];
        let times = [
            "",
            "T00:00",
            "T23:59Z",
            "T10:11:12",
            "T10:11:12Z",
            "T10:11:12.123",
            "T10:11:12.123Z",
            "T24:00:00Z",
            "T24:00",
            "T10:60",
            "T10:11:60Z",
            "T10:11:12.1Z",
            "T10:11:12.1234Z",
            "T10:11:12.123+01:00",
            "T10",
            "t10:11:12z",
            " 10:11",
            "T10:11z",
            "T10:11:12,123Z",
            "T10:11:12.12x",
            "Z",
            "T",
            "T10:11:12.123ZZ",
        ];
        let mut taken = 0;
        for d in dates {
            for t in times {
                let text = format!("{d}{t}");
                if let Some(p) = parse_plain(text.as_bytes()) {
                    taken += 1;
                    assert_eq!(Some(p), parse(&text), "{text}");
                }
            }
        }
        assert_eq!(taken, 5 * 7);
    }

    #[test]
    fn legacy_forms_round_trip() {
        for t in [
            0.0,
            -1000.0,
            1.6e12,
            MAX_TIME,
            -MAX_TIME,
            -62_198_755_200_000.0,
        ] {
            // toUTCString.
            assert_eq!(utc(&utc_string(t)), Some(t), "{}", utc_string(t));
            // toString in a zone at +05:30 (local = t + offset).
            let o = 19_800_000.0;
            let local = t + o;
            let s = format!(
                "{} {}{} (Some Zone)",
                date_string(local),
                time_string(local),
                time_zone_string(o)
            );
            assert_eq!(utc(&s), Some(t), "{s}");
            // toDateString: local midnight.
            let d = date_string(t);
            assert!(matches!(parse(&d), Some(Parsed::Local(_))), "{d}");
        }
        assert_eq!(utc(&iso_string(1.6e12)), Some(1.6e12));
        assert_eq!(utc("Thu, 01 Jan 1970 00:00:00 GMT"), Some(0.0));
        // A year 0-99 ("00YY" in these forms) keeps its value (§21.4.3.2; node gives 19YY or
        // 20YY, V8's 2-digit year rule).
        for y in [0.0, 49.0, 50.0, 99.0] {
            let day = make_day(y, 5.0, 15.0);
            let t = make_date(day, make_time(12.0, 34.0, 56.0, 0.0));
            assert_eq!(utc(&utc_string(t)), Some(t), "{}", utc_string(t));
            for o in [0.0, 19_800_000.0, -18_000_000.0] {
                let local = t + o;
                let s = format!(
                    "{} {}{}",
                    date_string(local),
                    time_string(local),
                    time_zone_string(o)
                );
                assert_eq!(utc(&s), Some(t), "{s}");
                let s = format!("{s} (Some Zone)");
                assert_eq!(utc(&s), Some(t), "{s}");
            }
            let d = date_string(t);
            assert_eq!(parse(&d), Some(Parsed::Local(make_date(day, 0.0))), "{d}");
        }
        assert_eq!(
            utc("Thu, 01 Jan 0099 00:00:00 GMT"),
            Some(make_date(make_day(99.0, 0.0, 1.0), 0.0))
        );
        assert_eq!(
            utc("Thu Jan 01 0000 00:00:00 GMT+0000"),
            Some(make_date(make_day(0.0, 0.0, 1.0), 0.0))
        );
        // V8's 2-digit year rule stays (node's values): no weekday, a 1- or 2-digit year, or
        // a string that parse_legacy does not take.
        let local = |s: &str| match parse(s) {
            Some(Parsed::Local(t)) => t,
            other => panic!("{s}: {other:?}"),
        };
        assert_eq!(local("May 1 99"), 925_516_800_000.0);
        assert_eq!(local("may 1 0099"), 925_516_800_000.0);
        assert_eq!(local("Jan 01 0099"), 915_148_800_000.0);
        assert_eq!(utc("Thu, 01 Jan 99 00:00:00 GMT"), Some(915_148_800_000.0));
        assert_eq!(utc("Tue, oct 31 0082 7:: UTC+1"), Some(404_892_000_000.0));
        assert_eq!(local("Mon June 09 0097 14:29:7"), 865_866_547_000.0);
        assert_eq!(utc("Thu Jan 01 1970 07:30:00 GMT+0730"), Some(0.0));
        assert_eq!(parse("Jan 01 2011 24:30"), None);
        assert_eq!(parse("Jan 01 2011 24:00:01"), None);
        // V8 takes these (node's values): an open "(" runs to the end, a zone name, a word
        // before the first number.
        assert_eq!(utc("Thu Jan 01 1970 07:30:00 GMT+0730 (x"), Some(0.0));
        assert_eq!(utc("Jan 01 1970 07:30:00 PST"), Some(55_800_000.0));
        assert_eq!(parse("Foo Jan 01 1970"), Some(Parsed::Local(0.0)));
        // A 4-byte offset word with a multibyte char in it (no panic; node gives NaN).
        for s in [
            "Jan 01 1970 GMT+1\u{20ac}",
            "Jan 01 1970 GMT+\u{20ac}1",
            "Jan 01 1970 UTC-1\u{e9}1",
            "Jan 01 1970 GMT+1\u{fffd}",
            "Jan 01 1970 GMT+1\u{800}",
        ] {
            assert_eq!(parse(s), None, "{s}");
        }
    }

    /// The slash forms (route JS3-VALIDATOR). Each value is node's (v26, `TZ=UTC`).
    #[test]
    fn slash_forms() {
        let day = |y: f64, m: f64, d: f64| make_date(make_day(y, m - 1.0, d), 0.0);
        let local = |s: &str| match parse(s) {
            Some(Parsed::Local(t)) => t,
            other => panic!("{s}: {other:?}"),
        };
        assert_eq!(local("08/04/2011"), day(2011.0, 8.0, 4.0));
        assert_eq!(local("8/4/2011"), day(2011.0, 8.0, 4.0));
        assert_eq!(local("Thu 08/04/2011"), day(2011.0, 8.0, 4.0));
        assert_eq!(local("Thu, 08/04/2011"), day(2011.0, 8.0, 4.0));
        assert_eq!(local("  08/04/2011  "), day(2011.0, 8.0, 4.0));
        assert_eq!(local("08/04/2011 (x)"), day(2011.0, 8.0, 4.0));
        // Each "(...)" is a space (V8 SkipParentheses): the words after it are read.
        assert_eq!(
            local("8/4/2011 (x) 12:00 (y)"),
            day(2011.0, 8.0, 4.0) + 43_200_000.0
        );
        assert_eq!(utc("8/4/2011 (a(b)) GMT"), Some(day(2011.0, 8.0, 4.0)));
        assert_eq!(local("2011/08/04"), day(2011.0, 8.0, 4.0));
        assert_eq!(local("2011/8/4"), day(2011.0, 8.0, 4.0));
        assert_eq!(local("08/04/11"), day(2011.0, 8.0, 4.0));
        assert_eq!(local("8/4/99"), day(1999.0, 8.0, 4.0));
        assert_eq!(local("8/4/49"), day(2049.0, 8.0, 4.0));
        assert_eq!(local("8/4/50"), day(1950.0, 8.0, 4.0));
        assert_eq!(local("8/4/0"), day(2000.0, 8.0, 4.0));
        assert_eq!(local("1/1/0099"), day(1999.0, 1.0, 1.0));
        assert_eq!(local("0099/1/1"), day(1999.0, 1.0, 1.0));
        assert_eq!(local("1/1/100"), day(100.0, 1.0, 1.0));
        assert_eq!(local("100/1/1"), day(100.0, 1.0, 1.0));
        assert_eq!(local("08/04/12345"), day(12345.0, 8.0, 4.0));
        // A day past the month end runs on (MakeDay), as in V8.
        assert_eq!(local("02/30/2011"), day(2011.0, 3.0, 2.0));
        // Y/M/D when the first value is not a day (0 or above 31), by value: leading zeros do
        // not count (V8 DayComposer::Write; node's values).
        assert_eq!(local("001/02/03"), day(2003.0, 1.0, 2.0));
        assert_eq!(local("008/04/2011"), day(2011.0, 8.0, 4.0));
        assert_eq!(local("32/1/1"), day(2032.0, 1.0, 1.0));
        assert_eq!(local("99/1/1"), day(1999.0, 1.0, 1.0));
        assert_eq!(local("0/1/1"), day(2000.0, 1.0, 1.0));
        assert_eq!(
            local("8/4/2011 1:2:3"),
            day(2011.0, 8.0, 4.0) + make_time(1.0, 2.0, 3.0, 0.0)
        );
        assert_eq!(local("08/04/2011 24:00"), day(2011.0, 8.0, 5.0));
        assert_eq!(
            utc("08/04/2011 10:00 GMT"),
            Some(day(2011.0, 8.0, 4.0) + make_time(10.0, 0.0, 0.0, 0.0))
        );
        assert_eq!(
            utc("08/04/2011 GMT+0200"),
            Some(day(2011.0, 8.0, 3.0) + make_time(22.0, 0.0, 0.0, 0.0))
        );
        assert_eq!(
            utc("12/31/1969 23:59:59 GMT-0100"),
            Some(make_time(0.0, 59.0, 59.0, 0.0))
        );
        assert_eq!(utc("1/1/1970 00:00 UTC"), Some(0.0));
        assert_eq!(
            utc("8/4/2011 12:00:00 Z"),
            Some(day(2011.0, 8.0, 4.0) + 43_200_000.0)
        );
        // node gives NaN for these.
        for bad in [
            "13/04/2011",
            "08/32/2011",
            "00/04/2011",
            "08/00/2011",
            "2011/13/01",
            "08/04/-2011",
            "1/+1/2011",
            "1/1/1e3",
            "8/4/2011 24:30",
            "8/4/2011 10:60",
            "8/4/2011 10:00:60",
            "8/4/2011 10:00 10:00",
            "8/4/2011 Thu",
            "\u{ff11}/1/2011",
            "013/01/01",
            "8/4/2011 (x) 99 (y)",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
        // V8's legacy loop takes these too (node's values): a missing year is 1 (2001), other
        // units between the numbers are skipped.
        assert_eq!(local("08/04"), day(2001.0, 8.0, 4.0));
        for s in ["08/04/2011/", "08//04/2011", "08/004/2011"] {
            assert_eq!(local(s), day(2011.0, 8.0, 4.0), "{s}");
        }
    }

    /// The forms of test262 staging/sm/Date/non-iso.js and two-digit-years.js (node's values
    /// at TZ=UTC).
    #[test]
    fn staging_sm_forms() {
        let local = |s: &str| match parse(s) {
            Some(Parsed::Local(t)) => t,
            other => panic!("{s}: {other:?}"),
        };
        // An ES5 date, then a space and a time with 1-digit fields: V8's legacy loop.
        assert_eq!(local("1997-03-08 1:1:1.01"), 857_782_861_010.0);
        assert_eq!(local("+001997-3-8 11:19:20"), local("1997-03-08T11:19:20"));
        assert_eq!(
            utc("1997-03-08 11:19:10-07"),
            utc("1997-03-08 11:19:10-0700")
        );
        for bad in [
            "1997-03-08 11",
            "1997-03-08T11",
            "1997-03-08T11:19:10-07",
            "1997-3-8T11:19:20",
            "1997-03-08T1:1:1",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
        // A named month: D Y when the first number is a day, else Y D; years 0-49 are 20YY
        // and 50-99 are 19YY.
        let may1 = |y: f64| make_date(make_day(y, 4.0, 1.0), 0.0);
        for s in ["may 1 0", "1 may 0", "1 0 may"] {
            assert_eq!(local(s), may1(2000.0), "{s}");
        }
        for s in ["may 99 1", "99 may 1", "99 1 may"] {
            assert_eq!(local(s), may1(1999.0), "{s}");
        }
        assert_eq!(local("may 1 100"), may1(100.0));
        for bad in ["may 1999 1999", "may 0 0", "99/1/99", "13/13/13", "0/10/0"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
        // One number and a month name: the year is 1 (2001), as in node.
        assert_eq!(local("May 5"), make_date(make_day(2001.0, 4.0, 5.0), 0.0));
    }

    /// The V8 port against node: every string of tests/golden/date-parse-node.txt (6,391
    /// strings, node v26.14.0 at TZ=UTC; a local time is UTC there) gives node's value.
    #[test]
    fn node_golden() {
        let text = include_str!("../../tests/golden/date-parse-node.txt");
        let mut bad = Vec::new();
        let mut n = 0;
        for line in text.lines().filter(|l| !l.starts_with('#')) {
            let (want, input) = line.split_once('\t').expect("two columns");
            let units = unescape(input);
            let got = match parse_v8(&units) {
                Some(Parsed::Utc(t) | Parsed::Local(t)) => crate::date::math::time_clip(t),
                None => f64::NAN,
            };
            let want: f64 = if want == "NaN" {
                f64::NAN
            } else {
                want.parse().expect("a number")
            };
            if !(got == want || (got.is_nan() && want.is_nan())) {
                bad.push(format!("{input:?}: node {want}, ep9 {got}"));
            }
            n += 1;
        }
        assert_eq!(n, 6391);
        assert!(
            bad.is_empty(),
            "{} of {n} differ:\n{}",
            bad.len(),
            bad.join("\n")
        );
    }

    /// The golden escapes: `\\` and `\uXXXX`.
    fn unescape(s: &str) -> Vec<u16> {
        let mut out = Vec::new();
        let mut it = s.chars();
        while let Some(c) = it.next() {
            if c != '\\' {
                out.push(c as u16);
                continue;
            }
            match it.next() {
                Some('\\') => out.push(u16::from(b'\\')),
                Some('u') => {
                    let hex: String = it.by_ref().take(4).collect();
                    out.push(u16::from_str_radix(&hex, 16).expect("4 hex digits"));
                }
                other => panic!("bad escape {other:?} in {s:?}"),
            }
        }
        out
    }

    /// A unit 0 ends the input, a word is any run of units from 'A' up (V8).
    #[test]
    fn v8_input_edges() {
        let units = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
        assert_eq!(
            parse_v8(&units("2000\u{0}garbage")),
            Some(Parsed::Utc(946_684_800_000.0))
        );
        // The offset is checked against 2^31 - 1 seconds (node's Smi range).
        assert!(parse_v8(&units("Jan 1 2000 00:00 GMT+596523:")).is_some());
        assert_eq!(parse_v8(&units("Jan 1 2000 00:00 GMT+596524:")), None);
        // A lone surrogate is a word unit: not right before a number (node's values).
        assert_eq!(
            parse_v8(&[0xD800, u16::from(b' '), u16::from(b'1')]),
            Some(Parsed::Local(978_307_200_000.0))
        );
        assert_eq!(parse_v8(&[0xD800, u16::from(b'1')]), None);
    }

    /// Whenever [`parse_plain`] takes a string from the 6,391-entry node golden, it matches
    /// [`parse`].
    #[test]
    fn plain_matches_parse_on_node_golden() {
        let text = include_str!("../../tests/golden/date-parse-node.txt");
        let mut n = 0;
        for line in text.lines().filter(|l| !l.starts_with('#')) {
            let (_want, input) = line.split_once('\t').expect("two columns");
            let units = unescape(input);
            if units.iter().all(|&u| u < 0x80) {
                let bytes: Vec<u8> = units.iter().map(|&u| u as u8).collect();
                if let Some(p) = parse_plain(&bytes) {
                    let s = core::str::from_utf8(&bytes).expect("ASCII");
                    assert_eq!(Some(p), parse(s), "{s:?}");
                }
            }
            n += 1;
        }
        assert_eq!(n, 6391);
    }

    /// RFC-2822, `toUTCString` and `toString` fast paths in [`parse_plain`] agree with [`parse`]
    /// and fall back on invalid weekdays, low years, and out-of-range fields.
    #[test]
    fn rfc_plain_forms() {
        let accepted = [
            "Thu, 01 Jan 1970 00:00:00 GMT",
            "Wed, 15 Jul 2026 12:34:56 GMT",
            "Wed, 15 Jul 2026 12:34:56 UTC",
            "Sun, 1 Feb 2026 01:02:03 GMT",
            "Mon, 9 Mar 0100 23:59:59 UTC",
            "Tue, 15 Apr 2026 12:34:56 EST",
            "Wed, 15 May 2026 12:34:56 EDT",
            "Thu, 15 Jun 2026 12:34:56 CST",
            "Fri, 15 Aug 2026 12:34:56 CDT",
            "Sat, 15 Sep 2026 12:34:56 MST",
            "Sun, 15 Oct 2026 12:34:56 MDT",
            "Mon, 15 Nov 2026 12:34:56 PST",
            "Tue, 15 Dec 2026 12:34:56 PDT",
            "wed, 15 jul 2026 12:34:56 gmt",
            "WED, 5 JUL 2026 12:34:56 pst",
            // Month rollover matches V8 MakeDay.
            "Wed, 30 Feb 2026 12:34:56 GMT",
            "Wed, 31 Apr 2026 12:34:56 GMT",
            // toString() without comment (33 bytes).
            "Thu Jan 01 1970 00:00:00 GMT+0000",
            "Thu Jan 01 1970 07:30:00 GMT+0730",
            "Thu Jan 01 1970 00:00:00 GMT-0500",
            "Wed Jul 15 2026 12:34:56 UTC+0530",
            "wed jul 15 2026 12:34:56 gmt-0000",
        ];
        for s in accepted {
            let fast = parse_plain(s.as_bytes());
            assert!(fast.is_some(), "expected fast path for {s:?}");
            assert_eq!(fast, parse(s), "{s:?}");
        }
        // Invalid weekdays, low years (< 100), and out-of-range fields must fall back (`None`).
        let fallback = [
            "Jan, 15 Jul 2026 12:34:56 GMT",
            "GMT, 15 Jul 2026 12:34:56 GMT",
            "Foo, 15 Jul 2026 12:34:56 GMT",
            "Jan Jul 15 2026 12:34:56 GMT+0000",
            "Thu, 01 Jan 0099 00:00:00 GMT",
            "Thu, 1 Jan 0000 00:00:00 GMT",
            "Thu Jan 01 0099 00:00:00 GMT+0000",
            "Wed, 00 Jul 2026 12:34:56 GMT",
            "Wed, 0 Jul 2026 12:34:56 GMT",
            "Wed, 32 Jul 2026 12:34:56 GMT",
            "Wed, 15 Jul 2026 24:00:00 GMT",
            "Wed, 15 Jul 2026 12:60:00 GMT",
            "Wed, 15 Jul 2026 12:34:60 GMT",
            "Wed, 15 Jul 2026 12:34:56 XYZ",
            "Wed Jul 15 2026 12:34:56 GMT+2400",
            "Wed Jul 15 2026 12:34:56 GMT+0060",
            "Wed Jul 15 2026 12:34:56 EST+0500",
        ];
        for s in fallback {
            assert_eq!(
                parse_plain(s.as_bytes()),
                None,
                "expected fallback for {s:?}"
            );
        }
        // Leading spaces must preserve the low-year (00YY) handler and never shift by 1900 years.
        for (plain, padded) in [
            (
                "Thu, 01 Jan 0099 00:00:00 GMT",
                " Thu, 01 Jan 0099 00:00:00 GMT",
            ),
            (
                "Thu, 01 Jan 0099 00:00:00 GMT",
                "   Thu, 01 Jan 0099 00:00:00 GMT",
            ),
            (
                "Thu Jan 01 0099 00:00:00 GMT+0000",
                " Thu Jan 01 0099 00:00:00 GMT+0000",
            ),
            (
                "Sat, 01 Jan 0000 00:00:00 GMT",
                "  Sat, 01 Jan 0000 00:00:00 GMT",
            ),
            ("Mon Jan 1 0001", " Mon Jan 1 0001"),
        ] {
            let unpadded = parse(plain);
            assert!(unpadded.is_some(), "{plain:?}");
            assert_eq!(parse(padded), unpadded, "{padded:?} vs {plain:?}");
            assert_ne!(
                parse(padded),
                parse("Fri, 01 Jan 1999 00:00:00 GMT"),
                "must not shift 0099 to 1999 for {padded:?}"
            );
        }
        assert!(is_formatted_low_year("Mon Jan 1 0001"));
        assert!(is_formatted_low_year(" Mon Jan 1 0001"));
    }
}

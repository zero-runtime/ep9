//! T4 (the `t4` mode): the currencies whose symbol in a locale is the ISO code itself, the
//! locales whose medium date style has no month name, and the digits of the hours and the days.
//!
//! ```text
//! cldr-json (cldr-json.commit)                          crates/ep9_intl/src/cldr/gen/t4.rs
//!   cldr-core/availableLocales.json ──────────────────►  the order of T4_LOCALE_SETS
//!   cldr-numbers-full/main/<locale>/currencies.json
//!     symbol, symbol-alt-narrow ──────────────────────►  T4_SETS (short codes, narrow codes)
//!   cldr-dates-full/main/<locale>/ca-gregorian.json
//!     dateFormats, availableFormats yMMMd ────────────►  T4_MONTH_NAME
//!     timeFormats, dateFormats.medium,
//!     availableFormats H Hm Hms h hm hms yMMMd ───────►  T4_ONE_DIGIT
//!     dateFormats.short, medium with digits only ─────►  T4_DATES, T4_LOCALE_DATES
//! ```
//!
//! `{ year: "numeric", month: "short", day: "numeric" }`: ICU4X takes the medium style, which is
//! "dd.MM.y" in German; the CLDR pattern for these fields, yMMMd, is "d. MMM y". T4_MONTH_NAME lists
//! the locales where the first has no month name and the second has one, or is the long style ("y年M月d日"
//! in Japanese).
//!
//! T4_ONE_DIGIT: ICU4X finds the time patterns and the medium dates by the region of the locale, so
//! some locales get those of another one: "03:05" in Spanish, whose pattern is "H:mm", and
//! "04 Nov 2023" in English of India, "d MMM y". Each locale has a bit per pattern: its hour or day
//! has one letter. T4_LOCALE_DATES has the short and the medium date style, if all of its fields
//! are digits, for the same reason: ICU4X gives "23-11-4" in English of Canada, "y-MM-dd".
//!
//! The ICU4X compiled data leaves out a symbol that is equal to the code ("USD" in Polish). Its
//! locale fallback then finds the symbol of a parent locale, for example "US$" of the root, so the
//! data alone gives a wrong text. T4 holds, per CLDR locale and width, the codes that must show as
//! the code although a parent of the locale has a symbol for them.
//!
//! The parents of a locale are taken as the ids that its id starts with, the root and the ids of
//! [`MIDDLE`] of the same language: at least the CLDR parents. One code too many in a set changes
//! nothing, because the set of a locale holds only codes that the locale itself shows as the code.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

use serde_json::Value;

use crate::{git_head, lit, number_lines, read_json, str_at};

/// The file the `t4` mode writes, relative to the output directory.
pub const OUTPUT_FILE: &str = "t4.rs";

/// The locales that are parents (CLDR parentLocales) of locales whose id does not start with theirs.
pub const MIDDLE: [&str; 6] = ["en-001", "en-150", "es-419", "pt-PT", "zh-Hant-HK", "no"];

/// The languages whose parent is "no".
const NORWEGIAN: [&str; 2] = ["nb", "nn"];

/// The codes of a set: the ones of the short symbols, then the ones of the narrow symbols.
pub type Set = (String, String);

/// The T4 data, read from one CLDR JSON checkout.
#[derive(Debug, PartialEq, Eq)]
pub struct T4 {
    /// The CLDR version (`cldr-core/package.json`).
    pub cldr_version: String,
    /// The cldr-json commit of the checkout.
    pub cldr_commit: String,
    /// The distinct sets, sorted; set 0 is empty.
    pub sets: Vec<Set>,
    /// The set of each `availableLocales.json` "full" id, in sort order (that of `CLDR_LOCALES`).
    pub locale_sets: Vec<u16>,
    /// The locales whose yMMMd pattern has a month name and whose medium date style has none.
    pub month_name: Vec<String>,
    /// The bits of [`one_digit`] of each locale, in the order of `locale_sets`.
    pub one_digit: Vec<u16>,
    /// The distinct date styles with digits only, sorted; pattern 0 is empty: none.
    pub dates: Vec<String>,
    /// The pattern of the short and of the medium date style of each locale.
    pub locale_dates: Vec<[u8; 2]>,
}

/// The symbols of one locale: per code, the short one and the narrow one.
type Symbols = BTreeMap<String, [String; 2]>;

/// The symbols in the file `currencies.json` of `locale`. A symbol that is absent is the code; a
/// narrow one that is absent is the short one (UTS 35).
fn symbols(main: &Path, locale: &str) -> Result<Symbols, String> {
    let file = main.join(locale).join("currencies.json");
    let json = read_json(&file)?;
    let all = json
        .pointer(&format!("/main/{locale}/numbers/currencies"))
        .and_then(Value::as_object)
        .ok_or_else(|| format!("{}: no currencies", file.display()))?;
    let mut out = Symbols::new();
    for (code, v) in all {
        let text = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
        let short = text("symbol").unwrap_or_else(|| code.clone());
        let narrow = text("symbol-alt-narrow").unwrap_or_else(|| short.clone());
        out.insert(code.clone(), [short, narrow]);
    }
    Ok(out)
}

/// The number of letters of the first field of `pattern` whose letter is in `letters`; 0: none.
fn width(pattern: &str, letters: &[char]) -> usize {
    let mut quoted = false;
    let mut field = None;
    let mut n = 0;
    for ch in pattern.chars() {
        quoted ^= ch == '\'';
        match field {
            Some(f) if f != ch => return n,
            None if quoted || !letters.contains(&ch) => {}
            _ => {
                field = Some(ch);
                n += 1;
            }
        }
    }
    n
}

/// Whether `pattern` has a year, a month in digits and a day, each once, and no other field.
fn is_date_of_digits(pattern: &str) -> bool {
    let mut quoted = false;
    let mut fields = Vec::new();
    for ch in pattern.chars() {
        quoted ^= ch == '\'';
        if !quoted && ch.is_ascii_alphabetic() && fields.last() != Some(&ch) {
            fields.push(ch);
        }
    }
    fields.sort_unstable();
    fields == ['M', 'd', 'y'] && !pattern.contains("MMM")
}

/// Whether the medium date style of `locale` loses the month name of its pattern yMMMd (see the
/// module text), and the bits of the patterns with one digit: 0 to 5 the hours of H, Hm, Hms, h, hm
/// and hms, 6 to 9 the hours of the time styles full, long, medium and short, 10 the time styles have
/// 24 hours, 11 the day of yMMMd, 12 the day of the medium date style, 13 the month of yMMMd. Then the
/// short and the medium date style, if they have digits only.
fn dates_of(dates: &Path, locale: &str) -> Result<(bool, u16, [String; 2]), String> {
    let file = dates.join(locale).join("ca-gregorian.json");
    let json = read_json(&file)?;
    let greg = json
        .pointer(&format!("/main/{locale}/dates/calendars/gregorian"))
        .ok_or_else(|| format!("{}: no gregorian", file.display()))?;
    let style = |kind: &str, length: &str| {
        let v = &greg[kind][length];
        v.as_str()
            .or_else(|| v["_value"].as_str())
            .ok_or_else(|| format!("{}: no {length} in {kind}", file.display()))
    };
    let fields = |skeleton: &str| {
        str_at(
            greg,
            &["dateTimeFormats", "availableFormats", skeleton],
            &file,
        )
    };
    let has_name = |p: &str| p.contains("MMM") || p.contains("LLL");
    let (medium, date) = (style("dateFormats", "medium")?, fields("yMMMd")?);
    let lost = !has_name(medium) && (has_name(date) || date == style("dateFormats", "long")?);
    let hours = ['H', 'k', 'h', 'K'];
    let mut bits = 0;
    let mut one = |bit: u16, is_one: bool| bits |= u16::from(is_one) << bit;
    for (bit, skeleton) in (0..).zip(["H", "Hm", "Hms", "h", "hm", "hms"]) {
        one(bit, width(fields(skeleton)?, &hours) == 1);
    }
    for (bit, length) in (6..).zip(["full", "long", "medium", "short"]) {
        one(bit, width(style("timeFormats", length)?, &hours) == 1);
    }
    one(10, width(style("timeFormats", "medium")?, &['H', 'k']) != 0);
    one(11, width(date, &['d']) == 1);
    one(12, width(medium, &['d']) == 1);
    one(13, width(date, &['M', 'L']) == 1);
    let digits = |p: &str| match is_date_of_digits(p) {
        true => p.to_owned(),
        false => String::new(),
    };
    let styles = [digits(style("dateFormats", "short")?), digits(medium)];
    Ok((lost, bits, styles))
}

/// Whether `p` can be a parent of the locale `l`.
fn is_parent(p: &str, l: &str) -> bool {
    let language = |x: &str| x.split('-').next().unwrap_or_default().to_owned();
    p == "und"
        || l.strip_prefix(p).is_some_and(|rest| rest.starts_with('-'))
        || (p != l && MIDDLE.contains(&p) && language(p) == language(l))
        || (p == "no" && NORWEGIAN.contains(&language(l).as_str()))
}

/// Reads T4 from the checkout `cldr` (the directory of `sync-cldr-json.sh`), which must be at the
/// commit `pin`.
pub fn read(cldr: &Path, pin: &str) -> Result<T4, String> {
    let head = git_head(cldr)?;
    if head != pin {
        return Err(format!(
            "{} is at {head}, not at the pin {pin}: run tools/cldr-tables/sync-cldr-json.sh",
            cldr.display()
        ));
    }
    let root = cldr.join("cldr-json");
    let core_pkg = root.join("cldr-core/package.json");
    let cldr_version = str_at(&read_json(&core_pkg)?, &["version"], &core_pkg)?.to_owned();
    let avail_file = root.join("cldr-core/availableLocales.json");
    let locales: BTreeSet<String> = read_json(&avail_file)?
        .pointer("/availableLocales/full")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("{}: no availableLocales.full", avail_file.display()))?
        .iter()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect();
    let main = root.join("cldr-numbers-full/main");
    let mut all: BTreeMap<&str, Symbols> = BTreeMap::new();
    for l in &locales {
        all.insert(l, symbols(&main, l)?);
    }
    let mut per_locale: Vec<Set> = Vec::new();
    for (l, own) in &all {
        let parents: Vec<&Symbols> = all
            .iter()
            .filter(|(p, _)| is_parent(p, l))
            .map(|(_, s)| s)
            .collect();
        let codes: BTreeSet<&String> = parents.iter().flat_map(|s| s.keys()).collect();
        let mut set = [String::new(), String::new()];
        for code in codes {
            for (w, out) in set.iter_mut().enumerate() {
                let is_code = |s: &Symbols| s.get(code).is_none_or(|t| t[w] == *code);
                if is_code(own) && !parents.iter().all(|p| is_code(p)) {
                    if code.len() != 3 || !code.is_ascii() {
                        return Err(format!("{l}: {code} is not an ISO 4217 code"));
                    }
                    out.push_str(code);
                }
            }
        }
        let [short, narrow] = set;
        per_locale.push((short, narrow));
    }
    let mut sets: BTreeSet<Set> = per_locale.iter().cloned().collect();
    sets.insert(Set::default());
    let sets: Vec<Set> = sets.into_iter().collect();
    // binary_search cannot fail: the list holds every set.
    let locale_sets = per_locale
        .iter()
        .map(|s| sets.binary_search(s).unwrap_or_default() as u16)
        .collect();
    let dates = root.join("cldr-dates-full/main");
    let mut month_name = Vec::new();
    let mut one_digit = Vec::new();
    let mut styles = Vec::new();
    for l in &locales {
        let (lost, bits, both) = dates_of(&dates, l)?;
        styles.push(both);
        if lost {
            month_name.push(l.clone());
        }
        one_digit.push(bits);
    }
    let mut dates: BTreeSet<String> = styles.iter().flatten().cloned().collect();
    dates.insert(String::new());
    let dates: Vec<String> = dates.into_iter().collect();
    let index = |p: &String| {
        dates
            .binary_search(p)
            .ok()
            .and_then(|i| u8::try_from(i).ok())
    };
    let mut locale_dates = Vec::new();
    for [short, medium] in &styles {
        let both = index(short).zip(index(medium));
        let (short, medium) = both.ok_or("more than 256 date patterns")?;
        locale_dates.push([short, medium]);
    }
    Ok(T4 {
        dates,
        locale_dates,
        one_digit,
        month_name,
        cldr_version,
        cldr_commit: head,
        sets,
        locale_sets,
    })
}

/// The text of `gen/t4.rs`.
pub fn render(t: &T4) -> String {
    let mut out = format!(
        "// Generated by tools/cldr-tables (mode t4). Do not edit: run the tool \
         (tools/cldr-tables/README.md).\n\
         // Source: CLDR {} JSON (unicode-org/cldr-json commit {}).\n\
         // Data: Copyright (c) Unicode, Inc. SPDX-License-Identifier: Unicode-3.0\n\n",
        t.cldr_version, t.cldr_commit
    );
    let _ = writeln!(
        out,
        "/// The distinct sets: the codes whose short symbol is the code, 3 letters each in sort\n\
         /// order, then those whose narrow symbol is the code.\n\
         pub(crate) static T4_SETS: [(&str, &str); {}] = [",
        t.sets.len()
    );
    for (short, narrow) in &t.sets {
        let _ = writeln!(out, "    ({}, {}),", lit(short), lit(narrow));
    }
    let _ = writeln!(
        out,
        "];\n\n/// The set of each locale of `CLDR_LOCALES`, in that order.\n\
         pub(crate) static T4_LOCALE_SETS: [u16; {}] = [",
        t.locale_sets.len()
    );
    let numbers: Vec<String> = t.locale_sets.iter().map(u16::to_string).collect();
    number_lines(&mut out, &numbers, 24);
    let _ = writeln!(
        out,
        "];\n\n/// The locales whose medium date style loses the month name of the pattern yMMMd, in sort\n\
         /// order.\npub(crate) static T4_MONTH_NAME: [&str; {}] = [",
        t.month_name.len()
    );
    for l in &t.month_name {
        let _ = writeln!(out, "    {},", lit(l));
    }
    let _ = writeln!(
        out,
        "];\n\n/// The patterns of each locale of `CLDR_LOCALES` with one digit, in that order. Bits 0 to 5: the\n\
         /// hours of H, Hm, Hms, h, hm, hms; 6 to 9: the hours of the time styles full, long, medium,\n\
         /// short; 10: the time styles have 24 hours; 11: the day of yMMMd; 12: the day of the medium\n\
         /// date style; 13: the month of yMMMd.\n\
         pub(crate) static T4_ONE_DIGIT: [u16; {}] = [",
        t.one_digit.len()
    );
    let numbers: Vec<String> = t.one_digit.iter().map(u16::to_string).collect();
    number_lines(&mut out, &numbers, 16);
    let _ = writeln!(
        out,
        "];\n\n/// The distinct date styles with digits only; pattern 0: none.\n\
         pub(crate) static T4_DATES: [&str; {}] = [",
        t.dates.len()
    );
    for p in &t.dates {
        let _ = writeln!(out, "    {},", lit(p));
    }
    let _ = writeln!(
        out,
        "];\n\n/// The short and the medium date style of each locale of `CLDR_LOCALES`, in that order.\n\
         pub(crate) static T4_LOCALE_DATES: [[u8; 2]; {}] = [",
        t.locale_dates.len()
    );
    let both = t.locale_dates.iter().map(|[s, m]| format!("[{s}, {m}]"));
    number_lines(&mut out, &both.collect::<Vec<_>>(), 9);
    out.push_str("];\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{default_paths, read_pin, stale};

    fn t4() -> T4 {
        let (cldr, pin, _) = default_paths();
        let pin = read_pin(&pin).expect("pin");
        read(&cldr, &pin).expect("run tools/cldr-tables/sync-cldr-json.sh first")
    }

    /// The generated file is the output of the generator (the `t4 --check` form).
    #[test]
    fn generated_file_is_current() {
        let (_, _, out) = default_paths();
        let files = BTreeMap::from([(OUTPUT_FILE, render(&t4()))]);
        assert!(
            stale(&out, &files).is_empty(),
            "run cargo run --locked --manifest-path tools/cldr-tables/Cargo.toml -- t4"
        );
    }

    /// The locales are those of the other tables, so one index serves all; the lists are sorted.
    #[test]
    fn locales_equal_the_tables_and_lists_are_sorted() {
        let t = t4();
        let (cldr, pin, _) = default_paths();
        let tables = crate::read(&cldr, &read_pin(&pin).expect("pin")).expect("tables");
        assert_eq!(t.locale_sets.len(), tables.locales.len());
        assert_eq!(t.one_digit.len(), tables.locales.len());
        assert_eq!(t.locale_dates.len(), tables.locales.len());
        assert!(t.dates.windows(2).all(|w| w[0] < w[1]) && t.dates[0].is_empty());
        assert!(t.sets.windows(2).all(|w| w[0] < w[1]));
        assert!(t.month_name.windows(2).all(|w| w[0] < w[1]));
        assert!(t.month_name.iter().all(|l| tables.locales.contains(l)));
        for (short, narrow) in &t.sets {
            assert!(short.len().is_multiple_of(3) && narrow.len().is_multiple_of(3));
        }
    }

    #[test]
    fn dates_with_digits_only() {
        for p in ["y-MM-dd", "d/M/yy", "yy. M. d.", "d.MM.y 'г'."] {
            assert!(is_date_of_digits(p), "{p}");
        }
        for p in ["d MMM y", "d/M/y G", "MM.y", "", "d 'de' MMM 'de' y"] {
            assert!(!is_date_of_digits(p), "{p}");
        }
    }

    #[test]
    fn widths_of_patterns() {
        for (pattern, letters, n) in [
            ("H:mm:ss", &['H', 'h'][..], 1),
            ("HH 'Uhr'", &['H', 'h'], 2),
            ("'h' mm", &['H', 'h'], 0),
            ("d 'de' MMM 'de' y", &['d'], 1),
            ("y-MM-dd", &['d'], 2),
            ("", &['d'], 0),
        ] {
            assert_eq!(width(pattern, letters), n, "{pattern}");
        }
    }
}

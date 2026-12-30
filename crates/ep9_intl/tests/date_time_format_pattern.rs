//! Intl.DateTimeFormat pattern work (INTL W4 DTF-PATTERN): the flexible day periods (T3),
//! the time fields that ICU4X adds, the text width per field, the numeric widths of the CLDR
//! availableFormats, the 2-digit year, the decimal sign of the fractional seconds and U+0020
//! before the day period, with and without GC stress. The expected lines are node
//! v26.13.1's output for the same script (`print` = `console.log` of the arguments, each
//! through `String`, joined by a space).

mod common;
use common::{lines, run_both};

const PATTERN: &str = r#"const d = Date.UTC(2024, 0, 1, 2, 35, 6, 789);
const f = (l, o, x = d) => new Intl.DateTimeFormat(l, Object.assign({timeZone: "UTC"}, o)).format(x);
const p = (l, o, x = d) => new Intl.DateTimeFormat(l, Object.assign({timeZone: "UTC"}, o)).formatToParts(x).map(q => q.type + ":" + q.value).join("/");
const h = (k) => Date.UTC(2017, 11, 12, k);
print([0, 6, 12, 13, 18, 21].map(k => f("en", {dayPeriod: "long"}, h(k))).join(), "|", f("en", {dayPeriod: "narrow"}, h(12)), "|", f("en", {dayPeriod: "short"}, h(12) + 60000));
print(f("en", {hour: "numeric", dayPeriod: "short"}, h(0)), "|", f("en", {hour: "numeric", minute: "numeric", dayPeriod: "long"}, h(12) + 60000), "|", f("de", {dayPeriod: "long"}, h(3)), "|", f("en", {hour: "numeric", dayPeriod: "long", hourCycle: "h23"}, h(3)));
print(p("en", {hour: "numeric", dayPeriod: "narrow"}, h(12)), "|", p("en", {dayPeriod: "long"}, h(21)));
print(f("en", {year: "numeric", month: "short", day: "numeric", hour: "numeric", dayPeriod: "long"}));
print(f("en", {minute: "numeric", second: "numeric"}), "|", p("en", {minute: "numeric", second: "numeric", fractionalSecondDigits: 2}), "|", f("en", {second: "numeric"}), "|", f("en", {minute: "2-digit"}));
print(f("de", {weekday: "short", day: "numeric", month: "long"}), "|", f("de", {weekday: "long", day: "numeric", month: "short"}), "|", f("en", {weekday: "short", year: "numeric", month: "long", day: "numeric"}));
print(f("de", {}), "|", f("de", {month: "numeric", day: "numeric"}), "|", f("en-GB", {}), "|", f("ja", {}), "|", f("de", {year: "numeric", month: "2-digit", day: "2-digit"}));
print(f("en-US", {dateStyle: "short"}, Date.UTC(1886, 4, 1)), "|", f("en", {year: "2-digit", month: "numeric", day: "numeric"}, Date.UTC(1886, 4, 1)), "|", f("de", {dateStyle: "short"}, Date.UTC(1886, 4, 1)));
print(f("en", {timeStyle: "short"}), "|", f("en-US-u-nu-arab", {hour: "numeric", minute: "numeric", second: "numeric", fractionalSecondDigits: 3}), "|", f("de", {minute: "numeric", second: "numeric", fractionalSecondDigits: 1}));
print(new Date(d).toLocaleString("de", {timeZone: "UTC"}), "|", new Date(d).toLocaleTimeString("en", {timeZone: "UTC"}));
"#;

/// dayPeriod (`dayPeriod-{long,short,narrow}-en.js`: "noon" at 12:00 when the pattern shows no
/// minute or the minute is 0, no "midnight", the hour before it with a space), {minute,
/// second} (`fractionalSecondDigits.js`), one width per field (`german-weekday-no-year.js`),
/// the numeric widths ("1.1.2024" in German: `staging/sm/String/internalUsage.js`), the
/// 2-digit year far from the present (`timedatestyle-en.js`) and the decimal sign of arab
/// (`numbering-system.js`).
#[test]
fn patterns_give_the_node_lines() {
    assert_eq!(
        run_both(PATTERN),
        lines(&[
            "in the morning,in the morning,noon,in the afternoon,in the evening,at night | n | noon",
            "12 in the morning | 12:01 in the afternoon | nachts | 03",
            "hour:12/literal: /dayPeriod:n | dayPeriod:at night",
            "Jan 1, 2024, 2 in the morning",
            "35:06 | minute:35/literal::/second:06/literal:./fractionalSecond:78 | 6 | 35",
            "Mo., 1. Januar | Montag, 1. Jan. | Mon, January 1, 2024",
            "1.1.2024 | 1.1. | 01/01/2024 | 2024/1/1 | 01.01.2024",
            "5/1/86 | 5/1/86 | 01.05.86",
            "2:35 AM | ٢:٣٥:٠٦٫٧٨٩ AM | 35:06,7",
            "1.1.2024, 02:35:06 | 2:35:06 AM",
        ])
    );
}

const H24: &str = r#"const f = (l, o, x = 0) => new Intl.DateTimeFormat(l, Object.assign({timeZone: "UTC"}, o)).format(x);
const p = (l, o, x = 0) => new Intl.DateTimeFormat(l, Object.assign({timeZone: "UTC"}, o)).formatToParts(x).map(q => q.type + ":" + q.value).join("/");
print(f("en", {hourCycle: "h24", hour: "2-digit", minute: "2-digit"}), "|", p("en", {hourCycle: "h24", hour: "2-digit", minute: "2-digit"}), "|", f("en", {hourCycle: "h24", timeStyle: "short"}), "|", f("en-u-hc-h24", {hour: "numeric"}), "|", f("en-u-nu-arab", {hourCycle: "h24", hour: "numeric", minute: "numeric"}), "|", f("en", {hourCycle: "h24", hour: "numeric", minute: "numeric"}, 3600000), "|", new Date(0).toLocaleTimeString("en-u-hc-h24", {timeZone: "UTC"}));
print(f("en", {hourCycle: "h24", hour: "numeric"}), "|", f("de", {hourCycle: "h24", dateStyle: "short", timeStyle: "short"}), "|", f("en", {hourCycle: "h24", hour: "numeric", dayPeriod: "short"}), "|", new Intl.DateTimeFormat("en", {hourCycle: "h24", hour: "numeric", timeZone: "UTC"}).resolvedOptions().hourCycle);
"#;

/// hourCycle "h24" (W4 Codex r1 F3): ICU4X has no h24, so the formatter takes h23; at hour 0
/// the hour field is "24" (FormatDateTimePattern 11.5.5, hour: h24 and v = 0 gives 24), in
/// the digits of the numbering system, for the components and the styles; hour 1 stays "01".
#[test]
fn h24_writes_24_at_midnight() {
    assert_eq!(
        run_both(H24),
        lines(&[
            "24:00 | hour:24/literal::/minute:00 | 24:00 | 24 | ٢٤:٠٠ | 01:00 | 24:00:00",
            "24 | 01.01.70, 24:00 | 24 | h24",
        ])
    );
}

const NARROW: &str = r#"const d = Date.UTC(2024, 0, 1, 2, 35, 6, 789);
const f = (l, o, x = d) => new Intl.DateTimeFormat(l, Object.assign({timeZone: "UTC"}, o)).format(x);
const p = (l, o, x = d) => new Intl.DateTimeFormat(l, Object.assign({timeZone: "UTC"}, o)).formatToParts(x).map(q => q.type + ":" + q.value).join("/");
print(f("en", {month: "narrow"}), "|", f("en", {weekday: "narrow"}), "|", f("en", {weekday: "narrow", month: "long", day: "numeric"}), "|", p("en", {month: "narrow", day: "numeric"}), "|", f("de", {month: "narrow"}), "|", f("ja", {weekday: "narrow"}));
print(f("en", {weekday: "narrow", month: "narrow", day: "numeric"}), "|", f("en", {weekday: "long", month: "narrow", day: "numeric"}), "|", f("en", {weekday: "narrow", year: "numeric", month: "short", day: "numeric"}), "|", f("ru", {month: "narrow"}), "|", f("ru", {month: "narrow", day: "numeric"}), "|", f("zh", {weekday: "narrow"}));
print(f("en-u-ca-buddhist", {month: "narrow", year: "numeric"}), "|", f("en-u-ca-japanese", {month: "narrow"}), "|", f("en-u-ca-roc", {month: "narrow"}), "|", f("fr-u-ca-iso8601", {month: "narrow"}));
print(["hebrew", "chinese", "dangi", "islamic-umalqura", "persian", "indian", "coptic", "ethioaa"].map(ca => f("en-u-ca-" + ca, {month: "narrow"})).join(" "), "|", f("fr-u-ca-hebrew", {month: "narrow"}));
const ro = new Intl.DateTimeFormat("en", {month: "narrow", weekday: "narrow"}).resolvedOptions();
print(ro.month, ro.weekday);
"#;

/// month and weekday "narrow" (W4 Codex r1 F4): the ICU4X field bag maps narrow to the
/// abbreviated length (or wide when another field is long), so the narrow name comes from
/// the ICU4X names data per field (format or stand-alone), in the calendar of the format (a
/// number where the data is numeric). The Hebrew month numbers are in
/// `hebrew_narrow_months_use_the_cldr_numbers`.
#[test]
fn narrow_weekday_and_month_names() {
    assert_eq!(
        run_both(NARROW),
        lines(&[
            "J | M | M, January 1 | month:J/literal: /day:1 | J | 月",
            "M, J 1 | Monday, J 1 | M, Jan 1, 2024 | Я | 1 Я | 一",
            "J 2567 BE | J | J | J",
            "4 11 11 6 10 10 4 4 | 4",
            "narrow narrow",
        ])
    );
}

const HEBREW: &str = r#"const f = (l, o, x) => new Intl.DateTimeFormat(l, Object.assign({timeZone: "UTC"}, o)).format(x);
const leap = [Date.UTC(2023, 8, 20), Date.UTC(2024, 0, 20), Date.UTC(2024, 1, 20), Date.UTC(2024, 2, 20), Date.UTC(2024, 3, 15), Date.UTC(2024, 7, 15), Date.UTC(2024, 8, 10)];
const plain = [Date.UTC(2024, 9, 10), Date.UTC(2025, 1, 10), Date.UTC(2025, 2, 15), Date.UTC(2025, 3, 15), Date.UTC(2025, 8, 1)];
const m = (l, o, xs) => xs.map(x => f(l + "-u-ca-hebrew", o, x)).join(" ");
print(m("en", {month: "narrow"}, leap), "|", m("en", {month: "narrow"}, plain));
print(m("bn", {month: "narrow"}, leap), "|", m("bn", {month: "narrow"}, plain));
print(m("mr", {month: "narrow"}, leap), "|", m("mr", {month: "narrow"}, plain));
print(m("en", {month: "narrow", day: "numeric"}, [leap[3], leap[4], plain[2]]), "|", m("fr", {month: "narrow"}, [leap[2], leap[3], plain[2]]), "|", m("ff-Adlm", {month: "narrow"}, [leap[2], leap[3], leap[6]]), "|", f("bn-u-ca-hebrew-nu-latn", {month: "narrow"}, leap[4]));
"#;

/// Hebrew narrow months where the CLDR names are digits (root, so en and fr; bn, mr,
/// ff-Adlm): the CLDR number, as in node. CLDR gives Adar I 6, Adar and Adar II 7, and the
/// months after Adar the ICU4X number plus 1 (Nisan 8, Elul 13). ICU4X numbers the months by
/// code (Nisan M07). The digits are the digits of the names (bn-u-nu-latn stays Bengali).
/// The dates: Tishrei, Shevat, Adar I, Adar II, Nisan, Av, Elul of the leap year 5784, and
/// Tishrei, Shevat, Adar, Nisan, Elul of 5785.
#[test]
fn hebrew_narrow_months_use_the_cldr_numbers() {
    assert_eq!(
        run_both(HEBREW),
        lines(&[
            "1 5 6 7 8 12 13 | 1 5 7 8 13",
            "১ ৫ ৬ ৭ ৮ ১২ ১৩ | ১ ৫ ৭ ৮ ১৩",
            "१ ५ ६ ७ ८ १२ १३ | १ ५ ७ ८ १३",
            "10 7 7 8 15 7 | 6 7 7 | 𞥖 𞥗 𞥑𞥓 | ৮",
        ])
    );
}

const WIDTHS: &str = r#"const ro = (l, o) => { const r = new Intl.DateTimeFormat(l, Object.assign({timeZone: "UTC"}, o)).resolvedOptions(); return ["year", "month", "day", "hour", "minute", "second"].filter(k => r[k]).map(k => k + ":" + r[k]).join(" "); };
print(ro("en-GB", {}), "|", ro("en", {hour: "numeric", minute: "numeric"}), "|", ro("en-GB", {hour: "numeric"}));
print(ro("en", {minute: "numeric", second: "numeric"}), "|", ro("de", {}), "|", ro("en", {year: "2-digit", month: "numeric", day: "numeric"}));
print(ro("fr", {}), "|", ro("en", {hour: "numeric", minute: "numeric", second: "numeric"}), "|", ro("en", {hour: "numeric", minute: "numeric", hourCycle: "h23"}), "|", ro("de", {hour: "numeric", hourCycle: "h11", minute: "numeric"}));
print(ro("en", {minute: "numeric"}), "|", ro("en", {hour: "numeric"}), "|", ro("en", {month: "2-digit", day: "numeric"}), "|", ro("en", {month: "numeric", day: "2-digit"}), "|", ro("en", {month: "short", day: "numeric"}), "|", ro("ja", {}));
"#;

/// resolvedOptions reports the widths of the pattern that format uses (W4 Codex r1 F5;
/// ECMA-402 11.3.7 reads [[DateTimeFormat]], the selected format, as V8 does): en-GB
/// "dd/MM/y" gives month and day "2-digit", en "h:mm a" gives minute "2-digit". A text field,
/// the year and a field the request did not have stay as they are.
#[test]
fn resolved_options_report_the_selected_widths() {
    assert_eq!(
        run_both(WIDTHS),
        lines(&[
            "year:numeric month:2-digit day:2-digit | hour:numeric minute:2-digit | hour:2-digit",
            "minute:2-digit second:2-digit | year:numeric month:numeric day:numeric | year:2-digit month:numeric day:numeric",
            "year:numeric month:2-digit day:2-digit | hour:numeric minute:2-digit second:2-digit | hour:2-digit minute:2-digit | hour:numeric minute:2-digit",
            "minute:numeric | hour:numeric | month:2-digit day:numeric | month:numeric day:2-digit | month:short day:numeric | year:numeric month:numeric day:numeric",
        ])
    );
}

const OLD_YEARS: &str = r#"const f = (l, y, o) => { const e = new Date(0); e.setUTCFullYear(y); return new Intl.DateTimeFormat(l, { timeZone: "UTC", ...o }).format(e); };
const ym = { year: "numeric", month: "long" };
print(["pt", "pt-BR", "pt-PT", "pt-u-nu-arab", "pt-BR-u-nu-deva", "es-u-nu-arab"].map((l) => f(l, 2025, ym)).join(" | "));
print(f("pt", 2025, { year: "2-digit", month: "long" }), "|", f("pt", 2025, { ...ym, era: "short" }), "|", f("pt", 1850, ym), "|", f("pt", 2025, { ...ym, day: "numeric" }), "|", f("pt", 2025, { year: "numeric", month: "short" }));
print(new Intl.DateTimeFormat("pt", { ...ym, timeZone: "UTC" }).formatToParts(0).map((p) => p.type + ":" + p.value).join("/"));
for (const y of [1000, 999, 99, 1, 0, -5]) print(f("en", y), "|", f("de", y), "|", f("en-GB", y, ym), "|", f("ja", y, { dateStyle: "long" }), "|", f("en", y, { dateStyle: "short" }), "|", f("en", y, { year: "numeric" }), "|", f("en", y, { year: "2-digit", month: "numeric" }), "|", f("pt", y, ym), "|", f("en", y, { era: "short" }));
print(new Intl.DateTimeFormat("en", { timeZone: "UTC" }).formatRange(Date.UTC(-1, 0), Date.UTC(-1, 1)), "|", new Intl.DateTimeFormat("en", { timeZone: "UTC" }).formatRange(new Date("0099-01-01"), new Date("0099-01-03")), "|", new Intl.DateTimeFormat("en", { timeZone: "UTC", dateStyle: "long" }).formatRange(new Date("0099-01-01"), new Date("0099-03-03")), "|", new Intl.DateTimeFormat("en", { timeZone: "UTC", dateStyle: "long" }).formatRange(new Date("-000099-01-01"), new Date("0099-03-03")));
"#;

/// The year of a format that does not ask for an era. The ICU4X data of Portuguese has no year in the
/// pattern of a long month with a year and an era (`is_year_lost`): the digits came out in ASCII, a
/// debug build stopped, and with an era the text was "janeiro de Y d.C.". And ICU4X writes an era
/// for a year before 1000 (`year_style`): "1/1/99 AD", also in a range. The lines are those of
/// node v24.22.1.
#[test]
fn a_year_has_its_digits_and_no_era() {
    assert_eq!(
        run_both(OLD_YEARS),
        lines(&[
            "janeiro de 2025 | janeiro de 2025 | janeiro de 2025 | janeiro de ٢٠٢٥ | janeiro de २०२५ | enero de ٢٠٢٥",
            "janeiro de 25 | janeiro de 2025 d.C. | janeiro de 1850 | 1 de janeiro de 2025 | jan. de 2025",
            "month:janeiro/literal: de /year:1970",
            "1/1/1000 | 1.1.1000 | January 1000 | 1000年1月1日 | 1/1/00 | 1000 | 1/00 | janeiro de 1000 | 1/1/1000 AD",
            "1/1/999 | 1.1.999 | January 999 | 999年1月1日 | 1/1/99 | 999 | 1/99 | janeiro de 999 | 1/1/999 AD",
            "1/1/99 | 1.1.99 | January 99 | 99年1月1日 | 1/1/99 | 99 | 1/99 | janeiro de 99 | 1/1/99 AD",
            "1/1/1 | 1.1.1 | January 1 | 1年1月1日 | 1/1/01 | 1 | 1/01 | janeiro de 1 | 1/1/1 AD",
            "1/1/1 | 1.1.1 | January 1 | 1年1月1日 | 1/1/01 | 1 | 1/01 | janeiro de 1 | 1/1/1 BC",
            "1/1/6 | 1.1.6 | January 6 | 6年1月1日 | 1/1/06 | 6 | 1/06 | janeiro de 6 | 1/1/6 BC",
            "1/1/2 – 2/1/2 | 1/1/99 – 1/3/99 | January 1 – March 3, 99 | January 1, 100 BC – March 3, 99 AD",
        ])
    );
}

const OTHER_CALENDARS: &str = r#"const f = (l, o) => new Intl.DateTimeFormat(l, { timeZone: "UTC", ...o }).format(1741183200000), ym = { year: "numeric", month: "long" };
for (const ca of ["japanese", "chinese", "dangi", "buddhist"]) print(["pt", "pt-BR", "pt-PT"].map((l) => f(`${l}-u-ca-${ca}`, { ...ym, era: "short" })).join(" | "));
print(["pt", "pt-BR"].map((l) => f(`${l}-u-ca-japanese`, ym)).join(" | "), "|", f("pt-u-ca-japanese-nu-arab", ym));
print(["pt-Latn", "pt-Latn-BR"].map((l) => [f(l, ym), f(l, { ...ym, era: "short" }), f(`${l}-u-nu-arab`, ym)].join(" | ")).join(" | "));
"#;

/// `is_year_lost` is for the calendars with the eras of the Gregorian one: the data of the others has
/// the year, and their short pattern has a number for the month ("03/7 Reiwa"). The locale can name
/// its script. The lines are those of node v24.22.1.
#[test]
fn a_portuguese_month_keeps_its_name_in_each_calendar() {
    assert_eq!(
        run_both(OTHER_CALENDARS),
        lines(&[
            "março de 7 Reiwa | março de 7 Reiwa | março de 7 Reiwa",
            "2025(yi-si) Mês 2 | 2025(yi-si) Mês 2 | 2025(yi-si) Mês 2",
            "2025(yi-si) Mês 2 | 2025(yi-si) Mês 2 | 2025(yi-si) Mês 2",
            "março de 2568 BE | março de 2568 BE | março de 2568 BE",
            "março de 7 Reiwa | março de 7 Reiwa | março de ٧ Reiwa",
            "março de 2025 | março de 2025 d.C. | março de ٢٠٢٥ | março de 2025 | março de 2025 d.C. | março de ٢٠٢٥",
        ])
    );
}

const FROM_ERA_TO_ERA: &str = r#"const at = (y, m, d, h) => { const e = new Date(Date.UTC(2000, m, d, h)); e.setUTCFullYear(y); return e; };
const r = (l, o) => new Intl.DateTimeFormat(l, { timeZone: "UTC", ...o }).formatRange(at(-500, 2, 5, 4), at(99, 2, 7, 16));
const n = "numeric", d2 = "2-digit", ymd = { year: n, month: n, day: n };
print(["gl", "el", "sw", "vi", "ko", "en"].map((l) => r(l, ymd)).join(" | "));
print(["ja", "de", "nb", "en-IN"].map((l) => r(l, ymd)).join(" | "));
print(["gl", "en-GB", "ja", "ga"].map((l) => r(l, { ...ymd, hour: n, hour12: false })).join(" | "));
print(["ja", "he", "en-u-nu-arab", "el"].map((l) => r(l, { ...ymd, day: d2, hour: n, hour12: false })).join(" | "));
print(["gl", "et", "de"].map((l) => r(l, { year: n, month: n })).join(" | "), "|", ["de", "en-GB"].map((l) => r(l, { year: n, month: "short", day: n })).join(" | "));
print(["gl", "gl-u-nu-arab", "en-GB"].map((l) => r(l, { month: "long", hour: n, minute: n, hour12: false })).join(" | "));
print(["de", "pt"].map((l) => r(l, { month: "long", hour: n, minute: n, hour12: false })).join(" | "));
"#;

/// A range from one era to the other names both, also in a format with no year that shows one (a month
/// with an hour). The digits of a date are those of the range pattern of the locale; next to a time
/// they are those of the format with no era. The lines are those of node v24.22.1.
#[test]
fn a_range_from_one_era_to_the_other_keeps_the_digits() {
    assert_eq!(
        run_both(FROM_ERA_TO_ERA),
        lines(&[
            "5/3/501 a.C. – 7/3/99 d.C. | 5/3/501 π.Χ. – 7/3/99 μ.Χ. | 5/3/501 KK – 7/3/99 BK | 5/3/501 TCN – 7/3/99 SCN | BC 501년 3월 5일 ~ AD 99년 3월 7일 | 3/5/501 BC – 3/7/99 AD",
            "紀元前501/03/05～西暦99/03/07 | 05.03.501 v. Chr. – 07.03.99 n. Chr. | 05.03.501 f.Kr.–07.03.99 e.Kr. | 05/03/501 BC – 07/03/99 AD",
            "5/3/501 a.C., 04 – 7/3/99 d.C., 16 | 05/03/501 BC, 04 – 07/03/99 AD, 16 | 紀元前501/3/5 4時～西暦99/3/7 16時 | 05/03/501 RC, 04 – 07/03/99 AD, 16",
            "紀元前501/3/05 4時～西暦99/3/07 16時 | 05/3/501 לפנה״ס, 4 – 07/3/99 לספירה, 16 | ٣/٠٥/٥٠١ BC, ٠٤ – ٣/٠٧/٩٩ AD, ١٦ | 05/3/501 π.Χ., 04 - 07/3/99 μ.Χ., 16",
            "3/501 a.C. – 3/99 d.C. | 3.501 eKr – 3.99 pKr | 03/501 v. Chr. – 03/99 n. Chr. | 5. März 501 v. Chr. – 7. März 99 n. Chr. | 5 Mar 501 BC – 7 Mar 99 AD",
            "5 de marzo de 501 a.C., 04:00 – 7 de marzo de 99 d.C., 16:00 | ٥ de marzo de ٥٠١ a.C., ٠٤:٠٠ – ٧ de marzo de ٩٩ d.C., ١٦:٠٠ | 5 March 501 BC at 04:00 – 7 March 99 AD at 16:00",
            "5. März 501 v. Chr. um 04:00 – 7. März 99 n. Chr. um 16:00 | 5 de março de 501 a.C. às 04:00 – 7 de março de 99 d.C. às 16:00",
        ])
    );
}

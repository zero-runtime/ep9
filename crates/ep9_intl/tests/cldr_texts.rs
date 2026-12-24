//! The texts that ICU4X has from another locale than the one asked for, and that ep9 takes from the
//! table T4 (tools/cldr-tables): the digits of the hour and the day, the month name of a medium
//! date, and the currencies whose symbol is the code. The expected lines are the output of node
//! 24 for the same script (U+00A0 as "~").

mod common;
use common::run;

/// The lines of `src`, with "~" for U+00A0.
fn shown(src: &str) -> Vec<String> {
    let lines = run(src, false).expect("no exception");
    lines.iter().map(|l| l.replace('\u{a0}', "~")).collect()
}

const DATES: &str = r#"const T = Date.UTC(2023, 10, 4, 3, 5, 9), z = {timeZone: "UTC"};
const s = (l, o) => new Date(T).toLocaleString(l, Object.assign({}, z, o)), all = (ls, o) => ls.map(l => s(l, o)).join(" | ");
print(all(["es", "it", "de", "fr", "en-GB", "pt-BR", "nl", "ja"], {}));
print(all(["es", "it", "de", "ja"], {timeStyle: "medium"}), "|", all(["es", "ja", "pl"], {timeStyle: "short"}), "|", s("es", {dateStyle: "short", timeStyle: "short"}));
print(all(["es", "it", "de"], {hour: "numeric", minute: "numeric"}), "|", all(["es", "it", "de"], {hour: "2-digit", minute: "2-digit"}), "|", s("es", {hour: "numeric"}));
print(all(["it", "en", "fr"], {hour: "numeric", hour12: true}), "|", all(["it", "en"], {hour: "2-digit", minute: "2-digit", hour12: true}));
print(all(["en-IN", "en-GB", "en-ZA", "de"], {dateStyle: "medium"}));
print(all(["de", "en-IN", "sr", "fr", "en"], {year: "numeric", month: "short", day: "numeric"}));
print(all(["de", "en", "fr"], {year: "numeric", month: "short"}), "|", all(["de", "fr"], {year: "numeric", month: "short", day: "2-digit"}));
print(all(["de", "en", "fr", "es"], {month: "short", day: "numeric", hour: "2-digit", minute: "2-digit"}));
print(all(["de", "en"], {year: "numeric", month: "short", day: "numeric", hour: "2-digit", minute: "2-digit"}));
print(all(["de", "fr", "en-GB", "en"], {hour: "numeric", minute: "2-digit"}));
print(all(["ja"], {year: "numeric", month: "short", day: "numeric"}), "|", all(["ja"], {year: "numeric", month: "short"}));
print(new Intl.DateTimeFormat("es", {timeZone: "UTC", timeStyle: "short"}).formatToParts(T).map(p => p.type + ":" + p.value).join("/"));
print(all(["en-CA", "pl", "cs", "vi", "ko", "de", "en-US", "lt"], {dateStyle: "short"}));
print(all(["en-CA", "cs", "ko", "pl", "hu"], {dateStyle: "short", timeStyle: "short"}), "|", all(["ko", "hu", "fi"], {dateStyle: "medium", timeStyle: "short"}));
print(all(["ja", "de"], {year: "numeric", month: "short", day: "numeric", hour: "numeric", minute: "numeric"}), "|", all(["ja", "zh-CN", "cs"], {month: "short", day: "numeric", hour: "2-digit", minute: "2-digit"}));
const y = (l, t) => new Intl.DateTimeFormat(l, {timeZone: "UTC", dateStyle: "short"}).format(t);
print(y("en-CA", Date.UTC(1886, 4, 1)), y("vi", Date.UTC(1886, 4, 1)), y("en-CA", Date.UTC(12345, 4, 1)), y("ko", 0));
const g = new Intl.DateTimeFormat("ko", {timeZone: "UTC", dateStyle: "short", timeStyle: "short"});
print(g.formatToParts(T).map(p => p.type + ":" + p.value).join("/"), "|", g.formatRange(T, T + 1e10));
print(new Intl.DateTimeFormat("ar-EG", {timeZone: "UTC", dateStyle: "short"}).format(T), new Intl.DateTimeFormat("en-CA-u-nu-arab", {timeZone: "UTC", dateStyle: "short"}).format(T));
"#;

/// "3:05" in Spanish (the pattern is "H:mm"), "4 Nov 2023" in English of India, "3 AM" in Italian;
/// a day stays "4" when the hour is "2-digit"; "Nov. 2023" in German and "2023年11月4日" in Japanese,
/// whose medium date styles have only digits.
#[test]
fn dates_have_the_digits_and_names_of_their_locale() {
    assert_eq!(
        shown(DATES),
        [
            "4/11/2023, 3:05:09 | 04/11/2023, 03:05:09 | 4.11.2023, 03:05:09 | 04/11/2023 03:05:09 | 04/11/2023, 03:05:09 | 04/11/2023, 03:05:09 | 4-11-2023, 03:05:09 | 2023/11/4 3:05:09",
            "3:05:09 | 03:05:09 | 03:05:09 | 3:05:09 | 3:05 | 3:05 | 03:05 | 4/11/23, 3:05",
            "3:05 | 03:05 | 03:05 | 03:05 | 03:05 | 03:05 | 3",
            "3 AM | 3 AM | 3 AM | 03:05 AM | 03:05 AM",
            "4 Nov 2023 | 4 Nov 2023 | 04 Nov 2023 | 04.11.2023",
            "4. Nov. 2023 | 4 Nov 2023 | 4. нов 2023. | 4 nov. 2023 | Nov 4, 2023",
            "Nov. 2023 | Nov 2023 | nov. 2023 | 04. Nov. 2023 | 04 nov. 2023",
            "4. Nov., 03:05 | Nov 4, 03:05 AM | 4 nov., 03:05 | 4 nov, 03:05",
            "4. Nov. 2023, 03:05 | Nov 4, 2023, 03:05 AM",
            "3:05 | 3:05 | 3:05 | 3:05 AM",
            "2023年11月4日 | 2023年11月",
            "hour:3/literal::/minute:05",
            "2023-11-04 | 4.11.2023 | 04.11.23 | 4/11/23 | 23. 11. 4. | 04.11.23 | 11/4/23 | 2023-11-04",
            "2023-11-04, 3:05 a.m. | 04.11.23 3:05 | 23. 11. 4. 오전 3:05 | 4.11.2023, 03:05 | 2023. 11. 04. 3:05 | 2023. 11. 4. 오전 3:05 | 2023. nov. 4. 3:05 | 4.11.2023 klo 3.05",
            "2023年11月4日 3:05 | 4. Nov. 2023, 03:05 | 11月4日 03:05 | 11月4日 03:05 | 4. 11. 03:05",
            "1886-05-01 1/5/86 12345-05-01 70. 1. 1.",
            "year:23/literal:. /month:11/literal:. /day:4/literal:. /dayPeriod:오전/literal: /hour:3/literal::/minute:05 | 23. 11. 4. 오전 3:05 ~ 24. 2. 27. 오후 8:51",
            "٤‏/١١‏/٢٠٢٣ ٢٠٢٣-١١-٠٤",
        ]
    );
}

const CLOCKS: &str = r#"const T = Date.UTC(2024, 0, 31, 3, 45, 7), U = T + 36e5 * 2, D = Date.UTC(2024, 10, 4, 3, 45, 7);
const at = (t, ls, o) => ls.map(l => new Date(t).toLocaleString(l, Object.assign({timeZone: "UTC"}, o))).join(" | "), all = (ls, o) => at(T, ls, o);
const f = (l, o) => new Intl.DateTimeFormat(l, Object.assign({timeZone: "UTC"}, o));
const h = {hour: "numeric", minute: "2-digit"}, twelve = ["en-US", "en-CA", "en-IN", "es-MX", "hi", "el", "ko", "ar"], own = ["en-GB", "de", "fr", "it", "es", "ja"];
print(all(twelve, {...h, hour12: false}));
print(all(twelve, {...h, hourCycle: "h23"}));
print(all(own, h));
print(all(own, {...h, hour12: false}));
print(all(["it", "ja", "de", "en-GB"], {timeStyle: "short", hour12: true}), "|", all(["zh-TW", "es-CO"], {timeStyle: "short", hour12: false}), "|", all(["en-US"], {dateStyle: "medium", timeStyle: "short", hour12: false}));
print(["it", "fr"].map(l => f(l, h).formatRange(T, U)).join(" | "), "|", f("en-GB", h).formatRangeToParts(T, U).filter(p => p.type == "hour").map(p => p.value).join(), "|", f("en-GB", h).formatRange(T, T));
print(f("en-GB", h).resolvedOptions().hour, f("en-US", {...h, hour12: false}).resolvedOptions().hour);
print(at(D, ["zh-HK", "zh-Hant-HK", "zh-MO", "zh-Hant-MO", "zh-TW", "zh-Hant", "zh-CN", "zh"], {dateStyle: "short"}));
print(at(D, ["en-ZA", "en-GB", "lt"], {month: "long", day: "numeric"}), "|", at(D, ["en-ZA", "en-GB", "lt"], {year: "numeric", month: "long", day: "numeric"}), "|", at(D, ["en-ZA", "en-GB"], {month: "short", day: "numeric"}));
"#;

/// "03:45" for a locale whose own clock has 12 hours and for the ends of a range, and "3:45" for one
/// with 24 hours; the short date of Hong Kong and Macao is not Taiwan's; a long month has the day with
/// one digit.
#[test]
fn the_digits_are_those_of_the_clock_and_the_region() {
    assert_eq!(
        shown(CLOCKS),
        [
            "03:45 | 03:45 | 03:45 | 03:45 | 03:45 | 03:45 | 03:45 | 03:45",
            "03:45 | 03:45 | 03:45 | 03:45 | 03:45 | 03:45 | 03:45 | 03:45",
            "3:45 | 3:45 | 3:45 | 3:45 | 3:45 | 3:45",
            "3:45 | 3:45 | 3:45 | 3:45 | 3:45 | 3:45",
            "03:45 AM | 午前3:45 | 03:45 AM | 03:45 am | 03:45 | 3:45 | Jan 31, 2024, 03:45",
            "03:45–05:45 | 03:45 – 05:45 | 03,05 | 3:45",
            "numeric 2-digit",
            "4/11/2024 | 4/11/2024 | 4/11/2024 | 4/11/2024 | 2024/11/4 | 2024/11/4 | 2024/11/4 | 2024/11/4",
            "4 November | 4 November | lapkričio 4 d. | 4 November 2024 | 4 November 2024 | 2024 m. lapkričio 4 d. | 04 Nov | 4 Nov",
        ]
    );
}

const CURRENCIES: &str = r#"const n = (l, c, d) => new Intl.NumberFormat(l, {style: "currency", currency: c, currencyDisplay: d || "symbol"}).format(1234.5);
print(["pl", "es", "it", "en-AU", "de", "fr", "en-US", "ja"].map(l => n(l, "USD")).join(" | "));
print(["pl", "es", "it", "en-AU"].map(l => n(l, "USD", "narrowSymbol")).join(" | "));
print(["pl", "es", "en-AU"].map(l => n(l, "EUR")).join(" | "), "|", n("en-AU", "AUD"), "|", n("pl", "PLN"), "|", n("es-MX", "USD"), "|", n("es-MX", "MXN"));
print(new Intl.NumberFormat("pl", {style: "currency", currency: "USD"}).formatToParts(5).map(p => p.type + ":" + p.value).join("/"));
"#;

/// CLDR gives "USD" the symbol "USD" in Polish: the "US$" of the root is not for it.
#[test]
fn a_symbol_that_is_the_code_is_no_gap_in_the_data() {
    assert_eq!(
        shown(CURRENCIES),
        [
            "1234,50~USD | 1234,50~US$ | 1234,50~USD | USD~1,234.50 | 1.234,50~$ | 1 234,50~$US | $1,234.50 | $1,234.50",
            "1234,50~$ | 1234,50~$ | 1234,50~$ | $1,234.50",
            "1234,50~€ | 1234,50~€ | EUR~1,234.50 | $1,234.50 | 1234,50~zł | USD~1,234.50 | $1,234.50",
            "integer:5/decimal:,/fraction:00/literal:~/currency:USD",
        ]
    );
}

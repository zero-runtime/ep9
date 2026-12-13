// Ported for ep9 from ada-url tests/wpt_url_tests.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! L1: the IdnaTestV2 runs in their 2 forms (R38 section 9.2, critic FIDELITY-10).
//!
//! ```text
//!  per object of the array (a string is a comment)
//!   input       UTF-16 units -> UTF-8 (transcode::utf16_to_utf8_lossy)
//!
//!  direct form  ada's test idna_test_v2_to_ascii (tests/wpt_url_tests.cpp:73-107): the host
//!               parser's to_ascii (ada's unicode::to_ascii(output, input, input.find('%')),
//!               src/unicode.cpp:678-694: the percent-decode, the IDNA step, then a failure
//!               for an empty result or a forbidden domain code point)
//!                 given = the result, or "" for a failure (ada: output.value_or(""))
//!                 output null: given is ""; output "s": given is s (so for "" a failure
//!                 passes: the empty input, whose IDNA result "" fails)
//!
//!  WPT form     the gate files IdnaTestV2.any.js and IdnaTestV2-removed.any.js (node's
//!               test/fixtures/wpt/url): parse("https://" + input + "/x")
//!                 output null: the parse fails
//!                 output "s":  host and hostname are s, pathname "/x", href "https://s/x"
//!                 IdnaTestV2.any.js skips the empty input (a URL cannot test it); the
//!                 removed file's test skips nothing
//! ```
//!
//! ```text
//!  file                                      cases  null  checked
//!  IdnaTestV2.json, Unicode 17 (node-test)   2,671  1,117 all (when the checkout is there)
//!  IdnaTestV2.json, Unicode 18 (ada v4.1.1)  2,676  1,115 all; 7 against the Unicode 17 answer
//!                                                          (below)
//!  IdnaTestV2-removed.json (ada v4.1.1)          20     20 all
//! ```
//!
//! The 2 forms differ for an input with a URL delimiter, a tab or a space, and the WPT form
//! also runs the URL parser around the host (R38 section 9.2). The done line of U2 counts the
//! WPT form on the Unicode 17 file (R38 section 9.6).
//!
//! **The Unicode 18 file (R38 section 9.2).** The tables are Unicode 17 (rule R-UCD), so a code
//! point that Unicode 18 assigns is disallowed here. A case whose input holds one and that
//! expects a failure runs as the others (it fails under both versions). A case that expects a
//! success is not skipped: the port must reject it, the Unicode 17 answer (the direct form
//! gives "", the WPT form a parse failure). R38's rule picks these cases (an input with a code
//! point that the tables do not assign); the 7 it picks are named in [`UNICODE_18_SUCCESSES`],
//! so a change of the set fails too. Their counts are printed and pinned.
//!
//! **The Unicode 17 file stays optional** under `EP9_URL_REQUIRE_ADA=1` until the node-test pin
//! and its sync script land (route NODE-TEST-PIN). Until then CI checks the 2 U+3E8AC cases of
//! that file that expect a failure through their equal cases in the Unicode 18 file (above).
//!
//! **Where ada's loop differs.** ada reads the input with simdjson's `get_string()`, which
//! throws on the lone surrogate escape of case #347 (`a\uD900z`); the `catch` (`:101`) ends
//! the loop, so ada's test checks the cases before it only. Here every case runs: a lone
//! surrogate becomes U+FFFD (node's path), which the map step rejects, as both cases expect.
//! ada has no WPT form of this run (its WPT-form check is `toascii_encoding`, `toascii.rs`).

use super::json::{self, Json};
use super::{data_file, repo, required, utf8};
use crate::host;
use crate::idna::{tables::Direction, validity::find_direction};
use crate::parse;

/// The host parser's `to_ascii` on `input`: ada `unicode::to_ascii(output, input,
/// input.find('%'))` (`src/unicode.cpp:678-694`).
pub(super) fn unicode_to_ascii(input: &[u8]) -> Option<Vec<u8>> {
    host::to_ascii(input, input.iter().position(|&b| b == b'%'))
}

/// The URL of the WPT form: `"https://" + input + "/x"` (`IdnaTestV2.any.js`,
/// `toascii.window.js`).
pub(super) fn wpt_url(input: &[u8]) -> Vec<u8> {
    [&b"https://"[..], input, b"/x"].concat()
}

/// The WPT form of one case: `Ok` when the parse of [`wpt_url`] agrees with `expected` (a
/// failure for `None`; else host, hostname, pathname and href), else what differs.
pub(super) fn check_wpt_form(input: &[u8], expected: Option<&[u8]>) -> Result<(), String> {
    let got = parse(&wpt_url(input), None);
    match (expected, got) {
        (None, Err(_)) => Ok(()),
        (None, Ok(url)) => Err(format!("parses to {:?}; expected a failure", url.href())),
        (Some(_), Err(_)) => Err("does not parse".to_string()),
        (Some(want), Ok(url)) => {
            let href = [&b"https://"[..], want, b"/x"].concat();
            let pairs: [(&str, &str, &[u8]); 4] = [
                ("host", url.host(), want),
                ("hostname", url.hostname(), want),
                ("pathname", url.pathname(), b"/x"),
                ("href", url.href(), &href),
            ];
            for (name, got, want) in pairs {
                if got.as_bytes() != want {
                    return Err(format!(
                        "{name} is {got:?}, expected {:?}",
                        String::from_utf8_lossy(want)
                    ));
                }
            }
            Ok(())
        }
    }
}

/// Whether the UTF-8 text holds a code point that the generated tables (Unicode 17) do not
/// assign: one with no Bidi_Class, as UnicodeData.txt lists every assigned code point.
fn holds_unassigned(text: &[u8]) -> bool {
    String::from_utf8_lossy(text)
        .chars()
        .any(|c| find_direction(u32::from(c)) == Direction::None)
}

/// The cases of the Unicode 18 file that expect a success and whose input holds a code point
/// that Unicode 17 does not assign: (the case number, from 0, comments not counted; that code
/// point). The port must reject each one (module docs). The Unicode 17 file has 2 of them, as
/// its cases 2492 and 2493, with output null; the other 5 are new in the Unicode 18 file.
const UNICODE_18_SUCCESSES: [(usize, u32); 7] = [
    (1481, 0x3F8CD),
    (1482, 0x3F8CD),
    (1483, 0x3F8CD),
    (2495, 0x3E8AC), // = case 2492 of the Unicode 17 file (null)
    (2496, 0x3E8AC), // = case 2493 of the Unicode 17 file (null)
    (2498, 0x3E8AC),
    (2499, 0x3E8AC),
];

/// One data file: where it is, and what the pin says of it.
struct File {
    name: &'static str,
    path: &'static str,
    /// A missing file fails under `EP9_URL_REQUIRE_ADA=1`.
    in_ada_checkout: bool,
    how: &'static str,
    cases: usize,
    null: usize,
    /// The Unicode 18 file: its successes in [`UNICODE_18_SUCCESSES`] must fail here.
    unicode_18: bool,
    /// The cases whose input holds a code point that Unicode 17 does not assign.
    hold_unassigned: usize,
    /// The WPT test of the file skips the empty input (`IdnaTestV2.any.js`; the removed
    /// file's test does not).
    wpt_skips_empty: bool,
}

const FILES: [File; 3] = [
    File {
        name: "IdnaTestV2.json (Unicode 17, node-test pin v24.22.1)",
        path: "third_party/node-test/test/fixtures/wpt/url/resources/IdnaTestV2.json",
        in_ada_checkout: false,
        how: "the node-test pin has no sync script yet (route NODE-TEST-PIN)",
        cases: 2671,
        null: 1117,
        unicode_18: false,
        hold_unassigned: 0,
        wpt_skips_empty: true,
    },
    File {
        name: "IdnaTestV2.json (Unicode 18, ada v4.1.1)",
        path: "third_party/ada-url/tests/wpt/IdnaTestV2.json",
        in_ada_checkout: true,
        how: "scripts/sync-ada-url.sh",
        cases: 2676,
        null: 1115,
        unicode_18: true,
        hold_unassigned: 579,
        wpt_skips_empty: true,
    },
    File {
        name: "IdnaTestV2-removed.json (ada v4.1.1)",
        path: "third_party/ada-url/tests/wpt/IdnaTestV2-removed.json",
        in_ada_checkout: true,
        how: "scripts/sync-ada-url.sh",
        cases: 20,
        null: 20,
        unicode_18: false,
        hold_unassigned: 0,
        wpt_skips_empty: false,
    },
];

/// The 2 forms of the run (module docs).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Form {
    Direct,
    Wpt,
}

/// One case of a file.
struct Case {
    /// The index of the object in the file's array (comments count too).
    index: usize,
    input: Vec<u8>,
    /// `None` for `"output": null`.
    expected: Option<Vec<u8>>,
    /// The input holds an unpaired surrogate escape.
    lone_surrogate: bool,
}

/// The cases of the file `name` (its text `text`).
fn cases(name: &str, text: &[u8]) -> Vec<Case> {
    let items = match json::parse(text) {
        Ok(Json::Array(items)) => items,
        Ok(_) => panic!("{name}: not an array"),
        Err(e) => panic!("{name}: {e}"),
    };
    let mut out = Vec::new();
    for (index, item) in items.iter().enumerate() {
        match item {
            Json::String(_) => continue, // a comment line
            Json::Object(_) => {}
            _ => panic!("{name} #{index}: neither a comment nor an object"),
        }
        let units = item
            .get("input")
            .and_then(Json::as_units)
            .unwrap_or_else(|| panic!("{name} #{index}: no input string"));
        let expected = match item.get("output") {
            Some(Json::Null) => None,
            Some(Json::String(units)) => Some(utf8(units)),
            _ => panic!("{name} #{index}: output is neither null nor a string"),
        };
        out.push(Case {
            index,
            input: utf8(units),
            expected,
            lone_surrogate: char::decode_utf16(units.iter().copied()).any(|c| c.is_err()),
        });
    }
    out
}

/// One run of every file in the form `form`: prints the counts per file, pins them, and
/// lists every failure before it fails.
fn run(test: &str, form: Form) {
    let mut failures = Vec::new();
    for file in &FILES {
        let path = repo().join(file.path);
        let must = file.in_ada_checkout && required();
        let Some(text) = data_file(test, &path, must, file.how) else {
            continue;
        };
        let cases = cases(file.name, &text);
        let (mut null, mut pass, mut hold, mut skipped) = (0, 0, 0, 0);
        let (mut unicode_18, mut rejected) = (0, 0);
        let first_lone_surrogate = cases.iter().position(|c| c.lone_surrogate);
        for (number, case) in cases.iter().enumerate() {
            null += usize::from(case.expected.is_none());
            let unassigned = holds_unassigned(&case.input);
            hold += usize::from(unassigned);
            let shown = String::from_utf8_lossy(&case.input);
            if form == Form::Wpt && file.wpt_skips_empty && case.input.is_empty() {
                skipped += 1;
                continue;
            }
            if file.unicode_18 && unassigned && case.expected.is_some() {
                // A success under Unicode 18 that the Unicode 17 tables must reject.
                unicode_18 += 1;
                let named = UNICODE_18_SUCCESSES
                    .iter()
                    .any(|&(n, cp)| n == number && shown.chars().any(|c| u32::from(c) == cp));
                let outcome = match form {
                    Form::Direct => unicode_to_ascii(&case.input).map_or(Ok(()), |got| {
                        Err(String::from_utf8_lossy(&got).into_owned())
                    }),
                    Form::Wpt => check_wpt_form(&case.input, None),
                };
                match (named, outcome) {
                    (true, Ok(())) => rejected += 1,
                    (named, outcome) => failures.push(format!(
                        "{} #{} ({number}): input {shown:?}: a Unicode 18 success (expected \
                         {:?}), {} in UNICODE_18_SUCCESSES; {}",
                        file.name,
                        case.index,
                        case.expected.as_deref().map(String::from_utf8_lossy),
                        if named { "named" } else { "not named" },
                        match outcome {
                            Ok(()) => "rejected".to_string(),
                            Err(got) => format!("not rejected: {got}"),
                        },
                    )),
                }
                continue;
            }
            let outcome = match form {
                Form::Direct => {
                    let given = unicode_to_ascii(&case.input).unwrap_or_default();
                    if given == case.expected.as_deref().unwrap_or_default() {
                        Ok(())
                    } else {
                        Err(format!("got {:?}", String::from_utf8_lossy(&given)))
                    }
                }
                Form::Wpt => check_wpt_form(&case.input, case.expected.as_deref()),
            };
            match outcome {
                Ok(()) => pass += 1,
                Err(why) => failures.push(format!(
                    "{} #{} ({number}): input {shown:?}: expected {:?}: {why}",
                    file.name,
                    case.index,
                    case.expected.as_deref().map(String::from_utf8_lossy),
                )),
            }
        }
        let u18_note = if file.unicode_18 {
            format!(
                ", {rejected} rejected as Unicode 17 does ({unicode_18} cases expect a success \
                 and hold a code point that Unicode 17 does not assign; {hold} cases hold such a \
                 code point)"
            )
        } else {
            String::new()
        };
        let skip_note = if form == Form::Wpt && file.wpt_skips_empty {
            format!(", {skipped} skipped (the empty input; the WPT test skips it too)")
        } else {
            String::new()
        };
        let ada_stop = match (form, first_lone_surrogate) {
            (Form::Direct, Some(c)) => {
                format!("; ada's own loop stops at case {c} (a lone surrogate)")
            }
            _ => String::new(),
        };
        println!(
            "{test}, {}: {} cases ({null} expect a failure): {pass} pass, {} fail\
             {u18_note}{skip_note}{ada_stop}",
            file.name,
            cases.len(),
            cases.len() - pass - rejected - skipped,
        );
        assert_eq!(
            (cases.len(), null),
            (file.cases, file.null),
            "{}: the case counts of the pin",
            file.name
        );
        if file.unicode_18 {
            assert_eq!(
                (unicode_18, hold),
                (UNICODE_18_SUCCESSES.len(), file.hold_unassigned),
                "{}: the Unicode 18 counts",
                file.name
            );
        }
        if form == Form::Wpt {
            assert_eq!(
                skipped,
                usize::from(file.wpt_skips_empty),
                "{}: the WPT test skips one case, the empty input",
                file.name
            );
        }
    }
    assert!(
        failures.is_empty(),
        "{test}: {} failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// ada's `idna_test_v2_to_ascii`, the direct form (module docs).
#[test]
fn idna_test_v2_to_ascii() {
    run("idna_test_v2_to_ascii", Form::Direct);
}

/// The WPT form of the same files: `IdnaTestV2.any.js` and `IdnaTestV2-removed.any.js` (module
/// docs).
#[test]
fn idna_test_v2_url() {
    run("idna_test_v2_url", Form::Wpt);
}

/// The 2 forms on cases made here (no data file needed): a delimiter, a tab and a space give
/// the WPT form another result than the direct one, the reason R38 runs both.
#[test]
fn the_forms_differ() {
    /// The WPT form's hostname and pathname, or `None` for a failure.
    type Wpt<'a> = Option<(&'a str, &'a str)>;
    // (input, the direct form, the WPT form)
    let rows: [(&str, Option<&str>, Wpt<'_>); 5] = [
        (
            "\u{e9}.example",
            Some("xn--9ca.example"),
            Some(("xn--9ca.example", "/x")),
        ),
        // A URL loses its tabs first; the host parser refuses one.
        ("a\tb", None, Some(("ab", "/x"))),
        // A '/' ends the host.
        ("a/b", None, Some(("a", "/b/x"))),
        // A space is a forbidden domain code point in both.
        ("a b", None, None),
        // A '?' ends the host: the rest is the query.
        ("\u{e9}?", None, Some(("xn--9ca", "/"))),
    ];
    for (input, direct, wpt) in rows {
        assert_eq!(
            unicode_to_ascii(input.as_bytes()).as_deref(),
            direct.map(str::as_bytes),
            "direct form of {input:?}"
        );
        let url = parse(&wpt_url(input.as_bytes()), None).ok();
        assert_eq!(
            url.as_ref().map(|u| (u.hostname(), u.pathname())),
            wpt,
            "WPT form of {input:?}"
        );
    }
}

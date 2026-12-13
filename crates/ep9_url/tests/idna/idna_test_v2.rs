// Ported for ep9 from ada-url tests/wpt_url_tests.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! L1: the direct form of ada's test `idna_test_v2_to_ascii` (`tests/wpt_url_tests.cpp:73-107`,
//! R38 section 9.2, critic FIDELITY-10). Each case calls ada's `unicode::to_ascii(output,
//! input, input.find('%'))` (`src/unicode.cpp:678-694`): the percent-decode, the IDNA step,
//! then a failure for an empty result or a forbidden domain code point.
//!
//! ```text
//!  per object of the array (a string is a comment)
//!   input       UTF-16 units -> UTF-8 (transcode::utf16_to_utf8_lossy)
//!   given       the result, or "" for a failure (ada: output.value_or(""))
//!   output null given is ""
//!   output "s"  given is s (so for "" a failure passes: the empty input of the Unicode 17
//!               file, whose IDNA result "" ada's unicode::to_ascii turns into a failure)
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
//! **The Unicode 18 file (R38 section 9.2).** The tables are Unicode 17 (rule R-UCD), so a code
//! point that Unicode 18 assigns is disallowed here. A case whose input holds one and that
//! expects a failure runs as the others (it fails under both versions). A case that expects a
//! success is not skipped: the port must reject it, the Unicode 17 answer. R38's rule picks
//! these cases (an input with a code point that the tables do not assign); the 7 it picks are
//! named in [`UNICODE_18_SUCCESSES`], so a change of the set fails too. Their counts are printed
//! and pinned.
//!
//! **The Unicode 17 file stays optional** under `EP9_URL_REQUIRE_ADA=1` until the node-test pin
//! and its sync script land (route NODE-TEST-PIN). Until then CI checks the 2 U+3E8AC cases of
//! that file that expect a failure through their equal cases in the Unicode 18 file (above).
//!
//! **Where ada's loop differs.** ada reads the input with simdjson's `get_string()`, which
//! throws on the lone surrogate escape of case #347 (`a\uD900z`); the `catch` (`:101`) ends
//! the loop, so ada's test checks the cases before it only. Here every case runs: a lone
//! surrogate becomes U+FFFD (node's path), which the map step rejects, as both cases expect.
//!
//! The Unicode 17 file is the gate's file; the WPT form of the run (`new URL("https://" +
//! input + "/x")`) needs the IDNA step in the host parser and comes in U2 pass 2.

use super::json::{self, Json};
use super::{data_file, repo, required, utf8};
use crate::idna::{self, tables::Direction, validity::find_direction};
use crate::unicode;

/// ada `unicode::to_ascii` (`src/unicode.cpp:678-694`) with the IDNA step of U2. `host.rs`
/// has the same function with the U1b boundary for a non-ASCII host until U2 pass 2.
fn unicode_to_ascii(plain: &[u8]) -> Option<Vec<u8>> {
    let first_percent = plain.iter().position(|&b| b == b'%');
    let decoded;
    let input = match first_percent {
        Some(_) => {
            decoded = unicode::percent_decode(plain, first_percent);
            &decoded[..]
        }
        None => plain,
    };
    // ada::idna::to_ascii(std::string_view) gives "" on a failure.
    let idna_ascii = idna::to_ascii(input).unwrap_or_default();
    if idna_ascii.is_empty() || unicode::contains_forbidden_domain_code_point(idna_ascii.as_bytes())
    {
        return None;
    }
    Some(idna_ascii.into_bytes())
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
    },
];

#[test]
fn idna_test_v2_to_ascii() {
    let mut failures = Vec::new();
    for file in &FILES {
        let path = repo().join(file.path);
        let must = file.in_ada_checkout && required();
        let Some(text) = data_file("idna_test_v2_to_ascii", &path, must, file.how) else {
            continue;
        };
        let items = match json::parse(&text) {
            Ok(Json::Array(items)) => items,
            Ok(_) => panic!("{}: not an array", file.name),
            Err(e) => panic!("{}: {e}", file.name),
        };
        let (mut cases, mut null, mut pass, mut hold) = (0, 0, 0, 0);
        let (mut unicode_18, mut rejected) = (0, 0);
        let mut first_lone_surrogate = None;
        for (index, item) in items.iter().enumerate() {
            match item {
                Json::String(_) => continue, // a comment line
                Json::Object(_) => {}
                _ => panic!("{} #{index}: neither a comment nor an object", file.name),
            }
            let units = item
                .get("input")
                .and_then(Json::as_units)
                .unwrap_or_else(|| panic!("{} #{index}: no input string", file.name));
            if first_lone_surrogate.is_none()
                && char::decode_utf16(units.iter().copied()).any(|c| c.is_err())
            {
                first_lone_surrogate = Some(cases);
            }
            let input = utf8(units);
            let expected = match item.get("output") {
                Some(Json::Null) => None,
                Some(Json::String(units)) => Some(utf8(units)),
                _ => panic!(
                    "{} #{index}: output is neither null nor a string",
                    file.name
                ),
            };
            cases += 1;
            null += usize::from(expected.is_none());
            let unassigned = holds_unassigned(&input);
            hold += usize::from(unassigned);
            if file.unicode_18 && unassigned && expected.is_some() {
                // A success under Unicode 18 that the Unicode 17 tables must reject.
                unicode_18 += 1;
                let named = UNICODE_18_SUCCESSES.iter().any(|&(case, cp)| {
                    case == cases - 1
                        && String::from_utf8_lossy(&input)
                            .chars()
                            .any(|c| u32::from(c) == cp)
                });
                let given = unicode_to_ascii(&input);
                if named && given.is_none() {
                    rejected += 1;
                } else {
                    failures.push(format!(
                        "{} #{index} ({}): input {:?}: a Unicode 18 success (expected {:?}), \
                         {}; got {:?}, expected a failure (Unicode 17)",
                        file.name,
                        cases - 1,
                        String::from_utf8_lossy(&input),
                        expected.as_deref().map(String::from_utf8_lossy),
                        if named {
                            "named in UNICODE_18_SUCCESSES"
                        } else {
                            "not named in UNICODE_18_SUCCESSES"
                        },
                        given.as_deref().map(String::from_utf8_lossy),
                    ));
                }
                continue;
            }
            let given = unicode_to_ascii(&input).unwrap_or_default();
            if given == expected.as_deref().unwrap_or_default() {
                pass += 1;
            } else {
                failures.push(format!(
                    "{} #{index} ({}): input {:?}: expected {:?}, got {:?}",
                    file.name,
                    cases - 1,
                    String::from_utf8_lossy(&input),
                    expected.as_deref().map(String::from_utf8_lossy),
                    String::from_utf8_lossy(&given),
                ));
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
        let ada_stop = first_lone_surrogate.map_or_else(String::new, |c| {
            format!("; ada's own loop stops at case {c} (a lone surrogate)")
        });
        println!(
            "{}: {cases} cases ({null} expect a failure): {pass} pass, {} fail{u18_note}{ada_stop}",
            file.name,
            cases - pass - rejected,
        );
        assert_eq!(
            (cases, null),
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
    }
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

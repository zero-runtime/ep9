// Ported for ep9 from ada-url tests/wpt_url_tests.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! L1: `toascii.json` (87 cases, 19 null; R38 section 9.2), in 2 forms:
//!
//! ```text
//!  ada's form   ada's test toascii_encoding (tests/wpt_url_tests.cpp:258-336), its parse
//!               part: the host parser's to_ascii on the input (ada's unicode::to_ascii)
//!                 a result: it is the output (a string), and parse("https://" + output +
//!                   "/x") gives host and hostname = output, pathname "/x", href
//!                 no result: the output is null (ada checks nothing here; the port does)
//!  WPT form     toascii.window.js, its URL rows (node's test/fixtures/wpt/url):
//!               parse("https://" + input + "/x"); output null: the parse fails; else host,
//!               hostname, pathname "/x" and href, as in the IdnaTestV2 run
//!  later        the host and hostname setter rows of both files: phase U3 (the setters)
//! ```
//!
//! The file is the one of ada v4.1.1's checkout (`third_party/ada-url/tests/wpt`); node
//! v24.22.1's fixture is byte-equal to it (sha256 644eba9d...).

use super::idna_test_v2::{check_wpt_form, unicode_to_ascii, wpt_url};
use super::json::{self, Json};
use super::{data_file, repo, required, utf8};
use crate::parse;

/// The cases and the null outputs of the file at the pin.
const CASES: (usize, usize) = (87, 19);

#[test]
fn toascii_encoding() {
    let path = repo().join("third_party/ada-url/tests/wpt/toascii.json");
    let Some(text) = data_file(
        "toascii_encoding",
        &path,
        required(),
        "scripts/sync-ada-url.sh",
    ) else {
        return;
    };
    let items = match json::parse(&text) {
        Ok(Json::Array(items)) => items,
        Ok(_) => panic!("toascii.json: not an array"),
        Err(e) => panic!("toascii.json: {e}"),
    };
    let mut failures = Vec::new();
    let (mut cases, mut null, mut ada_pass, mut wpt_pass) = (0, 0, 0, 0);
    for (index, item) in items.iter().enumerate() {
        match item {
            Json::String(_) => continue, // a comment line
            Json::Object(_) => {}
            _ => panic!("toascii.json #{index}: neither a comment nor an object"),
        }
        let input = item
            .get("input")
            .and_then(Json::as_units)
            .map(utf8)
            .unwrap_or_else(|| panic!("toascii.json #{index}: no input string"));
        let expected = match item.get("output") {
            Some(Json::Null) => None,
            Some(Json::String(units)) => Some(utf8(units)),
            _ => panic!("toascii.json #{index}: output is neither null nor a string"),
        };
        cases += 1;
        null += usize::from(expected.is_none());
        let shown = String::from_utf8_lossy(&input);
        let want = expected.as_deref().map(String::from_utf8_lossy);

        // ada's form.
        let ada = match (unicode_to_ascii(&input), expected.as_deref()) {
            (None, None) => Ok(()),
            (None, Some(_)) => Err("to_ascii fails".to_string()),
            (Some(got), None) => Err(format!(
                "to_ascii gives {:?}",
                String::from_utf8_lossy(&got)
            )),
            (Some(got), Some(want)) if got != want => Err(format!(
                "to_ascii gives {:?}",
                String::from_utf8_lossy(&got)
            )),
            // ada parses the output, so the host parser takes its ASCII path.
            (Some(got), Some(want)) => match parse(&wpt_url(&got), None) {
                Ok(url)
                    if url.host().as_bytes() == want
                        && url.hostname().as_bytes() == want
                        && url.pathname() == "/x"
                        && url.href().as_bytes() == wpt_url(want) =>
                {
                    Ok(())
                }
                Ok(url) => Err(format!("the output's URL is {:?}", url.href())),
                Err(_) => Err("the output's URL does not parse".to_string()),
            },
        };
        match ada {
            Ok(()) => ada_pass += 1,
            Err(why) => failures.push(format!(
                "ada's form #{index}: input {shown:?}: expected {want:?}: {why}"
            )),
        }

        // The WPT form.
        match check_wpt_form(&input, expected.as_deref()) {
            Ok(()) => wpt_pass += 1,
            Err(why) => failures.push(format!(
                "WPT form #{index}: input {shown:?}: expected {want:?}: {why}"
            )),
        }
    }
    println!(
        "toascii_encoding, toascii.json: {cases} cases ({null} expect a failure): ada's form \
         {ada_pass} pass, the WPT form {wpt_pass} pass (the setter rows: U3)"
    );
    assert_eq!(
        (cases, null),
        CASES,
        "toascii.json: the case counts of the pin"
    );
    assert!(
        failures.is_empty(),
        "toascii_encoding: {} failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

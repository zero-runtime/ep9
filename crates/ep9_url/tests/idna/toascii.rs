// Ported for ep9 from ada-url tests/wpt_url_tests.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! L1: `toascii.json` (87 cases, 19 null; R38 section 9.2), in 2 forms:
//!
//! ```text
//!  ada's form   ada's test toascii_encoding (tests/wpt_url_tests.cpp:258-336):
//!               the host parser's to_ascii on the input (ada's unicode::to_ascii)
//!                 a result: it is the output (a string), and parse("https://" + output +
//!                   "/x") gives host and hostname = output, pathname "/x", href; then the
//!                   setter rows (U3, :313-326) on one URL https://x/x: set_host(input), then
//!                   set_hostname(input), each gives true for a string output; host and
//!                   hostname = output (null: both stay "x")
//!                 no result: the output is null (ada checks nothing here; the port does)
//!  WPT form     toascii.window.js (node's test/fixtures/wpt/url): its URL rows,
//!               parse("https://" + input + "/x"); output null: the parse fails; else host,
//!               hostname, pathname "/x" and href, as in the IdnaTestV2 run. Its setter rows
//!               (U3): for host and for hostname, on a new URL https://x/x, the setter with
//!               the input; that getter = output (null: "x")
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

/// The setter rows that run at the pin: ada's form (the cases where to_ascii gives a result:
/// the 68 string outputs) and the WPT form (host and hostname for each of the 87 cases).
const SETTER_ROWS: (usize, usize) = (68, 174);

/// ada's setter rows (`tests/wpt_url_tests.cpp:313-326`): one URL `https://x/x`, `set_host`
/// then `set_hostname` with the input; each gives true exactly for a string output; then host
/// and hostname are the output, or `x` for a null output.
fn ada_setter_rows(input: &[u8], expected: Option<&[u8]>) -> Result<(), String> {
    let mut url = parse(b"https://x/x", None).map_err(|_| "https://x/x does not parse")?;
    let by_host = url.set_host(input);
    let by_hostname = url.set_hostname(input);
    if (by_host, by_hostname) != (expected.is_some(), expected.is_some()) {
        return Err(format!(
            "set_host gives {by_host}, set_hostname gives {by_hostname}"
        ));
    }
    let want = expected.unwrap_or(b"x");
    if url.host().as_bytes() != want || url.hostname().as_bytes() != want {
        return Err(format!(
            "host {:?}, hostname {:?}",
            url.host(),
            url.hostname()
        ));
    }
    Ok(())
}

/// A setter row of toascii.window.js: on a new URL `https://x/x`, `url[setter] = input`; then
/// that getter is the output, or `x` for a null output.
fn wpt_setter_row(setter: &str, input: &[u8], expected: Option<&[u8]>) -> Result<(), String> {
    let mut url = parse(b"https://x/x", None).map_err(|_| "https://x/x does not parse")?;
    let got = if setter == "host" {
        url.set_host(input);
        url.host()
    } else {
        url.set_hostname(input);
        url.hostname()
    };
    let want = expected.unwrap_or(b"x");
    if got.as_bytes() != want {
        return Err(format!("{setter} is {got:?}"));
    }
    Ok(())
}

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
    let (mut ada_setters, mut wpt_setters) = (0, 0);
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

        // ada's form, the setter rows: only where ada's to_ascii gives a result (:281).
        if unicode_to_ascii(&input).is_some() {
            match ada_setter_rows(&input, expected.as_deref()) {
                Ok(()) => ada_setters += 1,
                Err(why) => failures.push(format!(
                    "ada's form, setters #{index}: input {shown:?}: expected {want:?}: {why}"
                )),
            }
        }

        // The WPT form.
        match check_wpt_form(&input, expected.as_deref()) {
            Ok(()) => wpt_pass += 1,
            Err(why) => failures.push(format!(
                "WPT form #{index}: input {shown:?}: expected {want:?}: {why}"
            )),
        }
        for setter in ["host", "hostname"] {
            match wpt_setter_row(setter, &input, expected.as_deref()) {
                Ok(()) => wpt_setters += 1,
                Err(why) => failures.push(format!(
                    "WPT form, URL.{setter} #{index}: input {shown:?}: expected {want:?}: {why}"
                )),
            }
        }
    }
    println!(
        "toascii_encoding, toascii.json: {cases} cases ({null} expect a failure): ada's form \
         {ada_pass} pass, its setter rows {ada_setters} pass (the cases where to_ascii gives a \
         result); the WPT form {wpt_pass} pass, its setter rows {wpt_setters} pass (host and \
         hostname per case)"
    );
    assert_eq!(
        (cases, null),
        CASES,
        "toascii.json: the case counts of the pin"
    );
    assert_eq!(
        (ada_setters, wpt_setters),
        SETTER_ROWS,
        "toascii.json: the setter rows of the pin"
    );
    assert!(
        failures.is_empty(),
        "toascii_encoding: {} failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

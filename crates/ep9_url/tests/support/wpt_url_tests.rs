// Ported for ep9 from ada-url tests/wpt_url_tests.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url tests/url_components.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! L1: ada's WPT data tests of `tests/wpt_url_tests.cpp` that need only the parser (R38
//! section 9.2), on the one URL type (R38 D-2): `urltestdata_encoding` (`:338-461`) on the
//! urltestdata files, with 2 checks that ada's test does not have and the offset checks of
//! ada's `tests/url_components.cpp`, and `verify_dns_length` (`:463-496`). The IDNA tests
//! come with U2, the setter tests with U3. The inputs and the bases come through the JSON
//! reader as UTF-16 units and then `transcode::utf16_to_utf8_lossy`, as a JS string reaches
//! the parser.
//!
//! ```text
//!  per case (a comment line is not a case)
//!   a base         parse(base); it fails: a case that expects a failure passes (ada:
//!                  `continue`, :365-377), any other case fails
//!   parse(input, base)
//!   "failure"      the parse fails
//!   else           it succeeds; validate(); protocol, username, password, host, hostname,
//!                  port, pathname, search, hash and href equal the data; the "path" of the
//!                  to_string text equals the pathname (:431-448); the 8 offsets cut the
//!                  href into the getters (ada's tests/url_components.cpp, there on ada::url).
//!                  Not checked: origin (U3, get_origin; ada checks it when the key is there)
//!   ep9 checks     can_parse(input, base) equals the parses succeeding; the href of a
//!                  success parses again to itself
//!  skipped         the case's parses reached the IDNA step of phase U2 (host.rs idna_step):
//!                  a host whose bytes after percent-decoding hold one at or above 0x80 (R38
//!                  section 9.6); the count is printed per file
//! ```
//!
//! Each file must have the case count of the pin (module `support`, `URLTESTDATA_FILES`).
//! Every failure is listed before the test fails.

use super::json::{self, Json};
use super::{Case, URLTESTDATA_FILES, read_array, urltestdata_cases, utf8, wpt_dir};
use crate::host::idna_step;
use crate::{OMITTED, Url, can_parse, parse};

/// The counts of one file.
#[derive(Default)]
struct Tally {
    cases: usize,
    pass: usize,
    /// The cases whose parses reached the IDNA step of U2.
    skipped: usize,
    /// Of the skipped cases, those that expect a failure.
    skipped_failure: usize,
    fail: usize,
}

impl Tally {
    fn add(&mut self, other: &Tally) {
        self.cases += other.cases;
        self.pass += other.pass;
        self.skipped += other.skipped;
        self.skipped_failure += other.skipped_failure;
        self.fail += other.fail;
    }

    fn line(&self, name: &str) -> String {
        format!(
            "{name}: {} cases: {} pass, {} skipped (IDNA, phase U2: a host byte at or above 0x80 \
             after percent-decoding; {} of them expect a failure), {} fail",
            self.cases, self.pass, self.skipped, self.skipped_failure, self.fail
        )
    }
}

#[test]
fn urltestdata() {
    let Some(dir) = wpt_dir("urltestdata") else {
        return;
    };
    let mut failures = Vec::new();
    let mut total = Tally::default();
    for (file, count) in URLTESTDATA_FILES {
        let cases = urltestdata_cases(&dir, file);
        assert_eq!(cases.len(), count, "{file}: the case count at the pin");
        let mut tally = Tally {
            cases: cases.len(),
            ..Tally::default()
        };
        for case in &cases {
            idna_step::take();
            let result = run(case);
            if idna_step::take() > 0 {
                tally.skipped += 1;
                if case.failure {
                    tally.skipped_failure += 1;
                }
                continue;
            }
            match result {
                Ok(()) => tally.pass += 1,
                Err(why) => {
                    tally.fail += 1;
                    failures.push(format!(
                        "{file} #{} {:?}: {why}",
                        case.index,
                        String::from_utf8_lossy(&case.input)
                    ));
                }
            }
        }
        println!("{}", tally.line(file));
        total.add(&tally);
    }
    println!("{}", total.line("urltestdata, all 4 files"));
    assert!(
        failures.is_empty(),
        "{} urltestdata failure(s):\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// The 8 offsets cut the href into the getters: ada's test `url_components`
/// (`tests/url_components.cpp:43-149`, the cases that succeed), there on `ada::url` (out, R38
/// D-2), here on the offsets the one URL type keeps.
fn components_slice_the_href(url: &Url) -> Result<(), String> {
    let c = url.components();
    let href = url.href();
    let at = |offset: u32| offset as usize;
    let slice = |from: usize, to: usize| href.get(from..to).unwrap_or("<out of the href>");
    let mut cuts: Vec<(&str, &str, &str)> =
        vec![("protocol", slice(0, at(c.protocol_end)), url.protocol())];
    if url.has_non_empty_username() {
        let start = at(c.protocol_end) + 2;
        cuts.push(("username", slice(start, at(c.username_end)), url.username()));
    }
    if url.has_non_empty_password() {
        cuts.push((
            "password",
            slice(at(c.username_end) + 1, at(c.host_start)),
            url.password(),
        ));
    }
    let mut host_start = at(c.host_start);
    if url.has_credentials() {
        if href.as_bytes().get(host_start) != Some(&b'@') {
            return Err(format!("no '@' at host_start:\n{}", url.to_diagram()));
        }
        host_start += 1;
    }
    cuts.push((
        "hostname",
        slice(host_start, at(c.host_end)),
        url.hostname(),
    ));
    let pathname_end = [c.search_start, c.hash_start]
        .into_iter()
        .find(|&o| o != OMITTED)
        .map_or(href.len(), at);
    cuts.push((
        "pathname",
        slice(at(c.pathname_start), pathname_end),
        url.pathname(),
    ));
    if !url.search().is_empty() {
        let start = at(c.search_start);
        cuts.push((
            "search",
            slice(start, start + url.search().len()),
            url.search(),
        ));
    }
    if !url.hash().is_empty() {
        cuts.push(("hash", slice(at(c.hash_start), href.len()), url.hash()));
    }
    for (name, cut, getter) in cuts {
        if cut != getter {
            return Err(format!(
                "the offsets cut {name} as {cut:?}, the getter gives {getter:?}"
            ));
        }
    }
    let port = match url.port() {
        "" => OMITTED,
        digits => digits
            .parse()
            .map_err(|_| format!("the port {digits:?} is not a number"))?,
    };
    if c.port != port {
        return Err(format!(
            "components.port is {}, the getter gives {:?}",
            c.port,
            url.port()
        ));
    }
    Ok(())
}

/// One case (module docs): `Err` names the first check that failed.
fn run(case: &Case) -> Result<(), String> {
    let lossy = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    let base = match &case.base {
        None => None,
        Some(text) => match parse(text, None) {
            Ok(url) => Some(url),
            // ada: the failure was expected, so `continue` (:365-377).
            Err(_) if case.failure => {
                if can_parse(&case.input, Some(text)) {
                    return Err("can_parse is true, and the base does not parse".into());
                }
                return Ok(());
            }
            Err(_) => return Err(format!("the base {:?} does not parse", lossy(text))),
        },
    };
    let got = parse(&case.input, base.as_ref());
    let can = can_parse(&case.input, case.base.as_deref());
    if can != got.is_ok() {
        return Err(format!("can_parse is {can}, parse is {}", got.is_ok()));
    }
    if case.failure {
        return match got {
            Err(_) => Ok(()),
            Ok(url) => Err(format!(
                "parses to {:?}; the case expects a failure",
                url.href()
            )),
        };
    }
    let Ok(url) = got else {
        return Err("does not parse".into());
    };
    let Some(want) = &case.expected else {
        return Err("the case has no href".into());
    };
    if !url.validate() {
        return Err(format!("validate() is false:\n{}", url.to_diagram()));
    }
    let pairs: [(&str, &str, &[u8]); 10] = [
        ("protocol", url.protocol(), &want.protocol),
        ("username", url.username(), &want.username),
        ("password", url.password(), &want.password),
        ("host", url.host(), &want.host),
        ("hostname", url.hostname(), &want.hostname),
        ("port", url.port(), &want.port),
        ("pathname", url.pathname(), &want.pathname),
        ("search", url.search(), &want.search),
        ("hash", url.hash(), &want.hash),
        ("href", url.href(), &want.href),
    ];
    for (name, got, want) in pairs {
        if got.as_bytes() != want {
            return Err(format!(
                "{name} is {got:?}, the data says {:?}",
                lossy(want)
            ));
        }
    }
    components_slice_the_href(&url)?;
    // ada: the "path" of the to_string text is the pathname (:431-448).
    let text = url.to_string();
    let doc = json::parse(text.as_bytes())
        .map_err(|e| format!("the to_string text is not JSON ({e}):\n{text}"))?;
    let Some(path) = doc.get("path").and_then(Json::as_units) else {
        return Err(format!(
            "the to_string text has no \"path\" string:\n{text}"
        ));
    };
    if utf8(path) != want.pathname {
        return Err(format!(
            "the to_string \"path\" is not the pathname:\n{text}"
        ));
    }
    // ep9: the href parses again to itself.
    match parse(url.as_bytes(), None) {
        Ok(again) if again.href() == url.href() => Ok(()),
        Ok(again) => Err(format!(
            "the href {:?} parses again to {:?}",
            url.href(),
            again.href()
        )),
        Err(_) => Err(format!("the href {:?} does not parse again", url.href())),
    }
}

/// ada's test `verify_dns_length` (`tests/wpt_url_tests.cpp:463-496`) on
/// `verifydnslength_tests.json`: each input parses, and `has_valid_domain` is false exactly in
/// the cases that say `"failure": true` (ada runs it on `ada::url`; the one URL type has the
/// same function, `url_aggregator.cpp:1117-1129`).
#[test]
fn verify_dns_length() {
    const FILE: &str = "verifydnslength_tests.json";
    let Some(dir) = wpt_dir("verify_dns_length") else {
        return;
    };
    let mut cases = 0;
    for (index, item) in read_array(&dir, FILE).iter().enumerate() {
        if let Json::String(_) = item {
            continue; // a comment line
        }
        let input = item
            .get("input")
            .and_then(Json::as_units)
            .map(utf8)
            .unwrap_or_else(|| panic!("{FILE} #{index}: no input"));
        let failure = item
            .get("failure")
            .and_then(Json::as_bool)
            .unwrap_or_else(|| panic!("{FILE} #{index}: no failure bool"));
        let shown = String::from_utf8_lossy(&input);
        let url = parse(&input, None)
            .unwrap_or_else(|_| panic!("{FILE} #{index}: {shown:?} does not parse"));
        assert_eq!(
            !url.has_valid_domain(),
            failure,
            "{FILE} #{index}: {shown:?}"
        );
        cases += 1;
    }
    assert_eq!(cases, 17, "{FILE}: the case count at the pin");
    println!("{FILE}: {cases} cases, all pass");
}

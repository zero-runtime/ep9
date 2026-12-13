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
//!  skipped         a case that expects a success, whose parse that failed (of the base or
//!                  of the input) reached the IDNA step of phase U2 in that call (host.rs
//!                  idna_step): a host whose bytes after percent-decoding hold one at or above
//!                  0x80 (R38 section 9.6), which fails until U2. The can_parse check and the
//!                  check of a case that expects a failure always run
//! ```
//!
//! Each file must have the case count of the pin (module `support`, `URLTESTDATA_FILES`) and
//! the 2 IDNA counts of the pin (`IDNA_COUNTS`: the skipped cases, and the checked cases whose
//! parse reached the IDNA step); the counts are printed per file. Every failure is listed
//! before the test fails.

use super::json::{self, Json};
use super::{Case, Expected, URLTESTDATA_FILES, read_array, urltestdata_cases, utf8, wpt_dir};
use crate::host::idna_step;
use crate::{OMITTED, ParseError, Url, can_parse, parse};

/// The IDNA counts of each urltestdata file at the pin, in the order of `URLTESTDATA_FILES`:
/// the cases skipped (they expect a success that the IDNA step of U2 blocks), and the cases
/// checked whose parse reached that step (they expect a failure). A count that moves is a new
/// pin or a change of the host boundary (say, a byte of another component that reaches the
/// host parser); U2 makes the first count 0.
const IDNA_COUNTS: [(&str, usize, usize); 4] = [
    ("urltestdata.json", 13, 19),
    ("urltestdata-javascript-only.json", 0, 0),
    ("ada_extra_urltestdata.json", 1, 0),
    ("ada_long_urltestdata.json", 1, 0),
];

/// The counts of one file.
#[derive(Default)]
struct Tally {
    cases: usize,
    pass: usize,
    /// Of the passes, those whose parse reached the IDNA step of U2 (a case that expects a
    /// failure: all its checks ran).
    pass_idna: usize,
    /// The cases that expect a success that the IDNA step of U2 blocks.
    skipped: usize,
    fail: usize,
}

impl Tally {
    fn add(&mut self, other: &Tally) {
        self.cases += other.cases;
        self.pass += other.pass;
        self.pass_idna += other.pass_idna;
        self.skipped += other.skipped;
        self.fail += other.fail;
    }

    fn line(&self, name: &str) -> String {
        format!(
            "{name}: {} cases: {} pass ({} of them reach the IDNA step of U2 and expect a \
             failure), {} skipped (IDNA, phase U2: an expected success whose host has a byte at \
             or above 0x80 after percent-decoding), {} fail",
            self.cases, self.pass, self.pass_idna, self.skipped, self.fail
        )
    }
}

/// How a case ended when no check failed.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Outcome {
    /// Every check ran and passed; `idna`: a parse of the case reached the IDNA step of U2.
    Pass { idna: bool },
    /// The case expects a success, and the parse that failed (of the base or of the input)
    /// reached the IDNA step of U2 in that call; the can_parse check ran and passed.
    BlockedByIdna,
}

/// `parse(input, base)`, and whether that call reached the IDNA step of U2.
fn parse_idna(input: &[u8], base: Option<&Url>) -> (Result<Url, ParseError>, bool) {
    idna_step::take();
    let got = parse(input, base);
    (got, idna_step::take() > 0)
}

#[test]
fn urltestdata() {
    let Some(dir) = wpt_dir("urltestdata") else {
        return;
    };
    let mut failures = Vec::new();
    let mut total = Tally::default();
    for ((file, count), (idna_file, skipped, pass_idna)) in
        URLTESTDATA_FILES.into_iter().zip(IDNA_COUNTS)
    {
        assert_eq!(file, idna_file, "IDNA_COUNTS follows URLTESTDATA_FILES");
        let cases = urltestdata_cases(&dir, file);
        assert_eq!(cases.len(), count, "{file}: the case count at the pin");
        let mut tally = Tally {
            cases: cases.len(),
            ..Tally::default()
        };
        for case in &cases {
            match run(case) {
                Ok(Outcome::Pass { idna }) => {
                    tally.pass += 1;
                    tally.pass_idna += usize::from(idna);
                }
                Ok(Outcome::BlockedByIdna) => tally.skipped += 1,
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
        if (tally.skipped, tally.pass_idna) != (skipped, pass_idna) {
            failures.push(format!(
                "{file}: {} skipped and {} checked cases reach the IDNA step; the pin says {skipped} \
                 and {pass_idna} (IDNA_COUNTS)",
                tally.skipped, tally.pass_idna
            ));
        }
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

/// The skip rule on cases made here (no data folder needed): a case that expects a failure is
/// checked when its parse, or its base's, reaches the IDNA step of U2; only an expected success
/// that the step blocks in the parse that failed is skipped. A non-ASCII byte outside the host
/// does not reach the step.
#[test]
fn idna_skip_rule() {
    let case = |input: &str, base: Option<&str>, failure: bool| Case {
        index: 0,
        input: input.as_bytes().to_vec(),
        base: base.map(|b| b.as_bytes().to_vec()),
        failure,
        expected: (!failure).then(|| Expected {
            href: input.as_bytes().to_vec(),
            protocol: Vec::new(),
            username: Vec::new(),
            password: Vec::new(),
            host: Vec::new(),
            hostname: Vec::new(),
            port: Vec::new(),
            pathname: Vec::new(),
            search: Vec::new(),
            hash: Vec::new(),
        }),
    };
    let idna_host = "http://\u{e9}.example/";
    let pass_idna = Ok(Outcome::Pass { idna: true });
    for (input, base, failure, want) in [
        (idna_host, None, true, pass_idna.clone()),
        (idna_host, None, false, Ok(Outcome::BlockedByIdna)),
        (
            idna_host,
            Some("http://example.com/"),
            false,
            Ok(Outcome::BlockedByIdna),
        ),
        ("/x", Some(idna_host), true, pass_idna.clone()),
        ("/x", Some(idna_host), false, Ok(Outcome::BlockedByIdna)),
        (
            "http://example.com/",
            None,
            true,
            Err("parses to \"http://example.com/\"; the case expects a failure".to_string()),
        ),
        (
            "http://example.com/\u{e9}",
            None,
            true,
            Err("parses to \"http://example.com/%C3%A9\"; the case expects a failure".to_string()),
        ),
    ] {
        assert_eq!(
            run(&case(input, base, failure)),
            want,
            "{input:?} {base:?} {failure}"
        );
    }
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
fn run(case: &Case) -> Result<Outcome, String> {
    let lossy = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    let can = can_parse(&case.input, case.base.as_deref());
    let (base, base_idna) = match &case.base {
        None => (None, false),
        Some(text) => match parse_idna(text, None) {
            (Ok(url), idna) => (Some(url), idna),
            (Err(_), idna) => {
                if can {
                    return Err("can_parse is true, and the base does not parse".into());
                }
                return if case.failure {
                    // ada: the failure was expected, so `continue` (:365-377).
                    Ok(Outcome::Pass { idna })
                } else if idna {
                    Ok(Outcome::BlockedByIdna)
                } else {
                    Err(format!("the base {:?} does not parse", lossy(text)))
                };
            }
        },
    };
    let (got, input_idna) = parse_idna(&case.input, base.as_ref());
    let idna = base_idna || input_idna;
    if can != got.is_ok() {
        return Err(format!("can_parse is {can}, parse is {}", got.is_ok()));
    }
    if case.failure {
        return match got {
            Err(_) => Ok(Outcome::Pass { idna }),
            Ok(url) => Err(format!(
                "parses to {:?}; the case expects a failure",
                url.href()
            )),
        };
    }
    let url = match got {
        Ok(url) => url,
        Err(_) if input_idna => return Ok(Outcome::BlockedByIdna),
        Err(_) => return Err("does not parse".into()),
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
        Ok(again) if again.href() == url.href() => Ok(Outcome::Pass { idna }),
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

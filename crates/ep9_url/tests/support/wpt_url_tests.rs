// Ported for ep9 from ada-url tests/wpt_url_tests.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url tests/url_components.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! L1: ada's WPT data tests of `tests/wpt_url_tests.cpp` that need no IDNA data file (R38
//! section 9.2), on the one URL type (R38 D-2): `urltestdata_encoding` (`:338-461`) on the
//! urltestdata files, with 2 checks that ada's test does not have and the offset checks of
//! ada's `tests/url_components.cpp`; `setters_tests_encoding` (`:151-262`, phase U3) on the 2
//! setter files; and `verify_dns_length` (`:463-496`). The IDNA tests of the file
//! (`idna_test_v2_to_ascii`, `toascii_encoding`) are in `tests/idna/` (U2). The inputs, the
//! bases and the setter values come through the JSON reader as UTF-16 units and then
//! `transcode::utf16_to_utf8_lossy`, as a JS string reaches the parser.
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
//!                  href into the getters (ada's tests/url_components.cpp, there on ada::url);
//!                  origin() equals the data when the case has the key (:425-430)
//!   ep9 checks     can_parse(input, base) equals the parses succeeding; the href of a
//!                  success parses again to itself
//! ```
//!
//! Each file must have the case count of the pin (module `support`, `URLTESTDATA_FILES`); the
//! counts are printed per file. Every case runs: a host with a byte at or above 0x80 after
//! percent-decoding goes through the IDNA step (U2; until U2 the U1c run skipped the 15 such
//! cases that expect a success). Every failure is listed before the test fails.
//!
//! ```text
//!  per setter case (setters_tests.json, ada_extra_setters_tests.json; each category)
//!   parse(href)    it fails: a failure of the case
//!   the setter of the category with new_value (href: set_href, which must give true)
//!   checks         validate(); a setter that gives false leaves the URL equal to its clone
//!                  (R38 rule P-2); every getter that "expected" names equals the data (WPT's
//!                  url-setters.any.js; ada checks the getter of the category only); ep9: the
//!                  href parses again to itself
//! ```
//!
//! Each setter file must have the case count of the pin (`SETTERS_FILES`). Every case runs
//! (U3 pass 1, before the IDNA step of U2, skipped the 3 cases whose host needs domain to
//! ASCII).

use super::json::{self, Json};
use super::{Case, URLTESTDATA_FILES, read_array, read_json, urltestdata_cases, utf8, wpt_dir};
use crate::{OMITTED, Url, can_parse, parse};

#[test]
fn urltestdata() {
    let Some(dir) = wpt_dir("urltestdata") else {
        return;
    };
    let mut failures = Vec::new();
    let (mut all_cases, mut all_pass) = (0, 0);
    for (file, count) in URLTESTDATA_FILES {
        let cases = urltestdata_cases(&dir, file);
        assert_eq!(cases.len(), count, "{file}: the case count at the pin");
        let mut pass = 0;
        for case in &cases {
            match run(case) {
                Ok(()) => pass += 1,
                Err(why) => failures.push(format!(
                    "{file} #{} {:?}: {why}",
                    case.index,
                    String::from_utf8_lossy(&case.input)
                )),
            }
        }
        println!(
            "{file}: {} cases: {pass} pass, {} fail",
            cases.len(),
            cases.len() - pass
        );
        all_cases += cases.len();
        all_pass += pass;
    }
    println!(
        "urltestdata, all {} files: {all_cases} cases: {all_pass} pass, {} fail",
        URLTESTDATA_FILES.len(),
        all_cases - all_pass
    );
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
    let can = can_parse(&case.input, case.base.as_deref());
    let base = match &case.base {
        None => None,
        Some(text) => match parse(text, None) {
            Ok(url) => Some(url),
            Err(_) => {
                if can {
                    return Err("can_parse is true, and the base does not parse".into());
                }
                return if case.failure {
                    // ada: the failure was expected, so `continue` (:365-377).
                    Ok(())
                } else {
                    Err(format!("the base {:?} does not parse", lossy(text)))
                };
            }
        },
    };
    let got = parse(&case.input, base.as_ref());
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
    // ada: the origin, when the case has the key (:425-430).
    if let Some(origin) = &case.origin {
        let got = url.origin();
        if got.as_bytes() != origin.as_slice() {
            return Err(format!(
                "origin is {got:?}, the data says {:?}",
                lossy(origin)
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

/// The setter files of the pin (R38 section 9.2: 284 WPT cases and ada's 18), with their case
/// counts (the objects of all categories).
const SETTERS_FILES: [(&str, usize); 2] = [
    ("setters_tests.json", 284),
    ("ada_extra_setters_tests.json", 18),
];

/// One case of a setter file.
struct SetterCase {
    /// The category: the name of the setter (`protocol` .. `hash`, `href`).
    category: String,
    /// The index of the case in its category's array.
    index: usize,
    /// The URL before the call, as UTF-8.
    href: Vec<u8>,
    /// The value given to the setter, as UTF-8.
    new_value: Vec<u8>,
    /// The getters that the case names and their values after the call, as UTF-8.
    expected: Vec<(String, Vec<u8>)>,
}

/// The cases of one setter file of `dir`, in file order: an object of category arrays (the
/// `comment` member is not a category).
fn setter_cases(dir: &std::path::Path, file: &str) -> Vec<SetterCase> {
    let Json::Object(categories) = read_json(dir, file) else {
        panic!("{file}: not an object");
    };
    let mut cases = Vec::new();
    for (key, value) in &categories {
        let category = String::from_utf16_lossy(key);
        if category == "comment" {
            continue;
        }
        let items = value
            .as_array()
            .unwrap_or_else(|| panic!("{file} {category}: not an array"));
        for (index, item) in items.iter().enumerate() {
            let text = |key: &str| {
                item.get(key)
                    .and_then(Json::as_units)
                    .map(utf8)
                    .unwrap_or_else(|| panic!("{file} {category} #{index}: no {key} string"))
            };
            let Some(Json::Object(members)) = item.get("expected") else {
                panic!("{file} {category} #{index}: no expected object");
            };
            let expected = members
                .iter()
                .map(|(k, v)| {
                    let units = v.as_units().unwrap_or_else(|| {
                        panic!("{file} {category} #{index}: an expected value is not a string")
                    });
                    (String::from_utf16_lossy(k), utf8(units))
                })
                .collect();
            cases.push(SetterCase {
                category: category.clone(),
                index,
                href: text("href"),
                new_value: text("new_value"),
                expected,
            });
        }
    }
    cases
}

/// The getter of the URL Standard named `name`, or `None` for a name that is not one.
fn getter<'u>(url: &'u Url, name: &str) -> Option<&'u str> {
    Some(match name {
        "href" => url.href(),
        "protocol" => url.protocol(),
        "username" => url.username(),
        "password" => url.password(),
        "host" => url.host(),
        "hostname" => url.hostname(),
        "port" => url.port(),
        "pathname" => url.pathname(),
        "search" => url.search(),
        "hash" => url.hash(),
        _ => return None,
    })
}

/// The checks of a setter case after its call (module docs). `returned` is the result of the
/// setter (`None` for `set_search` and `set_hash`, which give nothing).
fn check_setter(
    case: &SetterCase,
    url: &Url,
    before: &Url,
    returned: Option<bool>,
) -> Result<(), String> {
    let lossy = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    if !url.validate() {
        return Err(format!("validate() is false:\n{}", url.to_diagram()));
    }
    if returned == Some(false) && url != before {
        return Err(format!(
            "the setter gives false and the URL changed: {:?} -> {:?}",
            before.href(),
            url.href()
        ));
    }
    if case.category == "href" && returned != Some(true) {
        return Err("set_href gives false".into());
    }
    for (name, want) in &case.expected {
        let got = getter(url, name).ok_or_else(|| format!("no getter {name:?}"))?;
        if got.as_bytes() != want.as_slice() {
            return Err(format!(
                "{name} is {got:?}, the data says {:?} (the setter gives {returned:?})",
                lossy(want)
            ));
        }
    }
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

/// One setter case (module docs): `Err` names the first check that failed.
fn run_setter(case: &SetterCase) -> Result<(), String> {
    let Ok(mut url) = parse(&case.href, None) else {
        return Err("the href does not parse".into());
    };
    let before = url.clone();
    let value = case.new_value.as_slice();
    let returned = match case.category.as_str() {
        "protocol" => Some(url.set_protocol(value)),
        "username" => Some(url.set_username(value)),
        "password" => Some(url.set_password(value)),
        "host" => Some(url.set_host(value)),
        "hostname" => Some(url.set_hostname(value)),
        "port" => Some(url.set_port(value)),
        "pathname" => Some(url.set_pathname(value)),
        "search" => {
            url.set_search(value);
            None
        }
        "hash" => {
            url.set_hash(value);
            None
        }
        "href" => Some(url.set_href(value)),
        other => return Err(format!("the category {other:?} is not a setter")),
    };
    check_setter(case, &url, &before, returned)
}

/// ada's test `setters_tests_encoding` (`tests/wpt_url_tests.cpp:151-262`, on `ada::url` and
/// `url_aggregator`; here the one URL type) on `setters_tests.json` and
/// `ada_extra_setters_tests.json`, with every expected getter checked (module docs).
#[test]
fn setters_tests() {
    let Some(dir) = wpt_dir("setters_tests") else {
        return;
    };
    let mut failures = Vec::new();
    for (file, count) in SETTERS_FILES {
        let cases = setter_cases(&dir, file);
        assert_eq!(cases.len(), count, "{file}: the case count at the pin");
        let mut pass = 0;
        for case in &cases {
            match run_setter(case) {
                Ok(()) => pass += 1,
                Err(why) => failures.push(format!(
                    "{file} {} #{} {:?} <- {:?}: {why}",
                    case.category,
                    case.index,
                    String::from_utf8_lossy(&case.href),
                    String::from_utf8_lossy(&case.new_value)
                )),
            }
        }
        println!(
            "{file}: {} cases: {pass} pass, {} fail",
            cases.len(),
            cases.len() - pass
        );
    }
    assert!(
        failures.is_empty(),
        "{} setters_tests failure(s):\n{}",
        failures.len(),
        failures.join("\n")
    );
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

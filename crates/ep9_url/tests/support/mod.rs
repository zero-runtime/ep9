// ep9 code, not ported from ada-url (R38 section 9: the L1 data tests and the seeded test).

//! The L1 data tests (R38 sections 9.1 and 9.2) and the seeded mutation test (L3, section 9.5)
//! of phase U1c, on the WPT data of the git-ignored checkout `third_party/ada-url/tests/wpt`
//! (`scripts/sync-ada-url.sh`; no data file is copied into the repo).
//!
//! ```text
//!  json.rs           the JSON reader: strings as UTF-16 units (a lone surrogate survives);
//!                    the IDNA data tests of phase U2 (`tests/idna`) use this module too
//!  wpt_url_tests.rs  urltestdata.json, urltestdata-javascript-only.json and ada's 2 extra
//!                    files: href, the 9 getters and the origin, or the failure (every case).
//!                    setters_tests.json and ada's extra file (U3): each setter, then every
//!                    expected getter (every case). verifydnslength_tests.json:
//!                    has_valid_domain
//!  mutation.rs       200,000 inputs mutated from the WPT inputs with a fixed seed; 100,000
//!                    setter chains with the checks of the fuzz target url_setters (U3)
//!  fast_paths.rs     fast = general (U5a): every L1 data string, seeded inputs and ada's
//!                    simple_absolute_fuzz and roller through each fast path and the general
//!                    parser; the can_parse fronts against the validation-only parse
//!  simd_twin.rs      part 3 of the SIMD twin test (U5b): every L1 data string through every
//!                    SIMD body against its scalar twin
//!  pattern_syntax.rs the U6a goldens: ada's token lists, part lists and constructor string
//!                    results for the pattern strings of urlpatterntestdata.json and a list of
//!                    extra strings (pattern_syntax.golden); the seeded mutation test of the
//!                    URLPattern tokenizer and parsers
//!  pattern_compile.rs the U6b goldens: ada's URLPattern components (type, pattern string,
//!                    group names, regex source), exec and test with a fake regex engine, the
//!                    canonicalizers and "process a URLPatternInit", for the cases of
//!                    urlpatterntestdata.json and extra lists (pattern_compile.golden)
//! ```
//!
//! **Why these are crate unit tests.** `src/lib.rs` compiles this folder into the crate's unit
//! tests (`#[cfg(test)]` and `#[path]`), not as an integration test: the IDNA data tests of
//! `tests/idna` (unit tests of `src/idna/mod.rs`, which read crate-private steps) share the JSON
//! reader of this folder. (In U1c the skip rule of the urltestdata run also read a test-only
//! count in `src/host.rs`; U2 removed it with the IDNA boundary it counted.) The tests here call
//! only the public API (`parse`, `parse_with`, `can_parse`, `can_parse_with`, the getters, the
//! setters, `origin`, `href_from_file`, `validate`) and the public `transcode`, but for
//! `fast_paths.rs`, `simd_twin.rs`, `pattern_syntax.rs` and `pattern_compile.rs`: they compare
//! the crate-private fast paths with the general parser alone, the crate-private SIMD bodies
//! with their scalar twins, and the crate-private URLPattern layers (the syntax of U6a; the
//! components, canonicalizers and process of U6b) with ada, which no public item gives (their
//! module docs). Cargo builds no
//! integration test from a subfolder of `tests/` with no `main.rs`, so this folder is built
//! once.
//!
//! **A missing data folder.** A local run without the checkout prints a skip line. CI syncs the
//! checkout and sets `EP9_URL_REQUIRE_ADA=1`: there a missing folder or file fails (the form of
//! `tests/port_map.rs`).

use std::path::{Path, PathBuf};

use crate::transcode;

mod fast_paths;
pub(crate) mod json;
mod mutation;
mod pattern_compile;
mod pattern_syntax;
mod simd_twin;
mod wpt_url_tests;

/// The urltestdata files of the pin, with their case counts (the objects of the array): the 2
/// WPT files that `url-constructor.any.js` reads, and ada's 2 extra files in the same form
/// (R38 section 9.2). A count that differs is a reader bug or a new pin (route ADA-BUMP).
const URLTESTDATA_FILES: [(&str, usize); 4] = [
    ("urltestdata.json", 904),
    ("urltestdata-javascript-only.json", 2),
    ("ada_extra_urltestdata.json", 28),
    ("ada_long_urltestdata.json", 1),
];

/// The data folder, or `None` after a skip line when it is not there and
/// `EP9_URL_REQUIRE_ADA` is not `1` (then it panics).
fn wpt_dir(test: &str) -> Option<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../third_party/ada-url/tests/wpt");
    if dir.is_dir() {
        return Some(dir);
    }
    let required = std::env::var("EP9_URL_REQUIRE_ADA").is_ok_and(|v| v == "1");
    assert!(
        !required,
        "EP9_URL_REQUIRE_ADA=1 and no third_party/ada-url/tests/wpt: run scripts/sync-ada-url.sh"
    );
    println!("{test}: skipped (no third_party/ada-url/tests/wpt; scripts/sync-ada-url.sh)");
    None
}

/// UTF-16 units as the parser's UTF-8 input: `transcode::utf16_to_utf8_lossy`, the path of a
/// JS string (R38 section 5.1).
fn utf8(units: &[u16]) -> Vec<u8> {
    let mut out = Vec::new();
    transcode::utf16_to_utf8_lossy(units, &mut out);
    out
}

/// The values a case expects of a URL that parses (the WPT names), as UTF-8.
#[derive(Debug)]
struct Expected {
    href: Vec<u8>,
    protocol: Vec<u8>,
    username: Vec<u8>,
    password: Vec<u8>,
    host: Vec<u8>,
    hostname: Vec<u8>,
    port: Vec<u8>,
    pathname: Vec<u8>,
    search: Vec<u8>,
    hash: Vec<u8>,
}

/// One case of a urltestdata file. `relativeTo`, `searchParams` and `comment` are not read.
#[derive(Debug)]
struct Case {
    /// The index of the object in the file's array (comments count too).
    index: usize,
    /// The input, as UTF-8 (through `transcode::utf16_to_utf8_lossy`).
    input: Vec<u8>,
    /// The base, when the case has one that is a string (null or no key: none).
    base: Option<Vec<u8>>,
    /// `"failure": true`.
    failure: bool,
    /// The values a success has; `None` when the case has no href (a failure case).
    expected: Option<Expected>,
    /// The origin of a success, when the case has the key (ada checks it then, as WPT's
    /// `url-origin.any.js`).
    origin: Option<Vec<u8>>,
}

/// The JSON value of the data file `file` of `dir`. Panics on a file that is missing or is not
/// JSON.
fn read_json(dir: &Path, file: &str) -> json::Json {
    let path = dir.join(file);
    let text = std::fs::read(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    json::parse(&text).unwrap_or_else(|e| panic!("{file}: {e}"))
}

/// The JSON array of the data file `file` of `dir`. Panics on a file that is missing or is not
/// a JSON array.
fn read_array(dir: &Path, file: &str) -> Vec<json::Json> {
    match read_json(dir, file) {
        json::Json::Array(items) => items,
        _ => panic!("{file}: not an array"),
    }
}

/// The cases of one urltestdata file of `dir`. Panics on a file that is missing or is not in
/// the urltestdata form.
fn urltestdata_cases(dir: &Path, file: &str) -> Vec<Case> {
    let items = read_array(dir, file);
    let mut cases = Vec::new();
    for (index, item) in items.iter().enumerate() {
        match item {
            json::Json::String(_) => continue, // a comment line
            json::Json::Object(_) => {}
            _ => panic!("{file} #{index}: neither a comment nor an object"),
        }
        let text = |key: &str| item.get(key).and_then(json::Json::as_units).map(utf8);
        let input = text("input").unwrap_or_else(|| panic!("{file} #{index}: no input"));
        let failure = match item.get("failure") {
            None => false,
            Some(v) => v
                .as_bool()
                .unwrap_or_else(|| panic!("{file} #{index}: failure is not a bool")),
        };
        let expected = text("href").map(|href| {
            let field = |key: &str| {
                text(key).unwrap_or_else(|| panic!("{file} #{index}: an href and no {key}"))
            };
            Expected {
                href,
                protocol: field("protocol"),
                username: field("username"),
                password: field("password"),
                host: field("host"),
                hostname: field("hostname"),
                port: field("port"),
                pathname: field("pathname"),
                search: field("search"),
                hash: field("hash"),
            }
        });
        assert!(
            failure || expected.is_some(),
            "{file} #{index}: neither a failure nor an href"
        );
        cases.push(Case {
            index,
            input,
            base: text("base"),
            failure,
            expected,
            origin: text("origin"),
        });
    }
    cases
}

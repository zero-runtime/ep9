//! The sha256 pins of the Unicode files of the IDNA tables (R38 section 6.2) agree in the 3
//! places that name them.
//!
//! ```text
//!  data/fetch-ucd.sh          FILES: "<path> <sha256>", 7 files, base .../Public/<version>
//!       │  = (the 6 inputs)
//!  src/idna/tables.rs         the header block "input (Unicode <version>) sha256"; the version
//!       │  = (the 7 files)
//!  THIRD-PARTY-LICENSE        entry "Unicode Character Database": the tables.rs paragraph; and
//!                             one sha256 per file name in the whole entry (ep9_rx1 pins
//!                             UnicodeData.txt, DerivedCoreProperties.txt and
//!                             DerivedNormalizationProps.txt too)
//! ```
//!
//! So a new generator run from other files (the header changes) must move the fetch pins and
//! the licence lines in the same change. CI's `gen-idna-tables.py --check` ties the header to
//! the files themselves.
use std::collections::BTreeMap;
use std::path::Path;

const FETCH: &str = include_str!("../data/fetch-ucd.sh");
const TABLES: &str = include_str!("../src/idna/tables.rs");

/// The test data file that fetch-ucd.sh fetches beside the 6 inputs of the generator.
const TEST_DATA: &str = "IdnaTestV2.txt";

fn is_sha256(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

/// fetch-ucd.sh: file name -> sha256, and the version of its base URL.
fn fetch_pins() -> (BTreeMap<String, String>, String) {
    let mut pins = BTreeMap::new();
    for line in FETCH.lines() {
        let line = line.trim();
        let Some(body) = line.strip_prefix('"').and_then(|l| l.strip_suffix('"')) else {
            continue;
        };
        let (path, sha) = body.split_once(' ').expect("\"<path> <sha256>\"");
        assert!(is_sha256(sha), "fetch-ucd.sh: {line}");
        let name = path.rsplit('/').next().expect("a file name");
        assert!(
            pins.insert(name.to_string(), sha.to_string()).is_none(),
            "fetch-ucd.sh names {name} twice"
        );
    }
    let base = FETCH
        .lines()
        .find_map(|l| l.strip_prefix("base=https://www.unicode.org/Public/"))
        .expect("fetch-ucd.sh: the base= line");
    (pins, base.trim().to_string())
}

/// The header block of tables.rs: file name -> sha256, and the version it names.
fn table_pins() -> (BTreeMap<String, String>, String) {
    let mut pins = BTreeMap::new();
    let mut version = None;
    let mut inside = false;
    for line in TABLES.lines() {
        let Some(text) = line.strip_prefix("//!") else {
            if inside {
                break;
            }
            continue;
        };
        let text = text.trim();
        if let Some(rest) = text.strip_prefix("input (Unicode ") {
            version = Some(rest.split(')').next().expect("a version").to_string());
            inside = true;
            continue;
        }
        if inside {
            if text.starts_with("```") {
                break;
            }
            let mut fields = text.split_whitespace();
            let (name, sha) = (
                fields.next().expect("a name"),
                fields.next().expect("a sha256"),
            );
            assert!(is_sha256(sha), "tables.rs: {text}");
            pins.insert(name.to_string(), sha.to_string());
        }
    }
    (pins, version.expect("tables.rs: the input block"))
}

/// The Unicode entry of THIRD-PARTY-LICENSE: every "<name> <sha256>" line, and the lines of
/// the paragraph of tables.rs.
fn licence_pins() -> (BTreeMap<String, Vec<String>>, BTreeMap<String, String>) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../THIRD-PARTY-LICENSE");
    let text = std::fs::read_to_string(&path).expect("read THIRD-PARTY-LICENSE");
    let start = text
        .find("\nUnicode Character Database (Unicode-3.0)\n")
        .expect("the Unicode entry");
    let entry = &text[start..];
    let entry = &entry[..entry.find("\nCopyright:").expect("the end of the entry")];
    let mut all: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut ours = BTreeMap::new();
    let mut in_ours = false;
    for line in entry.lines() {
        let t = line.trim();
        // A paragraph starts with its output file: "crates/<crate>/src/<file>.rs (what)".
        let t_body = t.strip_prefix("Derived:").map_or(t, str::trim);
        if t_body.starts_with("crates/") && t_body.contains(".rs (") {
            in_ours = t_body.starts_with("crates/ep9_url/src/idna/tables.rs (");
        }
        let mut fields = t.split_whitespace();
        if let (Some(name), Some(sha), None) = (fields.next(), fields.next(), fields.next())
            && name.ends_with(".txt")
            && is_sha256(sha)
        {
            all.entry(name.to_string())
                .or_default()
                .push(sha.to_string());
            if in_ours {
                ours.insert(name.to_string(), sha.to_string());
            }
        }
    }
    (all, ours)
}

#[test]
fn pins_agree() {
    let (fetch, fetch_version) = fetch_pins();
    let (tables, tables_version) = table_pins();
    let (all, ours) = licence_pins();
    assert_eq!(fetch.len(), 7, "fetch-ucd.sh fetches 7 files");
    assert_eq!(tables.len(), 6, "tables.rs names the 6 inputs");
    assert_eq!(fetch_version, tables_version, "one Unicode version");
    let mut inputs = fetch.clone();
    assert!(
        inputs.remove(TEST_DATA).is_some(),
        "fetch-ucd.sh fetches {TEST_DATA}"
    );
    assert_eq!(
        inputs, tables,
        "the inputs of tables.rs = the pins of fetch-ucd.sh"
    );
    assert_eq!(
        ours, fetch,
        "the tables.rs paragraph of THIRD-PARTY-LICENSE = the pins of fetch-ucd.sh"
    );
    for (name, shas) in &all {
        assert!(
            shas.iter().all(|s| s == &shas[0]),
            "THIRD-PARTY-LICENSE pins {name} to more than one sha256: {shas:?}"
        );
    }
}

#[test]
fn version_matches_the_tables() {
    let (_, version) = fetch_pins();
    let (a, b, c) = ep9_url::idna::UNICODE_VERSION;
    assert_eq!(version, format!("{a}.{b}.{c}"));
}

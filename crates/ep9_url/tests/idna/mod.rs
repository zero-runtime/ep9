// ep9 code, not ported from ada-url (R38 section 9.2: the IDNA data tests of phase U2).

//! The L1 data tests of the IDNA step (R38 section 9.2, phase U2), on data files that are not in
//! the repo:
//!
//! ```text
//!  idna_test_v2.rs      IdnaTestV2.json (Unicode 17, the node-test pin, node v24.22.1; and the
//!                       Unicode 18 file of ada v4.1.1, whose 7 successes with a code point that
//!                       Unicode 17 does not assign must fail: named, counted) and
//!                       IdnaTestV2-removed.json, in 2 forms:
//!                         direct  ada's test idna_test_v2_to_ascii (tests/wpt_url_tests.cpp:
//!                                 73-107): the host parser's to_ascii (unicode::to_ascii)
//!                         WPT     IdnaTestV2.any.js: parse("https://" + input + "/x")
//!  toascii.rs           toascii.json: ada's test toascii_encoding and toascii.window.js, each
//!                       with its URL rows and its host and hostname setter rows (U3)
//!  idna_test_v2_txt.rs  IdnaTestV2.txt at Unicode 17.0.0 (oracle 2): the B1-B6 and C1, C2
//!                       lines that the JSON files do not have; idna::to_ascii and to_unicode
//!                       (to_unicode on the expected ToASCII output, and on an ASCII source as
//!                       it is: ada's answer, where the file gives it)
//! ```
//!
//! **Why these are crate unit tests.** `src/idna/mod.rs` compiles this folder into the crate's
//! unit tests (`#[cfg(test)]` and `#[path]`): the direct form calls the host parser's
//! `to_ascii` (crate-private, the steps around the IDNA step in ada's `unicode::to_ascii`), and
//! the rule of the Unicode 18 file reads the Bidi_Class table. Cargo builds no integration test
//! from a subfolder of `tests/` with no `main.rs`.
//!
//! **The JSON reader** is the module `json` of the U1c data tests (`tests/support/json.rs`,
//! compiled once, in `tests/support/mod.rs`): strings as UTF-16 units, so the escape `\uD800`
//! survives; the inputs go through `transcode::utf16_to_utf8_lossy`, as a JS string reaches
//! the parser.
//!
//! **Missing data.** A local run without a file prints a skip line. With `EP9_URL_REQUIRE_ADA=1`
//! (CI) a missing ada checkout file or a missing `IdnaTestV2.txt` (`EP9_URL_UCD_DIR`, filled by
//! `data/fetch-ucd.sh`) fails; the node-test pin file is read when the checkout is there (the
//! pin has no sync script yet: route NODE-TEST-PIN).

use std::path::{Path, PathBuf};

use crate::l1::json;
use crate::transcode;

mod idna_test_v2;
mod idna_test_v2_txt;
mod toascii;

/// Whether CI asks for every data file (`EP9_URL_REQUIRE_ADA=1`).
fn required() -> bool {
    std::env::var("EP9_URL_REQUIRE_ADA").is_ok_and(|v| v == "1")
}

/// The repo root.
fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The file `path`, or `None` after a skip line for `test` when it is not there; with
/// `must` it panics instead.
fn data_file(test: &str, path: &Path, must: bool, how: &str) -> Option<Vec<u8>> {
    match std::fs::read(path) {
        Ok(bytes) => Some(bytes),
        Err(e) => {
            assert!(!must, "{test}: read {}: {e} ({how})", path.display());
            println!("{test}: skipped (no {}; {how})", path.display());
            None
        }
    }
}

/// UTF-16 units as UTF-8: `transcode::utf16_to_utf8_lossy` (a lone surrogate becomes U+FFFD),
/// the path of a JS string (R38 section 5.1).
fn utf8(units: &[u16]) -> Vec<u8> {
    let mut out = Vec::new();
    transcode::utf16_to_utf8_lossy(units, &mut out);
    out
}

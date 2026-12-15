//! The URL parser of ep9_url (R38 section 9.5; phase U1c): `ep9_url::parse_with` and
//! `can_parse_with`, the mirror of ada-url's `fuzz/parse.cc` (its parse part: the ada::url
//! type, the setters, get_origin, href_from_file and url_search_params are not in the port or
//! not yet: R38 D-2, U3) and of the parse part of `fuzz/max_length.cc` (a length limit). No
//! ada code is copied. Not in FUZZ_SMOKE: CI builds it and replays its seeds (`-runs=0`); it
//! joins FUZZ_SMOKE only after its first clean mutation run (route URL-FUZZ-FIRST).
//!
//! ```text
//! input: byte 0 = flags, then (bit 1) bytes 1-2 = the limit (u16 LE), then the text
//!   bit 0: the text is `input NUL base` (no NUL: no base); else all of it is the input
//!   bit 1: a length limit (Options::max_input_length); else the default (u32::MAX)
//!   bit 2: chain: the base text is parsed again against the result of input + base
//! parses, each with the limit: the input alone; the input against the base; the input
//! against a fixed base (https://example.com/a/b/c?query#hash); the chain
//! each parse: can_parse_with(input, base text) equals the parses succeeding (the base first)
//! each URL:   the href is ASCII (I-1); validate() (I-2); the href fits the limit and the Url
//!             keeps it; the getters rebuild the href; the href parses again (same limit) to
//!             the same href; to_string, to_diagram, components and the has_* tests run
//! crash = a panic or an abort anywhere, or a URL that breaks a rule above
//! ```
//!
//! The same checks run on 200,000 seeded inputs in the crate's tests
//! (`crates/ep9_url/tests/support/mutation.rs`), so a false report shows there first. A report
//! of "parses again to the same href" is first run on ada C++ v4.1.1 (R38 section 9.5, the
//! triage of the 2 checks): the same result there keeps the port and weakens the check.
#![no_main]

use ep9_url::{Options, Url, can_parse_with, parse_with};
use libfuzzer_sys::fuzz_target;

/// The fixed base of ada's parse.cc ("known-good base URL with fuzzed relative input").
const KNOWN_BASE: &[u8] = b"https://example.com/a/b/c?query#hash";

fuzz_target!(|data: &[u8]| {
    let Some((&flags, rest)) = data.split_first() else {
        return;
    };
    let (options, rest) = if flags & 2 != 0 {
        let Some((limit, rest)) = rest.split_first_chunk::<2>() else {
            return;
        };
        let max_input_length = u32::from(u16::from_le_bytes(*limit));
        (Options { max_input_length }, rest)
    } else {
        (Options::default(), rest)
    };
    let (input, base) = match rest.iter().position(|&b| b == 0) {
        Some(nul) if flags & 1 != 0 => (&rest[..nul], Some(&rest[nul + 1..])),
        _ => (rest, None),
    };

    check(input, None, &options);
    if let Some(base) = base {
        let level1 = check(input, Some(base), &options);
        if let (Some(level1), true) = (level1, flags & 4 != 0) {
            if let Ok(level2) = parse_with(base, Some(&level1), &options) {
                invariants(&level2, &options);
            }
        }
    }
    check(input, Some(KNOWN_BASE), &options);
});

/// One parse of `input` against the base text `base`, with its can_parse twin; the URL, when
/// it parses, after its invariants.
fn check(input: &[u8], base: Option<&[u8]>, options: &Options) -> Option<Url> {
    let base_url = match base {
        None => None,
        Some(text) => match parse_with(text, None, options) {
            Ok(url) => {
                invariants(&url, options);
                Some(url)
            }
            Err(_) => {
                assert!(
                    !can_parse_with(input, base, options),
                    "can_parse is true, and the base does not parse"
                );
                return None;
            }
        },
    };
    let got = parse_with(input, base_url.as_ref(), options);
    assert_eq!(
        can_parse_with(input, base, options),
        got.is_ok(),
        "can_parse and parse differ"
    );
    let url = got.ok()?;
    invariants(&url, options);
    Some(url)
}

/// The rules every URL keeps (module docs).
fn invariants(url: &Url, options: &Options) {
    let href = url.as_bytes();
    assert!(href.is_ascii(), "the href is not ASCII (I-1)");
    assert!(url.validate(), "validate() is false (I-2)");
    assert!(
        href.len() as u64 <= u64::from(options.max_input_length),
        "the href passes the limit"
    );
    assert_eq!(url.max_input_length(), options.max_input_length);
    assert!(
        rebuild(url) == url.href(),
        "the getters do not rebuild the href"
    );
    match parse_with(href, None, options) {
        Ok(again) => assert!(
            again.href() == url.href(),
            "the href parses again to another href"
        ),
        Err(_) => panic!("the href does not parse again"),
    }
    // ada's exercise_aggregator_predicates: each must run without a panic.
    let _ = (
        url.to_string(),
        url.to_diagram(),
        format!("{url:?}"),
        url.components(),
    );
    let _ = (
        url.has_valid_domain(),
        url.has_empty_hostname(),
        url.has_port(),
    );
    let _ = (url.has_non_empty_username(), url.has_non_empty_password());
    let _ = (url.scheme_type(), url.port());
}

/// The href rebuilt from the getters and the `has_*` tests by the URL serializer of the URL
/// Standard (the same function as the seeded test's): scheme, `//` and the credentials and
/// host when there is a host, `/.` for a path that starts with `//` and has no host (not
/// opaque), the path, the query and the fragment (an empty one keeps its `?` or `#`).
fn rebuild(url: &Url) -> String {
    let mut s = String::from(url.protocol());
    if url.has_hostname() {
        s.push_str("//");
        if url.has_credentials() {
            s.push_str(url.username());
            if url.has_password() {
                s.push(':');
                s.push_str(url.password());
            }
            s.push('@');
        }
        s.push_str(url.host());
    } else if !url.has_opaque_path() && url.pathname().starts_with("//") {
        s.push_str("/.");
    }
    s.push_str(url.pathname());
    if url.has_search() {
        s.push_str(if url.search().is_empty() {
            "?"
        } else {
            url.search()
        });
    }
    if url.has_hash() {
        s.push_str(if url.hash().is_empty() {
            "#"
        } else {
            url.hash()
        });
    }
    s
}

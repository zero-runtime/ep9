//! `can_parse` of ep9_url with its fast fronts (R38 sections 9.5 and 10.4; phase U5a): a front
//! that decides gives the validation-only parse. The mirror of ada-url's `fuzz/can_parse.cc`:
//! `can_parse` of a source and of the source against a base equals the parses, the empty
//! string, and `can_parse` of an href. ada also compares its 2 URL types; the port has one
//! (R38 D-2), so it compares each front (`try_can_parse_clean_http`,
//! `try_can_parse_absolute_fast`) and `can_parse_with` with the general `can_parse` (the
//! `cfg(fuzzing)` hooks of `Options`). No ada code is copied. Not in FUZZ_SMOKE and not in the
//! fuzz.yml matrix: CI builds it and replays its seeds (`-runs=0`); its mutation runs are
//! month-end only (R38 section 9.5).
//!
//! ```text
//! input: byte 0 = flags, then (bit 0) bytes 1-2 = the limit (u16 LE), then `source NUL base`
//!   (no NUL: no base)
//! checks, each with the default limit and (bit 0) with the limit too:
//!   each front that decides = the general can_parse with no base (with the default limit:
//!     the validation-only parse) = parse succeeding
//!   can_parse_with(source) = the general can_parse = parse succeeding
//!   can_parse_with(source, base) = the general can_parse = the parses succeeding (the base
//!     first)
//!   the empty string: can_parse = parse succeeding
//!   a URL of the source: can_parse of its href is true; its href parses again to itself
//! crash = a panic or an abort anywhere, or a result that breaks a rule above
//! ```
//!
//! The same compares run in the crate's tests (`crates/ep9_url/tests/support/fast_paths.rs`),
//! so a false report shows there first.
#![no_main]

use ep9_url::{Options, can_parse, can_parse_with, parse, parse_with};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Some((&flags, rest)) = data.split_first() else {
        return;
    };
    let (limited, rest) = if flags & 1 != 0 {
        let Some((limit, rest)) = rest.split_first_chunk::<2>() else {
            return;
        };
        let max_input_length = u32::from(u16::from_le_bytes(*limit));
        (Some(Options { max_input_length }), rest)
    } else {
        (None, rest)
    };
    let (source, base) = match rest.iter().position(|&b| b == 0) {
        Some(nul) => (&rest[..nul], Some(&rest[nul + 1..])),
        None => (rest, None),
    };

    // The fronts, with the default limit: each that decides is the validation-only parse.
    let general = Options::default().fuzz_can_parse_general(source, None);
    let parses = parse(source, None);
    assert!(
        general == parses.is_ok(),
        "the general can_parse and parse differ"
    );
    for (front, name) in Options::fuzz_can_parse_fronts(source)
        .into_iter()
        .zip(["try_can_parse_clean_http", "try_can_parse_absolute_fast"])
    {
        if let Some(r) = front {
            assert!(r == general, "{name} and the validation-only parse differ");
        }
    }

    for options in [Some(Options::default()), limited].into_iter().flatten() {
        check(source, None, &options);
        if let Some(base) = base {
            check(source, Some(base), &options);
        }
    }

    let empty = can_parse(b"", None);
    assert!(
        empty == parse(b"", None).is_ok(),
        "can_parse of the empty string"
    );

    if let Ok(url) = parses {
        assert!(
            can_parse(url.as_bytes(), None),
            "can_parse of an href is false"
        );
        match parse(url.as_bytes(), None) {
            Ok(again) => assert!(again.href() == url.href(), "the href is not idempotent"),
            Err(_) => panic!("the href does not parse again"),
        }
    }
});

/// `can_parse_with` = the general `can_parse` = the parses (the base first), with `options`.
fn check(source: &[u8], base: Option<&[u8]>, options: &Options) {
    let can = can_parse_with(source, base, options);
    assert!(
        can == options.fuzz_can_parse_general(source, base),
        "can_parse_with and the general can_parse differ"
    );
    let parses = match base {
        None => parse_with(source, None, options).is_ok(),
        Some(base) => parse_with(base, None, options)
            .and_then(|base| parse_with(source, Some(&base), options))
            .is_ok(),
    };
    assert!(can == parses, "can_parse_with and the parses differ");
}

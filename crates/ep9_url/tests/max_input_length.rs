// Ported for ep9 from ada-url tests/max_input_length.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! The parse and `can_parse` tests of ada's `tests/max_input_length.cpp` (R38 phases U1c and
//! U2, rule P-3). ada sets one process-wide limit (`set_max_input_length(1024)` in `SetUp`);
//! here each call takes [`Options`] with that limit.
//!
//! ```text
//!  ported here                                left for a later phase
//!  get_set_round_trip (as Options)            U3   the 17 setter tests, href_from_file (3)
//!  parse_rejects_overlength                   out  url_search_params (3)
//!  parse_accepts_under_limit
//!  parse_normalized_exceeds_limit
//!  parse_normalized_just_under_limit
//!  parse_query_normalized_exceeds_limit
//!  parse_fragment_normalized_exceeds_limit
//!  can_parse_matches_parse_for_idna_expansion (U2: the host goes through IDNA to grow)
//!  parse_with_base_normalized_exceeds_limit
//! ```

use ep9_url::{Options, can_parse_with, parse_with};

/// ada's `small_limit`: 1 KB, to test the limit without large inputs.
const SMALL_LIMIT: u32 = 1024;

/// The options of ada's `SetUp`.
const SMALL: Options = Options {
    max_input_length: SMALL_LIMIT,
};

#[test]
fn get_set_round_trip() {
    // ada's global limit round-trips; here the Options value, its default (ada's
    // TearDown value), and the limit a URL keeps.
    assert_eq!(SMALL.max_input_length, SMALL_LIMIT);
    assert_eq!(Options::default().max_input_length, u32::MAX);
    let url = parse_with(b"https://example.com/ok", None, &SMALL).unwrap();
    assert_eq!(url.max_input_length(), SMALL_LIMIT);
    assert_eq!(
        ep9_url::parse(b"https://example.com/ok", None)
            .unwrap()
            .max_input_length(),
        u32::MAX
    );
}

#[test]
fn parse_rejects_overlength() {
    let long_url = format!("https://example.com/{}", "a".repeat(SMALL_LIMIT as usize));
    assert!(long_url.len() > SMALL_LIMIT as usize);
    assert!(parse_with(long_url.as_bytes(), None, &SMALL).is_err());
}

#[test]
fn parse_accepts_under_limit() {
    let ok_url = "https://example.com/ok";
    assert!(ok_url.len() <= SMALL_LIMIT as usize);
    assert!(parse_with(ok_url.as_bytes(), None, &SMALL).is_ok());
}

#[test]
fn parse_normalized_exceeds_limit() {
    // Parsing can produce a normalized URL longer than the input. Spaces in paths are
    // percent-encoded to %20, tripling their size. "http://x/" = 9 chars of overhead, + "y" = 1
    // char trailer. With N spaces: normalized = 10 + 3*N bytes > 1024 for N = 339. Input size =
    // 10 + 339 = 349, well under the 1024 limit.
    let input = format!("http://x/{}y", " ".repeat(339));
    assert!(input.len() <= SMALL_LIMIT as usize);
    assert!(parse_with(input.as_bytes(), None, &SMALL).is_err());
    assert!(!can_parse_with(input.as_bytes(), None, &SMALL));
}

#[test]
fn parse_normalized_just_under_limit() {
    // With 337 spaces: normalized = 10 + 337*3 = 1021, under 1024.
    let input = format!("http://x/{}y", " ".repeat(337));
    assert!(input.len() <= SMALL_LIMIT as usize);
    let result = parse_with(input.as_bytes(), None, &SMALL).unwrap();
    assert!(result.href().len() <= SMALL_LIMIT as usize);
}

#[test]
fn parse_query_normalized_exceeds_limit() {
    // A URL that terminates in the query state returns before the end-of-parse length check.
    // file:// takes that slow path, so its expanded query must still be rejected. Normalized =
    // 10 ("file://x/?") + 3*339 spaces + 1 ("y") = 1028 > 1024.
    let input = format!("file://x/?{}y", " ".repeat(339));
    assert!(input.len() <= SMALL_LIMIT as usize);
    assert!(parse_with(input.as_bytes(), None, &SMALL).is_err());
    assert!(!can_parse_with(input.as_bytes(), None, &SMALL));
}

#[test]
fn parse_fragment_normalized_exceeds_limit() {
    // Userinfo forces the slow path, and a URL with no path ended by a fragment returns early
    // after appending the fragment. The expanded fragment must still be rejected. Normalized =
    // 11 ("http://u@x#") + 3*339 spaces + 1 ("y") = 1029 > 1024 (the href has a "/" more).
    let input = format!("http://u@x#{}y", " ".repeat(339));
    assert!(input.len() <= SMALL_LIMIT as usize);
    assert!(parse_with(input.as_bytes(), None, &SMALL).is_err());
    assert!(!can_parse_with(input.as_bytes(), None, &SMALL));
}

#[test]
fn can_parse_matches_parse_for_idna_expansion() {
    // IDNA expands a host by more than the 3x that percent-encoding gives: U+337F is 3 UTF-8
    // bytes and becomes the 17-byte "xn--6oqv20b1zgzxr", so a dotted host keeps 4.5x once the
    // label separator is amortized. 60 labels: input = 5 + 60*3 + 59 + 1 = 245 bytes, well under
    // the limit. Normalized = 5 + 60*17 + 59 + 1 = 1085 bytes > 1024.
    let host = vec!["\u{337f}"; 60].join(".");
    let input = format!("ws://{host}/");
    assert!(input.len() <= SMALL_LIMIT as usize);
    assert!(parse_with(input.as_bytes(), None, &SMALL).is_err());
    assert!(!can_parse_with(input.as_bytes(), None, &SMALL));
    // Not in ada: with no limit the host is the 60 labels (the growth is the IDNA step's).
    let url = ep9_url::parse(input.as_bytes(), None).unwrap();
    assert_eq!(url.hostname(), vec!["xn--6oqv20b1zgzxr"; 60].join("."));
    assert_eq!(url.href().len(), 1085);
}

#[test]
fn parse_with_base_normalized_exceeds_limit() {
    // Relative URL resolution can also produce long normalized URLs: "a" + 339 spaces + "y" ->
    // "http://x/" + "a" + 339*"%20" + "y" = 11 + 1017 = 1028 > 1024.
    let base = parse_with(b"http://x/", None, &SMALL).unwrap();
    let relative_input = format!("a{}y", " ".repeat(339));
    assert!(relative_input.len() <= SMALL_LIMIT as usize);
    assert!(parse_with(relative_input.as_bytes(), Some(&base), &SMALL).is_err());
    assert!(!can_parse_with(
        relative_input.as_bytes(),
        Some(b"http://x/"),
        &SMALL
    ));
}

#[test]
fn can_parse_takes_the_full_parse_near_the_limit() {
    // Not in ada: the 2 paths of can_parse (implementation.cpp:491-536). Under limit / 5 the
    // validation-only parse runs; above it the full parse checks the href length. An input of
    // 205 bytes (above 1024 / 5 = 204, and above 500 / 5) whose href grows past a limit of 500
    // but not past 1024.
    let grows = format!("http://x/{}y", " ".repeat(195));
    assert_eq!(grows.len(), 205);
    // Its href: 9 + 195 * 3 + 1 = 595 bytes.
    let tight = Options {
        max_input_length: 500,
    };
    assert!(parse_with(grows.as_bytes(), None, &tight).is_err());
    assert!(!can_parse_with(grows.as_bytes(), None, &tight));
    assert!(parse_with(grows.as_bytes(), None, &SMALL).is_ok());
    assert!(can_parse_with(grows.as_bytes(), None, &SMALL));
    // The base counts in the sum, and a base over the limit is refused first.
    let long_base = format!("http://x/{}", "b".repeat(1100));
    assert!(!can_parse_with(b"a", Some(long_base.as_bytes()), &SMALL));
    assert!(can_parse_with(
        b"a",
        Some(long_base.as_bytes()),
        &Options::default()
    ));
    // A base that does not parse: false on both paths.
    assert!(!can_parse_with(b"a", Some(b"not a url"), &SMALL));
    assert!(!can_parse_with(
        b"a",
        Some("z".repeat(300).as_bytes()),
        &SMALL
    ));
}

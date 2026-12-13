// Ported for ep9 from ada-url tests/max_input_length.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! The tests of ada's `tests/max_input_length.cpp` (rule P-3): parse and `can_parse` (R38 phases
//! U1c and U2), the setters and `href_from_file` (phase U3). ada sets one process-wide limit
//! (`set_max_input_length(1024)` in `SetUp`); here each parse takes [`Options`] with that
//! limit, and a URL keeps the limit it was parsed with, which its setters read. Where ada
//! changes the global limit after the parse (to 59 or 25), the URL here is parsed with that
//! limit (its href fits it).
//!
//! ```text
//!  ported here                                left out
//!  get_set_round_trip (as Options)            url_search_params (3, R38 D-2)
//!  parse_rejects_overlength
//!  parse_accepts_under_limit
//!  parse_normalized_exceeds_limit
//!  parse_normalized_just_under_limit
//!  parse_query_normalized_exceeds_limit
//!  parse_fragment_normalized_exceeds_limit
//!  can_parse_matches_parse_for_idna_expansion (U2: the host goes through IDNA to grow)
//!  parse_with_base_normalized_exceeds_limit
//!  the 16 setter tests (U3), and the pair of the IDNA one under a larger limit
//!  href_from_file (3, as href_from_file_with)
//! ```

use ep9_url::{Options, Url, can_parse_with, href_from_file_with, parse_with};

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

/// `ada::parse(input)` under ada's `SetUp` limit; it must succeed.
fn small(input: &str) -> Url {
    parse_with(input.as_bytes(), None, &SMALL).unwrap()
}

/// `n` bytes `c`.
fn bytes(n: u32, c: u8) -> Vec<u8> {
    vec![c; n as usize]
}

#[test]
fn set_href_rejects_overlength() {
    let mut result = small("https://example.com/");
    let long_url = [
        b"https://example.com/".as_slice(),
        &bytes(SMALL_LIMIT, b'b'),
    ]
    .concat();
    assert!(!result.set_href(&long_url));
}

#[test]
fn set_host_rejects_overlength() {
    let mut result = small("https://example.com/");
    assert!(!result.set_host(&bytes(SMALL_LIMIT + 1, b'a')));
}

#[test]
fn set_hostname_rejects_overlength() {
    let mut result = small("https://example.com/");
    assert!(!result.set_hostname(&bytes(SMALL_LIMIT + 1, b'a')));
}

#[test]
fn set_protocol_rejects_overlength() {
    // Use a non-special URL so the scheme change actually takes effect (special -> non-special
    // scheme changes are rejected as no-ops).
    let mut result = small("foo://example.com/");
    let original_href = result.href().to_owned();
    // A long all-alpha scheme that would result in a URL > 1024 bytes.
    assert!(!result.set_protocol(&bytes(SMALL_LIMIT, b'b')));
    assert_eq!(result.href(), original_href);
}

#[test]
fn set_username_rejects_overlength() {
    let mut result = small("https://example.com/");
    assert!(!result.set_username(&bytes(SMALL_LIMIT + 1, b'u')));
}

#[test]
fn set_password_rejects_overlength() {
    let mut result = small("https://example.com/");
    assert!(!result.set_password(&bytes(SMALL_LIMIT + 1, b'p')));
}

#[test]
fn set_port_rejects_overlength() {
    let mut result = small("https://example.com/");
    assert!(!result.set_port(&bytes(SMALL_LIMIT + 1, b'1')));
}

#[test]
fn set_pathname_rejects_overlength() {
    let mut result = small("https://example.com/");
    let long_path = [b"/".as_slice(), &bytes(SMALL_LIMIT + 1, b'x')].concat();
    assert!(!result.set_pathname(&long_path));
}

#[test]
fn set_search_ignores_overlength() {
    let mut result = small("https://example.com/");
    let original_search = result.search().to_owned();
    let long_search = [b"?".as_slice(), &bytes(SMALL_LIMIT + 1, b'q')].concat();
    result.set_search(&long_search);
    // search should remain unchanged
    assert_eq!(result.search(), original_search);
}

#[test]
fn set_hash_ignores_overlength() {
    let mut result = small("https://example.com/");
    let original_hash = result.hash().to_owned();
    let long_hash = [b"#".as_slice(), &bytes(SMALL_LIMIT + 1, b'h')].concat();
    result.set_hash(&long_hash);
    // hash should remain unchanged
    assert_eq!(result.hash(), original_hash);
}

#[test]
fn setters_accept_under_limit() {
    let mut result = small("https://example.com/");
    assert!(result.set_username(b"user"));
    assert!(result.set_password(b"pass"));
    assert!(result.set_pathname(b"/path"));
    assert!(result.set_port(b"8080"));
    result.set_search(b"?q=1");
    assert_eq!(result.search(), "?q=1");
    result.set_hash(b"#frag");
    assert_eq!(result.hash(), "#frag");
}

#[test]
fn percent_encoding_expansion_blocked() {
    // Percent encoding triples the size of each such byte (%XX). "https://example.com/" is 20
    // bytes. Each space character gets percent-encoded to %20 (3x expansion): 340 spaces ->
    // 1020 bytes of encoded path + 20 bytes base = 1040 > 1024.
    let mut result = small("https://example.com/");
    let original_href = result.href().to_owned();
    let spaces = bytes(340, b' ');
    assert!(spaces.len() < SMALL_LIMIT as usize); // input itself is under the limit
    assert!(!result.set_pathname(&spaces));
    assert_eq!(result.href(), original_href);

    // Also test with username (percent-encoded in userinfo set).
    assert!(!result.set_username(&spaces));
    assert_eq!(result.href(), original_href);

    // Also test with search (percent-encoded).
    result.set_search(&spaces);
    assert_eq!(result.href(), original_href);

    // Also test with hash (percent-encoded).
    result.set_hash(&spaces);
    assert_eq!(result.href(), original_href);
}

#[test]
fn url_unchanged_after_rejected_set() {
    // ada's host is example.com (kept: the repo allows it with credentials).
    let mut result = small("https://user:pass@example.com:8080/path?q=1#frag");
    let original = result.clone();

    let long_input = bytes(SMALL_LIMIT + 1, b'x');
    result.set_hash(&long_input);
    result.set_search(&long_input);
    assert!(!result.set_host(&long_input));
    assert!(!result.set_hostname(&long_input));
    assert!(!result.set_pathname(&long_input));
    assert!(!result.set_username(&long_input));
    assert!(!result.set_password(&long_input));
    assert!(!result.set_port(&long_input));
    assert!(!result.set_href(&long_input));

    // The URL should be completely unchanged (here: every field, not only the href).
    assert_eq!(result.href(), original.href());
    assert_eq!(result, original);
}

/// U+321E U+33AF U+3319 U+337F: 12 bytes of input (ada's value in
/// set_hostname_idna_expansion_respects_limit).
const IDNA_GROWS: &[u8] = b"\xe3\x88\x9e\xe3\x8e\xaf\xe3\x8c\x99\xe3\x8d\xbf";

/// The host that domain to ASCII makes of `IDNA_GROWS`: 54 bytes (ada's comment says 51), so
/// on `ws://a/` the href is 60 bytes.
const IDNA_GROWN: &str = "xn--()rads2-gf0d970k4gaujxd1f9118by94bup4avx4d1i7qo9jc";

#[test]
fn set_hostname_idna_expansion_respects_limit() {
    // Domain to ASCII can grow a host by more than 3x its input (U+337F, 3 bytes, becomes the
    // 17-byte label "xn--6oqv20b1zgzxr"). A host setter whose result does not fit the limit
    // must fail and leave the URL unchanged, however much IDNA grew it. ada parses with 1024
    // and then sets 59; here the URL is parsed with 59. The IDNA step accepts the value: the
    // href would be 60 bytes, one over the limit (set_hostname_idna_expansion_fits_a_larger_limit
    // is the same call under 60, where both setters give true).
    let mut url = parse_with(
        b"ws:a",
        None,
        &Options {
            max_input_length: 59,
        },
    )
    .unwrap();
    let before = url.clone();
    let ok = url.set_hostname(IDNA_GROWS);
    let ok_host = url.set_host(IDNA_GROWS);
    assert!(!ok);
    assert!(!ok_host);
    assert_eq!(url.href(), before.href());
    assert_eq!(url, before);
}

#[test]
fn set_hostname_idna_expansion_fits_a_larger_limit() {
    // Not in ada: the pair of set_hostname_idna_expansion_respects_limit. The same URL and value
    // under a limit of 60, which the grown href fits exactly: both setters give true and write
    // the IDNA result. So under 59 the IDNA step ran and grew the host, and the limit check
    // after it took the URL back.
    let limit = Options {
        max_input_length: 60,
    };
    let want = format!("ws://{IDNA_GROWN}/");
    assert_eq!(want.len(), 60);
    let mut url = parse_with(b"ws:a", None, &limit).unwrap();
    assert!(url.set_hostname(IDNA_GROWS));
    assert_eq!(url.hostname(), IDNA_GROWN);
    assert_eq!(url.href(), want);
    assert!(url.validate());
    let mut url = parse_with(b"ws:a", None, &limit).unwrap();
    assert!(url.set_host(IDNA_GROWS));
    assert_eq!(url.host(), IDNA_GROWN);
    assert_eq!(url.href(), want);
    assert!(url.validate());
}

#[test]
fn set_protocol_url_unchanged_after_reject() {
    let mut result = small("foo://example.com/path");
    let original_href = result.href().to_owned();
    assert!(!result.set_protocol(&bytes(SMALL_LIMIT, b'z')));
    assert_eq!(result.href(), original_href);
}

#[test]
fn set_host_port_that_does_not_fit_rolls_back() {
    // https://github.com/ada-url/ada/issues/1282 (ada parses with 1024 and then sets 25; here
    // the URL is parsed with 25).
    let mut url = parse_with(
        b"https://bank.example:1/",
        None,
        &Options {
            max_input_length: 25,
        },
    )
    .unwrap();
    assert!(!url.set_host(b"evil.example:9443"));
    assert_eq!(url.href(), "https://bank.example:1/");
    // Not in ada: a host and port that fit are taken.
    assert!(url.set_host(b"evil.example:94"));
    assert_eq!(url.href(), "https://evil.example:94/");
}

#[test]
fn href_from_file_rejects_overlength_input() {
    let long_path = bytes(SMALL_LIMIT + 1, b'a');
    assert_eq!(href_from_file_with(&long_path, &SMALL), None);
    // Not in ada: the input is checked before its tabs are removed, so an input past the
    // limit whose href would fit is refused too ("file:///a" here).
    let mut tabs = b"a".to_vec();
    tabs.extend(bytes(SMALL_LIMIT, b'\t'));
    assert_eq!(href_from_file_with(&tabs, &SMALL), None);
    tabs.pop();
    assert_eq!(href_from_file_with(&tabs, &SMALL).unwrap(), b"file:///a");
    // Not in ada: at the limit the input is taken (its href is 8 bytes longer, so the limit
    // here is that of the href).
    let at_limit = bytes(SMALL_LIMIT - 8, b'a');
    assert_eq!(
        href_from_file_with(&at_limit, &SMALL).map(|h| h.len()),
        Some(SMALL_LIMIT as usize)
    );
}

#[test]
fn href_from_file_rejects_expanded_result() {
    // Spaces in the path percent-encode to %20 (3x). With enough spaces the input stays under
    // the limit while "file://" + encoded path exceeds it. "file://" = 7, path starts with
    // '/', spaces encode to "%20". Result length = 7 + 1 + 3*N. Need 8 + 3*N > 1024 => N >
    // 338.6, use 339.
    let mut path = bytes(339, b' ');
    path.push(b'y'); // avoid trailing-space stripping edge cases on opaque paths
    assert!(path.len() <= SMALL_LIMIT as usize);
    assert_eq!(href_from_file_with(&path, &SMALL), None);
    // Control: fewer spaces must succeed and stay under the limit.
    let mut short_path = bytes(100, b' ');
    short_path.push(b'y');
    let ok = href_from_file_with(&short_path, &SMALL).unwrap();
    assert!(ok.len() <= SMALL_LIMIT as usize);
    assert!(ok.starts_with(b"file://"));
    // Not in ada: the result at the limit exactly (8 + 3 * 338 + 1 = 1023; one more byte).
    let mut edge = bytes(338, b' ');
    edge.extend_from_slice(b"yz");
    assert_eq!(
        href_from_file_with(&edge, &SMALL).map(|h| h.len()),
        Some(SMALL_LIMIT as usize)
    );
    edge.push(b'!');
    assert_eq!(href_from_file_with(&edge, &SMALL), None);
}

#[test]
fn href_from_file_accepts_under_limit() {
    // ada's path is in a home folder; a folder under /srv stands in.
    let ok = href_from_file_with(b"/srv/user/file.txt", &SMALL).unwrap();
    assert!(ok.len() <= SMALL_LIMIT as usize);
    assert_eq!(ok, b"file:///srv/user/file.txt");
}

// Ported for ep9 from ada-url tests/basic_tests.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! The tests of ada's `tests/basic_tests.cpp` on the public API: the parser, `can_parse` and the
//! getters (R38 phase U1c), the IDNA tests (U2), and the setters, `set_href` and `origin` (ada
//! `get_origin`; phase U3). Each test keeps its ada name; ada's `TYPED_TEST` runs `ada::url` and
//! `ada::url_aggregator`, and the port has the second only (R38 D-2).
//!
//! ```text
//!  ported here, whole                         not here
//!  U1c  parse + getters + can_parse           U5a  try_parse_simple_absolute_ada_url: a unit
//!  U2   the IDNA tests: host_nfc_reorders_         test in src/fast.rs (it calls the fast
//!       precomposed_starter, nodejs_51593,         path, which is crate-private)
//!       idna_mixed_label_xn_prefix_           out  ada::url only (ada_url_get_href_assembly,
//!       regression (an ada::url test; here         the ada::url halves), URLPattern (U6),
//!       on the one URL type), idna_bidi_*          the unicode and checkers unit tests (U1a)
//!  U3   setters + set_href + origin
//!  host_type, get_href_size: unit tests
//!  in src/parser.rs and src/setters.rs
//!  (crate-private)
//! ```
//!
//! Hosts: where ada's test URL has a username or a password, its host is ada's when that is
//! exactly `example.com` and a name under `.invalid` otherwise, and where ada names a real site
//! (a person's or a firm's), an example host stands in; each such test says so. ada's `url->set_x(url->get_x())` (a view into the URL's
//! own buffer, `setters_accept_views_into_their_own_url`) is a copy first here: a `&[u8]` of
//! the buffer cannot be given to a `&mut self` method.

use ep9_url::{ParseError, Url, can_parse, parse};

/// `ada::parse(input)`, which must succeed.
fn ok(input: impl AsRef<[u8]>) -> Url {
    let input = input.as_ref();
    parse(input, None).unwrap_or_else(|e| panic!("{:?}: {e}", String::from_utf8_lossy(input)))
}

/// `ada::parse(input)`, which may fail.
fn try_parse(input: impl AsRef<[u8]>) -> Result<Url, ParseError> {
    parse(input.as_ref(), None)
}

/// `ada::parse(input, &base)`.
fn with_base(input: impl AsRef<[u8]>, base: &Url) -> Result<Url, ParseError> {
    parse(input.as_ref(), Some(base))
}

/// ada's `assert_can_parse_consistent`: `can_parse` equals `parse` succeeding, and on a success
/// the href passes `can_parse` and parses again to itself (the `ada::url` half is out).
fn assert_can_parse_consistent(input: impl AsRef<[u8]>) {
    let input = input.as_ref();
    let shown = String::from_utf8_lossy(input);
    let cp = can_parse(input, None);
    let agg = parse(input, None);
    assert_eq!(cp, agg.is_ok(), "can_parse/parse mismatch for: {shown:?}");
    if let Ok(agg) = agg {
        let href = agg.href();
        assert!(
            can_parse(href.as_bytes(), None),
            "can_parse rejected normalised href {href:?} derived from: {shown:?}"
        );
        let reparsed = parse(href.as_bytes(), None)
            .unwrap_or_else(|_| panic!("re-parse of href {href:?} failed"));
        assert_eq!(
            reparsed.href(),
            href,
            "href idempotency failure for: {shown:?}"
        );
    }
}

#[test]
fn absolute_encoded_tail_boundaries() {
    let cases = [
        ("https://example.com/a b", "https://example.com/a%20b"),
        (
            "https://example.com/a b?q=hello world#f?g",
            "https://example.com/a%20b?q=hello%20world#f?g",
        ),
        (
            "https://example.com/a b#f?q",
            "https://example.com/a%20b#f?q",
        ),
        ("https://example.com/a b?#", "https://example.com/a%20b?#"),
        (
            "https://example.com/?q=hello world#f?q",
            "https://example.com/?q=hello%20world#f?q",
        ),
        (
            "https://example.com/?q=hello world",
            "https://example.com/?q=hello%20world",
        ),
        (
            "https://example.com/a b?x\ny#f ",
            "https://example.com/a%20b?xy#f",
        ),
    ];
    for (input, expected) in cases {
        assert_eq!(ok(input).href(), expected, "{input:?}");
    }
}

#[test]
fn encoded_path_normalization() {
    let cases = [
        ("https://example.com/a b/%2e/c/../\u{e9}/", "/a%20b/%C3%A9/"),
        ("https://example.com/a b/.%2E/final", "/final"),
        ("https://example.com/a b/%2e%2E", "/"),
        ("https://example.com/a b/%2e", "/a%20b/"),
        ("https://example.com/a b//%2e%2e/end", "/a%20b/end"),
        ("file:///C|/a b/../../\u{e9}", "/C:/%C3%A9"),
        ("file:///C:/a b/..\\\u{e9}", "/C:/%C3%A9"),
        ("custom://host/a b/%2e%2e/\u{e9}", "/%C3%A9"),
    ];
    for (input, expected) in cases {
        assert_eq!(ok(input).pathname(), expected, "{input:?}");
    }
    let mut file = ok("file:///");
    file.set_pathname(b"/C|?a b");
    assert_eq!(file.pathname(), "/C|%3Fa%20b");
    file.set_pathname(b"/C|#a b");
    assert_eq!(file.pathname(), "/C|%23a%20b");
}

#[test]
fn insane_url() {
    let r = ok("e:@EEEEEEEEEE");
    assert_eq!(r.protocol(), "e:");
    assert_eq!(r.username(), "");
    assert_eq!(r.password(), "");
    assert_eq!(r.hostname(), "");
    assert_eq!(r.port(), "");
    assert_eq!(r.pathname(), "@EEEEEEEEEE");
}

#[test]
fn bad_percent_encoding() {
    assert_eq!(
        ok("http://www.google.com/%X%").href(),
        "http://www.google.com/%X%"
    );
    assert!(try_parse("http://www.google%X%.com/").is_err());
    assert!(try_parse("http://www.google.com/").is_ok());
    // The set_href and set_host half (an example host stands in for ada's real site).
    let mut r = ok("http://www.example.com/");
    r.set_href(b"http://www.example.com/%X%");
    assert_eq!(r.href(), "http://www.example.com/%X%");
    assert!(!r.set_host(b"www.example%X%.com"));
}

#[test]
fn spaces_spaces() {
    assert_eq!(
        ok("http://www.google.com/%37/ /").href(),
        "http://www.google.com/%37/%20/"
    );
    // The set_href step (an example host stands in for ada's real site).
    let mut r = ok("http://www.example.com/%37/ /");
    r.set_href(b"http://www.example.com/  /  /+/");
    assert_eq!(r.href(), "http://www.example.com/%20%20/%20%20/+/");
    assert!(try_parse("http://www.google com/").is_err());
}

#[test]
fn pluses() {
    assert_eq!(
        ok("http://www.google.com/%37+/").href(),
        "http://www.google.com/%37+/"
    );
    assert_eq!(
        ok("http://www.google+com/").href(),
        "http://www.google+com/"
    );
}

#[test]
fn empty_url_should_return_false() {
    assert!(try_parse("").is_err());
}

#[test]
fn readme() {
    // ada's readme and readmefree (ada::parse with and without the type argument).
    assert!(try_parse("https://www.google.com").is_ok());
}

#[test]
fn file_shorten_path_normalized_drive_letter_only() {
    // https://url.spec.whatwg.org/#shorten-a-urls-path : a file path's first segment is
    // protected from ".." only when it is a *normalized Windows drive letter*, which is exactly
    // two code points (an ASCII alpha followed by ":"). Longer segments that merely start with
    // "<alpha>:" must be popped.
    assert_eq!(ok("file:c:x/..").href(), "file:///");
    assert_eq!(ok("file:u:p@h/..").href(), "file:///");
    // A real drive letter is still preserved.
    assert_eq!(ok("file:c:/..").href(), "file:///c:/");
}

#[test]
fn host_nfc_reorders_precomposed_starter() {
    // A precomposed starter followed by a combining mark of lower combining class is not in
    // NFC: normalization decomposes the starter and reorders the marks. %C3%A1%CC%A3 is U+00E1
    // (a + acute, class 230) then U+0323 (dot below, class 220); NFC is U+1EA1 (a + dot below)
    // with the acute floating -> xn--lsa752l.
    assert_eq!(ok("http://%C3%A1%CC%A3/").hostname(), "xn--lsa752l");
    assert_eq!(
        ok("https://%C5%9A%CC%A7.example/").hostname(),
        "xn--nga05f.example"
    );
}

#[test]
fn nodejs1() {
    let base = ok("http://other.com/");
    assert!(with_base("http://GOOgoo.com", &base).is_ok());
}

#[test]
fn nodejs2() {
    let mut url = ok("data:space    ?test");
    assert_eq!(url.search(), "?test");
    url.set_search(b"");
    assert_eq!(url.search(), "");
    assert_eq!(url.pathname(), "space   %20");
    assert_eq!(url.href(), "data:space   %20");
}

#[test]
fn nodejs3() {
    let mut url = ok("data:space    ?test#test");
    assert_eq!(url.search(), "?test");
    url.set_search(b"");
    assert_eq!(url.search(), "");
    assert_eq!(url.pathname(), "space   %20");
    assert_eq!(url.href(), "data:space   %20#test");
}

// https://github.com/nodejs/node/issues/46755
#[test]
fn nodejs4() {
    let mut url = ok("file:///var/log/system.log");
    url.set_href(b"http://0300.168.0xF0");
    assert_eq!(url.protocol(), "http:");
    assert_eq!(url.href(), "http://192.168.0.240/");
}

#[test]
fn empty_url() {
    assert!(try_parse("").is_err());
}

#[test]
fn just_hash() {
    assert!(try_parse("#x").is_err());
}

#[test]
fn empty_host_dash_dash_path() {
    let url = ok("something:/.//");
    assert!(!url.has_opaque_path());
    assert_eq!(url.href(), "something:/.//");
    assert_eq!(url.pathname(), "//");
    assert_eq!(url.hostname(), "");
}

#[test]
fn confusing_mess() {
    let base_url = ok("http://example.org/foo/bar");
    let url = with_base("http://::@c@d:2", &base_url).unwrap();
    assert!(!url.has_opaque_path());
    assert_eq!(url.hostname(), "d");
    assert_eq!(url.host(), "d:2");
    assert_eq!(url.pathname(), "/");
    assert_eq!(url.href(), "http://:%3A%40c@d:2/");
    assert_eq!(url.origin(), "http://d:2");
}

#[test]
fn standard_file() {
    let url = ok("file:///tmp/mock/path");
    assert!(url.has_empty_hostname());
    assert!(!url.has_opaque_path());
    assert_eq!(url.pathname(), "/tmp/mock/path");
    assert_eq!(url.hostname(), "");
    assert_eq!(url.host(), "");
    assert_eq!(url.href(), "file:///tmp/mock/path");
}

#[test]
fn test_amazon() {
    assert_eq!(ok("HTTP://AMAZON.COM").href(), "http://amazon.com/");
}

#[test]
fn node_issue_47889() {
    let urlbase = ok("a:b");
    assert_eq!(urlbase.href(), "a:b");
    assert_eq!(urlbase.protocol(), "a:");
    assert_eq!(urlbase.pathname(), "b");
    assert!(urlbase.has_opaque_path());
    let expected_url = ok("a:b#");
    assert!(expected_url.has_opaque_path());
    assert_eq!(expected_url.href(), "a:b#");
    assert_eq!(expected_url.pathname(), "b");
    // The base has an opaque path and the input does not begin with '#', so "no scheme state"
    // returns failure. It must report that instead of crashing, which is what the node issue
    // asked for.
    assert!(with_base("..#", &urlbase).is_err());
    assert!(with_base("x#f", &urlbase).is_err());
    // A fragment-only input is the one relative form such a base accepts.
    let url = with_base("#f", &urlbase).unwrap();
    assert!(url.has_opaque_path());
    assert_eq!(url.href(), "a:b#f");
    assert_eq!(url.pathname(), "b");
}

#[test]
fn opaque_base_relative_hash_no_authority() {
    // A '#' anywhere in the input must not turn an opaque-path base into a hierarchical one:
    // the authority here is never parsed.
    let base = ok("about:blank");
    assert!(base.has_opaque_path());
    assert!(with_base("//evil.com/p", &base).is_err());
    assert!(with_base("//evil.com/p#", &base).is_err());
    assert!(with_base("/etc/passwd#", &base).is_err());
}

#[test]
fn can_parse_basic() {
    // ada's can_parse test (its hosts, a person's site, are example hosts here).
    assert!(can_parse(b"https://www.example.co", None));
    assert!(can_parse(b"/hello", Some(b"https://example.co")));
    assert!(!can_parse(b"/hello", Some(b"!!!!!!!1")));
    assert!(!can_parse(b"!!!", None));
}

#[test]
fn can_parse_consistency_clean_http_frontend() {
    for input in [
        "https://example.com/",
        "https://example.de/a/long/path?query=value#fragment",
        "http://foo_bar.example/path with spaces",
        "http://example.com",
        "http://",
        "http://?query",
        "http:///path",
        "http://Example.com/",
        "http://example.com:65536/",
        "http://1.2.3.999/",
        "http://xn--/",
        "http://example.com./",
        "http://%65xample.com/",
        "http://foo.0xffffffff/",
        "http://foo.0xfffffffff/",
        "http://0xfffffffff/",
        "http://example.0x/",
        "http://foo.0x1/",
        "http://0xffffffff/",
    ] {
        assert_can_parse_consistent(input);
    }
}

#[test]
fn can_parse_consistency_extra_slashes() {
    // Regression: extra slashes after "://" are consumed by SPECIAL_AUTHORITY_IGNORE_SLASHES in
    // the full parser. The second input has a host that is not ASCII (the IDNA step).
    for input in [
        "ws://////////00s:",
        "ws:///\u{320c}\u{3208}",
        "ws://////5///\\Ws:",
        "ws:///host",
        "http:////example.com",
        "wss:///host/path",
    ] {
        assert_can_parse_consistent(input);
    }
}

#[test]
fn can_parse_consistency_percent_encoded_host() {
    for input in [
        "Ws://%2E",
        "ws://%2E",
        "http://%2E/",
        "http://1%2E2%2E3%2E4/",
        "ws://host%2Eexample/",
        "ws://%00/",
        "ws://%2F/",
        "http://@19%2E68.1.10.",
        "http://19%2E68.1.10.",
        "http://@19%2E68.1.10.0.@'foo",
    ] {
        assert_can_parse_consistent(input);
    }
}

#[test]
fn percent_encoded_ipv4_url_aggregator_agree() {
    // The url_aggregator half: ada compares it with ada::url (out) and checks validate().
    for input in [
        "http://@19%2E68.1.10.",
        "http://19%2E68.1.10.",
        "http://19%2E68.1.10./x",
        "http://@19%2E68.1.10.0.@'foo",
        "http://0xffffffff.",
        "http://%31%2e%32%2e%33%2e%34/",
        "http://19%2E68.1.10",
    ] {
        if let Ok(agg) = try_parse(input) {
            assert!(agg.validate(), "{input}");
        }
    }
}

#[test]
fn can_parse_consistency_ipv4_invalid_port() {
    for input in [
        "wS://1.3.3.51.:+",
        "ws://1.2.3.4:+",
        "ws://1.2.3.4:abc",
        "ws://0.0.0.0:!",
        "ws://255.255.255.255:65536a",
    ] {
        assert_can_parse_consistent(input);
    }
}

#[test]
fn can_parse_consistency_port_leading_zeros() {
    let ubsan_crash = [
        &b"ws://L:000000000\\\x14\x44"[..],
        &[0x8c; 14],
        &[0x97],
        &[0x8c; 8],
        &[b'd'; 169],
        b":",
    ]
    .concat();
    let inputs: [&[u8]; 6] = [
        b"ws://000000000S:0000000000000\\SS:",
        &ubsan_crash,
        b"ws://host:0000001/",
        b"ws://host:0000000000000/",
        b"ws://host:065535/",
        b"ws://host:065536/",
    ];
    for input in inputs {
        assert_can_parse_consistent(input);
    }
}

#[test]
fn can_parse_consistency() {
    for input in [
        "ws:.", "wss:.", "http:.", "https:.", "ws:/./", "ws://.", "ws://./", "ws:./",
    ] {
        let cp = can_parse(input.as_bytes(), None);
        let agg = try_parse(input);
        assert_eq!(cp, agg.is_ok(), "can_parse/parse mismatch for: {input}");
        // If the URL parsed successfully, its href must also be can_parse-able.
        if let Ok(agg) = agg {
            assert!(
                can_parse(agg.as_bytes(), None),
                "can_parse rejected normalised href {:?} derived from input: {input}",
                agg.href()
            );
        }
    }
}

#[test]
fn can_parse_consistency_opaque_path() {
    // Regression: can_parse("", &"W:") returned true while parse("", base) returned false.
    let cp = can_parse(b"", Some(b"W:"));
    let base_url = ok("W:");
    let agg = with_base("", &base_url);
    assert_eq!(
        cp,
        agg.is_ok(),
        "can_parse/parse mismatch for input='' base='W:'"
    );
}

#[test]
fn can_parse_consistency_special_chars_in_authority() {
    assert_can_parse_consistent(b"ws:// @@@@@@@@@@@@@@@@@@@@@@@@:@@@@\xf5@@@@@@@@@@@@5");
}

#[test]
fn node_issue_48254() {
    let base_url = ok("localhost:80");
    assert_eq!(base_url.hostname(), "");
    assert_eq!(base_url.host(), "");
    assert_eq!(base_url.pathname(), "80");
    assert_eq!(base_url.href(), "localhost:80");
    assert_eq!(base_url.origin(), "null");
    assert!(base_url.has_opaque_path());
    assert!(with_base("", &base_url).is_err());
}

#[test]
fn nodejs_51514() {
    assert!(try_parse("http://1.1.1.256").is_err());
}

#[test]
fn nodejs_51593() {
    assert_eq!(
        ok("http://\u{200b}123.123.123.123").href(),
        "http://123.123.123.123/"
    );
}

#[test]
fn nodejs_51619() {
    assert!(try_parse("https://0.0.0.0x100/").is_err());
}

#[test]
fn ipv4_hex_leading_zeros() {
    // Leading zeros are permitted in a hex IPv4 number, so digit runs longer than eight still
    // map to a <= 32-bit value.
    assert_eq!(ok("http://0x0000000ff/").hostname(), "0.0.0.255");
    assert_eq!(ok("http://0x00000000ff/").hostname(), "0.0.0.255");
    // A value that genuinely exceeds 32 bits is still rejected.
    assert!(try_parse("http://0x100000000/").is_err());
}

#[test]
fn ipv4_fast_path_malformed_groups() {
    // Group longer than three digits:
    assert!(try_parse("http://1234.5.6.7/").is_err());
    assert!(try_parse("http://1.2345.6.7/").is_err());
    // Empty group / consecutive dots:
    assert!(try_parse("http://1..2.34/").is_err());
    assert!(try_parse("http://12.3..4/").is_err());
    // A well-formed address with the same length still parses:
    assert_eq!(ok("http://12.34.56.78/").hostname(), "12.34.56.78");
}

#[test]
fn ipv6_double_colon_boundary_checks() {
    // "::" must elide at least one group.
    assert!(try_parse("http://[1::2:3:4:5:6:7:8]/").is_err());
    // Eliding exactly one group is valid; a single elided zero-piece is NOT compressed back to
    // "::" on serialization (only runs of >= 2 are).
    assert_eq!(
        ok("http://[1::2:3:4:5:6:7]/").hostname(),
        "[1:0:2:3:4:5:6:7]"
    );
    // A group may hold at most 4 hex digits.
    assert!(try_parse("http://[::abcde]/").is_err());
    assert_eq!(ok("http://[::abcd]/").hostname(), "[::abcd]");
    // Uppercase hex digits are accepted and normalized to lowercase.
    assert_eq!(ok("http://[AB::CD]/").hostname(), "[ab::cd]");
    // A leading single colon not immediately followed by another colon is invalid, even when a
    // genuine "::" appears later in the same host.
    assert!(try_parse("http://[:1::2]/").is_err());
    // Likewise for a single trailing colon, even with an earlier genuine "::".
    assert!(try_parse("http://[1::2:]/").is_err());
    // More than one "::" is invalid.
    assert!(try_parse("http://[1::2::3]/").is_err());
}

#[test]
fn ipv6_full_width_no_compression() {
    assert_eq!(
        ok("http://[ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff]/").hostname(),
        "[ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff]"
    );
    // One digit too many on any group is invalid.
    assert!(try_parse("http://[fffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff]/").is_err());
}

#[test]
fn ipv6_serialization_lengths_and_zero_runs() {
    let cases = [
        ("[0:0:0:0:0:0:0:0]", "[::]"),
        ("[0:0:0:0:0:0:0:1]", "[::1]"),
        ("[2001:0DB8:0:0:0:0:0:1]", "[2001:db8::1]"),
        ("[::ffff:192.0.2.1]", "[::ffff:c000:201]"),
        ("[1:0:0:2:0:0:3:4]", "[1::2:0:0:3:4]"),
        ("[1:2:3:4:5:6:0:0]", "[1:2:3:4:5:6::]"),
        ("[1:2:3:4:5:6:7:0]", "[1:2:3:4:5:6:7:0]"),
        (
            "[FFFF:FFFF:FFFF:FFFF:FFFF:FFFF:FFFF:FFFF]",
            "[ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff]",
        ),
    ];
    for (input, expected) in cases {
        let mut url = ok(format!("http://{input}/"));
        assert_eq!(url.hostname(), expected, "{input}");
        let round_trip = ok(url.href());
        assert_eq!(round_trip.href(), url.href());
        assert!(url.set_hostname(b"[::1]"));
        assert!(url.set_hostname(input.as_bytes()));
        assert_eq!(url.hostname(), expected, "{input}");
    }
}

#[test]
fn nodejs_undici_2971() {
    // ada's base host is a real site; an example host stands in for it here.
    let base_url = ok("https://non-ascii-location-header.example.com/redirect");
    let out = with_base("/\u{c548}\u{b155}", &base_url).unwrap();
    assert_eq!(
        out.href(),
        "https://non-ascii-location-header.example.com/%EC%95%88%EB%85%95"
    );
}

#[test]
fn path_setter_bug() {
    let mut base_url = ok("blob:/?");
    assert!(base_url.validate());
    assert!(base_url.set_pathname(b"//.."));
    assert!(base_url.validate());
}

#[test]
fn test_possible_asan() {
    assert_eq!(ok("file:///").protocol(), "file:");
}

#[test]
fn test_issue_935() {
    assert_eq!(ok("file:///foo/.bar/../baz.js").pathname(), "/foo/baz.js");
    // this should go into the fast path also
    assert_eq!(ok("file:///foo/bar/baz.js").pathname(), "/foo/bar/baz.js");
}

#[test]
fn test_issue_970() {
    assert_eq!(ok("http://foo/bar^baz").pathname(), "/bar%5Ebaz");
}

#[test]
fn test_workerd_issue_5144_1() {
    let url = ok("https://example.sub.com/??");
    assert_eq!(url.search(), "??");
    assert_eq!(url.href(), "https://example.sub.com/??");
}

#[test]
fn test_workerd_issue_5144_2() {
    let url = ok("https://example.sub.com/???");
    assert_eq!(url.search(), "???");
    assert_eq!(url.href(), "https://example.sub.com/???");
}

#[test]
fn test_workerd_issue_5144_3() {
    let url = ok("https://example.sub.com/????");
    assert_eq!(url.search(), "????");
    assert_eq!(url.href(), "https://example.sub.com/????");
}

#[test]
fn empty_query_base_consistency() {
    // The url_aggregator halves (ada compares each with ada::url, out).
    // FILE state: empty source against file:// base with empty query.
    let ra = with_base("", &ok("file:///path?")).unwrap();
    assert!(ra.has_search());
    assert_eq!(ra.search(), "");
    // FILE state: original fuzzer crash input.
    assert!(with_base("", &ok("file://e//.U./UU.//&eSe?")).is_ok());
    // RELATIVE_SCHEME state: empty source against https:// base with empty query.
    let ra = with_base("", &ok("https://example.com/path?")).unwrap();
    assert!(ra.has_search());
    // NO_SCHEME state: fragment-only input against opaque-path base with empty query.
    assert!(with_base("#hash", &ok("foo:bar?")).is_ok());
}

#[test]
fn idna_mixed_label_xn_prefix_regression() {
    // ada runs this on ada::url only (TEST, not TYPED_TEST); here on the one URL type. A mixed
    // label whose ASCII part spells "xn--" must not be refused by the Punycode decode, and the
    // href parses again to itself. (ada's comment names the label "xn--xn---ue6f785fgsonh6a";
    // U+33FF and U+33FD map first, so the host is "xn--gal30xn---p55s". ep9 checks that href
    // too: ada C++ v4.1.1 gives the same in run (b) of tools/url-ref.)
    let r = ok("http://\u{33ff}\u{33fd}xn--./");
    let href = r.href();
    assert_eq!(href, "http://xn--gal30xn---p55s./");
    assert_eq!(
        ok(href).href(),
        href,
        "href must be idempotent after re-parse"
    );
}

#[test]
fn simple_absolute_fast_path() {
    // The parse parts (ada's url / url_aggregator comparison loop is out).
    let url = ok("https://www.google.com/imghp?hl=en&tab=wi");
    assert_eq!(url.protocol(), "https:");
    assert_eq!(url.hostname(), "www.google.com");
    assert_eq!(url.pathname(), "/imghp");
    assert_eq!(url.search(), "?hl=en&tab=wi");
    assert_eq!(url.href(), "https://www.google.com/imghp?hl=en&tab=wi");

    let url = ok("https://example.com");
    assert_eq!(url.pathname(), "/");
    assert_eq!(url.href(), "https://example.com/");

    let url = ok("https://example.com?q=1");
    assert_eq!(url.pathname(), "/");
    assert_eq!(url.search(), "?q=1");
    assert_eq!(url.href(), "https://example.com/?q=1");

    let url = ok("https://example.com/path?continue=https%3A%2F%2Fexample.com%2F");
    assert_eq!(
        url.href(),
        "https://example.com/path?continue=https%3A%2F%2Fexample.com%2F"
    );

    let url = ok("http://WWW.Example.COM/file.js");
    assert_eq!(url.hostname(), "www.example.com");
    assert_eq!(url.pathname(), "/file.js");
    assert_eq!(url.href(), "http://www.example.com/file.js");

    let url = ok("https://example.com/a/./b/../c");
    assert_eq!(url.pathname(), "/a/c");
    assert_eq!(url.href(), "https://example.com/a/c");

    let url = ok("https://example.com/foo/%2e");
    assert_eq!(url.pathname(), "/foo/");
    assert_eq!(url.href(), "https://example.com/foo/");

    let url = ok("https://example.com/foo/%2e%2e");
    assert_eq!(url.pathname(), "/");
    assert_eq!(url.href(), "https://example.com/");

    let url = ok("https://user:pass@example.com:8080/x?y=1#z");
    assert_eq!(url.username(), "user");
    assert_eq!(url.password(), "pass");
    assert_eq!(url.port(), "8080");
    assert_eq!(url.pathname(), "/x");
    assert_eq!(url.search(), "?y=1");
    assert_eq!(url.hash(), "#z");

    let url = ok("ws://example.com/chat");
    assert_eq!(url.protocol(), "ws:");
    assert_eq!(url.hostname(), "example.com");
    assert_eq!(url.pathname(), "/chat");
    assert_eq!(url.href(), "ws://example.com/chat");

    let url = ok("https://example.com/foo'bar");
    assert_eq!(url.pathname(), "/foo'bar");
    assert_eq!(url.href(), "https://example.com/foo'bar");

    let url = ok("https://example.com/foo%20bar");
    assert_eq!(url.pathname(), "/foo%20bar");
    assert_eq!(url.href(), "https://example.com/foo%20bar");

    let url = ok("https://example.com?q='x'");
    assert_eq!(url.search(), "?q=%27x%27");
    assert_eq!(url.href(), "https://example.com/?q=%27x%27");

    // Host, path, query, and fragment long enough to exercise the 16-byte scanners, including a
    // stop character inside a SIMD block.
    let url = ok("https://this-is-a-long-hostname.example.com/\
                  abcdefghijklmnopqrstuvwxyz?q=abcdefghijklmnopqrstuvwxyz#h");
    assert_eq!(url.hostname(), "this-is-a-long-hostname.example.com");
    assert_eq!(url.pathname(), "/abcdefghijklmnopqrstuvwxyz");
    assert_eq!(url.search(), "?q=abcdefghijklmnopqrstuvwxyz");
    assert_eq!(url.hash(), "#h");

    let url = ok("https://THIS-IS-A-LONG-HOSTNAME.EXAMPLE.COM/abc.def.ghi.jkl.mno/foo");
    assert_eq!(url.hostname(), "this-is-a-long-hostname.example.com");
    assert_eq!(url.pathname(), "/abc.def.ghi.jkl.mno/foo");

    assert_eq!(
        ok("https://example.com/abcdefghijklmnop%20rest").pathname(),
        "/abcdefghijklmnop%20rest"
    );
    assert_eq!(ok("https://example.com/foo\\bar").pathname(), "/foo/bar");
    assert_eq!(ok("https://example.com#foo\"bar").hash(), "#foo%22bar");

    let url = ok("https://example.com/path?q=1#f`x");
    assert_eq!(url.search(), "?q=1");
    assert_eq!(url.hash(), "#f%60x");

    let url = ok("https://example.com:8080/x");
    assert_eq!(url.port(), "8080");
    assert_eq!(url.hostname(), "example.com");

    let url = ok("ftp://ftp.example.com/file");
    assert_eq!(url.protocol(), "ftp:");
    assert_eq!(url.href(), "ftp://ftp.example.com/file");
}

#[test]
fn idna_bidi_domain_rejects_ascii_labels_that_break_rfc5893() {
    // https://github.com/ada-url/ada/issues/1277
    // RFC 5893 applies to every label in a Bidi domain, including ASCII ones.
    for s in [&b"http://1.\xd8\xa7/"[..], b"http://\xd8\xa7.1a/"] {
        assert!(try_parse(s).is_err(), "{}", s.escape_ascii());
    }
    // An LTR label that satisfies rules 1, 5 and 6 is still allowed.
    assert_eq!(
        ok(b"http://example.\xd8\xa7/").hostname(),
        "example.xn--mgb"
    );
}

#[test]
fn last_label_may_be_a_number_gate() {
    // Ordinary .com hosts end with a hex letter; the last-label gate must still treat them as
    // domains, not IPv4. (The host_type asserts are a unit test in src/parser.rs.)
    let url = ok("https://www.google.com/search");
    assert_eq!(url.hostname(), "www.google.com");
    assert_eq!(url.href(), "https://www.google.com/search");

    assert_eq!(ok("http://192.168.1.1/").hostname(), "192.168.1.1");

    let url = ok("http://127.0.0.1:8080/");
    assert_eq!(url.hostname(), "127.0.0.1");
    assert_eq!(url.port(), "8080");
    assert_eq!(url.href(), "http://127.0.0.1:8080/");

    assert_eq!(ok("http://0x7f.0.0.1/").hostname(), "127.0.0.1");

    // Last label is a number but the host is not valid IPv4.
    assert!(try_parse("https://foo.123").is_err());
    assert!(try_parse("https://foo.0x").is_err());

    assert_eq!(ok("http://192.168.1.1./").hostname(), "192.168.1.1");
}

#[test]
fn simple_absolute_fast_path_edges() {
    // Scheme forms the fast path rejects (falls through to the state machine).
    let url = ok("http:/example.com");
    assert_eq!(url.protocol(), "http:");
    assert_eq!(url.hostname(), "example.com");
    assert_eq!(ok("http:example.com").protocol(), "http:");
    let url = ok("wsx://example.com");
    assert_eq!(url.protocol(), "wsx:");
    assert_eq!(url.hostname(), "example.com");
    assert!(try_parse("http:///").is_err());
    // IPv6 must not enter the host scanner.
    assert_eq!(ok("http://[::1]/").hostname(), "[::1]");
    assert_eq!(ok("https://[2001:db8::1]/path").hostname(), "[2001:db8::1]");
    // Last-label gate inside the fast path (non-digit-led hosts).
    assert!(try_parse("https://foo.123").is_err());
    assert!(try_parse("https://foo.123.").is_err());
    assert!(try_parse("https://foo.0xFF").is_err());
    assert_eq!(ok("ws://123").hostname(), "0.0.0.123");
    assert_eq!(ok("https://foo.x/").hostname(), "foo.x");
    assert_eq!(ok("https://example.com./path").hostname(), "example.com.");
    // Punycode and overlong hosts leave the fast path.
    assert_eq!(ok("http://xn--ls8h.com/").hostname(), "xn--ls8h.com");
    let long_host = "a".repeat(254);
    assert_eq!(ok(format!("http://{long_host}/")).hostname(), long_host);
    // Uppercase host plus percent-encoding.
    let url = ok("https://WWW.EXAMPLE.COM/foo%20bar");
    assert_eq!(url.hostname(), "www.example.com");
    assert_eq!(url.pathname(), "/foo%20bar");
    let url = ok("https://WWW.EXAMPLE.COM?q='x'");
    assert_eq!(url.hostname(), "www.example.com");
    assert_eq!(url.search(), "?q=%27x%27");
    assert_eq!(url.pathname(), "/");
    assert_eq!(ok("https://WWW.EXAMPLE.COM#foo\"bar").hash(), "#foo%22bar");
    // Dots that are not dot-segments stay on the copy path.
    assert_eq!(ok("https://example.com/file.txt").pathname(), "/file.txt");
    assert_eq!(ok("https://example.com/.hidden").pathname(), "/.hidden");
    // Dot-segment handoff at the start and middle of the path.
    assert_eq!(ok("https://example.com/./a").pathname(), "/a");
    assert_eq!(ok("https://example.com/../a").pathname(), "/a");
    assert_eq!(ok("https://example.com/foo/./bar").pathname(), "/foo/bar");
    assert_eq!(ok("https://example.com/foo/../bar").pathname(), "/bar");
    assert_eq!(ok("https://example.com/foo/.").pathname(), "/foo/");
    assert_eq!(ok("https://example.com/foo/..").pathname(), "/");
    // Path encoding then query/hash; query encoding then hash.
    let url = ok("https://example.com/foo bar?q=1");
    assert_eq!(url.pathname(), "/foo%20bar");
    assert_eq!(url.search(), "?q=1");
    let url = ok("https://example.com/foo bar#h");
    assert_eq!(url.pathname(), "/foo%20bar");
    assert_eq!(url.hash(), "#h");
    let url = ok("https://example.com/foo?q='x'#h");
    assert_eq!(url.search(), "?q=%27x%27");
    assert_eq!(url.hash(), "#h");
    assert_eq!(
        ok("https://example.com/foo{bar}").pathname(),
        "/foo%7Bbar%7D"
    );
    // SIMD block + scalar remainder (host/path/query/hash > 16 bytes).
    let url = ok("https://abcdefghijklmnopxyz.example.com/\
                  0123456789abcdefghi?q=0123456789abcdefghi#0123456789abcdefghi");
    assert_eq!(url.hostname(), "abcdefghijklmnopxyz.example.com");
    assert_eq!(url.pathname(), "/0123456789abcdefghi");
    assert_eq!(url.search(), "?q=0123456789abcdefghi");
    assert_eq!(url.hash(), "#0123456789abcdefghi");
    let url = ok("https://ABCDEFGHIJKLMNOP.example.com/0123456789abcdef%20rest");
    assert_eq!(url.hostname(), "abcdefghijklmnop.example.com");
    assert_eq!(url.pathname(), "/0123456789abcdef%20rest");
    assert_eq!(
        ok("https://example.com/0123456789abcdef?q=0123456789abcdef'x#h").search(),
        "?q=0123456789abcdef%27x"
    );
    assert_eq!(
        ok("https://example.com#0123456789abcdef\"rest").hash(),
        "#0123456789abcdef%22rest"
    );
    // wss and no-path hash/query already-canonical copies.
    let url = ok("wss://example.com/chat");
    assert_eq!(url.protocol(), "wss:");
    assert_eq!(url.href(), "wss://example.com/chat");
    let url = ok("https://example.com#frag");
    assert_eq!(url.pathname(), "/");
    assert_eq!(url.hash(), "#frag");
    let url = ok("https://example.com?q=1");
    assert_eq!(url.pathname(), "/");
    assert_eq!(url.search(), "?q=1");
    // '@' in the path is not userinfo; the fast path must still accept it.
    // (ada's host and account name here are an example host and "@someone".)
    let url = ok("https://www.example.com/@someone/video/7133277734310038830");
    assert_eq!(url.hostname(), "www.example.com");
    assert_eq!(url.pathname(), "/@someone/video/7133277734310038830");
    let url = ok("https://user:pass@www.example.invalid:8080/path/to/resource?foo=bar#s");
    assert_eq!(url.username(), "user");
    assert_eq!(url.password(), "pass");
    assert_eq!(url.hostname(), "www.example.invalid");
    assert_eq!(url.port(), "8080");
    let mut url = url;
    // set_href re-parses a credential URL; the '@' skip must not reject it.
    assert!(url.set_href(
        b"https://user:pass@www.example.invalid:8080/path/to/resource?foo=bar&baz=qux#section"
    ));
    assert_eq!(url.username(), "user");
    assert_eq!(
        url.href(),
        "https://user:pass@www.example.invalid:8080/path/to/resource?foo=bar&baz=qux#section"
    );
    // 8-byte scheme match + 32-byte host window (BBC-style CDN hosts).
    let url = ok("https://abcdefghijklmnopqrstuvwxyz.com/0123456789abcdef0123456789");
    assert_eq!(url.hostname(), "abcdefghijklmnopqrstuvwxyz.com");
    assert_eq!(url.pathname(), "/0123456789abcdef0123456789");
    assert_eq!(ok("ws://example.com/chat").protocol(), "ws:");
    // 'x' in the path must not force an xn-- reject of a clean host.
    let url = ok("https://example.com/xn--path");
    assert_eq!(url.hostname(), "example.com");
    assert_eq!(url.pathname(), "/xn--path");
    // Uppercase in the path of a short host must not lowercase the path.
    let url = ok("https://ex.com/FooBar");
    assert_eq!(url.hostname(), "ex.com");
    assert_eq!(url.pathname(), "/FooBar");
    assert_eq!(url.href(), "https://ex.com/FooBar");

    assert!(can_parse(b"https://foo_bar.com/", None));
    assert!(can_parse(b"https://foo~bar.com/", None));
    assert!(can_parse(b"https://foo-bar.com/", None));
    assert!(can_parse(b"http://ab.cd.ef/", None));
    // SWAR must not treat "./" or "_^" as eight clean host bytes.
    assert!(!can_parse(b"https://foo_^bar.com/", None));
    assert!(try_parse("https://foo_^bar.com/").is_err());
    for input in [
        "https://foo_^bar.com/",
        "https://x./xxxxx",
        "file://",
        "file://p",
        "abcd://",
        "xxxx://",
    ] {
        assert_can_parse_consistent(input);
    }

    let u = ok("https://example.com/a%20b/c%2Fd");
    assert_eq!(u.pathname(), "/a%20b/c%2Fd");
    assert_eq!(u.href(), "https://example.com/a%20b/c%2Fd");
    let u = ok("http://example.com:80/x");
    assert_eq!(u.port(), "");
    assert_eq!(u.href(), "http://example.com/x");
    let u = ok("https://example.com:443");
    assert_eq!(u.port(), "");
    assert_eq!(u.href(), "https://example.com/");
    let u = ok("http://example.com:8080/x?y#z");
    assert_eq!(u.port(), "8080");
    assert_eq!(u.href(), "http://example.com:8080/x?y#z");
    let u = ok("https://example.com:0080/x");
    assert_eq!(u.port(), "80");
    assert_eq!(u.href(), "https://example.com:80/x");
    let u = ok("http://example.com:0080/x");
    assert_eq!(u.port(), "");
    assert_eq!(u.href(), "http://example.com/x");

    let base = ok("https://example.com/a/b?old#old");
    assert_eq!(
        with_base("/c/d?q=1#f", &base).unwrap().href(),
        "https://example.com/c/d?q=1#f"
    );
    assert_eq!(
        with_base("?new", &base).unwrap().href(),
        "https://example.com/a/b?new"
    );
    let qmark_query = with_base("??a=b&c=d", &base).unwrap();
    assert_eq!(qmark_query.search(), "??a=b&c=d");
    assert_eq!(qmark_query.href(), "https://example.com/a/b??a=b&c=d");
    assert_eq!(
        with_base("#new", &base).unwrap().href(),
        "https://example.com/a/b?old#new"
    );
    assert_eq!(
        with_base("c/d?q", &base).unwrap().href(),
        "https://example.com/a/c/d?q"
    );
}

#[test]
fn file_relative_windows_drive_letter_path_is_not_opaque() {
    // https://github.com/ada-url/ada/issues/1278
    let file = ok("file:");
    let mut url = with_base("C|", &file).unwrap();
    assert_eq!(url.href(), "file:///C:");
    assert!(!url.has_opaque_path());
    let relative = with_base("x", &url).unwrap();
    assert_eq!(relative.href(), "file:///C:/x");
    assert!(url.set_hostname(b"h"));
    assert_eq!(url.href(), "file://h/C:");
}

#[test]
fn absolute_fast_path_strips_tab_newline_and_trailing_space() {
    // The absolute fast path must remove ASCII tab/newline and trim a trailing C0 control or
    // space just like the general parser.
    let check = |input: &str, expected: &str| assert_eq!(ok(input).href(), expected, "{input:?}");
    check("wss://ab?x\n9", "wss://ab/?x9");
    check("http://ab?a\tb", "http://ab/?ab");
    check("wss://ab?x9 ", "wss://ab/?x9");
    check("http://ab#f\ng", "http://ab/#fg");
    check("http://ab#f ", "http://ab/#f");
    check("http://ab/p ", "http://ab/p");
    // with an explicit port
    check("http://ab:81?x\n9", "http://ab:81/?x9");
    check("http://ab:81/p?x\ty#h", "http://ab:81/p?xy#h");
    check("http://ab:81#f ", "http://ab:81/#f");
    // a byte that legitimately needs encoding is still encoded
    check("http://ab?x y", "http://ab/?x%20y");
}

#[test]
fn neon_scans_ignore_flush_to_zero() {
    // The parse loops of ada's aarch64-only test (its FPCR set-up is for the NEON scans, which
    // come in U5b). The parser removes every ASCII tab or newline from the input, so inserting
    // one anywhere must not change the result.
    for base in [
        "http://abc.de/fg?hijklm",
        "https://user:pass@www.example.invalid:8080/path/to/file?query#fragment",
        "foo://example.com/path/to/file?query#fragment",
    ] {
        let expected = ok(base);
        for c in ['\t', '\n', '\r'] {
            for i in 0..=base.len() {
                let mut input = base.to_string();
                input.insert(i, c);
                assert_eq!(
                    ok(&input).href(),
                    expected.href(),
                    "byte {} at {i} in {base}",
                    c as u32
                );
            }
        }
    }
    // Place the port delimiter at every offset of a 16-byte block of the host delimiter scans.
    for scheme in ["HTTPS://", "foo://"] {
        for n in 0..32 {
            let host = format!("{}example.com", "x".repeat(n));
            let host_and_port = format!("{host}:{}8080", "0".repeat(16));
            let r = ok(format!("{scheme}{host_and_port}/p"));
            assert_eq!(r.hostname(), host, "{host_and_port}");
            assert_eq!(r.port(), "8080", "{host_and_port}");
            let mut u = ok(format!("{scheme}a/p"));
            assert!(u.set_host(host_and_port.as_bytes()), "{host_and_port}");
            assert_eq!(u.hostname(), host, "{host_and_port}");
            assert_eq!(u.port(), "8080", "{host_and_port}");
        }
    }
}

// The tests of ada's file that call a setter, set_href or get_origin from the start (R38 phase
// U3), in ada's order.

#[test]
fn set_host_should_return_false_sometimes() {
    // ada's opaque path is an email address; a name under .invalid stands in for its host.
    let mut r = ok("mailto:a@b.invalid");
    assert!(!r.set_host(b"something"));
    let mut r2 = ok("mailto:a@b.invalid");
    assert!(!r2.set_host(b"something"));
}

#[test]
fn set_host_should_return_true_sometimes() {
    // An example host stands in for ada's real site.
    let mut r = ok("https://www.example.com");
    assert!(r.set_host(b"something"));
}

// A failed set_host on a non-special URL that has no authority must leave the URL untouched.
// url_aggregator used to roll back through update_base_hostname, which re-added the "//"
// authority ("non-spec:/x" -> "non-spec:///x").
#[test]
fn failed_set_host_keeps_authority_less_url() {
    let mut r = ok("non-spec:/x");
    assert!(!r.set_host(b"@\x08["));
    assert_eq!(r.href(), "non-spec:/x");
    assert!(!r.set_hostname(b"@\x08["));
    assert_eq!(r.href(), "non-spec:/x");
}

#[test]
fn set_hostname_should_return_false_sometimes() {
    // ada's opaque path is an email address; a name under .invalid stands in for its host.
    let mut r = ok("mailto:a@b.invalid");
    assert!(!r.set_hostname(b"something"));
}

#[test]
fn set_hostname_should_return_true_sometimes() {
    // An example host stands in for ada's real site.
    let mut r = ok("https://www.example.com");
    assert!(r.set_hostname(b"something"));
}

#[test]
fn readme2() {
    // ada's readme2 and readme2free; a name under .invalid stands in for ada's real site (the
    // URL gets credentials).
    let mut url = ok("https://www.example.invalid");
    url.set_username(b"username");
    url.set_password(b"password");
    assert_eq!(url.href(), "https://username:password@www.example.invalid/");
}

#[test]
fn set_empty_host_on_non_special_without_authority() {
    // A non-special URL with a non-opaque path but no authority (e.g. "foo:/bar") must gain an
    // empty authority when its host is set to the empty string. The WHATWG host setter only
    // returns early for an opaque path, and ada::url already behaves this way; url_aggregator
    // must match.
    let mut a = ok("non-special:/x");
    assert!(a.set_host(b""));
    assert_eq!(a.href(), "non-special:///x");
    let mut b = ok("sc:/x");
    assert!(b.set_hostname(b""));
    assert_eq!(b.href(), "sc:///x");
}

#[test]
fn readme3() {
    // ada's readme3 and readme3free; an example host stands in for ada's real site.
    let mut url = ok("https://www.example.com");
    assert!(url.set_protocol(b"wss"));
    assert_eq!(url.protocol(), "wss:");
    assert_eq!(url.href(), "wss://www.example.com/");
}

#[test]
fn set_protocol_should_return_false_sometimes() {
    // An example host stands in for ada's real site.
    let mut url = ok("file:");
    assert!(!url.set_protocol(b"https"));
    assert!(url.set_host(b"example.com"));
    assert_eq!(url.href(), "file://example.com/");
}

// Companion to set_protocol_should_return_false_sometimes: the same WHATWG state-override
// validation errors apply when the target scheme is non-special. parse_scheme's fast path
// (special target) and slow path (non-special target) must agree.
#[test]
fn set_protocol_non_special_target_returns_false() {
    // file: with empty host -> cannot change scheme (validation error #4).
    let mut url = ok("file:");
    assert!(!url.set_protocol(b"foo"));
    assert_eq!(url.protocol(), "file:");

    // Special -> non-special is also a validation error (#1, mirror of the existing readme3
    // test which goes special -> special and succeeds).
    let mut url = ok("https://example.com/");
    assert!(!url.set_protocol(b"foo"));
    assert_eq!(url.protocol(), "https:");
    assert_eq!(url.href(), "https://example.com/");

    // Non-special -> non-special must still succeed.
    let mut url = ok("git://example.com/");
    assert!(url.set_protocol(b"svn"));
    assert_eq!(url.protocol(), "svn:");
}

#[test]
fn set_protocol_should_return_true_sometimes() {
    // An example host stands in for ada's real site.
    let mut url = ok("file:");
    assert!(url.set_host(b"example.com"));
    assert!(url.set_protocol(b"https"));
    assert_eq!(url.href(), "https://example.com/");
}

// Changing to a non-special scheme (default port 0) must not drop an explicit port of 0. The
// port is only cleared when it equals the target scheme's default port, and a non-special
// scheme has none.
#[test]
fn set_protocol_keeps_zero_port_non_special_target() {
    let mut url = ok("a://h:0");
    assert!(url.set_protocol(b"b"));
    assert_eq!(url.port(), "0");
    assert_eq!(url.href(), "b://h:0");
}

#[test]
fn readme4() {
    // Example hosts stand in for ada's real sites (here and in readme5 .. readme8).
    let mut url = ok("https://www.example.com");
    url.set_host(b"example.org");
    assert_eq!(url.host(), "example.org");
}

#[test]
fn readme5() {
    let mut url = ok("https://www.example.com");
    url.set_port(b"8080");
    assert_eq!(url.port(), "8080");
}

#[test]
fn readme6() {
    let mut url = ok("https://www.example.com");
    url.set_pathname(b"/my-super-long-path");
    assert_eq!(url.pathname(), "/my-super-long-path");
}

#[test]
fn readme7() {
    let mut url = ok("https://www.example.com");
    url.set_search(b"target=self");
    assert_eq!(url.search(), "?target=self");
}

#[test]
fn readme8() {
    let mut url = ok("https://www.example.com");
    url.set_hash(b"is-this-the-real-life");
    assert_eq!(url.hash(), "#is-this-the-real-life");
}

#[test]
fn default_port_should_be_removed() {
    // An example host stands in for ada's real site.
    let mut url = ok("http://www.example.com:443");
    url.set_protocol(b"https");
    assert_eq!(url.port(), "");
    assert_eq!(url.host(), "www.example.com");
}

#[test]
fn remove_username() {
    // ada's host is example.net; with credentials a name under .invalid stands in (here and in
    // the 2 tests after this one; the repo allows only example.com with credentials).
    let mut url = ok("http://me@example.invalid");
    url.set_username(b"");
    assert_eq!(url.username(), "");
    assert_eq!(url.href(), "http://example.invalid/");
}

#[test]
fn remove_password() {
    let mut url = ok("http://user:pass@example.invalid");
    url.set_password(b"");
    assert_eq!(url.password(), "");
    assert_eq!(url.href(), "http://user@example.invalid/");
}

#[test]
fn remove_password_with_empty_username() {
    let mut url = ok("http://:pass@example.invalid");
    url.set_password(b"");
    assert_eq!(url.username(), "");
    assert_eq!(url.password(), "");
    assert_eq!(url.href(), "http://example.invalid/");
}

#[test]
fn should_remove_dash_dot() {
    let mut url = ok("non-spec:/.//p");
    assert!(!url.has_empty_hostname());
    assert!(!url.has_hostname());
    url.set_hostname(b"h");
    assert!(url.has_hostname());
    assert!(!url.has_empty_hostname());
    assert_eq!(url.pathname(), "//p");
    assert_eq!(url.href(), "non-spec://h//p");
}

#[test]
fn should_remove_dash_dot_with_empty_hostname() {
    let mut url = ok("non-spec:/.//p");
    assert_eq!(url.pathname(), "//p");
    assert!(!url.has_empty_hostname());
    assert!(!url.has_hostname());
    url.set_hostname(b"");
    assert!(url.has_hostname());
    assert!(url.has_empty_hostname());
    assert_eq!(url.pathname(), "//p");
    assert_eq!(url.href(), "non-spec:////p");
}

#[test]
fn should_add_dash_dot_on_pathname() {
    let mut url = ok("non-spec:/");
    url.set_pathname(b"//p");
    assert_eq!(url.pathname(), "//p");
    assert_eq!(url.href(), "non-spec:/.//p");
}

#[test]
fn should_update_password_correctly() {
    let mut url = ok("https://username:password@host:8000/path?query#fragment");
    assert!(url.set_password(b"test"));
    assert_eq!(url.password(), "test");
    assert_eq!(
        url.href(),
        "https://username:test@host:8000/path?query#fragment"
    );
}

#[test]
fn credential_replacement_preserves_url_tail() {
    let mut url = ok("https://initial:secret@example.com/path?before=yes#fragment");

    assert!(url.set_username(b"changed"));
    assert!(url.set_password(b"planet"));
    assert_eq!(
        url.href(),
        "https://changed:planet@example.com/path?before=yes#fragment"
    );

    assert!(url.set_username(b"x"));
    assert!(url.set_password(b"y"));
    assert_eq!(
        url.href(),
        "https://x:y@example.com/path?before=yes#fragment"
    );

    assert!(url.set_username(b"a-much-longer-username"));
    assert!(url.set_password(b"a-much-longer-password"));
    assert_eq!(
        url.href(),
        "https://a-much-longer-username:a-much-longer-password@example.com/path?before=yes#fragment"
    );
}

#[test]
fn credential_insertion_and_encoding_preserve_url_tail() {
    let mut url = ok("https://example.com/path?q=1#fragment");

    assert!(url.set_username(b"a b"));
    assert!(url.set_password(b"p@ss"));
    assert_eq!(
        url.href(),
        "https://a%20b:p%40ss@example.com/path?q=1#fragment"
    );

    assert!(url.set_username(b""));
    assert!(url.set_password(b""));
    assert_eq!(url.href(), "https://example.com/path?q=1#fragment");
}

#[test]
fn query_replacement_preserves_url_tail() {
    let mut url = ok("https://user:pass@example.com/path?before=yes#fragment");

    url.set_search(b"?same=value");
    assert_eq!(
        url.href(),
        "https://user:pass@example.com/path?same=value#fragment"
    );

    url.set_search(b"?a=1");
    assert_eq!(
        url.href(),
        "https://user:pass@example.com/path?a=1#fragment"
    );

    url.set_search(b"?longer query=value");
    assert_eq!(
        url.href(),
        "https://user:pass@example.com/path?longer%20query=value#fragment"
    );
}

#[test]
fn query_insertion_and_encoding_preserve_url_tail() {
    let mut url = ok("https://example.com/path#fragment");

    url.set_search(b"?value='x y'");
    assert_eq!(
        url.href(),
        "https://example.com/path?value=%27x%20y%27#fragment"
    );

    url.set_search(b"");
    assert_eq!(url.href(), "https://example.com/path#fragment");
}

// https://github.com/nodejs/node/issues/49650
#[test]
fn nodejs_49650() {
    let mut out = ok("http://foo");
    assert!(!out.set_host(b"::"));
    assert_eq!(out.href(), "http://foo/");
}

// https://github.com/nodejs/node/issues/50235
#[test]
fn nodejs_50235() {
    // An example host stands in for ada's host of a real domain.
    let mut out = ok("http://example.com:5/?param=1");
    assert!(out.set_pathname(b"path"));
    assert_eq!(out.href(), "http://example.com:5/path?param=1");
}

#[test]
fn negativeport() {
    // An example host stands in for ada's real site.
    let mut url = ok("https://www.example.com");
    assert!(!url.set_port(b"-1"));
}

// https://github.com/ada-url/ada/issues/826
#[test]
fn set_invalid_port() {
    let mut url = ok("fake://dummy.test");
    assert!(!url.set_port(b"invalid80"));
    assert_eq!(url.port(), "");
    assert!(url.set_port(b"80valid"));
    // ada also checks is_valid twice here: a Url has no such flag (R38 rule P-2).
    assert_eq!(url.port(), "80");
    assert!(url.validate());
}

// https://github.com/ada-url/ada/issues/1076
// Setting pathname to a "//" path on a non-special URL without authority but with a query or
// hash component should not trigger a validate() assertion failure caused by stale
// search_start/hash_start offsets after "/." insertion.
#[test]
fn issue_1076_set_pathname_dashdot_with_query() {
    // Non-special URL with a query: no authority, has search component
    let mut url = ok("foo:/?q");
    assert!(url.validate());
    assert!(url.set_pathname(b"//bar"));
    assert!(url.validate());
    assert_eq!(url.pathname(), "//bar");
    assert_eq!(url.search(), "?q");
}

#[test]
fn issue_1076_set_pathname_dashdot_with_hash() {
    // Non-special URL with a hash: no authority, has hash component
    let mut url = ok("foo:/#h");
    assert!(url.validate());
    assert!(url.set_pathname(b"//bar"));
    assert!(url.validate());
    assert_eq!(url.pathname(), "//bar");
    assert_eq!(url.hash(), "#h");
}

#[test]
fn issue_1076_set_pathname_dashdot_with_query_and_hash() {
    // Non-special URL with both query and hash
    let mut url = ok("foo:/?q#h");
    assert!(url.validate());
    assert!(url.set_pathname(b"//bar"));
    assert!(url.validate());
    assert_eq!(url.pathname(), "//bar");
    assert_eq!(url.search(), "?q");
    assert_eq!(url.hash(), "#h");
}

#[test]
fn issue_1076_blob_with_query() {
    // blob: scheme with query - similar to existing path_setter_bug test
    let mut url = ok("blob:/?q");
    assert!(url.validate());
    assert!(url.set_pathname(b"//p"));
    assert!(url.validate());
    assert_eq!(url.pathname(), "//p");
    assert_eq!(url.search(), "?q");
}

#[test]
fn issue_1076_setter_sequence() {
    // Simulates the fuzzer scenario: parse a URL, then call multiple setters to put it into a
    // vulnerable state before set_pathname
    let mut url = ok("foo://host/path?query#hash");
    assert!(url.validate());
    // Clear the host to remove authority
    url.set_hostname(b"");
    url.set_host(b"");
    assert!(url.validate());
    // Now set pathname to something starting with //
    assert!(url.set_pathname(b"//newpath"));
    assert!(url.validate());
}

// Regression test for parse_host fast paths not restoring is_valid=true. If a setter call fails
// (leaving is_valid=false) and a subsequent set_host call succeeds via the fast path (lowercase
// ASCII, no forbidden code points), is_valid would remain false. parse_port gates on is_valid,
// so the port would silently not update. A Url has no is_valid flag (R38 rule P-2), so the
// steps must simply work.
#[test]
fn set_host_fast_path_restores_is_valid() {
    let mut url = ok("https://user:pass@example.com:8080/path?query=1#hash");

    // Step 1: fail with a forbidden code point in the host.
    assert!(!url.set_host(b"@invalid"));

    // Step 2: succeed with a lowercase ASCII host + port via the fast path. Port must be
    // updated to 1, not silently left at 8080.
    assert!(url.set_host(b"rf:1"));
    assert!(url.validate());
    assert_eq!(url.hostname(), "rf");
    assert_eq!(url.port(), "1");
}

#[test]
fn failed_set_host_does_not_poison_set_port() {
    let mut url = ok("https://user:pass@example.com:8080/path?query=1#hash");

    // A rejected set_host must leave the URL fully usable. Rolling back through
    // update_base_port left is_valid=false in ada, which made the following set_port fail
    // (port stuck at 8080) instead of updating it.
    assert!(!url.set_host(b"7\x03"));
    assert!(url.set_port(b"1"));
    assert_eq!(url.port(), "1");
    assert_eq!(
        url.href(),
        "https://user:pass@example.com:1/path?query=1#hash"
    );
}

#[test]
fn set_host_with_port_strips_dash_dot() {
    // A non-special URL with a null host and a path starting with "//" carries a "/." guard in
    // its serialization. Setting a host that contains a port (so the ":" host/port split is
    // taken) must drop that guard, exactly like the no-port path already does. url_aggregator
    // used to leave the "/." wedged in the path, diverging from ada::url.
    let mut url = ok("non-spec:/.//p");
    assert_eq!(url.href(), "non-spec:/.//p");

    assert!(url.set_host(b"host:99"));
    assert_eq!(url.host(), "host:99");
    assert_eq!(url.pathname(), "//p");
    assert_eq!(url.href(), "non-spec://host:99//p");
}

#[test]
fn setters_accept_views_into_their_own_url() {
    // ada passes a view into the URL's own buffer; here each value is copied first (module
    // docs).
    let href = "http://user:pass@example.com/pa/th?q#f";
    let mut url = ok(href);
    let username = url.username().to_owned();
    assert!(url.set_username(username.as_bytes()));
    let password = url.password().to_owned();
    assert!(url.set_password(password.as_bytes()));
    let hostname = url.hostname().to_owned();
    assert!(url.set_hostname(hostname.as_bytes()));
    let pathname = url.pathname().to_owned();
    assert!(url.set_pathname(pathname.as_bytes()));
    let search = url.search().to_owned();
    url.set_search(search.as_bytes());
    let hash = url.hash().to_owned();
    url.set_hash(hash.as_bytes());
    assert_eq!(url.href(), href);
}

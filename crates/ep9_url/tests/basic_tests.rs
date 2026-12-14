// Ported for ep9 from ada-url tests/basic_tests.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! The tests of ada's `tests/basic_tests.cpp` that need only the parser, `can_parse` and the
//! getters (R38 phases U1c and U2), on the public API. Each test keeps its ada name; ada's
//! `TYPED_TEST` runs `ada::url` and `ada::url_aggregator`, and the port has the second only
//! (R38 D-2).
//!
//! ```text
//!  ported here, whole or the parse part      left for a later phase (the part)
//!  U1c  parse + getters + can_parse          U3   the setters and set_href, get_origin
//!  U2   the IDNA tests: host_nfc_reorders_   U5a  try_parse_simple_absolute_ada_url
//!       precomposed_starter, nodejs_51593,   out  ada::url only (ada_url_get_href_assembly,
//!       idna_mixed_label_xn_prefix_               the ada::url halves), URLPattern (U6),
//!       regression (an ada::url test; here        the unicode and checkers unit tests (U1a)
//!       on the one URL type), idna_bidi_*
//!  host_type, get_href_size: unit tests
//!  in src/parser.rs (crate-private)
//! ```
//!
//! A test whose ada body also calls a setter or `get_origin` is ported up to that call, and the
//! comment names the phase of the rest.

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
    // U3: the set_pathname half.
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
    // U3: the set_href and set_host half.
}

#[test]
fn spaces_spaces() {
    assert_eq!(
        ok("http://www.google.com/%37/ /").href(),
        "http://www.google.com/%37/%20/"
    );
    // U3: the set_href step.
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
fn nodejs2_and_nodejs3() {
    // The parse step of nodejs2 and nodejs3; U3: the set_search step and the asserts after it.
    assert_eq!(ok("data:space    ?test").search(), "?test");
    assert_eq!(ok("data:space    ?test#test").search(), "?test");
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
    // U3: get_origin() == "http://d:2".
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
    // U3: get_origin() == "null".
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
        let url = ok(format!("http://{input}/"));
        assert_eq!(url.hostname(), expected, "{input}");
        let round_trip = ok(url.href());
        assert_eq!(round_trip.href(), url.href());
        // U3: the 2 set_hostname steps.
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
    // The parse step; U3: set_pathname("//..") and the validate() after it.
    assert!(ok("blob:/?").validate());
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
    // U3: the set_href step.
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
    let url = with_base("C|", &file).unwrap();
    assert_eq!(url.href(), "file:///C:");
    assert!(!url.has_opaque_path());
    let relative = with_base("x", &url).unwrap();
    assert_eq!(relative.href(), "file:///C:/x");
    // U3: the set_hostname step.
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
            // U3: the set_host half.
        }
    }
}

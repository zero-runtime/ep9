// Ported for ep9 from ada-url tests/max_length_fuzzer.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! ada's `tests/max_length_fuzzer.cpp` (rule P-3; R38 phase U3): with a limit of 512 bytes, no
//! parse, no parse against a base and no setter makes an href longer than the limit. ada sets
//! one process-wide limit for the whole program; here every parse takes [`Options`] with it,
//! and a URL keeps it for its setters. ada runs each step on `ada::url` and on
//! `url_aggregator`; here the one URL type (R38 D-2). Each step also checks `validate()` (not in
//! ada).
//!
//! ```text
//!  parse           each input, with the limit
//!  parse + base    each input against each base
//!  setters         each start URL, each value: the 9 setters and set_href in ada's order
//!  cumulative      each start URL: for each value in turn, set_username, set_pathname,
//!                  set_search, set_hash on the same URL
//! ```
//!
//! Hosts that ada's lists name and that are not example hosts are example hosts here, and a
//! URL with credentials has a host under `.invalid` (the comments say where).

use ep9_url::{Options, Url, parse_with};

/// ada's `kMaxLength`.
const MAX_LENGTH: u32 = 512;

/// ada's `set_max_input_length(kMaxLength)`.
const LIMIT: Options = Options {
    max_input_length: MAX_LENGTH,
};

/// ada's `check_length`, and `validate()`.
fn check_length(url: &Url, context: &str) {
    assert!(
        url.as_bytes().len() <= MAX_LENGTH as usize,
        "FAIL [{context}]: href size {} passes the limit {MAX_LENGTH}",
        url.as_bytes().len()
    );
    assert!(url.validate(), "[{context}]: validate() is false");
}

/// ada's `try_setters`: the 9 setters and set_href, in ada's order.
fn try_setters(url: &mut Url, val: &[u8]) {
    url.set_protocol(val);
    check_length(url, "set_protocol");
    url.set_username(val);
    check_length(url, "set_username");
    url.set_password(val);
    check_length(url, "set_password");
    url.set_hostname(val);
    check_length(url, "set_hostname");
    url.set_host(val);
    check_length(url, "set_host");
    url.set_pathname(val);
    check_length(url, "set_pathname");
    url.set_search(val);
    check_length(url, "set_search");
    url.set_hash(val);
    check_length(url, "set_hash");
    url.set_port(val);
    check_length(url, "set_port");
    url.set_href(val);
    check_length(url, "set_href");
}

/// ada's `inputs`.
fn inputs() -> Vec<Vec<u8>> {
    let r = |c: char, n: usize| c.to_string().repeat(n);
    let mut v: Vec<String> = vec![
        // Basic URLs
        "http://x/".into(),
        "https://example.com/path?query=1#hash".into(),
        "ftp://ftp.example.com/pub/file.txt".into(),
        // ada: a public WebSocket echo host.
        "ws://echo.example.org/".into(),
        "wss://secure.example.com:8443/chat".into(),
        "file:///tmp/test.txt".into(),
        // Non-special schemes
        "foo://bar/baz".into(),
        "custom-scheme://host/path".into(),
        // Percent-encoding expansion (spaces -> %20, 3x)
        format!("http://x/{}y", r(' ', 200)),
        format!("http://x/{}end", r(' ', 170)),
        // Percent-encoding via braces and angle brackets
        format!("http://x/{}y", r('{', 200)),
        format!("http://x/{}y", r('<', 200)),
        // Control characters that get percent-encoded
        format!("http://x/{}y", r('\x01', 200)),
        format!("http://x/{}y", r('\x7f', 200)),
        // Long paths (just under and just over the limit)
        format!("http://x/{}", r('a', 500)),
        format!("http://x/{}", r('a', 510)),
        // Long hostnames
        format!("http://{}.com/", r('a', 500)),
        // Long query strings
        format!("http://x/?{}", r('q', 500)),
        // Long hash
        format!("http://x/#{}", r('h', 500)),
        // Username/password
        format!("http://{}:{}@x/", r('u', 200), r('p', 200)),
        // Port edge cases
        "http://x:65535/".into(),
        "http://x:0/".into(),
        // IPv6
        "http://[::1]/path".into(),
        "http://[2001:db8::1]:8080/".into(),
        // Empty components
        "http://x".into(),
        "http://x?".into(),
        "http://x#".into(),
        // Opaque paths
        "data:text/html,<h1>Hello</h1>".into(),
        "javascript:void(0)".into(),
        // ada: a mail address with another local part.
        "mailto:x@example.com".into(),
        // Mixed case scheme
        "HTTP://EXAMPLE.COM/PATH".into(),
        // Relative-looking inputs (parsed as absolute)
        "//example.com/path".into(),
        "../relative/path".into(),
        "/absolute/path".into(),
        // Tab and newline stripping
        "htt\tp://ex\nample.com/pa\rth".into(),
        // Backslash normalization
        "http://x\\path\\to\\file".into(),
        // Dots in paths
        "http://x/a/b/../c/./d/../e".into(),
    ];
    // Already-encoded input: 10 lines of 15 "%20", then 7 more, then "y".
    v.push(format!("http://x/{}y", "%20".repeat(157)));
    v.into_iter().map(String::into_bytes).collect()
}

/// ada's `setter_values`.
fn setter_values() -> Vec<Vec<u8>> {
    let r = |c: char, n: usize| c.to_string().repeat(n);
    [
        String::new(),
        "a".into(),
        r('x', 512),
        r(' ', 200),
        r('{', 200),
        r('\x01', 100),
        "http".into(),
        "https".into(),
        "ftp".into(),
        "wss".into(),
        "custom".into(),
        r('u', 300),
        "8080".into(),
        "65535".into(),
        "?query=value".into(),
        "#fragment".into(),
        "/path/to/resource".into(),
        r('/', 200),
        format!("{}20", r('%', 100)),
    ]
    .into_iter()
    .map(String::into_bytes)
    .collect()
}

/// ada's `start_urls`.
const START_URLS: [&str; 3] = [
    "http://x/",
    // ada: credentials on example.com.
    "https://user:pass@host.invalid:8080/path?q=1#frag",
    "foo://bar/baz",
];

#[test]
fn parse() {
    for input in inputs() {
        if let Ok(url) = parse_with(&input, None, &LIMIT) {
            check_length(&url, "parse");
        }
    }
}

#[test]
fn parse_with_base() {
    let bases = ["http://x/", "https://example.com/a/b/c", "foo://bar/baz"];
    for input in inputs() {
        for base in bases {
            let Ok(base) = parse_with(base.as_bytes(), None, &LIMIT) else {
                continue;
            };
            if let Ok(url) = parse_with(&input, Some(&base), &LIMIT) {
                check_length(&url, "parse(base)");
            }
        }
    }
}

#[test]
fn setters() {
    let mut started = 0;
    for start in START_URLS {
        for val in setter_values() {
            if let Ok(mut url) = parse_with(start.as_bytes(), None, &LIMIT) {
                started += 1;
                try_setters(&mut url, &val);
            }
        }
    }
    // Every start URL parses under the limit, so no case is left out.
    assert_eq!(started, START_URLS.len() * setter_values().len());
}

#[test]
fn cumulative_setters() {
    for start in START_URLS {
        let Ok(mut url) = parse_with(start.as_bytes(), None, &LIMIT) else {
            panic!("{start} does not parse under the limit");
        };
        for val in setter_values() {
            url.set_username(&val);
            check_length(&url, "cumulative set_username");
            url.set_pathname(&val);
            check_length(&url, "cumulative set_pathname");
            url.set_search(&val);
            check_length(&url, "cumulative set_search");
            url.set_hash(&val);
            check_length(&url, "cumulative set_hash");
        }
        // The values grow the URL: the limit must have refused some (the href is near it).
        assert!(url.as_bytes().len() > 100, "{start}: {}", url.href());
    }
}

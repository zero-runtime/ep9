//! The fast paths of ep9_url (R38 sections 9.5 and 10.4; phase U5a): each fast path equals the
//! general parser, byte for byte. The mirror of ada-url's `fuzz/simple_absolute.cc`: its
//! candidate URLs (a scheme, a host, a path, a query and a fragment from fixed lists, then an
//! insert and a set byte), the raw bytes after `http://` or `https://`, and its anchors. ada
//! compares its 2 URL types; the port has one (R38 D-2), so it compares the parse with the
//! fast entries on and the general parser alone (the `cfg(fuzzing)` hooks of `Options`). No
//! ada code is copied. Not in FUZZ_SMOKE: CI builds it and replays its seeds (`-runs=0`).
//!
//! ```text
//! input: bytes 0-4 = the list index of the scheme, host, path, query and fragment (each mod
//!   its list length), byte 5 = flags, then (bit 0) a length byte (mod 25), a position byte and
//!   the inserted bytes, then (bit 1) a position byte and the byte to set; the rest is the raw
//!   input (at most 512 bytes; "https://" before it when its first byte is odd, else
//!   "http://")
//!   flags bit 2: the candidate and the raw input also against the 3 fixed BASES, and the raw
//!   input with no prefix against them (the relative fast path)
//! each input (the candidate, the raw input, the 22 anchors of ada):
//!   parse_with = fuzz_parse_general: both fail, or the same URL (with no base: equal, the
//!     host type and the limit too; with a base: the href, the 8 offsets, the scheme type,
//!     the opaque path flag and the limit: the host type of a relative hit may be the base's)
//!   fuzz_fast_entry, the fast path alone with no gate: a hit is valid and ASCII and equals
//!     the general result
//!   a URL: the href parses again to itself; set_href of its href on a clone gives true and
//!     the same href; validate()
//! crash = a panic or an abort anywhere, or a URL that breaks a rule above
//! ```
//!
//! The same compares run in the crate's tests (`crates/ep9_url/tests/support/fast_paths.rs`:
//! every L1 data string, 200,000 seeded inputs, ada's `simple_absolute_fuzz` and roller), so a
//! false report shows there first.
#![no_main]

use ep9_url::{Options, ParseError, Url, parse_with};
use libfuzzer_sys::fuzz_target;

/// ada's `kSchemes`.
const SCHEMES: [&str; 8] = [
    "http://", "https://", "HTTP://", "Https://", "http:", "https:", "htTP://", "HTTPS://",
];

/// ada's `kHosts` (where ada names a real site, an example name stands in).
const HOSTS: [&str; 20] = [
    "example.com",
    "www.example.com",
    "WWW.Example.COM",
    "a",
    "a.b.c",
    "maps.example.org",
    "192.168.0.1",
    "0x7f.1",
    "127.1",
    "0",
    "3232235777",
    "xn--nxasmq6b.invalid",
    "xn--a",
    "XN--A",
    "user@example.com",
    "user:pass@example.com",
    "example.com:8080",
    "example.com:0",
    "example.com:65535",
    "",
];

/// ada's `kPaths`.
const PATHS: [&str; 16] = [
    "",
    "/",
    "/path",
    "/path/file.js",
    "/a/./b/../c",
    "/foo/%2e",
    "/foo/%2e%2e",
    "/foo/%2E%2E/bar",
    "/path with space",
    "/path\twith\ttab",
    "\\path",
    "/continue=https%3A%2F%2Fexample.com%2F",
    "/imghp",
    "/./",
    "/../",
    "/%2e%2e%2f",
];

/// ada's `kQueries`.
const QUERIES: [&str; 6] = [
    "",
    "?",
    "?q=1",
    "?hl=en&tab=wi",
    "?continue=https%3A%2F%2Fexample.com%2F",
    "?a=1&b=2&c=3",
];

/// ada's `kFrags`.
const FRAGS: [&str; 5] = ["", "#", "#frag", "#x%20y", "#/"];

/// ada's `kAnchors` (where ada names a real site, an example name stands in).
const ANCHORS: [&str; 22] = [
    "https://example.com",
    "https://example.com/",
    "https://example.com?q=1",
    "https://example.com#frag",
    "https://example.com/?q=1#frag",
    "http://www.example.com/path/file.js",
    "http://WWW.Example.COM/file.js",
    "https://www.example.org/imghp?hl=en&tab=wi",
    "http://192.168.0.1/x",
    "http://0x7f.1/",
    "https://user:pass@example.com/x",
    "https://example.com:8080/x",
    "https://example.com/a/./b/../c",
    "https://example.com/foo/%2e%2e",
    "https://xn--nxasmq6b.invalid/",
    "https://xn--a/",
    "http://foo.0xffffffff/",
    "http://example.0x/",
    "https://example.com:0080/x",
    "http://@19%2E68.1.10.",
    "http://19%2E68.1.10.",
    "http://0xffffffff.",
];

/// The bases of the relative fast path: a path and a query and a fragment, an IPv4 host (the
/// host type of a hit is the base's), a path that ends in a slash.
const BASES: [&str; 3] = [
    "https://example.com/a/b/c?query#hash",
    "http://1.2.3.4/a/b",
    "ws://h/dir/",
];

/// A reader of the input bytes: 0 after the end.
struct Bytes<'a>(&'a [u8]);

impl Bytes<'_> {
    fn byte(&mut self) -> u8 {
        match self.0.split_first() {
            Some((&b, rest)) => {
                self.0 = rest;
                b
            }
            None => 0,
        }
    }

    fn take(&mut self, n: usize) -> &[u8] {
        let (head, rest) = self.0.split_at(n.min(self.0.len()));
        self.0 = rest;
        head
    }
}

fuzz_target!(|data: &[u8]| {
    let mut bytes = Bytes(data);
    let mut candidate = Vec::new();
    candidate.extend_from_slice(SCHEMES[usize::from(bytes.byte()) % SCHEMES.len()].as_bytes());
    candidate.extend_from_slice(HOSTS[usize::from(bytes.byte()) % HOSTS.len()].as_bytes());
    candidate.extend_from_slice(PATHS[usize::from(bytes.byte()) % PATHS.len()].as_bytes());
    candidate.extend_from_slice(QUERIES[usize::from(bytes.byte()) % QUERIES.len()].as_bytes());
    candidate.extend_from_slice(FRAGS[usize::from(bytes.byte()) % FRAGS.len()].as_bytes());
    let flags = bytes.byte();
    if flags & 1 != 0 {
        let len = usize::from(bytes.byte()) % 25;
        let at = usize::from(bytes.byte()) % (candidate.len() + 1);
        let mid = bytes.take(len).to_vec();
        candidate.splice(at..at, mid);
    }
    if flags & 2 != 0 {
        let at = usize::from(bytes.byte()) % candidate.len();
        candidate[at] = bytes.byte();
    }
    let with_bases = flags & 4 != 0;
    check(&candidate, with_bases);

    let raw = bytes.take(512);
    if let Some(&first) = raw.first() {
        let prefix: &[u8] = if first & 1 != 0 {
            b"https://"
        } else {
            b"http://"
        };
        check(&[prefix, raw].concat(), with_bases);
        if with_bases {
            relative(raw);
        }
    }
    for anchor in ANCHORS {
        check(anchor.as_bytes(), false);
    }
});

/// The checks of one input (module docs), alone and (with `with_bases`) against the BASES.
fn check(input: &[u8], with_bases: bool) {
    one(input, None, &Options::default());
    if with_bases {
        relative(input);
    }
}

/// The checks of one input against each of the BASES only.
fn relative(input: &[u8]) {
    let options = Options::default();
    for base in BASES {
        let base = parse_with(base.as_bytes(), None, &options).expect("a fixed base parses");
        one(input, Some(&base), &options);
    }
}

/// The checks of one input against an optional base URL.
fn one(input: &[u8], base: Option<&Url>, options: &Options) {
    let got = parse_with(input, base, options);
    let general = options.fuzz_parse_general(input, base);
    match (&got, &general) {
        (Ok(fast), Ok(general)) => same(fast, general, base.is_some()),
        (Err(ParseError::Invalid), Err(ParseError::Invalid)) => {}
        _ => panic!("parse and the general parser differ (Ok or Err)"),
    }
    if let Some(hit) = options.fuzz_fast_entry(input, base) {
        assert!(hit.as_bytes().is_ascii(), "a hit is not ASCII");
        assert!(hit.validate(), "a hit is not valid");
        match &general {
            Ok(general) => same(&hit, general, base.is_some()),
            Err(_) => panic!("a fast path hit where the general parser fails"),
        }
    }
    let Ok(url) = got else {
        return;
    };
    match parse_with(url.as_bytes(), None, options) {
        Ok(again) => assert!(again.href() == url.href(), "the href is not idempotent"),
        Err(_) => panic!("the href does not parse again"),
    }
    let mut copy = url.clone();
    assert!(
        copy.set_href(url.as_bytes()),
        "set_href of the href gives false"
    );
    assert!(copy.href() == url.href(), "set_href of the href changes it");
    assert!(copy.validate(), "validate() after set_href");
}

/// Fast = general for one URL (module docs).
fn same(fast: &Url, general: &Url, relative: bool) {
    if !relative {
        assert!(
            fast == general,
            "a fast path URL differs from the general one"
        );
        return;
    }
    assert!(fast.href() == general.href(), "the href differs");
    assert!(
        fast.components() == general.components(),
        "the offsets differ"
    );
    assert!(
        fast.scheme_type() == general.scheme_type(),
        "the scheme type differs"
    );
    assert!(
        fast.has_opaque_path() == general.has_opaque_path(),
        "the opaque path flag differs"
    );
    assert!(
        fast.max_input_length() == general.max_input_length(),
        "the limit differs"
    );
}

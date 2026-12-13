//! The setters of ep9_url (R38 sections 4.3 and 9.5; phase U3): a random chain of setter calls
//! on one URL, the mirror of the setter parts of ada-url's `fuzz/parse.cc` (the fixed-order
//! setters, the setter chain, set_href, the clear methods, href_from_file, get_origin), of the
//! setter part of `fuzz/max_length.cc` (chains under a length limit) and of `length_fuzz` in
//! `tests/basic_fuzzer.cpp`. No ada code is copied. Not in FUZZ_SMOKE: CI builds it and
//! replays its seeds (`-runs=0`); it joins FUZZ_SMOKE only after its first clean mutation run
//! (route URL-FUZZ-FIRST).
//!
//! ```text
//! input: byte 0 = flags, then (bit 4) bytes 1-2 = the limit (u16 LE), then pieces cut at NUL
//!   bits 0-3: the start URL: 0 ..= 14 a fixed start (STARTS); 15: the first piece is its text
//!   bit 4:    a length limit (Options::max_input_length) for the start and every step; else
//!             the default (u32::MAX)
//!   bit 5:    ada's fixed order: each step value goes to the 9 setters in the order of
//!             parse.cc (protocol, username, password, hostname, host, pathname, search,
//!             hash, port), and its op is not read
//! each later piece is one step (at most MAX_STEPS; an empty piece is skipped):
//!   byte 0 = the op (mod 15): 0 set_href, 1 set_protocol, 2 set_username, 3 set_password,
//!            4 set_host, 5 set_hostname, 6 set_port, 7 set_pathname, 8 set_search,
//!            9 set_hash, 10 clear_port, 11 clear_search, 12 clear_hash,
//!            13 href_from_file of the value, 14 origin
//!            bit 7: each byte 0x01 of the value becomes 0x00 (so a value can hold a NUL)
//!   the rest = the value
//! each step:  a setter that gives false leaves the URL equal to its clone (rule P-2);
//!             set_href gives can_parse_with(value) with the URL's limit, and when it gives
//!             true the URL equals parse_with(value) (ada :541); a clear method clears its part
//!             (ada's checks after clear_port, clear_search, clear_hash); on a file URL, a host
//!             setter that gives true leaves no host "localhost" (ada :865-869) and set_pathname
//!             no first drive letter with "|" (ada :1704-1714)
//! each URL:   the href is ASCII (I-1); validate() (I-2); the href fits the limit, and the URL
//!             keeps the limit it started with; the getters rebuild the href; the href parses
//!             again (the same limit) to the same URL (rule P-2; not the host type, and a file
//!             URL that the protocol setter made parses to its href with the host "localhost"
//!             made empty and a first drive letter "C|" written "C:": see file_reparse_href);
//!             to_string, to_diagram, components and the has_* tests run
//! origin:     ASCII; "null", or an origin that parses to a URL with the same origin
//! href_from_file: a result is ASCII, fits the limit and parses (the same limit) to itself
//! crash = a panic or an abort anywhere, or a URL or a step that breaks a rule above
//! ```
//!
//! The same checks run on 100,000 seeded chains in the crate's tests
//! (`crates/ep9_url/tests/support/mutation.rs`, `seeded_setter_chains`), so a false report
//! shows there first. A report of "parses again to the same URL" or of "a setter that gives
//! false leaves the URL as it was" is first run on ada C++ v4.1.1 (R38 section 9.5, the triage
//! of the 2 checks): the same result there keeps the port and weakens the check.
#![no_main]

use std::borrow::Cow;

use ep9_url::{Options, Url, can_parse_with, href_from_file_with, parse_with};
use libfuzzer_sys::fuzz_target;

/// The fixed start URLs (flags bits 0-3).
const STARTS: [&[u8]; 15] = [
    // The start of ada's setter chain in parse.cc, with a host under .invalid (ada's start has
    // credentials on another host).
    b"https://user:pass@host.invalid:8080/path?query=1#hash",
    // The start of ada's fixed-order setters in parse.cc (ada's names its own site).
    b"https://www.example.com",
    // The start of max_length.cc and of length_fuzz.
    b"http://x/",
    b"file:///C:/dir/file.txt",
    b"file://server/share/x",
    b"sc://host/p?q#f",
    b"sc:opaque",
    b"data:text/plain,a b",
    b"blob:https://example.com/uuid",
    b"http://[::1]:8080/",
    b"http://192.0.2.1/a/b",
    b"non-spec:/.//p",
    b"ws://example.com/chat",
    b"sc://",
    b"ftp://example.org/dir/",
];

/// The most steps of one input (ada: 8 in parse.cc, 16 in max_length.cc, 20 in length_fuzz).
const MAX_STEPS: usize = 32;

/// ada's fixed order of parse.cc (flags bit 5), as op numbers: protocol, username, password,
/// hostname, host, pathname, search, hash, port.
const FIXED_ORDER: [u8; 9] = [1, 2, 3, 5, 4, 7, 8, 9, 6];

fuzz_target!(|data: &[u8]| {
    let Some((&flags, rest)) = data.split_first() else {
        return;
    };
    let (options, rest) = if flags & 0x10 != 0 {
        let Some((limit, rest)) = rest.split_first_chunk::<2>() else {
            return;
        };
        let max_input_length = u32::from(u16::from_le_bytes(*limit));
        (Options { max_input_length }, rest)
    } else {
        (Options::default(), rest)
    };
    let mut pieces = rest.split(|&b| b == 0);
    let start = match flags & 0x0f {
        15 => pieces.next().unwrap_or_default(),
        n => STARTS[usize::from(n)],
    };
    let Ok(mut url) = parse_with(start, None, &options) else {
        return;
    };
    rules(&url, &options);
    for piece in pieces.filter(|p| !p.is_empty()).take(MAX_STEPS) {
        let (op, value) = (piece[0], &piece[1..]);
        let value: Cow<'_, [u8]> = if op & 0x80 != 0 {
            Cow::Owned(value.iter().map(|&b| if b == 1 { 0 } else { b }).collect())
        } else {
            Cow::Borrowed(value)
        };
        if flags & 0x20 != 0 {
            for op in FIXED_ORDER {
                step(&mut url, op, &value, &options);
            }
        } else {
            step(&mut url, (op & 0x7f) % 15, &value, &options);
        }
    }
});

/// One step (module docs), then the rules of the URL.
fn step(url: &mut Url, op: u8, value: &[u8], options: &Options) {
    let before = url.clone();
    let returned = match op {
        0 => {
            let parsed = url.set_href(value);
            assert!(
                parsed == can_parse_with(value, None, options),
                "set_href and can_parse differ"
            );
            // ada :541: on success the URL is the parse of the value (the same limit).
            assert!(
                !parsed || parse_with(value, None, options).is_ok_and(|direct| *url == direct),
                "set_href gave true and the URL is not the parse of the value"
            );
            Some(parsed)
        }
        1 => Some(url.set_protocol(value)),
        2 => Some(url.set_username(value)),
        3 => Some(url.set_password(value)),
        4 => Some(url.set_host(value)),
        5 => Some(url.set_hostname(value)),
        6 => Some(url.set_port(value)),
        7 => Some(url.set_pathname(value)),
        8 => {
            url.set_search(value);
            None
        }
        9 => {
            url.set_hash(value);
            None
        }
        10 => {
            url.clear_port();
            assert!(
                !url.has_port() && url.port().is_empty(),
                "clear_port left a port"
            );
            None
        }
        11 => {
            url.clear_search();
            assert!(
                !url.has_search() && url.search().is_empty(),
                "clear_search left a query"
            );
            None
        }
        12 => {
            url.clear_hash();
            assert!(
                !url.has_hash() && url.hash().is_empty(),
                "clear_hash left a fragment"
            );
            None
        }
        13 => {
            from_file(value, options);
            return;
        }
        _ => {
            origin(url);
            return;
        }
    };
    if returned == Some(false) {
        assert!(
            *url == before,
            "a setter gave false and changed the URL (P-2)"
        );
    }
    if returned == Some(true) && url.protocol() == "file:" {
        // The 2 forms that file_reparse_href lets a parse change come only from the protocol
        // setter: the host setters make "localhost" empty (ada :865-869) and set_pathname
        // writes a first drive letter with ":" (ada :1704-1714).
        match op {
            4 | 5 => assert!(
                url.hostname() != "localhost",
                "a host setter left the host localhost on a file URL"
            ),
            7 => assert!(
                !bar_drive_letter(url.pathname()),
                "set_pathname left a drive letter with | on a file URL"
            ),
            _ => {}
        }
    }
    rules(url, options);
}

/// The rules every URL keeps (module docs).
fn rules(url: &Url, options: &Options) {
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
    let Ok(again) = parse_with(href, None, options) else {
        panic!("the href does not parse again");
    };
    if let Some(expected) = file_reparse_href(url) {
        // A file URL that the protocol setter made (the triage of the module docs: the same
        // result in ada keeps the port and weakens the check for that class).
        assert!(
            again.href() == expected,
            "a file URL from the protocol setter parses again to another href"
        );
    } else {
        // The same URL: every part but the host type, which is not public. A domain or an
        // opaque host leaves ada's host type as it was (ada reads it nowhere), and a parse
        // starts from DEFAULT, so it can differ (crates/ep9_url/src/host.rs, "The host type").
        assert!(
            again.as_bytes() == href
                && again.components() == url.components()
                && again.scheme_type() == url.scheme_type()
                && again.has_opaque_path() == url.has_opaque_path(),
            "the href parses again to another URL (P-2)"
        );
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

/// Whether the first segment of a pathname is a Windows drive letter with "|": a letter and
/// "|", then the end or "/". A parse of a file URL writes it with ":" (ada
/// url_aggregator.cpp:1704-1714, the path state of the URL Standard).
fn bar_drive_letter(pathname: &str) -> bool {
    matches!(pathname.as_bytes(), [b'/', letter, b'|', rest @ ..]
        if letter.is_ascii_alphabetic() && matches!(rest.first(), None | Some(b'/')))
}

/// The href that a parse gives for a file URL with the host "localhost" or a first drive
/// letter with "|", or None for any other URL. Only the protocol setter makes such a URL: it
/// changes the scheme and keeps the host and the path (the scheme state with a state override
/// of the URL Standard; ada parse_scheme_with_colon, url_aggregator.cpp:44-125), so
/// `http://localhost/C|/a` becomes `file://localhost/C|/a`. A parse makes the host "localhost"
/// empty and writes the drive letter with ":": `file:///C:/a`. A file URL has no credentials
/// and no port, so its href is `file://`, the host, the pathname, then the query and the
/// fragment.
fn file_reparse_href(url: &Url) -> Option<String> {
    let (localhost, path) = (url.hostname() == "localhost", url.pathname());
    let drive = bar_drive_letter(path);
    if url.protocol() != "file:" || !(localhost || drive) {
        return None;
    }
    let rest = url
        .href()
        .strip_prefix("file://")
        .and_then(|r| r.strip_prefix(url.host()))
        .and_then(|r| r.strip_prefix(path))
        .expect("a file href is file://, the host, the pathname, then the rest");
    let mut out = String::from("file://");
    if !localhost {
        out.push_str(url.host());
    }
    if drive {
        // ASCII: the href is ASCII (I-1, checked first).
        out.push_str(&path[..2]);
        out.push(':');
        out.push_str(&path[3..]);
    } else {
        out.push_str(path);
    }
    out.push_str(rest);
    Some(out)
}

/// The origin of the URL (module docs).
fn origin(url: &Url) {
    let origin = url.origin();
    assert!(origin.is_ascii(), "the origin is not ASCII");
    if origin != "null" {
        match parse_with(origin.as_bytes(), None, &Options::default()) {
            Ok(again) => assert!(
                again.origin() == origin,
                "the origin parses to another origin"
            ),
            Err(_) => panic!("the origin does not parse"),
        }
    }
}

/// `href_from_file_with` of the value (module docs).
fn from_file(value: &[u8], options: &Options) {
    let Some(href) = href_from_file_with(value, options) else {
        return;
    };
    assert!(href.is_ascii(), "the file href is not ASCII");
    assert!(
        href.len() as u64 <= u64::from(options.max_input_length),
        "the file href passes the limit"
    );
    match parse_with(&href, None, options) {
        Ok(url) => assert!(
            url.as_bytes() == href.as_slice(),
            "the file href parses again to another href"
        ),
        Err(_) => panic!("the file href does not parse"),
    }
}

/// The href rebuilt from the getters and the `has_*` tests by the URL serializer of the URL
/// Standard (the function of url_parse and of the seeded test): scheme, `//` and the
/// credentials and host when there is a host, `/.` for a path that starts with `//` and has no
/// host (not opaque), the path, the query and the fragment (an empty one keeps its `?` or `#`).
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

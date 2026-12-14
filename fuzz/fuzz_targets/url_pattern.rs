//! The URLPattern code of ep9_url (R38 section 9.5, the `url_pattern` row; phase U6b): the
//! tokenizer, the 2 parsers, the canonicalizers, the component compile and the match paths,
//! the mirror of ada-url's `fuzz/url_pattern.cc` at v4.1.1 with a regex provider that runs no
//! regex (its answer is a hash of the source and the input). No ada code is copied. Not in
//! FUZZ_SMOKE: CI builds it and replays its seeds (`-runs=0`); its mutation runs are month-end
//! only (R38 section 9.5).
//!
//! ```text
//! input: byte 0 = flags, byte 1 = the subset mask, then pieces cut at NUL (a missing piece
//!   is empty); each byte of a piece is taken mod 128 (ada's to_ascii), each piece is cut to
//!   its length (ada's ConsumeRandomLengthString bound)
//!   flags bit 0: options.ignore_case; bits 1-3: the member of the one-member init (0-7, in
//!   the order protocol, username, password, hostname, port, pathname, search, hash)
//!   p0, p1    source 1 = "/" p0 "/" p1 (50, 50); source 2 = "https://ada-url.com/*"
//!   p2, p3    the base of source 1 = "/" p2 "/" p3 (50, 50); of source 2 "https://ada-url.com"
//!   p4, p5    the test input = "https://" p4 "/" p5 (30, 20); its base "https://ada-url.com"
//!   p6        the value of the one-member init (50)
//!   p7-p14    the init of all 8 members (10, 10, 10, 20, 5, "/" 20, 10, 10)
//!   p15       the pathname "/" p15 (20) of an init with baseURL "https://example.com"
//!   p16, p17  the pathname "/" p16 (15) and the baseURL "https://" p17 (20) of an init
//!   p18-p25   the subset init, the members of the mask bits 0-7 in ada's order: protocol (8),
//!             hostname (20), port (5), pathname "/" (20), search, hash, username, password
//!             (10 each)
//! for each source: the pattern alone, with its base, with its base and the options; then
//!   the 4 inits (one member with the source's base, all members, the 2 baseURL inits, the
//!   subset); for each pattern that parses: the getters, ignore_case, has_regexp_groups, and
//!   exec and test on the test input (alone, with its base, as an init pathname),
//!   test_components on the parts of the parsed test input, and match
//! checks: exec gives a result exactly when test gives true (each of the 3 inputs); each
//!   regex source and each input the provider gets is ASCII
//! crash = a panic or an abort anywhere, or a check above that fails
//! ```
#![no_main]

use std::convert::Infallible;

use ep9_url::pattern::{
    RegexProvider, UrlPattern, UrlPatternInit, UrlPatternInput, UrlPatternOptions,
    UrlPatternResult, UrlPatternResultInput,
};
use libfuzzer_sys::fuzz_target;

/// The provider that runs no regex: a regex is its source, and an input matches when the
/// FNV-1a hash of the source, a 0 byte and the input is even. `search` gives, on a match, one
/// value for each `(` of the source: missing when bit `k` (mod 64) of the hash of the input,
/// a 0 byte and the source is set, else the first `k` bytes of the input for the value `k`
/// (cut to the input). So `exec` and `test` must agree.
struct NoRegex;

/// The FNV-1a 64 hash of `source`, a 0 byte and `input`.
fn hash(source: &str, input: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in source.as_bytes().iter().chain(&[0]).chain(input.as_bytes()) {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

impl RegexProvider for NoRegex {
    type Regex = String;
    type Error = Infallible;

    fn create(&mut self, pattern: &str, _: bool) -> Result<Option<String>, Infallible> {
        assert!(pattern.is_ascii(), "a regex source that is not ASCII");
        Ok(Some(pattern.to_string()))
    }

    fn search(
        &mut self,
        input: &str,
        re: &String,
    ) -> Result<Option<Vec<Option<String>>>, Infallible> {
        if !self.is_match(input, re)? {
            return Ok(None);
        }
        let n = re.bytes().filter(|&c| c == b'(').count();
        let h = hash(input, re);
        Ok(Some(
            (0..n)
                .map(|k| {
                    // Bit k (mod 64) of a second hash: set, the value is missing.
                    if (h >> (k % 64)) & 1 == 1 {
                        None
                    } else {
                        input.get(..k.min(input.len())).map(str::to_string)
                    }
                })
                .collect(),
        ))
    }

    fn is_match(&mut self, input: &str, re: &String) -> Result<bool, Infallible> {
        assert!(input.is_ascii(), "a component input that is not ASCII");
        Ok(hash(re, input) % 2 == 0)
    }
}

/// The pieces of the input (the module docs).
struct Pieces<'a> {
    rest: std::slice::Split<'a, u8, fn(&u8) -> bool>,
}

impl Pieces<'_> {
    /// The next piece, mod 128 and cut to `max` bytes (empty when there is none).
    fn next(&mut self, max: usize) -> Vec<u8> {
        let piece = self.rest.next().unwrap_or_default();
        piece.iter().take(max).map(|b| b % 128).collect()
    }

    /// `prefix` and the next piece.
    fn after(&mut self, prefix: &[u8], max: usize) -> Vec<u8> {
        let mut out = prefix.to_vec();
        out.extend(self.next(max));
        out
    }
}

/// The member `index` (0-7, ada's init order) of `init`.
fn member(init: &mut UrlPatternInit, index: u8) -> &mut Option<Vec<u8>> {
    match index {
        0 => &mut init.protocol,
        1 => &mut init.username,
        2 => &mut init.password,
        3 => &mut init.hostname,
        4 => &mut init.port,
        5 => &mut init.pathname,
        6 => &mut init.search,
        _ => &mut init.hash,
    }
}

/// Reads every field of a match result (ada's exercise_match_result).
fn read_result(result: &UrlPatternResult) -> usize {
    let mut len = 0;
    for c in [
        &result.protocol,
        &result.username,
        &result.password,
        &result.hostname,
        &result.port,
        &result.pathname,
        &result.search,
        &result.hash,
    ] {
        len += c.input.len();
        for (name, value) in &c.groups {
            len += name.len() + value.as_ref().map_or(0, Vec::len);
        }
    }
    for input in &result.inputs {
        if let UrlPatternResultInput::String(s) = input {
            len += s.len();
        }
    }
    len
}

/// The checks of one pattern (ada's exercise_result and exercise_exec_and_test).
fn exercise(pattern: &UrlPattern<NoRegex>, test_input: &[u8], test_base: &[u8]) {
    let mut provider = NoRegex;
    let mut len = 0usize;
    for getter in [
        pattern.get_protocol(),
        pattern.get_username(),
        pattern.get_password(),
        pattern.get_hostname(),
        pattern.get_port(),
        pattern.get_pathname(),
        pattern.get_search(),
        pattern.get_hash(),
    ] {
        len += getter.len();
    }
    len += usize::from(pattern.ignore_case()) + usize::from(pattern.has_regexp_groups());

    let path_init = UrlPatternInit {
        pathname: Some(test_input.to_vec()),
        ..UrlPatternInit::default()
    };
    for (what, input, base) in [
        ("the string", UrlPatternInput::String(test_input), None),
        (
            "the string with its base",
            UrlPatternInput::String(test_input),
            Some(test_base),
        ),
        ("the init", UrlPatternInput::Init(&path_init), None),
    ] {
        let exec = pattern.exec(&mut provider, input, base);
        let test = pattern.test(&mut provider, input, base);
        let exec_matched = matches!(exec, Ok(Some(_)));
        let test_matched = matches!(test, Ok(true));
        assert_eq!(exec_matched, test_matched, "exec and test differ on {what}");
        if let Ok(Some(result)) = &exec {
            len += read_result(result);
        }
    }

    // test_components on the parts of the parsed test input (ada passes the getters as they
    // are, with the protocol's ":" and the delimiters of the search and hash).
    if let Ok(url) = ep9_url::parse(test_input, None) {
        let parts = [
            url.protocol(),
            url.username(),
            url.password(),
            url.hostname(),
            url.port(),
            url.pathname(),
            url.search(),
            url.hash(),
        ];
        let parts = parts.map(str::as_bytes);
        let _ = pattern.test_components(&mut provider, parts);
    }

    // match, the method under exec.
    let _ = pattern.r#match(&mut provider, UrlPatternInput::String(test_input), None);
    std::hint::black_box(len);
}

/// The constructor with `provider`, then the checks when it parses.
fn try_pattern(
    input: UrlPatternInput<'_>,
    base: Option<&[u8]>,
    options: Option<&UrlPatternOptions>,
    test_input: &[u8],
    test_base: &[u8],
) {
    if let Ok(pattern) = UrlPattern::new(&mut NoRegex, input, base, options) {
        exercise(&pattern, test_input, test_base);
    }
}

fuzz_target!(|data: &[u8]| {
    let Some((&[flags, mask], rest)) = data.split_first_chunk::<2>() else {
        return;
    };
    let mut p = Pieces {
        rest: rest.split((|b| *b == 0) as fn(&u8) -> bool),
    };
    let mut source_1 = p.after(b"/", 50);
    source_1.extend(p.after(b"/", 50));
    let mut base_1 = p.after(b"/", 50);
    base_1.extend(p.after(b"/", 50));
    let mut test_input = p.after(b"https://", 30);
    test_input.extend(p.after(b"/", 20));
    let test_base: &[u8] = b"https://ada-url.com";
    let options = UrlPatternOptions {
        ignore_case: flags & 1 != 0,
    };

    let mut single = UrlPatternInit::default();
    *member(&mut single, (flags >> 1) & 7) = Some(p.next(50));
    let all = UrlPatternInit {
        protocol: Some(p.next(10)),
        username: Some(p.next(10)),
        password: Some(p.next(10)),
        hostname: Some(p.next(20)),
        port: Some(p.next(5)),
        pathname: Some(p.after(b"/", 20)),
        search: Some(p.next(10)),
        hash: Some(p.next(10)),
        base_url: None,
    };
    let base_in_init = UrlPatternInit {
        pathname: Some(p.after(b"/", 20)),
        base_url: Some(b"https://example.com".to_vec()),
        ..UrlPatternInit::default()
    };
    let fuzz_base = UrlPatternInit {
        pathname: Some(p.after(b"/", 15)),
        base_url: Some(p.after(b"https://", 20)),
        ..UrlPatternInit::default()
    };
    // The subset: ada's mask order (protocol, hostname, port, pathname, search, hash,
    // username, password) and lengths.
    let mut subset = UrlPatternInit::default();
    for (bit, index, prefix, max) in [
        (0, 0, &b""[..], 8),
        (1, 3, b"", 20),
        (2, 4, b"", 5),
        (3, 5, b"/", 20),
        (4, 6, b"", 10),
        (5, 7, b"", 10),
        (6, 1, b"", 10),
        (7, 2, b"", 10),
    ] {
        let value = p.after(prefix, max);
        if mask & (1 << bit) != 0 {
            *member(&mut subset, index) = Some(value);
        }
    }

    let sources: [(&[u8], &[u8]); 2] = [
        (&source_1, &base_1),
        (b"https://ada-url.com/*", b"https://ada-url.com"),
    ];
    for (source, base) in sources {
        let input = UrlPatternInput::String(source);
        try_pattern(input, None, None, &test_input, test_base);
        try_pattern(input, Some(base), None, &test_input, test_base);
        try_pattern(input, Some(base), Some(&options), &test_input, test_base);
        // An init with a base is a type error, as in ada's target.
        try_pattern(
            UrlPatternInput::Init(&single),
            Some(base),
            None,
            &test_input,
            test_base,
        );
        for init in [&all, &base_in_init, &fuzz_base, &subset] {
            try_pattern(
                UrlPatternInput::Init(init),
                None,
                None,
                &test_input,
                test_base,
            );
        }
    }
});

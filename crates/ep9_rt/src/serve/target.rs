//! The URL of a request of `Ep9.serve` (R40 3.4, fast path F6): the rule of `buildUrl` and
//! `newRequest` of `@hono/node-server` 2.1.13 (MIT), so a program sees the `req.url` that it
//! sees on node. Plain Rust.
//!
//! ```text
//!  target http://… or https://…     the href of the parsed target
//!  target /…   the host and the target need no parse  ─► "http://" + host + target   (no parse)
//!                the host of the request before: its "http://" + host is still there (Href)
//!                a % too: a parse keeps it, so the text is the href when nothing else in the
//!                target and in the host is a thing that a parse changes (percent_needs_no_parse)
//!              else the href of the parsed text; the parse must not change the host
//!  any other target (*, a:80)       refused
//!  refused: a backslash in the path, an encoded dot segment, a host that the parse changes, a
//!           text that does not parse ─► 400
//! ```

/// The target, or the host, of a request is refused (a 400 answer).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct BadTarget;

const SCHEME: &str = "http://";

/// The URL of a request. The next request writes into it again: with the same `Host` it writes
/// only its target.
#[derive(Default)]
pub(super) struct Href {
    text: String,
    /// `text` starts with this many bytes of `http://` and a [`plain_host`]; 0: it does not.
    origin: usize,
    /// A parse leaves that host as it is ([`fixed_host`]).
    fixed: bool,
}

impl Href {
    pub(super) fn as_str(&self) -> &str {
        &self.text
    }

    pub(super) fn capacity(&self) -> usize {
        self.text.capacity()
    }
}

/// Whether `host` is the host of an `http` href as it is: `[a-z0-9._-]+`, with no port or a port
/// from 1000 on with no leading zero (`reValidHost`: 80 leaves the href, so a short port parses).
fn plain_host(host: &[u8]) -> bool {
    let (name, port) = match host.iter().position(|&b| b == b':') {
        Some(i) => (host.get(..i), host.get(i + 1..)),
        None => (Some(host), None),
    };
    let name_ok = name.is_some_and(|n| {
        !n.is_empty()
            && n.iter()
                .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b'-'))
    });
    let port_ok = match port {
        None => true,
        Some([first, rest @ ..]) => {
            let digits = rest.iter().all(u8::is_ascii_digit);
            match first {
                b'1'..=b'5' => digits && matches!(rest.len(), 3 | 4),
                b'6'..=b'9' => digits && rest.len() == 3,
                _ => false,
            }
        }
        Some([]) => false,
    };
    name_ok && port_ok
}

/// Whether a parse leaves the [`plain_host`] `host` as it is. False for a last label that starts
/// with a digit (the host can be an IPv4 address, which a parse changes or refuses: `127.1`), but
/// for an address in its one form (`127.0.0.1`); and for a label of punycode, which a parse decodes.
fn fixed_host(host: &[u8]) -> bool {
    let name = host.split(|&b| b == b':').next().unwrap_or_default();
    if name.windows(4).any(|w| w == b"xn--") {
        return false;
    }
    let last = name.strip_suffix(b".").unwrap_or(name);
    match last.rsplit(|&b| b == b'.').next() {
        Some([first, ..]) if !first.is_ascii_digit() => true,
        _ => {
            let mut parts = 0;
            name.split(|&b| b == b'.').all(|part| {
                parts += 1;
                match part {
                    [b'0'] => true,
                    [b'1'..=b'9', rest @ ..]
                        if rest.len() < 3 && rest.iter().all(u8::is_ascii_digit) =>
                    {
                        part.iter().fold(0, |n, b| n * 10 + u32::from(b - b'0')) < 256
                    }
                    _ => false,
                }
            }) && parts == 4
        }
    }
}

/// A byte of a target that can start a dot segment.
const DOT: u8 = 1;
/// A byte of a target that needs a parse.
const ODD: u8 = 2;
/// `%`: hono parses such a target. A parse keeps the byte.
const PERCENT: u8 = 4;
/// `?`: the query starts here, or before.
const QUERY: u8 = 8;
/// `'`: a parse makes it `%27` in a query.
const QUOTE: u8 = 16;

/// The class of each byte of a target. Not [`ODD`] and not [`PERCENT`]: the byte stays as it is in
/// the path, the query and the fragment of an href, and only a [`DOT`] needs a look at its
/// neighbours (`reValidRequestUrl`).
const CLASS: [u8; 256] = {
    let mut table = [0; 256];
    let mut rest: &mut [u8] = &mut table;
    let mut b = 0u8;
    while let [slot, tail @ ..] = rest {
        *slot = match b {
            b'.' => DOT,
            b'%' => PERCENT,
            b'?' => QUERY,
            b'\'' => QUOTE,
            b'!' | b'#' | b'$' | b'&'..=b';' | b'=' | b'@'..=b'[' | b']' | b'_' => 0,
            b'a'..=b'z' | b'~' => 0,
            _ => ODD,
        };
        rest = tail;
        b = b.wrapping_add(1);
    }
    table
};

/// The classes of the bytes of `target`, joined.
fn classes(target: &[u8]) -> u8 {
    target.iter().fold(0, |seen, &b| {
        seen | CLASS.get(usize::from(b)).copied().unwrap_or(ODD)
    })
}

/// Whether hono takes `target` (its classes: `seen`) as the end of an href as it is.
fn plain_target(target: &[u8], seen: u8) -> bool {
    seen & (ODD | PERCENT) == 0 && (seen & DOT == 0 || !dot_segment(target))
}

/// Whether a parse leaves `target` (its classes: `seen`) as it is, with a `%` in it. hono parses
/// each target with a `%`, and a parse keeps a `%` and what is behind it, also `%27` and `%zz`. What
/// it changes: an [`ODD`] byte, a dot segment (the encoded ones are refused before: [`check_path`])
/// and a `'` in the query, which is `%27` in the href.
fn percent_needs_no_parse(target: &[u8], seen: u8) -> bool {
    seen & ODD == 0
        && seen & (QUERY | QUOTE) != QUERY | QUOTE
        && (seen & DOT == 0 || !dot_segment(target))
}

/// Whether a segment of `target` is `.` or `..` (`reDotSegment`).
fn dot_segment(target: &[u8]) -> bool {
    let mut rest = target;
    while let Some(i) = rest.iter().position(|&b| b == b'/') {
        rest = rest.get(i + 1..).unwrap_or_default();
        let after = match rest {
            [b'.', b'.', after @ ..] | [b'.', after @ ..] => after,
            _ => continue,
        };
        if matches!(after, [] | [b'/' | b'?' | b'#', ..]) {
            return true;
        }
    }
    false
}

/// Whether a segment of `path` is a `.` or `..` with at least one of its dots as `%2e`
/// (`reEncodedDotSegment`).
fn encoded_dot_segment(path: &[u8]) -> bool {
    /// The bytes after one dot (`.` or `%2e`), and whether it was encoded.
    fn dot(s: &[u8]) -> Option<(&[u8], bool)> {
        match s {
            [b'.', rest @ ..] => Some((rest, false)),
            [b'%', b'2', b'e' | b'E', rest @ ..] => Some((rest, true)),
            _ => None,
        }
    }
    let mut rest = path;
    while let Some(i) = rest.iter().position(|&b| b == b'/') {
        rest = rest.get(i + 1..).unwrap_or_default();
        let Some((one, first)) = dot(rest) else {
            continue;
        };
        let (after, encoded) = match dot(one) {
            Some((two, second)) => (two, first || second),
            None => (one, first),
        };
        if encoded && matches!(after, [] | [b'/' | b'#', ..]) {
            return true;
        }
    }
    false
}

/// `validateRequestTarget`: no backslash in the path and no encoded dot segment.
fn check_path(target: &[u8]) -> Result<(), BadTarget> {
    let path = target.split(|&b| b == b'?').next().unwrap_or_default();
    if path.contains(&b'\\') || encoded_dot_segment(path) {
        return Err(BadTarget);
    }
    Ok(())
}

/// Appends `bytes` as text: each byte is the char of its value (node reads a head as Latin-1).
fn push(out: &mut String, bytes: &[u8]) {
    match std::str::from_utf8(bytes) {
        Ok(s) if s.is_ascii() => out.push_str(s),
        _ => out.extend(bytes.iter().map(|&b| char::from(b))),
    }
}

/// `out` = its href.
fn parse(out: &mut String) -> Result<(), BadTarget> {
    let url = ep9_url::parse(out.as_bytes(), None).map_err(|_| BadTarget)?;
    out.clear();
    out.push_str(url.href());
    Ok(())
}

/// Writes the URL of a request for `target` on `host` (the `Host` value) to `href`. No
/// allocation on the fast path when `href` has the room.
pub(super) fn url_of(host: &[u8], target: &[u8], href: &mut Href) -> Result<(), BadTarget> {
    let Href {
        text: out,
        origin,
        fixed,
    } = href;
    if target.first() != Some(&b'/') {
        *origin = 0;
        out.clear();
        if target.starts_with(b"http://") || target.starts_with(b"https://") {
            check_path(target)?;
            push(out, target);
            return parse(out);
        }
        return Err(BadTarget);
    }
    if *origin > 0 && out.as_bytes().get(SCHEME.len()..*origin) == Some(host) {
        out.truncate(*origin);
    } else {
        out.clear();
        out.push_str(SCHEME);
        push(out, host);
        *origin = if plain_host(host) { out.len() } else { 0 };
        *fixed = *origin > 0 && fixed_host(host);
    }
    if *origin > 0 {
        push(out, target);
        let seen = classes(target);
        if plain_target(target, seen) {
            return Ok(());
        }
        check_path(target)?;
        if *fixed && percent_needs_no_parse(target, seen) {
            return Ok(());
        }
        *origin = 0;
        return parse(out);
    }
    check_path(target)?;
    push(out, target);
    let url = ep9_url::parse(out.as_bytes(), None).map_err(|_| BadTarget)?;
    // `host` with no `:<digits>` end, in lower case.
    let name = match host.iter().rposition(|&b| b == b':') {
        Some(i)
            if host
                .get(i + 1..)
                .is_some_and(|p| !p.is_empty() && p.iter().all(u8::is_ascii_digit)) =>
        {
            host.get(..i).unwrap_or_default()
        }
        _ => host,
    };
    if !url.hostname().as_bytes().eq_ignore_ascii_case(name) {
        return Err(BadTarget);
    }
    out.clear();
    out.push_str(url.href());
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::{
        BadTarget, CLASS, DOT, Href, ODD, PERCENT, QUERY, QUOTE, fixed_host, parse, plain_host,
        url_of,
    };

    fn url(host: &str, target: &[u8]) -> Option<String> {
        let mut out = Href {
            text: "old".to_string(),
            ..Href::default()
        };
        url_on(&mut out, host, target)
    }

    /// The URL of a request behind the ones that wrote `out`.
    fn url_on(out: &mut Href, host: &str, target: &[u8]) -> Option<String> {
        match url_of(host.as_bytes(), target, out) {
            Ok(()) => Some(out.as_str().to_string()),
            Err(BadTarget) => None,
        }
    }

    /// The bytes of `reValidRequestUrl`, and the ones with a class of their own.
    #[test]
    fn the_classes_of_the_bytes() {
        for (b, &class) in (0..=255).zip(&CLASS) {
            let plain = matches!(
                b,
                b'!' | b'#' | b'$' | b'&'..=b';' | b'=' | b'?'..=b'[' | b']' | b'_' | b'a'..=b'z'
                    | b'~'
            );
            let want = match b {
                b'.' => DOT,
                b'?' => QUERY,
                b'\'' => QUOTE,
                b'%' => PERCENT,
                _ if plain => 0,
                _ => ODD,
            };
            assert_eq!(class, want, "{b}");
        }
    }

    /// The expected texts are the output of `buildUrl` of `@hono/node-server` 2.1.13 on node.
    #[test]
    fn the_url_of_a_request() {
        let cases: [(&str, &[u8], Option<&str>); 55] = [
            // No parse.
            ("127.0.0.1:3000", b"/", Some("http://127.0.0.1:3000/")),
            (
                "localhost",
                b"/a/b?x=1&y=2",
                Some("http://localhost/a/b?x=1&y=2"),
            ),
            (
                "h.example:65000",
                b"/a.b/..c/.d",
                Some("http://h.example:65000/a.b/..c/.d"),
            ),
            ("127.1:3000", b"/x", Some("http://127.1:3000/x")),
            // A parse of the target.
            ("h:3000", b"/a b", Some("http://h:3000/a%20b")),
            ("h:3000", b"/%41%zz", Some("http://h:3000/%41%zz")),
            ("h:3000", b"/a/../b", Some("http://h:3000/b")),
            ("h:3000", b"/a/..", Some("http://h:3000/")),
            ("h:3000", b"/./b", Some("http://h:3000/b")),
            ("h:3000", b"/a/.?q", Some("http://h:3000/a/?q")),
            ("h:3000", b"/a?\\", Some("http://h:3000/a?\\")),
            ("h:3000", b"/a?/%2e%2e/b", Some("http://h:3000/a?/%2e%2e/b")),
            ("h:3000", b"/\xe9", Some("http://h:3000/%C3%A9")),
            ("h:3000", b"/%2ea", Some("http://h:3000/%2ea")),
            // A `%`, with no parse (where hono parses) and with one.
            (
                "h:3000",
                b"/a%20b?q=%41%zz&%",
                Some("http://h:3000/a%20b?q=%41%zz&%"),
            ),
            (
                "h:3000",
                b"/%C3%a9/%2F?#%",
                Some("http://h:3000/%C3%a9/%2F?#%"),
            ),
            ("h:3000", b"/%27'?q=%27", Some("http://h:3000/%27'?q=%27")),
            (
                "h:3000",
                b"/%27?q='%27'",
                Some("http://h:3000/%27?q=%27%27%27"),
            ),
            ("h:3000", b"/%20?q#'", Some("http://h:3000/%20?q#'")),
            ("h:3000", b"//x//%20", Some("http://h:3000//x//%20")),
            ("h:3000", b"//%2e%2e/%20", None),
            (
                "h:3000",
                b"/%2e%2e%2e/.%2ex",
                Some("http://h:3000/%2e%2e%2e/.%2ex"),
            ),
            ("h:3000", b"/a/../%20", Some("http://h:3000/%20")),
            ("h:3000", b"/%20/.", Some("http://h:3000/%20/")),
            ("h:3000", b"/%20?/../", Some("http://h:3000/%20?/../")),
            ("h:3000", b"/%20\xe9", Some("http://h:3000/%20%C3%A9")),
            ("h:3000", b"/%20\\", None),
            ("h:3000", b"/%20?\\", Some("http://h:3000/%20?\\")),
            ("127.0.0.1:3000", b"/%20", Some("http://127.0.0.1:3000/%20")),
            ("127.1:3000", b"/%20", Some("http://127.0.0.1:3000/%20")),
            ("0x7f.1:3000", b"/%20", Some("http://127.0.0.1:3000/%20")),
            ("127.0.0.01", b"/%20", Some("http://127.0.0.1/%20")),
            ("1.2.3.256", b"/%20", None),
            ("xn--a:3000", b"/", Some("http://xn--a:3000/")),
            ("xn--a:3000", b"/%20", Some("http://xn--a:3000/%20")),
            // A parse of the host.
            ("h:80", b"/", Some("http://h/")),
            ("h:443", b"/", Some("http://h:443/")),
            ("LocalHost:3000", b"/A", Some("http://localhost:3000/A")),
            ("[::1]:3000", b"/", Some("http://[::1]:3000/")),
            ("h:60000", b"/", Some("http://h:60000/")),
            // Refused.
            ("h:65536", b"/", None),
            ("127.1:80", b"/", None),
            ("u@h", b"/", None),
            ("h/x", b"/", None),
            ("h x", b"/", None),
            ("\u{e9}.com", b"/", None),
            ("h:3000", b"/a\\b", None),
            ("h:3000", b"/%2e%2e/b", None),
            ("h:3000", b"/a/.%2E", None),
            ("h:3000", b"/%2e", None),
            ("h:3000", b"*", None),
            ("h:3000", b"h:80", None),
            // The absolute form: the Host value is not read.
            ("h:3000", b"http://other/a/../b", Some("http://other/b")),
            ("h:3000", b"https://other:443/", Some("https://other/")),
            ("h:3000", b"http://", None),
        ];
        for (host, target, want) in cases {
            let t = String::from_utf8_lossy(target);
            assert_eq!(url(host, target).as_deref(), want, "{host} {t}");
        }
        // One connection after another: a request takes nothing from the ones before it.
        for (host_1, target_1, want_1) in cases {
            for (host_2, target_2, want_2) in cases {
                let mut out = Href::default();
                for (host, target, want) in [
                    (host_1, target_1, want_1),
                    (host_2, target_2, want_2),
                    (host_1, target_1, want_1),
                ] {
                    let got = url_on(&mut out, host, target);
                    assert_eq!(
                        got.as_deref(),
                        want,
                        "{host_1} {host_2} {target_1:?} {target_2:?}"
                    );
                }
            }
        }
        // A host that starts as the one before it, and a target that looks like the end of a host.
        let mut out = Href::default();
        for host in ["h", "h:3000", "h:30001", "h:3000", "h", "hh", "h"] {
            let want = format!("http://{host}/:3000");
            assert_eq!(url_on(&mut out, host, b"/:3000"), Some(want));
        }
        assert_eq!(url("h:3000", b""), None);
        assert_eq!(url("h:3000", b"http://h/%2e%2e/"), None);
    }

    /// The numbers of a small generator (the same ones in each run).
    struct Numbers(u64);

    impl Numbers {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % n as u64) as usize
        }

        /// Up to `most` of `parts`, joined.
        fn text(&mut self, parts: &[&str], most: usize) -> String {
            (0..self.below(most + 1))
                .map(|_| parts[self.below(parts.len())])
                .collect()
        }
    }

    /// A host that [`fixed_host`] takes is the host of the href of a parse.
    #[test]
    fn a_parse_leaves_a_fixed_host_as_it_is() {
        let parts = [
            ".",
            ".",
            "0",
            "1",
            "9",
            "25",
            "255",
            "256",
            "0x",
            "x",
            "a",
            "f",
            "-",
            "--",
            "_",
            "xn",
            "xn--",
            "com",
            "localhost",
            "127.0.0.1",
            "10.",
        ];
        let mut numbers = Numbers(0x9E37_79B9_7F4A_7C15);
        let (mut fixed, mut other) = (0, 0);
        for _ in 0..60_000 {
            let mut host = numbers.text(&parts, 6);
            host.push_str(["", ":3000", ":59999"][numbers.below(3)]);
            if !plain_host(host.as_bytes()) {
                continue;
            }
            let href = format!("http://{host}/");
            let mut parsed = href.clone();
            let same = parse(&mut parsed).is_ok() && parsed == href;
            if fixed_host(host.as_bytes()) {
                assert!(same, "{host}: {parsed}");
                fixed += 1;
            } else {
                other += 1;
            }
        }
        assert!(fixed > 10_000 && other > 10_000, "{fixed} {other}");
        for host in [
            "localhost",
            "127.0.0.1:3000",
            "a.example",
            "a.b.",
            "0.0.0.0",
            "a_b",
        ] {
            assert!(fixed_host(host.as_bytes()), "{host}");
        }
        for host in [
            "127.1",
            "1",
            "a.1",
            "1.2.3.4.",
            "1.2.3.256",
            "a.0x1",
            ".",
            "a..",
            "a.xn--b",
        ] {
            assert!(!fixed_host(host.as_bytes()), "{host}");
        }
    }

    /// The rule of hono for a target with a `%` on a host that it takes: the checks of the target,
    /// then the href of a parse.
    fn percent_by_parse(host: &str, target: &[u8]) -> Option<String> {
        super::check_path(target).ok()?;
        let mut text = format!("http://{host}");
        super::push(&mut text, target);
        parse(&mut text).ok()?;
        Some(text)
    }

    /// 200,000 targets with a `%`: the URL is the one of a parse.
    #[test]
    fn a_percent_gives_the_url_of_a_parse() {
        let parts = [
            "%", "%2", "%20", "%27", "%2e", "%2E", "%2f", "%zz", "%C3%A9", ".", "..", "/", "/",
            "/", "//", "?", "#", "'", "\\", "a", "users", "Z", "0", "=", "&", ";", ":", "@", "[",
            "]", "~", "+", "|", "^", "`", "{", "\"", "<", " ", "\t", "\u{e9}", "http://",
        ];
        let hosts = [
            "h",
            "h.example:3000",
            "127.0.0.1:3000",
            "127.1:3000",
            "1.2.3.256",
            "xn--a",
        ];
        let mut numbers = Numbers(0x2545_F491_4F6C_DD1D);
        let mut out = Href::default();
        let (mut seen, mut kept) = (0, 0);
        while seen < 200_000 {
            // Mostly plain parts, so that many targets need no parse.
            let few = if numbers.below(4) == 0 {
                parts.len()
            } else {
                33
            };
            let target = format!("/{}", numbers.text(&parts[..few], 9));
            if !target.contains('%') {
                continue;
            }
            seen += 1;
            let host = hosts[numbers.below(hosts.len())];
            let got = url_on(&mut out, host, target.as_bytes());
            assert_eq!(
                got,
                percent_by_parse(host, target.as_bytes()),
                "{host} {target}"
            );
            kept += u32::from(out.origin > 0 && got.is_some());
        }
        assert!(kept > 20_000, "{kept}");
    }
}
